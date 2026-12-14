//! The desk: the protocol's own market maker, the liquidity every market starts with.
//!
//! One account (the house) quotes every listed market from one capital number. Most markets
//! trade by request for quote (RFQ): a trader asks for a price for a size, the desk answers with
//! a firm two-way price that holds for a few seconds, and the trader takes it or not. Markets
//! that trade enough get a central order book, where the desk keeps a ladder at the inside and
//! anyone else may quote too. Its risk is bounded by the capital: a gross inventory limit across
//! all markets and a limit per market. A side that would break a limit is not quoted; a side
//! that brings inventory back always is.

use crate::curve::Curve;
use crate::exchange::{AcctKind, Exchange, OrderAck, OrderType, PlaceParams, Tif, MAKER_FEE, MARKET_BAND, MAX_ORDER_QTY, MIN_NOTIONAL, TAKER_FEE};
use crate::market::{DeskQuote, Kind, MarketState, Venue, PLAYER_IMPACT_NOTIONAL, TEAM_IMPACT_NOTIONAL};
use crate::util::{d2f, f2d, now_ms, to_tick, Round};
use engine::Side;
use rust_decimal::prelude::Signed;
use rust_decimal::Decimal;
use rust_decimal_macros::dec;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// What the desk runs with at launch, unless FRANCHISE_DESK_CAPITAL says otherwise.
pub const LAUNCH_CAPITAL: Decimal = dec!(2000);
/// one trader's live quotes at a time
const MAX_LIVE_QUOTES: usize = 20;
/// an expired quote is kept this long, so taking it late says it expired rather than "not found"
const QUOTE_GRACE_MS: i64 = 60_000;
/// the most the desk holds in one market however big its capital (the old house's limits)
const TEAM_CAP: f64 = 4_000_000.0;
const PLAYER_CAP: f64 = 400_000.0;
/// the book ladder's first level (USD) before the capital limits, and how many levels a side
const TEAM_LEVEL: f64 = 60_000.0;
const PLAYER_LEVEL: f64 = 6_000.0;
const LEVELS: usize = 8;
/// an RFQ price is this much wider than the book's …
const RFQ_WIDEN: f64 = 1.5;
/// … and never wider than this either side of the centre
const MAX_HALF_SPREAD: f64 = 0.05;
/// a book market stands at least this long before it can go back to RFQ
const MIN_BOOK_SECS: i64 = 7 * 86_400;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DeskConfig {
    /// what the desk may put at risk (USD); None = the house account's whole equity
    pub capital: Option<Decimal>,
    /// gross inventory limit, as a multiple of capital
    pub leverage: f64,
    /// one market's inventory limit, as a share of the gross limit
    pub market_share: f64,
    /// how long a quote stays firm
    pub quote_ttl_ms: i64,
    /// franchises and clubs trade on an order book from day one
    pub teams_on_book: bool,
    /// a player market moves to the book with this much real volume in 7 days (USD) …
    pub promote_volume: f64,
    /// … from at least this many real traders
    pub promote_traders: usize,
    /// a book market (not a team) goes back to RFQ under this 7-day volume, after a week on the book
    pub demote_volume: f64,
    /// how far the curve moves when the desk takes its whole limit in a player market (a share) …
    pub curve_move_player: f64,
    /// … and in a franchise or club market
    pub curve_move_team: f64,
    /// curves follow the model value (until outside data replaces it)
    pub repeg_on_model: bool,
}

impl Default for DeskConfig {
    fn default() -> Self {
        Self {
            capital: None,
            leverage: 5.0,
            market_share: 0.2,
            quote_ttl_ms: 10_000,
            teams_on_book: true,
            promote_volume: 25_000.0,
            promote_traders: 5,
            demote_volume: 10_000.0,
            curve_move_player: 0.01,
            curve_move_team: 0.005,
            repeg_on_model: true,
        }
    }
}

/// The desk's running totals.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DeskStats {
    pub quotes: u64,
    pub accepted: u64,
    /// trades the desk filled in RFQ markets (accepted quotes and immediate orders)
    pub rfq_fills: u64,
    /// their notional (USD)
    pub rfq_volume: f64,
    /// how many times a curve was moved to a new price
    pub repegs: u64,
    /// what those moves did to the desk's inventory (USD): position × the move × multiplier
    pub repeg_pnl: f64,
}

/// A firm two-way price for one size, good until `expires_ms`.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Quote {
    pub id: u64,
    #[serde(skip)]
    pub account: i64,
    pub market: String,
    pub qty: Decimal,
    /// what you get selling (the desk buys); None when the desk has no room on that side
    pub bid: Option<Decimal>,
    /// what you pay buying (the desk sells)
    pub ask: Option<Decimal>,
    /// the most the desk can sell you, and buy from you, right now (contracts)
    pub max_buy_qty: Decimal,
    pub max_sell_qty: Decimal,
    pub mark: f64,
    pub created_ms: i64,
    pub expires_ms: i64,
    /// the model price when quoted: a score update voids the quote
    #[serde(skip)]
    pub anchor: f64,
    /// the curve's re-peg count when quoted: a re-peg voids the quote
    #[serde(skip)]
    pub curve_gen: u64,
}

/// The desk's room, worked out once per pass: its capital, the gross limit and what it holds.
#[derive(Clone, Copy, Debug)]
pub struct Room {
    pub capital: f64,
    pub gross_cap: f64,
    pub gross: f64,
}

/// The book half-spread: 6 bps on a team, 20 bps on a player scaled by position volatility and
/// injury, half as much again on game days.
pub fn half_spread(m: &MarketState) -> f64 {
    let (vol, inj, game) = m.risk_parts();
    let base = match m.kind {
        Kind::Team => 0.0006,
        Kind::Player => 0.0020 * vol * inj,
    };
    base * game
}

/// Where a market's curve starts: partly the model, partly the index and the mark. Once a
/// market has a curve, the curve sets the desk's prices and this is no longer used for them.
pub fn fair(m: &MarketState) -> f64 {
    0.25 * m.anchor + 0.45 * m.index + 0.3 * m.mark
}

fn impact_notional(m: &MarketState) -> f64 {
    match m.kind {
        Kind::Team => TEAM_IMPACT_NOTIONAL,
        Kind::Player => PLAYER_IMPACT_NOTIONAL,
    }
}

fn cancelled() -> OrderAck {
    OrderAck { order_id: 0, status: "cancelled", filled: Decimal::ZERO, avg_price: None, remaining: Decimal::ZERO }
}

impl Exchange {
    /// The capital the desk sizes from: its setting, never more than the house actually has.
    pub fn desk_capital(&self) -> f64 {
        let eq = d2f(self.equity(self.house_id)).max(0.0);
        match self.desk.capital {
            Some(c) => d2f(c).max(0.0).min(eq),
            None => eq,
        }
    }

    pub fn desk_room(&self) -> Room {
        let capital = self.desk_capital();
        let gross = self
            .positions
            .get(&self.house_id)
            .map(|ps| ps.iter().filter_map(|(sym, p)| self.markets.get(sym).map(|m| d2f(p.size.abs()) * m.mark * d2f(m.mult))).sum())
            .unwrap_or(0.0);
        Room { capital, gross_cap: capital * self.desk.leverage, gross }
    }

    /// One market's inventory limit (USD).
    fn market_cap(&self, m: &MarketState, room: &Room) -> f64 {
        let kind = match m.kind {
            Kind::Team => TEAM_CAP,
            Kind::Player => PLAYER_CAP,
        };
        kind.min(room.gross_cap * self.desk.market_share).max(0.0)
    }

    /// The desk's position here (contracts), how far it may run either way (contracts) and a
    /// contract's value at the mark.
    fn desk_reach(&self, m: &MarketState, room: &Room) -> (f64, f64, f64) {
        let u = m.mark * d2f(m.mult);
        let p = d2f(self.position(self.house_id, &m.symbol).size);
        if u <= 0.0 {
            return (p, 0.0, 0.0);
        }
        let other = (room.gross - p.abs() * u).max(0.0);
        let limit = self.market_cap(m, room).min(room.gross_cap - other).max(0.0);
        (p, limit / u, u)
    }

    /// How far the curve moves when the desk takes its whole limit here (a share of the price).
    fn curve_move(&self, m: &MarketState) -> f64 {
        match m.kind {
            Kind::Team => self.desk.curve_move_team,
            Kind::Player => self.desk.curve_move_player,
        }
    }

    /// The curve's depth for this market from the desk's capital now: taking the market's own
    /// limit moves the curve by the set share, however much the desk holds elsewhere. A desk that
    /// holds more than that limit (the capital was lowered) sizes from what it holds, so the
    /// curve still reaches its position.
    fn curve_depth(&self, m: &MarketState, room: &Room) -> f64 {
        let u = m.mark * d2f(m.mult);
        let p = d2f(self.position(self.house_id, &m.symbol).size);
        let limit = if u > 0.0 { self.market_cap(m, room) / u } else { 0.0 };
        Curve::depth_for(limit.max(p.abs()), self.curve_move(m))
    }

    /// Re-size each curve to the depth the desk's capital and settings call for now, keeping its
    /// price at the desk's position; live quotes in a re-sized market are void. Without `force`,
    /// only a curve more than twice too deep or too shallow is re-sized, so the mark's drift
    /// doesn't void quotes every second. Not a re-peg: the price doesn't move.
    pub fn resize_curves(&mut self, force: bool) {
        let room = self.desk_room();
        self.resize_curves_in(force, &room);
    }

    fn resize_curves_in(&mut self, force: bool, room: &Room) {
        let house = self.house_id;
        let sized: Vec<(String, Curve)> = self
            .markets
            .values()
            .filter_map(|m| {
                let mut c = m.curve?;
                let target = self.curve_depth(m, room);
                let off = if force { target != c.depth } else { !(0.5..=2.0).contains(&(target / c.depth)) };
                if !off {
                    return None;
                }
                let p = d2f(self.position(house, &m.symbol).size);
                let px = c.price(p)?;
                let before = c;
                c.repeg(p, px, target);
                (c != before).then(|| (m.symbol.clone(), c))
            })
            .collect();
        for (sym, c) in sized {
            self.markets.get_mut(&sym).unwrap().curve = Some(c);
        }
    }

    /// Give a market its curve if it has none: priced at the desk's fair value for the position
    /// it holds, so nothing jumps. Delisted markets get one too, for closing trades.
    pub(crate) fn ensure_curve(&mut self, sym: &str, room: &Room) {
        let Some(m) = self.markets.get(sym) else { return };
        if m.curve.is_some() {
            return;
        }
        let f = fair(m);
        let (p, _, u) = self.desk_reach(m, room);
        if !(f > 0.0 && u > 0.0) {
            return;
        }
        let c = Curve::priced_at(f, p, self.curve_depth(m, room), m.anchor);
        if c.price(p).is_some() {
            self.markets.get_mut(sym).unwrap().curve = Some(c);
        }
    }

    /// The desk's price here: its curve's price at the position the desk holds.
    pub fn desk_centre(&self, sym: &str) -> Option<f64> {
        let m = self.markets.get(sym)?;
        m.curve?.price(d2f(self.position(self.house_id, sym).size))
    }

    /// Move a market's curve so the desk's price there is `price`: the one place an outside
    /// price enters (today the model value, later outside data; an admin can call it too). Live
    /// quotes in the market are void, a book ladder re-lays on its next pass, and what the move
    /// does to the desk's inventory is counted. Returns that amount (USD).
    pub fn repeg(&mut self, sym: &str, price: f64) -> Result<f64, String> {
        let room = self.desk_room();
        let pnl = self.repeg_in(sym, price, &room)?;
        self.refresh_desk_quote(sym, &room);
        Ok(pnl)
    }

    fn repeg_in(&mut self, sym: &str, price: f64, room: &Room) -> Result<f64, String> {
        if !(price.is_finite() && price > 0.0) {
            return Err("price must be a positive number".into());
        }
        if !self.markets.contains_key(sym) {
            return Err(format!("unknown market {sym}"));
        }
        self.ensure_curve(sym, room);
        let m = &self.markets[sym];
        let Some(mut c) = m.curve else { return Err(format!("{sym} has no desk price to move yet")) };
        let p = d2f(self.position(self.house_id, sym).size);
        let (depth, mult) = (self.curve_depth(m, room), d2f(m.mult));
        let moved = c.repeg(p, price, depth);
        if Some(c) == m.curve {
            return Err(format!("the curve can't be set to {price} here"));
        }
        let pnl = p * moved * mult;
        self.markets.get_mut(sym).unwrap().curve = Some(c);
        self.desk_stats.repegs += 1;
        self.desk_stats.repeg_pnl += pnl;
        Ok(pnl)
    }

    /// Curves follow the model value: when it changes, the curve moves by the same proportion,
    /// so it keeps what trading taught it and adds the news. With following off, the curve holds
    /// and the new model value is noted, so turning it back on never replays old news. A model
    /// value that isn't a positive number is ignored.
    fn follow_models(&mut self, room: &Room) {
        let follow = self.desk.repeg_on_model;
        let house = self.house_id;
        let news: Vec<(String, f64, Option<f64>)> = self
            .markets
            .values()
            .filter(|m| !m.delisted)
            .filter_map(|m| {
                let c = m.curve?;
                let model = m.anchor;
                if !(model.is_finite() && model > 0.0) || model == c.model_ref {
                    return None;
                }
                // a curve that never saw a good model value starts following from this one
                let target = (follow && c.model_ref.is_finite() && c.model_ref > 0.0)
                    .then(|| c.price(d2f(self.position(house, &m.symbol).size)))
                    .flatten()
                    .map(|px| px * model / c.model_ref);
                Some((m.symbol.clone(), model, target))
            })
            .collect();
        for (sym, model, target) in news {
            if let Some(t) = target {
                let _ = self.repeg_in(&sym, t, room);
            }
            if let Some(c) = self.markets.get_mut(&sym).and_then(|m| m.curve.as_mut()) {
                c.model_ref = model;
            }
        }
    }

    /// The most the desk can trade with a client on `client_side` right now (contracts): as much
    /// as brings it back to flat, plus what its limits allow beyond.
    pub fn desk_max_qty(&self, sym: &str, client_side: Side, room: &Room) -> Decimal {
        let Some(m) = self.markets.get(sym) else { return Decimal::ZERO };
        let (p, reach, u) = self.desk_reach(m, room);
        if u <= 0.0 {
            return Decimal::ZERO;
        }
        // a client buy leaves the desk at p − q, which may go down to −reach
        let q = match client_side {
            Side::Buy => p + reach,
            Side::Sell => reach - p,
        };
        f2d((q.max(0.0) + 1e-9).floor())
    }

    /// The price for `qty` contracts, before checking the desk's room: the curve's average price
    /// over the trade, plus the RFQ half-spread. The curve's own move does what size widening and
    /// leaning against inventory used to. None without a curve, past its end, or when rounding to
    /// the tick would put the price on the wrong side of the curve (a market cheaper than a tick).
    fn desk_px(&self, m: &MarketState, client_side: Side, qty: f64) -> Option<Decimal> {
        let c = m.curve?;
        let p = d2f(self.position(self.house_id, &m.symbol).size);
        let centre = c.price(p)?;
        let hs = (half_spread(m) * RFQ_WIDEN).min(MAX_HALF_SPREAD);
        let px = match client_side {
            Side::Buy => to_tick(c.avg_buy(p, qty)? * (1.0 + hs), m.tick, Round::Up),
            Side::Sell => to_tick(c.avg_sell(p, qty)? * (1.0 - hs), m.tick, Round::Down),
        };
        let x = d2f(px);
        let sided = match client_side {
            Side::Buy => x > centre,
            Side::Sell => x < centre,
        };
        (px > Decimal::ZERO && sided).then_some(px)
    }

    /// Ask the desk for a two-way price for `qty` contracts. A side the desk has no room for
    /// comes back empty, with the most it can do.
    pub fn request_quote(&mut self, id: i64, sym: &str, qty: Decimal) -> Result<Quote, String> {
        self.kind_of(id).ok_or("unknown account")?;
        let m = self.markets.get(sym).ok_or_else(|| format!("unknown market {sym}"))?;
        if m.venue != Venue::Rfq {
            return Err("This market has an order book: place an order instead of asking for a quote.".into());
        }
        let qty = qty.trunc();
        if qty < Decimal::ONE {
            return Err("quantity must be at least 1 contract".into());
        }
        if qty > MAX_ORDER_QTY {
            return Err("quantity is too large".into());
        }
        let now = now_ms();
        self.quotes.retain(|_, q| q.expires_ms + QUOTE_GRACE_MS > now);
        if self.quotes.values().filter(|q| q.account == id && q.expires_ms > now).count() >= MAX_LIVE_QUOTES {
            return Err(format!("you already have {MAX_LIVE_QUOTES} live quotes: take one or wait a few seconds"));
        }
        let room = self.desk_room();
        self.ensure_curve(sym, &room);
        let mut max_buy = self.desk_max_qty(sym, Side::Buy, &room);
        let mut max_sell = self.desk_max_qty(sym, Side::Sell, &room);
        let m = &self.markets[sym];
        if m.delisted {
            // closing only
            let pos = self.position(id, sym).size;
            if pos.is_zero() {
                return Err("this market is delisted — closing orders only".into());
            }
            if pos > Decimal::ZERO {
                max_buy = Decimal::ZERO;
                max_sell = max_sell.min(pos);
            } else {
                max_sell = Decimal::ZERO;
                max_buy = max_buy.min(-pos);
            }
        }
        let ask = if max_buy >= qty { self.desk_px(m, Side::Buy, d2f(qty)) } else { None };
        let bid = if max_sell >= qty { self.desk_px(m, Side::Sell, d2f(qty)) } else { None };
        let q = Quote {
            id: self.next_quote_id,
            account: id,
            market: sym.to_string(),
            qty,
            bid,
            ask,
            max_buy_qty: max_buy,
            max_sell_qty: max_sell,
            mark: m.mark,
            created_ms: now,
            expires_ms: now + self.desk.quote_ttl_ms,
            anchor: m.anchor,
            curve_gen: m.curve.map_or(0, |c| c.gen),
        };
        self.next_quote_id += 1;
        self.desk_stats.quotes += 1;
        if bid.is_some() || ask.is_some() {
            self.quotes.insert(q.id, q.clone());
        }
        Ok(q)
    }

    /// Take a quote: buy at its ask or sell at its bid, for its whole size. A quote is used once;
    /// it is void once expired or after a score update moves the model price.
    pub fn accept_quote(&mut self, id: i64, quote_id: u64, side: Side, reduce_only: bool) -> Result<OrderAck, String> {
        let now = now_ms();
        let q = self.quotes.get(&quote_id).filter(|q| q.account == id).cloned().ok_or("quote not found — it was used, or it expired")?;
        let void = |ex: &mut Exchange, why: &str| -> Result<OrderAck, String> {
            ex.quotes.remove(&quote_id);
            Err(why.to_string())
        };
        if now > q.expires_ms {
            return void(self, "This quote has expired. Ask for a new price.");
        }
        let Some(m) = self.markets.get(&q.market) else { return void(self, "unknown market") };
        if m.venue != Venue::Rfq {
            return void(self, "This market has moved to the order book. Place an order instead.");
        }
        if m.anchor != q.anchor {
            return void(self, "The price moved since this quote (a game update). Ask for a new price.");
        }
        if m.curve.map_or(true, |c| c.gen != q.curve_gen) {
            return void(self, "The price moved since this quote. Ask for a new price.");
        }
        let delisted = m.delisted;
        let price = match side {
            Side::Buy => q.ask,
            Side::Sell => q.bid,
        }
        .ok_or("The desk didn't quote that side for this size.")?;
        let room = self.desk_room();
        if self.desk_max_qty(&q.market, side, &room) < q.qty {
            return void(self, "The desk's room on that side has changed. Ask for a new price.");
        }
        let reduce = reduce_only || delisted;
        if reduce {
            let pos = self.position(id, &q.market).size;
            if pos.is_zero() || pos.signum() == side.sign() {
                return Err("reduce-only order would not reduce your position".into());
            }
            if q.qty > pos.abs() {
                return Err(format!("this quote is for more than your position — ask for {} to close it", pos.abs()));
            }
        }
        let ack = self.desk_fill(id, &q.market, side, q.qty, price, reduce)?;
        self.quotes.remove(&quote_id);
        self.desk_stats.accepted += 1;
        Ok(ack)
    }

    /// An order in an RFQ market: market and immediate orders trade at the desk's price at once,
    /// as much as the desk has room for; resting and post-only orders have no book to go to.
    pub(crate) fn desk_take(&mut self, id: i64, p: PlaceParams) -> Result<OrderAck, String> {
        let m = self.markets.get(&p.market).ok_or_else(|| format!("unknown market {}", p.market))?;
        if p.post_only {
            return Err("This market trades by quote (RFQ), so there is no book to post on. Ask the desk for a price.".into());
        }
        if p.kind == OrderType::Limit && p.tif == Tif::Gtc && !p.reduce_only {
            return Err("This market trades by quote (RFQ): ask the desk for a price, or send a market or immediate-or-cancel order.".into());
        }
        if m.delisted && !p.reduce_only {
            return Err("this market is delisted — closing orders only".into());
        }
        let mark = m.mark;
        let mut qty = p.qty.trunc();
        if qty < Decimal::ONE {
            return Err("quantity must be at least 1 contract".into());
        }
        if qty > MAX_ORDER_QTY {
            return Err("quantity is too large".into());
        }
        if p.reduce_only {
            let pos = self.position(id, &p.market).size;
            if pos.is_zero() || pos.signum() == p.side.sign() {
                return Err("reduce-only order would not reduce your position".into());
            }
            qty = qty.min(pos.abs());
        }
        let limit = match p.kind {
            OrderType::Market => match p.side {
                Side::Buy => f2d(mark * (1.0 + MARKET_BAND)),
                Side::Sell => f2d(mark * (1.0 - MARKET_BAND)),
            },
            OrderType::Limit => p.price.ok_or("limit orders need a price")?,
        };
        if limit <= Decimal::ZERO {
            return Err("price must be positive".into());
        }
        let room = self.desk_room();
        self.ensure_curve(&p.market, &room);
        let fill = qty.min(self.desk_max_qty(&p.market, p.side, &room));
        if fill < Decimal::ONE || (p.tif == Tif::Fok && fill < qty) {
            return Ok(cancelled());
        }
        let Some(price) = self.desk_px(&self.markets[&p.market], p.side, d2f(fill)) else { return Ok(cancelled()) };
        let within = match p.side {
            Side::Buy => price <= limit,
            Side::Sell => price >= limit,
        };
        if !within {
            return Ok(cancelled());
        }
        let mut ack = self.desk_fill(id, &p.market, p.side, fill, price, p.reduce_only)?;
        if fill < qty {
            ack.status = "partial";
        }
        Ok(ack)
    }

    /// Book a trade between a client and the desk, after the same margin check an order gets.
    fn desk_fill(&mut self, id: i64, sym: &str, side: Side, qty: Decimal, price: Decimal, reduce_only: bool) -> Result<OrderAck, String> {
        let kind = self.kind_of(id).ok_or("unknown account")?;
        let m = &self.markets[sym];
        let (mult, mark) = (m.mult, f2d(m.mark));
        let notional = qty * price * mult;
        if matches!(kind, AcctKind::Human | AcctKind::Bot) {
            if !reduce_only && notional < MIN_NOTIONAL {
                return Err(format!("minimum order size is ${MIN_NOTIONAL} notional"));
            }
            // exposure is valued at mark, so a price worse than mark is an instant loss to cover
            let adverse = (qty * mult * side.sign() * (price - mark)).max(Decimal::ZERO);
            let fee = notional * TAKER_FEE;
            let eq = self.equity(id);
            if reduce_only {
                if adverse + fee > eq {
                    return Err("that close would execute too far from the mark for your remaining equity".into());
                }
            } else {
                let before = self.market_req(id, sym, Decimal::ZERO, Decimal::ZERO, Decimal::ZERO);
                let after = self.market_req(id, sym, Decimal::ZERO, Decimal::ZERO, side.sign() * qty);
                if after > before || adverse > Decimal::ZERO {
                    let need = self.margin_used(id) - before + after + fee + adverse;
                    if need > eq {
                        return Err(format!("insufficient margin: this order needs ${:.2} more collateral", need - eq));
                    }
                }
            }
        }
        let now = now_ms();
        let ts = now / 1000;
        let oid = self.next_order_id;
        self.next_order_id += 1;
        let house = self.house_id;
        self.apply_fill(id, sym, mult, side, price, qty, TAKER_FEE, "rfq", ts);
        self.apply_fill(house, sym, mult, side.opposite(), price, qty, MAKER_FEE, "maker", ts);
        self.note_organic(id, sym, d2f(notional), ts);
        let src = self.flow_src(id);
        let m = self.markets.get_mut(sym).unwrap();
        m.record_trade(now, price, qty, side);
        m.push_flow(now, "fill", side, price, qty, src);
        self.desk_stats.rfq_fills += 1;
        self.desk_stats.rfq_volume += d2f(notional);
        // the desk's standing price leans on its new inventory; the mark follows each second
        let room = self.desk_room();
        self.refresh_desk_quote(sym, &room);
        Ok(OrderAck { order_id: oid, status: "filled", filled: qty, avg_price: Some(price), remaining: Decimal::ZERO })
    }

    /// The desk's standing price in an RFQ market, for an impact-sized trade (or what its limit allows).
    fn refresh_desk_quote(&mut self, sym: &str, room: &Room) {
        let Some(m) = self.markets.get(sym) else { return };
        if m.venue != Venue::Rfq || m.delisted {
            self.markets.get_mut(sym).unwrap().desk_quote = None;
            return;
        }
        let (_, _, u) = self.desk_reach(m, room);
        if u <= 0.0 {
            return;
        }
        let size = (impact_notional(m).min(self.market_cap(m, room).max(u)) / u).max(1.0).floor();
        let (bid, ask) = (self.desk_px(m, Side::Sell, size), self.desk_px(m, Side::Buy, size));
        let depth = d2f(self.desk_max_qty(sym, Side::Buy, room).min(self.desk_max_qty(sym, Side::Sell, room))) * u;
        if let (Some(b), Some(a)) = (bid, ask) {
            self.markets.get_mut(sym).unwrap().desk_quote = Some(DeskQuote { bid: d2f(b), ask: d2f(a), depth_usd: depth });
        }
    }

    /// Every engine second: drop expired quotes, give any market without a curve one, let the
    /// curves follow the model value, and refresh the desk's standing price in each RFQ market.
    pub fn desk_tick(&mut self) {
        let now = now_ms();
        self.quotes.retain(|_, q| q.expires_ms + QUOTE_GRACE_MS > now);
        let room = self.desk_room();
        let bare: Vec<String> = self.markets.values().filter(|m| m.curve.is_none()).map(|m| m.symbol.clone()).collect();
        for sym in bare {
            self.ensure_curve(&sym, &room);
        }
        self.resize_curves_in(false, &room);
        self.follow_models(&room);
        let syms: Vec<String> = self.markets.values().filter(|m| m.venue == Venue::Rfq).map(|m| m.symbol.clone()).collect();
        for sym in syms {
            self.refresh_desk_quote(&sym, &room);
        }
    }

    /// Every two seconds: the desk's ladder in each order-book market, re-laid when the curve's
    /// price moved (a fill or a re-peg), when it is 12 seconds old, or when the flow took some of it.
    pub fn desk_requote_books(&mut self) {
        let house = self.house_id;
        if !self.mm_enabled {
            if self.open_order_count(house) > 0 {
                self.cancel_all(house, None);
                for m in self.markets.values_mut() {
                    m.mm_orders.clear();
                }
            }
            return;
        }
        let now = now_ms();
        let room = self.desk_room();
        let syms: Vec<String> = self.markets.values().filter(|m| !m.delisted && m.venue == Venue::Book).map(|m| m.symbol.clone()).collect();
        for sym in syms {
            self.ensure_curve(&sym, &room);
            let Some(centre) = self.desk_centre(&sym) else { continue };
            let m = &self.markets[&sym];
            let hs = half_spread(m);
            let placed = m.mm_orders.len();
            let resting = m.mm_orders.iter().filter(|id| m.book.get(**id).is_some()).count();
            let moved = m.mm_ref <= 0.0 || (centre - m.mm_ref).abs() / centre > hs * 0.35;
            let stale = now - m.mm_ts > 12_000;
            let hit = if placed <= 4 { resting < placed } else { resting + 2 < placed };
            if moved || stale || hit {
                self.lay_ladder(&sym, centre, hs, now, &room);
            }
        }
    }

    /// Eight levels a side along the curve, sized from the capital and never more on a side than
    /// the desk could hold if all of it filled. Each level is priced at the curve's average over
    /// its slice of size, so sweeping the ladder costs what the curve says, plus the spread.
    fn lay_ladder(&mut self, sym: &str, centre: f64, hs: f64, now: i64, room: &Room) {
        let house = self.house_id;
        let old: Vec<u64> = std::mem::take(&mut self.markets.get_mut(sym).unwrap().mm_orders);
        for id in old {
            self.remove_order(id);
        }
        let m = &self.markets[sym];
        let Some(curve) = m.curve else { return };
        let (tick, mult, kind) = (m.tick, d2f(m.mult), m.kind);
        let (p, reach, u) = self.desk_reach(m, room);
        let cap = self.market_cap(m, room);
        if u <= 0.0 || cap <= 0.0 {
            return;
        }
        let base = match kind {
            Kind::Team => TEAM_LEVEL,
            Kind::Player => PLAYER_LEVEL,
        }
        .min(cap / 10.0);
        let (mut room_buy, mut room_sell) = (((reach - p).max(0.0) + 1e-9).floor(), ((reach + p).max(0.0) + 1e-9).floor());
        // what each side has laid so far (contracts), and its outermost price
        let (mut cum_bid, mut cum_ask) = (0.0, 0.0);
        let (mut last_bid, mut last_ask): (Option<Decimal>, Option<Decimal>) = (None, None);
        let mut ids = Vec::with_capacity(LEVELS * 2);
        for k in 0..LEVELS {
            let size_mult = 1.0 + 0.6 * k as f64;
            for side in [Side::Buy, Side::Sell] {
                let left = match side {
                    Side::Buy => room_buy,
                    Side::Sell => room_sell,
                };
                if left < 1.0 {
                    continue;
                }
                let qty = (base * size_mult / (centre * mult)).round().max(1.0).min(left);
                // the desk buys at a bid (it goes to p + cum_bid + qty) and sells at an ask
                let px = match side {
                    Side::Buy => curve.avg_sell(p + cum_bid, qty).map(|a| {
                        let px = to_tick(a * (1.0 - hs), tick, Round::Down);
                        last_bid.map_or(px, |l| if px >= l { l - tick } else { px })
                    }),
                    Side::Sell => curve.avg_buy(p - cum_ask, qty).map(|a| {
                        let px = to_tick(a * (1.0 + hs), tick, Round::Up);
                        last_ask.map_or(px, |l| if px <= l { l + tick } else { px })
                    }),
                };
                // a level the curve can't price is skipped; so is one that rounding put on the
                // wrong side of the centre (a market cheaper than a tick), so the ladder never crosses
                let Some(px) = px.filter(|px| {
                    let x = d2f(*px);
                    *px > Decimal::ZERO
                        && match side {
                            Side::Buy => x < centre,
                            Side::Sell => x > centre,
                        }
                }) else {
                    continue;
                };
                let mut o = PlaceParams::limit(sym, side, f2d(qty), px);
                o.tif = Tif::Gtc;
                let Ok(ack) = self.place_order(house, o) else { continue };
                if ack.status == "resting" || ack.status == "partial" {
                    ids.push(ack.order_id);
                }
                match side {
                    Side::Buy => (room_buy, cum_bid, last_bid) = (room_buy - qty, cum_bid + qty, Some(px)),
                    Side::Sell => (room_sell, cum_ask, last_ask) = (room_sell - qty, cum_ask + qty, Some(px)),
                }
            }
        }
        let m = self.markets.get_mut(sym).unwrap();
        m.mm_orders = ids;
        m.mm_ref = centre;
        m.mm_ts = now;
    }

    /// Where a market belongs by rule: teams on the book (unless the setting says otherwise);
    /// a player moves to the book on real volume and back to RFQ when it fades.
    fn venue_by_rule(&self, m: &MarketState, now: i64) -> Venue {
        let cfg = &self.desk;
        if m.kind == Kind::Team && cfg.teams_on_book {
            return Venue::Book;
        }
        let (vol, traders) = m.organic_7d(now);
        match m.venue {
            Venue::Book if vol < cfg.demote_volume && now - m.venue_ts >= MIN_BOOK_SECS => Venue::Rfq,
            Venue::Book => Venue::Book,
            Venue::Rfq if vol >= cfg.promote_volume && traders >= cfg.promote_traders => Venue::Book,
            Venue::Rfq => Venue::Rfq,
        }
    }

    /// Put each market where the rule (or an admin's pin) says it belongs. Returns the moves.
    pub fn retier(&mut self, now: i64) -> Vec<(String, Venue)> {
        let moves: Vec<(String, Venue)> = self
            .markets
            .values()
            .filter(|m| !m.delisted)
            .filter_map(|m| {
                let want = m.venue_pin.unwrap_or_else(|| self.venue_by_rule(m, now));
                (want != m.venue).then(|| (m.symbol.clone(), want))
            })
            .collect();
        for (sym, v) in &moves {
            self.set_venue(sym, *v, now);
        }
        moves
    }

    /// An admin's choice for one market: pin it to a venue, or (None) hand it back to the rule.
    /// Handing it back applies the rule at once: the week a market stays on the book guards
    /// against flapping on real volume, not against an admin's own undo.
    pub fn pin_venue(&mut self, sym: &str, pin: Option<Venue>, now: i64) -> Result<Venue, String> {
        let m = self.markets.get_mut(sym).ok_or("unknown market")?;
        m.venue_pin = pin;
        if pin.is_none() {
            m.venue_ts = 0;
        }
        self.retier(now);
        if let Some(m) = self.markets.get_mut(sym) {
            if pin.is_none() && m.venue_ts == 0 {
                // the rule left it where it was: it has been there since now
                m.venue_ts = now;
            }
        }
        Ok(self.markets[sym].venue)
    }

    /// Move a market to the book or to RFQ. Moving to RFQ cancels every resting order in it
    /// (there is no book any more); moving to the book voids its live quotes.
    pub fn set_venue(&mut self, sym: &str, venue: Venue, now: i64) {
        let Some(m) = self.markets.get(sym) else { return };
        if m.venue == venue {
            return;
        }
        if venue == Venue::Rfq {
            let ids: Vec<u64> = m.book.orders().map(|o| o.id).collect();
            for id in ids {
                self.remove_order(id);
            }
        }
        self.quotes.retain(|_, q| q.market != sym);
        let m = self.markets.get_mut(sym).unwrap();
        m.venue = venue;
        m.venue_ts = now;
        m.mm_orders.clear();
        m.mm_ref = 0.0;
        m.desk_quote = None;
        if venue == Venue::Rfq {
            let room = self.desk_room();
            self.ensure_curve(sym, &room);
            self.refresh_desk_quote(sym, &room);
        }
    }

    /// The desk at a glance, for the admin: capital, limits, what it holds, its venues and its
    /// share of the order books it quotes.
    pub fn desk_view(&self) -> Value {
        let room = self.desk_room();
        let house = self.house_id;
        let now = crate::util::now_ts();
        let (mut book, mut rfq) = (0, 0);
        let (mut mine, mut all) = (0.0, 0.0);
        for m in self.markets.values().filter(|m| !m.delisted) {
            match m.venue {
                Venue::Book => {
                    book += 1;
                    let mid = match (m.book.best_bid(), m.book.best_ask()) {
                        (Some(b), Some(a)) => d2f((b + a) / dec!(2)),
                        _ => m.mark,
                    };
                    for o in m.book.orders() {
                        let px = d2f(o.price);
                        if mid > 0.0 && (px - mid).abs() / mid <= 0.02 {
                            let usd = d2f(o.remaining) * px * d2f(m.mult);
                            all += usd;
                            if o.account == house {
                                mine += usd;
                            }
                        }
                    }
                }
                Venue::Rfq => rfq += 1,
            }
        }
        let mut held: Vec<(f64, Value)> = self
            .positions
            .get(&house)
            .map(|ps| {
                ps.iter()
                    .filter_map(|(sym, p)| {
                        let m = self.markets.get(sym)?;
                        let usd = d2f(p.size) * m.mark * d2f(m.mult);
                        let c = m.curve.unwrap_or_default();
                        Some((
                            usd.abs(),
                            json!({
                                "market": sym, "size": p.size, "notional": usd, "venue": m.venue.as_str(),
                                "curvePrice": c.price(d2f(p.size)), "peg": c.peg, "depth": c.depth,
                            }),
                        ))
                    })
                    .collect()
            })
            .unwrap_or_default();
        held.sort_by(|a, b| b.0.total_cmp(&a.0));
        let promoted: Vec<Value> = self
            .markets
            .values()
            .filter(|m| !m.delisted && m.kind == Kind::Player)
            .filter_map(|m| {
                let (vol, traders) = m.organic_7d(now);
                (vol > 0.0).then(|| json!({ "market": m.symbol, "venue": m.venue.as_str(), "volume7d": vol, "traders7d": traders }))
            })
            .collect();
        let s = &self.desk_stats;
        json!({
            "config": self.desk,
            "capital": room.capital,
            "equity": d2f(self.equity(house)),
            "grossCap": room.gross_cap,
            "gross": room.gross,
            "utilization": if room.gross_cap > 0.0 { room.gross / room.gross_cap } else { 0.0 },
            "venues": { "book": book, "rfq": rfq },
            "curves": self.markets.values().filter(|m| !m.delisted && m.curve.is_some()).count(),
            "bookShare": if all > 0.0 { mine / all } else { 0.0 },
            "liveQuotes": self.quotes.values().filter(|q| q.expires_ms > now_ms()).count(),
            "stats": s,
            "hitRatio": if s.quotes > 0 { s.accepted as f64 / s.quotes as f64 } else { 0.0 },
            "positions": held.into_iter().take(12).map(|(_, v)| v).collect::<Vec<_>>(),
            "realVolume": promoted,
            "crowd": self.sim_enabled,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exchange::STARTING_BALANCE;
    use crate::market::Kind;
    use crate::util::{d2f, now_ms, now_ts};
    use crate::valuation::Pos;

    /// a team on the book and a $100M player (one contract = $100) quoted by the desk
    fn setup(capital: Option<Decimal>) -> (Exchange, i64) {
        let mut ex = Exchange::new();
        ex.desk.capital = capital;
        let now = now_ts();
        ex.markets.insert("DAL".into(), MarketState::new_team("DAL", "Dallas Cowboys", "6", "", 17.0, now));
        ex.markets.insert("STAR".into(), MarketState::new("STAR", Kind::Player, "Star Player", "DAL", "1", Some(Pos::QB), "QB1", "", 100.0, now));
        let a = ex.create_account("alice", "", AcctKind::Human, STARTING_BALANCE, false).unwrap();
        (ex, a)
    }

    fn player(ex: &mut Exchange, sym: &str) {
        ex.markets.insert(sym.into(), MarketState::new(sym, Kind::Player, "Other Player", "DAL", sym, Some(Pos::QB), "QB1", "", 100.0, now_ts()));
    }

    fn drift(ex: &Exchange) -> Decimal {
        (ex.total_deposits - ex.ledger_total()).abs()
    }

    fn mid(q: &Quote) -> f64 {
        (d2f(q.bid.unwrap()) + d2f(q.ask.unwrap())) / 2.0
    }

    #[test]
    fn players_open_by_quote_and_teams_on_the_book() {
        let (mut ex, _) = setup(None);
        assert_eq!(ex.markets["STAR"].venue, Venue::Rfq);
        assert_eq!(ex.markets["DAL"].venue, Venue::Book);
        ex.retier(now_ts());
        assert_eq!(ex.markets["STAR"].venue, Venue::Rfq);
        assert_eq!(ex.markets["DAL"].venue, Venue::Book);
    }

    #[test]
    fn a_quote_is_the_curves_average_price_plus_the_spread() {
        let (mut ex, a) = setup(Some(dec!(2000)));
        let q = ex.request_quote(a, "STAR", dec!(10)).unwrap();
        let m = &ex.markets["STAR"];
        let (c, hs) = (m.curve.unwrap(), half_spread(m) * RFQ_WIDEN);
        assert_eq!(q.ask, Some(to_tick(c.avg_buy(0.0, 10.0).unwrap() * (1.0 + hs), m.tick, Round::Up)));
        assert_eq!(q.bid, Some(to_tick(c.avg_sell(0.0, 10.0).unwrap() * (1.0 - hs), m.tick, Round::Down)));
    }

    #[test]
    fn taking_the_whole_limit_moves_a_player_one_percent() {
        // $2,000 of capital: 20 contracts of STAR fill the desk's limit in one market
        let (mut ex, a) = setup(Some(dec!(2000)));
        ex.desk_tick();
        let c0 = ex.desk_centre("STAR").unwrap();
        ex.place_order(a, PlaceParams::market("STAR", Side::Sell, dec!(20))).unwrap();
        assert_eq!(ex.position(ex.house_id, "STAR").size, dec!(20));
        assert!((ex.desk_centre("STAR").unwrap() / c0 - 0.99).abs() < 1e-9);
    }

    #[test]
    fn a_buy_and_the_matching_sell_put_the_price_back_and_the_trader_pays_the_spread() {
        let (mut ex, a) = setup(Some(dec!(2000)));
        ex.desk_tick();
        let c0 = ex.desk_centre("STAR").unwrap();
        ex.place_order(a, PlaceParams::market("STAR", Side::Buy, dec!(10))).unwrap();
        assert!(ex.desk_centre("STAR").unwrap() > c0);
        ex.place_order(a, PlaceParams::market("STAR", Side::Sell, dec!(10))).unwrap();
        assert_eq!(ex.desk_centre("STAR").unwrap(), c0);
        assert!(ex.equity(a) < STARTING_BALANCE);
    }

    #[test]
    fn a_desk_past_its_reach_still_quotes_the_side_that_brings_it_back() {
        let (mut ex, a) = setup(Some(dec!(2000)));
        ex.place_order(a, PlaceParams::market("STAR", Side::Sell, dec!(20))).unwrap();
        ex.desk.capital = Some(dec!(200));
        ex.desk_tick();
        let q = ex.request_quote(a, "STAR", dec!(5)).unwrap();
        assert!(q.ask.is_some() && q.bid.is_none(), "{q:?}");
        assert!(ex.desk_centre("STAR").unwrap().is_finite());
    }

    #[test]
    fn a_delisted_market_quotes_the_close_from_its_curve() {
        let (mut ex, a) = setup(Some(dec!(2000)));
        ex.place_order(a, PlaceParams::market("STAR", Side::Buy, dec!(5))).unwrap();
        ex.markets.get_mut("STAR").unwrap().delisted = true;
        let q = ex.request_quote(a, "STAR", dec!(5)).unwrap();
        assert!(q.bid.is_some() && q.ask.is_none());
        assert_eq!(ex.accept_quote(a, q.id, Side::Sell, false).unwrap().status, "filled");
        assert!(ex.position(a, "STAR").size.is_zero());
    }

    #[test]
    fn a_quote_brackets_the_curve_and_widens_with_size() {
        let (mut ex, a) = setup(None);
        let small = ex.request_quote(a, "STAR", dec!(1)).unwrap();
        let big = ex.request_quote(a, "STAR", dec!(400)).unwrap();
        let f = ex.desk_centre("STAR").unwrap();
        assert!(d2f(small.bid.unwrap()) < f && f < d2f(small.ask.unwrap()), "{small:?} around {f}");
        assert!(big.ask.unwrap() - big.bid.unwrap() > small.ask.unwrap() - small.bid.unwrap());
        assert_eq!(small.expires_ms - small.created_ms, ex.desk.quote_ttl_ms);
    }

    #[test]
    fn accepting_trades_at_the_quoted_price_and_conserves_money() {
        let (mut ex, a) = setup(None);
        let before = drift(&ex);
        let q = ex.request_quote(a, "STAR", dec!(10)).unwrap();
        let ack = ex.accept_quote(a, q.id, Side::Buy, false).unwrap();
        assert_eq!(ack.status, "filled");
        assert_eq!(ack.avg_price, q.ask);
        assert_eq!(ex.position(a, "STAR").size, dec!(10));
        assert_eq!(ex.position(ex.house_id, "STAR").size, dec!(-10));
        assert_eq!(drift(&ex), before);
        assert!(ex.accept_quote(a, q.id, Side::Buy, false).is_err(), "a quote is used once");
        assert_eq!(ex.desk_stats.accepted, 1);
    }

    #[test]
    fn the_desk_leans_against_its_inventory() {
        let (mut ex, a) = setup(Some(dec!(2000)));
        let before = ex.request_quote(a, "STAR", dec!(1)).unwrap();
        let q = ex.request_quote(a, "STAR", dec!(10)).unwrap();
        ex.accept_quote(a, q.id, Side::Buy, false).unwrap();
        // the desk is now short: it bids and offers higher to buy back
        let after = ex.request_quote(a, "STAR", dec!(1)).unwrap();
        assert!(mid(&after) > mid(&before), "{} then {}", mid(&before), mid(&after));
    }

    #[test]
    fn capital_caps_the_side_that_grows_inventory() {
        // $2,000 × 5 = $10,000 gross; 20% of it, $2,000, in one market: 20 contracts of STAR
        let (mut ex, a) = setup(Some(dec!(2000)));
        let q = ex.request_quote(a, "STAR", dec!(50)).unwrap();
        assert!(q.bid.is_none() && q.ask.is_none());
        assert_eq!((q.max_buy_qty, q.max_sell_qty), (dec!(20), dec!(20)));
        let q = ex.request_quote(a, "STAR", dec!(15)).unwrap();
        ex.accept_quote(a, q.id, Side::Buy, false).unwrap();
        // short 15: five more to sell, but 35 to buy back (15 to flat, 20 long)
        let q = ex.request_quote(a, "STAR", dec!(10)).unwrap();
        assert_eq!((q.max_buy_qty, q.max_sell_qty), (dec!(5), dec!(35)));
        assert!(q.ask.is_none() && q.bid.is_some());
    }

    #[test]
    fn the_gross_limit_spreads_capital_across_markets() {
        let (mut ex, a) = setup(Some(dec!(2000)));
        ex.desk.market_share = 1.0;
        player(&mut ex, "OTHER");
        let q = ex.request_quote(a, "STAR", dec!(80)).unwrap();
        ex.accept_quote(a, q.id, Side::Buy, false).unwrap();
        // $8,000 of the $10,000 is used: $2,000 (20 contracts) left for the other market
        let room = ex.desk_room();
        assert_eq!(ex.desk_max_qty("OTHER", Side::Buy, &room), dec!(20));
    }

    #[test]
    fn an_expired_quote_is_refused() {
        let (mut ex, a) = setup(None);
        let q = ex.request_quote(a, "STAR", dec!(1)).unwrap();
        ex.quotes.get_mut(&q.id).unwrap().expires_ms = now_ms() - 1;
        let err = ex.accept_quote(a, q.id, Side::Buy, false).unwrap_err();
        assert!(err.contains("expired"), "{err}");
        assert!(ex.position(a, "STAR").size.is_zero());
    }

    #[test]
    fn a_quote_taken_late_says_it_expired_even_after_the_engine_ticks() {
        let (mut ex, a) = setup(None);
        let q = ex.request_quote(a, "STAR", dec!(1)).unwrap();
        ex.quotes.get_mut(&q.id).unwrap().expires_ms = now_ms() - 1;
        ex.desk_tick();
        let err = ex.accept_quote(a, q.id, Side::Buy, false).unwrap_err();
        assert!(err.starts_with("This quote has expired"), "{err}");
        // and it no longer counts against the trader's live quotes
        for _ in 0..20 {
            ex.request_quote(a, "STAR", dec!(1)).unwrap();
        }
    }

    #[test]
    fn a_score_update_voids_the_quote() {
        let (mut ex, a) = setup(None);
        let q = ex.request_quote(a, "STAR", dec!(1)).unwrap();
        ex.markets.get_mut("STAR").unwrap().anchor = 110.0;
        let err = ex.accept_quote(a, q.id, Side::Buy, false).unwrap_err();
        assert!(err.contains("moved"), "{err}");
    }

    #[test]
    fn only_the_trader_who_asked_can_accept() {
        let (mut ex, a) = setup(None);
        let b = ex.create_account("bob", "", AcctKind::Human, STARTING_BALANCE, false).unwrap();
        let q = ex.request_quote(a, "STAR", dec!(1)).unwrap();
        assert!(ex.accept_quote(b, q.id, Side::Buy, false).unwrap_err().contains("not found"));
    }

    #[test]
    fn an_order_book_market_takes_orders_not_quotes() {
        let (mut ex, a) = setup(None);
        assert!(ex.request_quote(a, "DAL", dec!(1)).unwrap_err().contains("order book"));
    }

    #[test]
    fn live_quotes_per_trader_are_capped() {
        let (mut ex, a) = setup(None);
        for _ in 0..20 {
            ex.request_quote(a, "STAR", dec!(1)).unwrap();
        }
        assert!(ex.request_quote(a, "STAR", dec!(1)).is_err());
    }

    #[test]
    fn an_rfq_market_refuses_resting_orders_and_fills_immediate_ones_from_the_desk() {
        let (mut ex, a) = setup(None);
        let before = drift(&ex);
        let err = ex.place_order(a, PlaceParams::limit("STAR", Side::Buy, dec!(1), dec!(100))).unwrap_err();
        assert!(err.contains("quote"), "{err}");
        let ack = ex.place_order(a, PlaceParams::market("STAR", Side::Buy, dec!(3))).unwrap();
        assert_eq!(ack.status, "filled");
        assert_eq!(ex.position(a, "STAR").size, dec!(3));
        assert_eq!(ex.position(ex.house_id, "STAR").size, dec!(-3));
        // an immediate sell far above the desk's bid does not trade
        let mut p = PlaceParams::limit("STAR", Side::Sell, dec!(3), dec!(115));
        p.tif = Tif::Ioc;
        assert_eq!(ex.place_order(a, p).unwrap().status, "cancelled");
        // closing goes through the desk too
        let mut close = PlaceParams::market("STAR", Side::Sell, dec!(3));
        close.reduce_only = true;
        assert_eq!(ex.place_order(a, close).unwrap().status, "filled");
        assert!(ex.position(a, "STAR").size.is_zero());
        assert_eq!(drift(&ex), before);
    }

    #[test]
    fn the_desk_checks_the_traders_margin() {
        let (mut ex, _) = setup(None);
        let poor = ex.create_account("poor", "", AcctKind::Human, dec!(50), false).unwrap();
        let err = ex.place_order(poor, PlaceParams::market("STAR", Side::Buy, dec!(100))).unwrap_err();
        assert!(err.contains("insufficient margin"), "{err}");
        let q = ex.request_quote(poor, "STAR", dec!(100)).unwrap();
        assert!(ex.accept_quote(poor, q.id, Side::Buy, false).unwrap_err().contains("insufficient margin"));
    }

    #[test]
    fn moving_a_market_to_rfq_cancels_its_resting_orders() {
        let (mut ex, a) = setup(None);
        ex.place_order(a, PlaceParams::limit("DAL", Side::Buy, dec!(1), dec!(16.9))).unwrap();
        assert_eq!(ex.open_order_count(a), 1);
        ex.set_venue("DAL", Venue::Rfq, now_ts());
        assert_eq!(ex.open_order_count(a), 0);
        assert_eq!(ex.markets["DAL"].venue, Venue::Rfq);
    }

    #[test]
    fn real_volume_graduates_a_player_and_simulated_volume_does_not() {
        let (mut ex, _) = setup(None);
        player(&mut ex, "BOTTED");
        for i in 0..5 {
            let h = ex.create_account(&format!("human{i}"), "", AcctKind::Human, STARTING_BALANCE, false).unwrap();
            ex.place_order(h, PlaceParams::market("STAR", Side::Buy, dec!(60))).unwrap();
            let b = ex.create_account(&format!("bot{i}"), "", AcctKind::Bot, STARTING_BALANCE, false).unwrap();
            ex.place_order(b, PlaceParams::market("BOTTED", Side::Buy, dec!(60))).unwrap();
        }
        ex.retier(now_ts());
        assert_eq!(ex.markets["STAR"].venue, Venue::Book, "five traders, $30,000");
        assert_eq!(ex.markets["BOTTED"].venue, Venue::Rfq, "the simulated crowd doesn't count");
    }

    #[test]
    fn a_quiet_book_market_returns_to_rfq_after_a_week() {
        let (mut ex, _) = setup(None);
        let now = now_ts();
        ex.set_venue("STAR", Venue::Book, now - 86_400);
        ex.retier(now);
        assert_eq!(ex.markets["STAR"].venue, Venue::Book, "a day on the book is too soon to judge");
        ex.markets.get_mut("STAR").unwrap().venue_ts = now - 8 * 86_400;
        ex.retier(now);
        assert_eq!(ex.markets["STAR"].venue, Venue::Rfq);
        assert_eq!(ex.markets["DAL"].venue, Venue::Book, "teams stay on the book");
    }

    #[test]
    fn clearing_a_pin_puts_the_market_where_the_rule_says_at_once() {
        let (mut ex, _) = setup(None);
        let now = now_ts();
        ex.pin_venue("STAR", Some(Venue::Book), now).unwrap();
        assert_eq!(ex.markets["STAR"].venue, Venue::Book);
        ex.pin_venue("STAR", None, now).unwrap();
        assert_eq!(ex.markets["STAR"].venue, Venue::Rfq, "a quiet player goes back to quotes, no week on the book");
        assert_eq!(ex.markets["STAR"].venue_pin, None);
    }

    #[test]
    fn a_pin_overrides_the_rule() {
        let (mut ex, _) = setup(None);
        ex.markets.get_mut("STAR").unwrap().venue_pin = Some(Venue::Book);
        ex.markets.get_mut("DAL").unwrap().venue_pin = Some(Venue::Rfq);
        ex.retier(now_ts());
        assert_eq!(ex.markets["STAR"].venue, Venue::Book);
        assert_eq!(ex.markets["DAL"].venue, Venue::Rfq);
    }

    #[test]
    fn the_book_ladder_stays_inside_the_desk_limits() {
        let (mut ex, _) = setup(Some(dec!(2000)));
        ex.set_venue("STAR", Venue::Book, now_ts());
        ex.desk_requote_books();
        let house = ex.house_id;
        for (sym, per) in [("STAR", 100.0), ("DAL", 170.0)] {
            let m = &ex.markets[sym];
            let (mut bid, mut ask) = (0.0, 0.0);
            for o in m.book.orders().filter(|o| o.account == house) {
                match o.side {
                    Side::Buy => bid += d2f(o.remaining),
                    Side::Sell => ask += d2f(o.remaining),
                }
            }
            assert!(bid >= 1.0 && ask >= 1.0, "{sym} quotes both sides");
            assert!(bid * per <= 2000.0 && ask * per <= 2000.0, "{sym}: {bid} / {ask}");
            let f = ex.desk_centre(sym).unwrap();
            assert!(d2f(m.book.best_bid().unwrap()) < f && f < d2f(m.book.best_ask().unwrap()));
        }
    }

    #[test]
    fn the_book_ladder_is_laid_along_the_curve() {
        let (mut ex, _) = setup(Some(dec!(2000)));
        ex.set_venue("STAR", Venue::Book, now_ts());
        ex.desk_requote_books();
        let house = ex.house_id;
        for sym in ["STAR", "DAL"] {
            let m = &ex.markets[sym];
            let mut bids: Vec<_> = m.book.orders().filter(|o| o.account == house && o.side == Side::Buy).map(|o| (o.price, o.remaining)).collect();
            let mut asks: Vec<_> = m.book.orders().filter(|o| o.account == house && o.side == Side::Sell).map(|o| (o.price, o.remaining)).collect();
            bids.sort_by(|a, b| b.0.cmp(&a.0));
            asks.sort_by(|a, b| a.0.cmp(&b.0));
            let centre = ex.desk_centre(sym).unwrap();
            assert!(d2f(bids[0].0) < centre && centre < d2f(asks[0].0), "{sym}");
            let (c, hs) = (m.curve.unwrap(), half_spread(m));
            assert_eq!(asks[0].0, to_tick(c.avg_buy(0.0, d2f(asks[0].1)).unwrap() * (1.0 + hs), m.tick, Round::Up), "{sym}");
            assert!(bids.windows(2).all(|w| w[0].0 > w[1].0) && asks.windows(2).all(|w| w[0].0 < w[1].0), "{sym} steps outward");
        }
    }

    #[test]
    fn a_cheap_markets_ladder_never_crosses() {
        // under one tick, rounding alone would put the bid and the ask on the same price
        let (mut ex, _) = setup(Some(dec!(2000)));
        ex.markets.insert("CHEAP".into(), MarketState::new("CHEAP", Kind::Player, "Cheap Player", "DAL", "9", Some(Pos::QB), "QB1", "", 0.009, now_ts()));
        ex.set_venue("CHEAP", Venue::Book, now_ts());
        ex.desk_requote_books();
        let house = ex.house_id;
        let m = &ex.markets["CHEAP"];
        let best_bid = m.book.orders().filter(|o| o.account == house && o.side == Side::Buy).map(|o| o.price).max();
        let best_ask = m.book.orders().filter(|o| o.account == house && o.side == Side::Sell).map(|o| o.price).min();
        assert!(best_ask.is_some(), "the desk still offers");
        if let Some(b) = best_bid {
            assert!(b < best_ask.unwrap(), "{b} vs {best_ask:?}");
        }
        assert!(m.mm_orders.iter().all(|id| m.book.get(*id).is_some()), "no level of the ladder cancelled another");
        assert!(ex.position(house, "CHEAP").size.is_zero());
    }

    #[test]
    fn an_rfq_markets_mark_follows_the_desks_price() {
        let (mut ex, a) = setup(Some(dec!(2000)));
        ex.desk_tick();
        let mark0 = ex.markets["STAR"].mark;
        let q = ex.request_quote(a, "STAR", dec!(18)).unwrap();
        ex.accept_quote(a, q.id, Side::Buy, false).unwrap();
        ex.desk_tick();
        let q = ex.markets["STAR"].desk_quote.unwrap();
        assert!(q.bid < q.ask);
        let t0 = ex.markets["STAR"].mark_ts_ms;
        let m = ex.markets.get_mut("STAR").unwrap();
        for i in 1..=60 {
            m.update_mark(t0 + i * 1000);
        }
        assert!(m.mark > mark0, "the short desk leans up: {mark0} then {}", m.mark);
    }

    #[test]
    fn a_market_from_before_the_curve_starts_at_the_desks_fair_value() {
        let (mut ex, a) = setup(Some(dec!(2000)));
        ex.place_order(a, PlaceParams::market("STAR", Side::Buy, dec!(5))).unwrap();
        ex.markets.get_mut("STAR").unwrap().curve = None;
        ex.desk_tick();
        let f = fair(&ex.markets["STAR"]);
        assert!((ex.desk_centre("STAR").unwrap() - f).abs() < 1e-9);
        assert!(ex.markets["DAL"].curve.is_some());
    }

    #[test]
    fn curves_and_their_totals_survive_a_restart() {
        let (mut ex, _) = setup(Some(dec!(2000)));
        ex.desk_tick();
        let m = &ex.markets["STAR"];
        let back: MarketState = serde_json::from_value(serde_json::to_value(m).unwrap()).unwrap();
        assert_eq!(back.curve, m.curve);
        let c: DeskConfig = serde_json::from_str("{}").unwrap();
        assert_eq!((c.curve_move_player, c.curve_move_team, c.repeg_on_model), (0.01, 0.005, true));
        let s: DeskStats = serde_json::from_str("{}").unwrap();
        assert_eq!((s.repegs, s.repeg_pnl), (0, 0.0));
    }

    #[test]
    fn a_model_update_repegs_the_curve_in_proportion_and_books_the_pnl() {
        let (mut ex, a) = setup(Some(dec!(2000)));
        ex.desk_tick();
        ex.place_order(a, PlaceParams::market("STAR", Side::Buy, dec!(10))).unwrap();
        let c0 = ex.desk_centre("STAR").unwrap();
        ex.markets.get_mut("STAR").unwrap().anchor *= 1.1;
        ex.desk_tick();
        let c1 = ex.desk_centre("STAR").unwrap();
        assert!((c1 / (c0 * 1.1) - 1.0).abs() < 1e-9);
        let mult = d2f(ex.markets["STAR"].mult);
        assert_eq!(ex.desk_stats.repegs, 1);
        assert!((ex.desk_stats.repeg_pnl - (-10.0 * (c1 - c0) * mult)).abs() < 1e-6);
    }

    #[test]
    fn with_following_off_the_curve_holds_and_never_replays_the_news() {
        let (mut ex, _) = setup(Some(dec!(2000)));
        ex.desk.repeg_on_model = false;
        ex.desk_tick();
        let c0 = ex.desk_centre("STAR").unwrap();
        ex.markets.get_mut("STAR").unwrap().anchor *= 1.1;
        ex.desk_tick();
        ex.desk.repeg_on_model = true;
        ex.desk_tick();
        assert_eq!((ex.desk_centre("STAR").unwrap(), ex.desk_stats.repegs), (c0, 0));
    }

    #[test]
    fn a_broken_model_value_never_repegs() {
        let (mut ex, _) = setup(Some(dec!(2000)));
        ex.desk_tick();
        let c0 = ex.desk_centre("STAR").unwrap();
        for bad in [0.0, -5.0, f64::NAN] {
            ex.markets.get_mut("STAR").unwrap().anchor = bad;
            ex.desk_tick();
        }
        assert_eq!((ex.desk_centre("STAR").unwrap(), ex.desk_stats.repegs), (c0, 0));
    }

    #[test]
    fn a_repeg_sets_the_desks_price_and_voids_live_quotes() {
        let (mut ex, a) = setup(Some(dec!(2000)));
        let q = ex.request_quote(a, "STAR", dec!(1)).unwrap();
        ex.repeg("STAR", 105.0).unwrap();
        assert!((ex.desk_centre("STAR").unwrap() - 105.0).abs() < 1e-9);
        assert!(ex.accept_quote(a, q.id, Side::Buy, false).unwrap_err().contains("moved since this quote"));
        for bad in [0.0, -1.0, f64::NAN] {
            assert!(ex.repeg("STAR", bad).is_err());
        }
        assert!(ex.repeg("NOPE", 10.0).is_err());
    }

    #[test]
    fn a_curves_depth_comes_from_the_markets_own_limit() {
        // one market may hold the whole $10,000; $8,000 of it sits in OTHER
        let (mut ex, a) = setup(Some(dec!(2000)));
        ex.desk.market_share = 1.0;
        player(&mut ex, "OTHER");
        let q = ex.request_quote(a, "OTHER", dec!(80)).unwrap();
        ex.accept_quote(a, q.id, Side::Buy, false).unwrap();
        ex.desk_tick();
        // STAR's own limit is 100 contracts, though only 20 fit in the gross limit now
        assert_eq!(ex.markets["STAR"].curve.unwrap().depth, Curve::depth_for(100.0, 0.01));
    }

    #[test]
    fn raising_the_capital_deepens_every_curve_at_its_price_within_a_second() {
        let (mut ex, a) = setup(Some(dec!(2000)));
        ex.desk_tick();
        let c0 = ex.desk_centre("STAR").unwrap();
        let q = ex.request_quote(a, "STAR", dec!(1)).unwrap();
        ex.desk.capital = Some(dec!(20000));
        ex.desk_tick();
        assert_eq!(ex.markets["STAR"].curve.unwrap().depth, Curve::depth_for(200.0, 0.01));
        assert!((ex.desk_centre("STAR").unwrap() - c0).abs() < 1e-9);
        assert_eq!(ex.desk_stats.repegs, 0, "a re-size is not a re-peg");
        assert!(ex.accept_quote(a, q.id, Side::Buy, false).unwrap_err().contains("moved since this quote"));
    }

    #[test]
    fn a_change_of_curve_settings_resizes_the_curves_at_their_price() {
        let (mut ex, _) = setup(Some(dec!(2000)));
        ex.desk_tick();
        let c0 = ex.desk_centre("STAR").unwrap();
        ex.desk.curve_move_player = 0.02;
        ex.resize_curves(true);
        assert_eq!(ex.markets["STAR"].curve.unwrap().depth, Curve::depth_for(20.0, 0.02));
        assert!((ex.desk_centre("STAR").unwrap() - c0).abs() < 1e-9);
    }

    #[test]
    fn a_cheap_markets_quote_never_puts_its_bid_on_its_ask() {
        let (mut ex, a) = setup(Some(dec!(2000)));
        ex.markets.insert("CHEAP".into(), MarketState::new("CHEAP", Kind::Player, "Cheap Player", "DAL", "9", Some(Pos::QB), "QB1", "", 0.009, now_ts()));
        let q = ex.request_quote(a, "CHEAP", dec!(1)).unwrap();
        let centre = ex.desk_centre("CHEAP").unwrap();
        assert!(q.bid.map_or(true, |b| d2f(b) < centre), "{q:?} around {centre}");
        assert!(q.ask.is_some_and(|x| d2f(x) > centre), "{q:?} around {centre}");
    }

    #[test]
    fn the_desk_view_reports_the_curves() {
        let (mut ex, _) = setup(Some(dec!(2000)));
        ex.desk_tick();
        ex.repeg("STAR", 101.0).unwrap();
        let v = ex.desk_view();
        assert_eq!(v["curves"], 2);
        assert_eq!(v["stats"]["repegs"], 1);
        assert_eq!(v["config"]["curveMovePlayer"], 0.01);
    }

    #[test]
    fn the_desk_view_reports_capital_and_venues() {
        let (ex, _) = setup(Some(dec!(2000)));
        let v = ex.desk_view();
        assert_eq!(v["capital"], 2000.0);
        assert_eq!(v["venues"]["rfq"], 1);
        assert_eq!(v["venues"]["book"], 1);
    }
}

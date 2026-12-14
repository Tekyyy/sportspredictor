//! The exchange: accounts, cross margin, order placement, settlement,
//! liquidations, the insurance fund and funding. In-memory and
//! authoritative; `persist.rs` snapshots it to disk.
//!
//! Money conservation: every transfer is between two accounts (trader ↔
//! trader for PnL, trader → insurance for fees, insurance → trader for bad
//! debt, longs ↔ shorts for funding). External money only enters through
//! `deposit`, which is tracked in `total_deposits`.

use crate::feed::FeedData;
use crate::market::{next_boundary, FundingLegs, Kind, League, MarketState, COLLEGE_PLAYER_TICK};
use crate::util::{d2f, f2d, now_ms, now_ts, to_tick, Round};
use crate::cfb::CollegePull;
use crate::spain::{self, SpainPull};
use crate::valuation::{self, ClubInputs, CollegeInputs, PlayerInputs, SoccerInputs, TeamInputs};
use engine::{Order, Side};
use rust_decimal::prelude::Signed;
use rust_decimal::Decimal;
use rust_decimal_macros::dec;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};

pub const STARTING_BALANCE: Decimal = dec!(100000);
pub const HOUSE_BALANCE: Decimal = dec!(25000000);
pub const INSURANCE_SEED: Decimal = dec!(2000000);
pub const TAKER_FEE: Decimal = dec!(0.0005);
pub const MAKER_FEE: Decimal = dec!(0.0001);
pub const LIQ_FEE: Decimal = dec!(0.005);
pub const MIN_NOTIONAL: Decimal = dec!(10);
pub const MAX_OPEN_ORDERS: usize = 200;
pub const MAX_ORDER_QTY: Decimal = dec!(1000000);
pub const MARKET_BAND: f64 = 0.10;
pub const LIMIT_BAND: f64 = 0.25;
pub const DEFAULT_LEVERAGE: u32 = 3;
const FILLS_CAP: usize = 200;
const PAYMENTS_CAP: usize = 200;
const EVENTS_CAP: usize = 400;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AcctKind {
    Human,
    House,
    Bot,
    Insurance,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Account {
    pub id: i64,
    pub username: String,
    pub pw_hash: String,
    pub balance: Decimal,
    pub kind: AcctKind,
    pub is_admin: bool,
    pub created_ts: i64,
    pub leverage: BTreeMap<String, u32>,
    /// cumulative external deposits (PnL = equity − deposits)
    pub deposits: Decimal,
    pub style: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
pub struct Position {
    /// signed contracts: + long, − short
    pub size: Decimal,
    pub entry: Decimal,
    pub realized: Decimal,
    /// cumulative funding paid (+) / received (−)
    pub funding: Decimal,
    pub opened_ts: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Fill {
    pub ts: i64,
    pub market: String,
    pub side: Side,
    pub price: Decimal,
    pub qty: Decimal,
    pub fee: Decimal,
    pub realized: Decimal,
    /// taker | maker | liquidation | takeover
    pub role: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FundingPayment {
    pub ts: i64,
    pub market: String,
    pub rate: f64,
    pub size: Decimal,
    /// paid (+) / received (−)
    pub amount: Decimal,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FundingEvent {
    pub ts: i64,
    pub market: String,
    pub mark: f64,
    pub index: f64,
    pub legs: FundingLegs,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiqEvent {
    pub ts: i64,
    pub market: String,
    /// side of the position that was closed: long | short
    pub side: String,
    pub qty: Decimal,
    pub price: Decimal,
    pub notional: Decimal,
    pub bad_debt: Decimal,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OrderType {
    Limit,
    Market,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tif {
    Gtc,
    Ioc,
    Fok,
}

#[derive(Clone, Debug)]
pub struct PlaceParams {
    pub market: String,
    pub side: Side,
    pub kind: OrderType,
    pub qty: Decimal,
    pub price: Option<Decimal>,
    pub tif: Tif,
    pub post_only: bool,
    pub reduce_only: bool,
}

impl PlaceParams {
    pub fn market(sym: &str, side: Side, qty: Decimal) -> Self {
        Self { market: sym.into(), side, kind: OrderType::Market, qty, price: None, tif: Tif::Ioc, post_only: false, reduce_only: false }
    }
    pub fn limit(sym: &str, side: Side, qty: Decimal, price: Decimal) -> Self {
        Self { market: sym.into(), side, kind: OrderType::Limit, qty, price: Some(price), tif: Tif::Gtc, post_only: false, reduce_only: false }
    }
}

#[derive(Serialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct OrderAck {
    pub order_id: u64,
    /// filled | partial | resting | cancelled
    pub status: &'static str,
    pub filled: Decimal,
    pub avg_price: Option<Decimal>,
    pub remaining: Decimal,
}

pub struct Exchange {
    pub accounts: BTreeMap<i64, Account>,
    pub by_name: HashMap<String, i64>,
    pub positions: HashMap<i64, BTreeMap<String, Position>>,
    pub order_market: HashMap<u64, String>,
    pub acct_orders: HashMap<i64, BTreeSet<u64>>,
    /// the same orders, by account then market: margin checks read one market's orders
    /// without scanning the account's whole book (a quoting account can rest thousands)
    pub mkt_orders: HashMap<i64, HashMap<String, BTreeSet<u64>>>,
    pub markets: BTreeMap<String, MarketState>,
    pub fills: HashMap<i64, VecDeque<Fill>>,
    pub payments: HashMap<i64, VecDeque<FundingPayment>>,
    pub funding_events: VecDeque<FundingEvent>,
    pub liquidations: VecDeque<LiqEvent>,
    pub sessions: HashMap<String, i64>,
    /// API keys for programs that trade, by key id (see gateway.rs)
    pub api_keys: HashMap<String, crate::gateway::ApiKey>,
    pub next_order_id: u64,
    pub next_account_id: i64,
    pub house_id: i64,
    pub insurance_id: i64,
    pub mm_enabled: bool,
    pub sim_enabled: bool,
    pub registration_open: bool,
    pub total_deposits: Decimal,
    pub last_tick_ms: i64,
    pub bots: HashMap<i64, crate::sim::BotState>,
    pub feed_meta: Value,
    /// the desk: the protocol's own market maker (see desk.rs)
    pub desk: crate::desk::DeskConfig,
    pub desk_stats: crate::desk::DeskStats,
    /// live RFQ quotes by id; they last seconds, so they are not saved
    pub quotes: HashMap<u64, crate::desk::Quote>,
    pub next_quote_id: u64,
}

fn round_to_tick(px: Decimal, tick: Decimal) -> Decimal {
    ((px / tick).round() * tick).normalize()
}

impl Default for Exchange {
    fn default() -> Self {
        Self::new()
    }
}

impl Exchange {
    pub fn new() -> Self {
        Self::with_house(HOUSE_BALANCE)
    }

    /// A fresh exchange whose house (the desk's account) starts with `house_balance`: the
    /// demo's play money, or the desk's real capital at launch.
    pub fn with_house(house_balance: Decimal) -> Self {
        let mut ex = Exchange {
            accounts: BTreeMap::new(),
            by_name: HashMap::new(),
            positions: HashMap::new(),
            order_market: HashMap::new(),
            acct_orders: HashMap::new(),
            mkt_orders: HashMap::new(),
            markets: BTreeMap::new(),
            fills: HashMap::new(),
            payments: HashMap::new(),
            funding_events: VecDeque::new(),
            liquidations: VecDeque::new(),
            sessions: HashMap::new(),
            api_keys: HashMap::new(),
            next_order_id: 1,
            next_account_id: 1,
            house_id: 0,
            insurance_id: 0,
            mm_enabled: true,
            sim_enabled: true,
            registration_open: true,
            total_deposits: Decimal::ZERO,
            last_tick_ms: now_ms(),
            bots: HashMap::new(),
            feed_meta: Value::Null,
            desk: crate::desk::DeskConfig::default(),
            desk_stats: crate::desk::DeskStats::default(),
            quotes: HashMap::new(),
            next_quote_id: 1,
        };
        ex.house_id = ex.create_account("house", "", AcctKind::House, house_balance, false).unwrap();
        ex.insurance_id = ex.create_account("insurance", "", AcctKind::Insurance, INSURANCE_SEED, false).unwrap();
        ex
    }

    // -----------------------------------------------------------------------
    // accounts
    // -----------------------------------------------------------------------

    pub fn create_account(&mut self, username: &str, pw_hash: &str, kind: AcctKind, balance: Decimal, is_admin: bool) -> Result<i64, String> {
        let key = username.to_lowercase();
        if self.by_name.contains_key(&key) {
            return Err("that username is taken".into());
        }
        let id = self.next_account_id;
        self.next_account_id += 1;
        self.accounts.insert(
            id,
            Account {
                id,
                username: username.to_string(),
                pw_hash: pw_hash.to_string(),
                balance,
                kind,
                is_admin,
                created_ts: now_ts(),
                leverage: BTreeMap::new(),
                deposits: balance,
                style: None,
            },
        );
        self.by_name.insert(key, id);
        self.total_deposits += balance;
        Ok(id)
    }

    pub fn deposit(&mut self, id: i64, amount: Decimal) -> Result<(), String> {
        let a = self.accounts.get_mut(&id).ok_or("unknown account")?;
        if a.balance + amount < Decimal::ZERO {
            return Err("withdrawal exceeds balance".into());
        }
        a.balance += amount;
        a.deposits += amount;
        self.total_deposits += amount;
        Ok(())
    }

    fn credit(&mut self, id: i64, amount: Decimal) {
        if let Some(a) = self.accounts.get_mut(&id) {
            a.balance += amount;
        }
    }

    pub fn kind_of(&self, id: i64) -> Option<AcctKind> {
        self.accounts.get(&id).map(|a| a.kind)
    }

    pub fn position(&self, id: i64, sym: &str) -> Position {
        self.positions.get(&id).and_then(|m| m.get(sym)).copied().unwrap_or_default()
    }

    pub fn leverage_of(&self, id: i64, sym: &str) -> u32 {
        let max = self.markets.get(sym).map(|m| m.max_leverage()).unwrap_or(1);
        let want = self.accounts.get(&id).and_then(|a| a.leverage.get(sym).copied()).unwrap_or(DEFAULT_LEVERAGE);
        want.clamp(1, max)
    }

    pub fn set_leverage(&mut self, id: i64, sym: &str, lev: u32) -> Result<u32, String> {
        let m = self.markets.get(sym).ok_or("unknown market")?;
        let max = m.max_leverage();
        if lev < 1 || lev > max {
            return Err(format!("leverage must be between 1x and {max}x for {sym}"));
        }
        let prev = self.accounts.get(&id).and_then(|a| a.leverage.get(sym).copied());
        self.accounts.get_mut(&id).ok_or("unknown account")?.leverage.insert(sym.to_string(), lev);
        if self.margin_used(id) > self.equity(id) {
            let a = self.accounts.get_mut(&id).unwrap();
            match prev {
                Some(p) => a.leverage.insert(sym.to_string(), p),
                None => a.leverage.remove(sym),
            };
            return Err("your current exposure would not be covered at that leverage".into());
        }
        Ok(lev)
    }

    // -----------------------------------------------------------------------
    // risk
    // -----------------------------------------------------------------------

    pub fn mark_of(&self, sym: &str) -> Decimal {
        self.markets.get(sym).map(|m| m.mark_dec()).unwrap_or_default()
    }

    pub fn upnl(&self, id: i64) -> Decimal {
        self.positions
            .get(&id)
            .map(|ps| {
                ps.iter()
                    .filter_map(|(sym, p)| {
                        let m = self.markets.get(sym)?;
                        Some(p.size * (m.mark_dec() - p.entry) * m.mult)
                    })
                    .sum()
            })
            .unwrap_or_default()
    }

    pub fn equity(&self, id: i64) -> Decimal {
        self.accounts.get(&id).map(|a| a.balance).unwrap_or_default() + self.upnl(id)
    }

    /// Resting (buy, sell) quantity an account has in one market.
    fn open_qty(&self, id: i64, sym: &str) -> (Decimal, Decimal) {
        let mut buy = Decimal::ZERO;
        let mut sell = Decimal::ZERO;
        let Some(m) = self.markets.get(sym) else { return (buy, sell) };
        for oid in self.mkt_orders.get(&id).and_then(|by| by.get(sym)).into_iter().flatten() {
            if let Some(o) = m.book.get(*oid) {
                match o.side {
                    Side::Buy => buy += o.remaining,
                    Side::Sell => sell += o.remaining,
                }
            }
        }
        (buy, sell)
    }

    /// Initial margin one market needs: worst-case exposure across resting
    /// orders (so reducing orders are free) at the market's mark, over the
    /// account's leverage.
    pub(crate) fn market_req(&self, id: i64, sym: &str, extra_buy: Decimal, extra_sell: Decimal, size_delta: Decimal) -> Decimal {
        let Some(m) = self.markets.get(sym) else { return Decimal::ZERO };
        let size = self.position(id, sym).size + size_delta;
        let (b, s) = self.open_qty(id, sym);
        let exposure = (size + b + extra_buy).abs().max((size - s - extra_sell).abs());
        exposure * m.mark_dec() * m.mult / Decimal::from(self.leverage_of(id, sym))
    }

    /// Initial margin across every market the account rests orders or holds a position in
    /// (no copies of market names: a quoting account calls this on every order it places).
    pub fn margin_used(&self, id: i64) -> Decimal {
        let z = Decimal::ZERO;
        let by = self.mkt_orders.get(&id);
        let mut total: Decimal = by.into_iter().flat_map(|b| b.keys()).map(|s| self.market_req(id, s, z, z, z)).sum();
        if let Some(ps) = self.positions.get(&id) {
            for s in ps.keys() {
                if by.map(|b| !b.contains_key(s)).unwrap_or(true) {
                    total += self.market_req(id, s, z, z, z);
                }
            }
        }
        total
    }

    pub fn maintenance(&self, id: i64) -> Decimal {
        self.positions
            .get(&id)
            .map(|ps| {
                ps.iter()
                    .filter_map(|(sym, p)| {
                        let m = self.markets.get(sym)?;
                        Some(p.size.abs() * m.mark_dec() * m.mult * m.maint_rate())
                    })
                    .sum()
            })
            .unwrap_or_default()
    }

    /// Mark at which this position alone would tip the account into
    /// liquidation, holding every other position at its current mark.
    pub fn liq_price(&self, id: i64, sym: &str) -> Option<Decimal> {
        let p = self.position(id, sym);
        let m = self.markets.get(sym)?;
        if p.size.is_zero() {
            return None;
        }
        let mark = m.mark_dec();
        let mult = m.mult;
        let eq = self.equity(id);
        let maint_other = self.maintenance(id) - p.size.abs() * mark * mult * m.maint_rate();
        // eq + s·m·(P − mark) = maint_other + |s|·m·P·mmr
        let denom = p.size * mult - p.size.abs() * mult * m.maint_rate();
        if denom.is_zero() {
            return None;
        }
        let px = (maint_other - eq + p.size * mult * mark) / denom;
        if px <= Decimal::ZERO {
            None
        } else {
            Some(px.round_dp(m.price_dp + 1))
        }
    }

    // -----------------------------------------------------------------------
    // orders
    // -----------------------------------------------------------------------

    pub(crate) fn index_order(&mut self, id: i64, oid: u64, sym: &str) {
        self.acct_orders.entry(id).or_default().insert(oid);
        self.order_market.insert(oid, sym.to_string());
        self.mkt_orders.entry(id).or_default().entry(sym.to_string()).or_default().insert(oid);
    }

    fn unindex_order(&mut self, id: i64, oid: u64) {
        if let Some(sym) = self.order_market.remove(&oid) {
            if let Some(by) = self.mkt_orders.get_mut(&id) {
                if let Some(set) = by.get_mut(&sym) {
                    set.remove(&oid);
                    if set.is_empty() {
                        by.remove(&sym);
                    }
                }
                if by.is_empty() {
                    self.mkt_orders.remove(&id);
                }
            }
        }
        if let Some(set) = self.acct_orders.get_mut(&id) {
            set.remove(&oid);
            if set.is_empty() {
                self.acct_orders.remove(&id);
            }
        }
    }

    /// Where an order came from, for the public order flow (never who).
    pub fn flow_src(&self, id: i64) -> &'static str {
        if id == self.house_id || id == self.insurance_id {
            return "house";
        }
        match self.accounts.get(&id) {
            Some(a) if a.style.as_deref().map(|s| s.starts_with("master")).unwrap_or(false) => "master",
            Some(a) if a.kind == AcctKind::Bot => "bot",
            Some(_) => "trader",
            None => "house",
        }
    }

    /// Count a real trader's side of a trade toward the market's 7-day volume: people and
    /// API keys only, never the simulated crowd, the desk or the insurance fund.
    pub(crate) fn note_organic(&mut self, id: i64, sym: &str, notional: f64, ts: i64) {
        if self.kind_of(id) == Some(AcctKind::Human) {
            if let Some(m) = self.markets.get_mut(sym) {
                m.note_organic(ts, id, notional);
            }
        }
    }

    /// How many orders an account rests in one market.
    pub fn resting_in(&self, id: i64, sym: &str) -> usize {
        self.mkt_orders.get(&id).and_then(|by| by.get(sym)).map(|s| s.len()).unwrap_or(0)
    }

    /// Pull an order out of its book. Returns it if it was resting.
    pub fn remove_order(&mut self, oid: u64) -> Option<Order> {
        let sym = self.order_market.get(&oid)?.clone();
        let o = self.markets.get_mut(&sym)?.book.cancel(oid)?;
        self.unindex_order(o.account, oid);
        let src = self.flow_src(o.account);
        if let Some(m) = self.markets.get_mut(&sym) {
            m.push_flow(now_ms(), "cancel", o.side, o.price, o.remaining, src);
        }
        Some(o)
    }

    pub fn cancel_order(&mut self, id: i64, oid: u64) -> Result<(), String> {
        let sym = self.order_market.get(&oid).ok_or("order not found")?.clone();
        let owner = self.markets.get(&sym).and_then(|m| m.book.get(oid)).map(|o| o.account);
        if owner != Some(id) {
            return Err("order not found".into());
        }
        self.remove_order(oid);
        if let Some(m) = self.markets.get_mut(&sym) {
            m.update_mark(now_ms());
        }
        Ok(())
    }

    pub fn cancel_all(&mut self, id: i64, market: Option<&str>) -> usize {
        let ids: Vec<u64> = match market {
            Some(m) => self.mkt_orders.get(&id).and_then(|by| by.get(m)).map(|s| s.iter().copied().collect()).unwrap_or_default(),
            None => self.acct_orders.get(&id).map(|s| s.iter().copied().collect()).unwrap_or_default(),
        };
        let n = ids.len();
        for oid in ids {
            self.remove_order(oid);
        }
        n
    }

    pub fn open_order_count(&self, id: i64) -> usize {
        self.acct_orders.get(&id).map(|s| s.len()).unwrap_or(0)
    }

    pub fn place_order(&mut self, id: i64, p: PlaceParams) -> Result<OrderAck, String> {
        let now = now_ms();
        let kind = self.kind_of(id).ok_or("unknown account")?;
        let m = self.markets.get(&p.market).ok_or_else(|| format!("unknown market {}", p.market))?;
        // an RFQ market has no book to rest on or take from: the desk prices the trade
        if m.venue == crate::market::Venue::Rfq && id != self.house_id {
            return self.desk_take(id, p);
        }
        if m.delisted && !p.reduce_only {
            return Err("this market is delisted — closing orders only".into());
        }
        let (tick, mult, mark) = (m.tick, m.mult, m.mark);
        let mut qty = p.qty.trunc();
        if qty < Decimal::ONE {
            return Err("quantity must be at least 1 contract".into());
        }
        if qty > MAX_ORDER_QTY {
            return Err("quantity is too large".into());
        }
        let pos = self.position(id, &p.market);
        if p.reduce_only {
            if pos.size.is_zero() || pos.size.signum() == p.side.sign() {
                return Err("reduce-only order would not reduce your position".into());
            }
            qty = qty.min(pos.size.abs());
        }

        let limit = match p.kind {
            OrderType::Limit => {
                let px = p.price.ok_or("limit orders need a price")?;
                if px <= Decimal::ZERO {
                    return Err("price must be positive".into());
                }
                // band check on the raw price first: an absurd price would
                // overflow the tick division
                if (d2f(px) - mark).abs() / mark > LIMIT_BAND {
                    return Err(format!("price is more than {:.0}% away from the mark", LIMIT_BAND * 100.0));
                }
                round_to_tick(px, tick)
            }
            OrderType::Market => match p.side {
                Side::Buy => to_tick(mark * (1.0 + MARKET_BAND), tick, Round::Up),
                Side::Sell => to_tick(mark * (1.0 - MARKET_BAND), tick, Round::Down),
            },
        };
        let tif = if p.kind == OrderType::Market || p.reduce_only {
            if p.tif == Tif::Fok { Tif::Fok } else { Tif::Ioc }
        } else {
            p.tif
        };
        let ref_px = if p.kind == OrderType::Market { f2d(mark) } else { limit };
        let notional = qty * ref_px * mult;
        let trader = matches!(kind, AcctKind::Human | AcctKind::Bot);
        if trader && !p.reduce_only && notional < MIN_NOTIONAL {
            return Err(format!("minimum order size is ${MIN_NOTIONAL} notional"));
        }
        if kind == AcctKind::Human && tif == Tif::Gtc && self.open_order_count(id) >= MAX_OPEN_ORDERS {
            return Err(format!("you already have {MAX_OPEN_ORDERS} open orders"));
        }
        if p.post_only {
            let book = &self.markets[&p.market].book;
            let crosses = match p.side {
                Side::Buy => book.best_ask().map(|a| a <= limit).unwrap_or(false),
                Side::Sell => book.best_bid().map(|b| b >= limit).unwrap_or(false),
            };
            if crosses {
                return Err("post-only order would take liquidity".into());
            }
        }

        // pre-trade margin check. Exposure is valued at mark, so the part of
        // the order that executes immediately at a worse price than mark is
        // an instant loss that must be collateralised too — otherwise two
        // accounts could trade far from mark and hand the hole to insurance.
        if trader {
            let book = &self.markets[&p.market].book;
            let own_qty: Decimal = book.crossing_ids(id, p.side, limit).iter().filter_map(|o| book.get(*o)).map(|o| o.remaining).sum();
            let (fill_q, avg) = book.sweep_price(p.side, limit, qty + own_qty);
            let fill_q = (fill_q - own_qty).max(Decimal::ZERO);
            let adverse = avg.map(|a| (fill_q * mult * p.side.sign() * (a - f2d(mark))).max(Decimal::ZERO)).unwrap_or_default();
            let fee = notional * TAKER_FEE;
            let eq = self.equity(id);
            if p.reduce_only {
                if adverse + fee > eq {
                    return Err("that close would execute too far from the mark for your remaining equity — use a limit order closer to the mark".into());
                }
            } else {
                let before = self.market_req(id, &p.market, Decimal::ZERO, Decimal::ZERO, Decimal::ZERO);
                let after = match (tif, p.side) {
                    (Tif::Gtc, Side::Buy) => self.market_req(id, &p.market, qty, Decimal::ZERO, Decimal::ZERO),
                    (Tif::Gtc, Side::Sell) => self.market_req(id, &p.market, Decimal::ZERO, qty, Decimal::ZERO),
                    _ => self.market_req(id, &p.market, Decimal::ZERO, Decimal::ZERO, p.side.sign() * qty),
                };
                if after > before || adverse > Decimal::ZERO {
                    let need = self.margin_used(id) - before + after + fee + adverse;
                    if need > eq {
                        return Err(format!("insufficient margin: this order needs ${:.2} more collateral", need - eq));
                    }
                }
            }
        }

        // fill-or-kill is judged on liquidity that isn't our own, before
        // self-trade prevention touches anything
        let own = self.markets[&p.market].book.crossing_ids(id, p.side, limit);
        if tif == Tif::Fok {
            let book = &self.markets[&p.market].book;
            let own_qty: Decimal = own.iter().filter_map(|o| book.get(*o)).map(|o| o.remaining).sum();
            if book.available(p.side, limit) - own_qty < qty {
                return Ok(OrderAck { order_id: 0, status: "cancelled", filled: Decimal::ZERO, avg_price: None, remaining: qty });
            }
        }
        // self-trade prevention: cancel our own resting orders it would cross
        for oid in own {
            self.remove_order(oid);
        }

        let oid = self.next_order_id;
        self.next_order_id += 1;
        let matches = self.markets.get_mut(&p.market).unwrap().book.take(p.side, limit, qty);
        let ts = now / 1000;
        let mut filled = Decimal::ZERO;
        let mut notional_filled = Decimal::ZERO;
        for mt in &matches {
            self.apply_fill(id, &p.market, mult, p.side, mt.price, mt.qty, TAKER_FEE, "taker", ts);
            self.apply_fill(mt.maker_account, &p.market, mult, mt.maker_side, mt.price, mt.qty, MAKER_FEE, "maker", ts);
            let notional = d2f(mt.price * mt.qty * mult);
            self.note_organic(id, &p.market, notional, ts);
            self.note_organic(mt.maker_account, &p.market, notional, ts);
            if mt.maker_remaining <= Decimal::ZERO {
                self.unindex_order(mt.maker_account, mt.maker_id);
            }
            filled += mt.qty;
            notional_filled += mt.qty * mt.price;
        }
        let src = self.flow_src(id);
        {
            let m = self.markets.get_mut(&p.market).unwrap();
            for mt in &matches {
                m.record_trade(now, mt.price, mt.qty, p.side);
                m.push_flow(now, "fill", p.side, mt.price, mt.qty, src);
            }
        }
        let remaining = qty - filled;
        let status = if remaining > Decimal::ZERO && tif == Tif::Gtc {
            {
                let m = self.markets.get_mut(&p.market).unwrap();
                m.book.insert(Order { id: oid, account: id, side: p.side, price: limit, qty, remaining, ts: now });
                m.push_flow(now, "add", p.side, limit, remaining, src);
            }
            self.index_order(id, oid, &p.market);
            if filled > Decimal::ZERO { "partial" } else { "resting" }
        } else if remaining.is_zero() {
            "filled"
        } else if filled > Decimal::ZERO {
            "partial"
        } else {
            "cancelled"
        };
        self.markets.get_mut(&p.market).unwrap().update_mark(now);
        Ok(OrderAck {
            order_id: oid,
            status,
            filled,
            avg_price: if filled > Decimal::ZERO { Some((notional_filled / filled).round_dp(6)) } else { None },
            remaining: if tif == Tif::Gtc { remaining } else { Decimal::ZERO },
        })
    }

    /// Book a fill against an account: position, realized PnL, fee.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn apply_fill(&mut self, id: i64, sym: &str, mult: Decimal, side: Side, price: Decimal, qty: Decimal, fee_rate: Decimal, role: &str, ts: i64) {
        let signed = side.sign() * qty;
        let book = self.positions.entry(id).or_default();
        let pos = book.entry(sym.to_string()).or_default();
        let mut realized = Decimal::ZERO;
        if pos.size.is_zero() || pos.size.signum() == signed.signum() {
            let new_size = pos.size + signed;
            // full Decimal precision: rounding the average entry (or the
            // realized PnL below) leaks money between counterparties
            pos.entry = (pos.entry * pos.size.abs() + price * qty) / new_size.abs();
            if pos.size.is_zero() {
                pos.opened_ts = ts;
            }
            pos.size = new_size;
        } else {
            let close = qty.min(pos.size.abs());
            realized = close * (price - pos.entry) * pos.size.signum() * mult;
            let new_size = pos.size + signed;
            if new_size.is_zero() {
                pos.entry = Decimal::ZERO;
            } else if new_size.signum() != pos.size.signum() {
                pos.entry = price;
                pos.opened_ts = ts;
            }
            pos.size = new_size;
        }
        pos.realized += realized;
        let flat = pos.size.is_zero();
        if flat {
            book.remove(sym);
        }
        if book.is_empty() {
            self.positions.remove(&id);
        }
        // fees flow to the insurance fund; the fund itself trades fee-free
        // (charging it would debit a fee that nobody receives)
        let fee = if id == self.insurance_id { Decimal::ZERO } else { (qty * price * mult * fee_rate).round_dp(6) };
        self.credit(id, realized - fee);
        if fee > Decimal::ZERO {
            let ins = self.insurance_id;
            self.credit(ins, fee);
        }
        let fills = self.fills.entry(id).or_default();
        fills.push_front(Fill { ts, market: sym.to_string(), side, price, qty, fee, realized, role: role.to_string() });
        fills.truncate(FILLS_CAP);
    }

    /// Close a market for good (a college player who left the 68 schools): cancel its resting
    /// orders, then close every position at its last fair value, fee-free. Every holder gets the
    /// same price, so longs and shorts net out and money only moves between them. Returns the
    /// number of positions closed.
    pub fn settle_market(&mut self, sym: &str, now: i64) -> usize {
        let Some(m) = self.markets.get(sym) else { return 0 };
        let price = f2d(m.anchor).round_dp(6);
        let mult = m.mult;
        let oids: Vec<u64> = m.book.orders().map(|o| o.id).collect();
        for oid in oids {
            self.remove_order(oid);
        }
        let holders: Vec<(i64, Decimal)> = self
            .positions
            .iter()
            .filter_map(|(id, book)| book.get(sym).map(|p| (*id, p.size)))
            .filter(|(_, size)| !size.is_zero())
            .collect();
        for (id, size) in &holders {
            let side = if size.is_sign_positive() { Side::Sell } else { Side::Buy };
            self.apply_fill(*id, sym, mult, side, price, size.abs(), Decimal::ZERO, "settlement", now);
        }
        if let Some(m) = self.markets.get_mut(sym) {
            m.delisted = true;
            m.delisted_ts = Some(now);
        }
        holders.len()
    }

    /// Open a settled market again (its player is back at one of the 68 schools). Nothing carries over.
    pub fn reopen_market(&mut self, sym: &str) {
        if let Some(m) = self.markets.get_mut(sym) {
            m.delisted = false;
            m.delisted_ts = None;
        }
    }

    // -----------------------------------------------------------------------
    // liquidations & insurance
    // -----------------------------------------------------------------------

    pub fn run_liquidations(&mut self) -> usize {
        let candidates: Vec<i64> = self
            .positions
            .keys()
            .copied()
            .filter(|id| matches!(self.kind_of(*id), Some(AcctKind::Human | AcctKind::Bot)))
            .collect();
        let mut n = 0;
        for id in candidates {
            if self.equity(id) < self.maintenance(id) {
                self.liquidate(id);
                n += 1;
            }
        }
        // an account that no longer covers its initial margin keeps its
        // positions but loses its resting orders, so a stale bid can't fill
        // and dig the hole deeper
        let short_of_margin: Vec<i64> = self
            .acct_orders
            .keys()
            .copied()
            .filter(|id| matches!(self.kind_of(*id), Some(AcctKind::Human | AcctKind::Bot)))
            .filter(|id| self.equity(*id) < self.margin_used(*id))
            .collect();
        for id in short_of_margin {
            self.cancel_all(id, None);
        }
        // a flat account can still be under water after a gap through its
        // liquidation price: the insurance fund absorbs the hole
        let negative: Vec<i64> = self
            .accounts
            .values()
            .filter(|a| matches!(a.kind, AcctKind::Human | AcctKind::Bot) && a.balance < Decimal::ZERO && !self.positions.contains_key(&a.id))
            .map(|a| a.id)
            .collect();
        for id in negative {
            self.cover_bad_debt(id);
        }
        n
    }

    fn cover_bad_debt(&mut self, id: i64) -> Decimal {
        let bal = self.accounts.get(&id).map(|a| a.balance).unwrap_or_default();
        if bal >= Decimal::ZERO {
            return Decimal::ZERO;
        }
        let deficit = -bal;
        self.credit(id, deficit);
        let ins = self.insurance_id;
        self.credit(ins, -deficit);
        deficit
    }

    /// Close every position at mark; the insurance fund takes the other side
    /// and works it out of the book over the following seconds.
    pub fn liquidate(&mut self, id: i64) {
        self.cancel_all(id, None);
        let ts = now_ts();
        let held: Vec<(String, Position)> = self.positions.get(&id).map(|p| p.iter().map(|(k, v)| (k.clone(), *v)).collect()).unwrap_or_default();
        let ins = self.insurance_id;
        let mut events = Vec::new();
        for (sym, pos) in held {
            let Some(m) = self.markets.get(&sym) else { continue };
            let px = to_tick(m.mark, m.tick, Round::Nearest);
            let mult = m.mult;
            let close_side = if pos.size > Decimal::ZERO { Side::Sell } else { Side::Buy };
            let qty = pos.size.abs();
            self.apply_fill(id, &sym, mult, close_side, px, qty, LIQ_FEE, "liquidation", ts);
            self.apply_fill(ins, &sym, mult, close_side.opposite(), px, qty, Decimal::ZERO, "takeover", ts);
            events.push(LiqEvent {
                ts,
                market: sym,
                side: if pos.size > Decimal::ZERO { "long".into() } else { "short".into() },
                qty,
                price: px,
                notional: (qty * px * mult).round_dp(2),
                bad_debt: Decimal::ZERO,
            });
        }
        let debt = self.cover_bad_debt(id);
        if let Some(last) = events.last_mut() {
            last.bad_debt = debt.round_dp(2);
        }
        for e in events {
            self.liquidations.push_front(e);
        }
        self.liquidations.truncate(100);
    }

    /// The insurance fund sells taken-over positions back into the book in
    /// slices, never paying more than 2% away from the mark.
    pub fn unwind_insurance(&mut self) {
        let ins = self.insurance_id;
        let held: Vec<(String, Decimal)> = self.positions.get(&ins).map(|p| p.iter().map(|(k, v)| (k.clone(), v.size)).collect()).unwrap_or_default();
        for (sym, size) in held {
            let Some(m) = self.markets.get(&sym) else { continue };
            let side = if size > Decimal::ZERO { Side::Sell } else { Side::Buy };
            let px = match side {
                Side::Sell => to_tick(m.mark * 0.98, m.tick, Round::Down),
                Side::Buy => to_tick(m.mark * 1.02, m.tick, Round::Up),
            };
            let chunk = (size.abs() * dec!(0.25)).ceil().max(Decimal::ONE);
            let mut p = PlaceParams::limit(&sym, side, chunk, px);
            p.tif = Tif::Ioc;
            p.reduce_only = true;
            let _ = self.place_order(ins, p);
        }
    }

    // -----------------------------------------------------------------------
    // funding
    // -----------------------------------------------------------------------

    /// Net / gross positioning of traders (humans + bots), ignoring the
    /// house market maker and the insurance fund.
    pub fn trader_skew(&self, sym: &str) -> f64 {
        let mut net = Decimal::ZERO;
        let mut gross = Decimal::ZERO;
        for (id, ps) in &self.positions {
            if !matches!(self.kind_of(*id), Some(AcctKind::Human | AcctKind::Bot)) {
                continue;
            }
            if let Some(p) = ps.get(sym) {
                net += p.size;
                gross += p.size.abs();
            }
        }
        if gross.is_zero() { 0.0 } else { d2f(net / gross) }
    }

    pub fn open_interest(&self, sym: &str) -> Decimal {
        self.positions.values().filter_map(|ps| ps.get(sym)).filter(|p| p.size > Decimal::ZERO).map(|p| p.size).sum()
    }

    pub fn apply_funding(&mut self, now: i64, force: bool) -> Vec<(String, f64)> {
        let due: Vec<String> = self.markets.values().filter(|m| force || now >= m.next_funding_ts).map(|m| m.symbol.clone()).collect();
        let mut applied = Vec::new();
        for sym in due {
            let skew = self.trader_skew(&sym);
            let m = &self.markets[&sym];
            let legs = m.funding_legs(skew);
            let rate = f2d(legs.rate);
            let mark = m.mark_dec();
            let mult = m.mult;
            let (mk, ix) = (m.mark, m.index);
            let holders: Vec<(i64, Decimal)> = self.positions.iter().filter_map(|(id, ps)| ps.get(&sym).map(|p| (*id, p.size))).collect();
            let mut net = Decimal::ZERO;
            for (id, size) in holders {
                let pay = (size * mark * mult * rate).round_dp(6);
                if pay.is_zero() {
                    continue;
                }
                if let Some(p) = self.positions.get_mut(&id).and_then(|ps| ps.get_mut(&sym)) {
                    p.funding += pay;
                }
                self.credit(id, -pay);
                net += pay;
                if matches!(self.kind_of(id), Some(AcctKind::Human | AcctKind::Bot)) {
                    let q = self.payments.entry(id).or_default();
                    q.push_front(FundingPayment { ts: now, market: sym.clone(), rate: legs.rate, size, amount: pay });
                    q.truncate(PAYMENTS_CAP);
                }
            }
            // longs and shorts net to zero; the rounding residue goes to insurance
            let ins = self.insurance_id;
            self.credit(ins, net);
            let m = self.markets.get_mut(&sym).unwrap();
            m.premium_acc = 0.0;
            m.premium_t = 0.0;
            m.next_funding_ts = next_boundary(now, m.interval());
            m.last_funding = Some(legs.clone());
            applied.push((sym.clone(), legs.rate));
            self.funding_events.push_front(FundingEvent { ts: now, market: sym, mark: mk, index: ix, legs });
        }
        self.funding_events.truncate(EVENTS_CAP);
        applied
    }

    // -----------------------------------------------------------------------
    // clock
    // -----------------------------------------------------------------------

    pub fn tick(&mut self) {
        let now = now_ms();
        let dt = ((now - self.last_tick_ms) as f64 / 1000.0).clamp(0.0, 5.0);
        self.last_tick_ms = now;
        let ts = now / 1000;
        for m in self.markets.values_mut() {
            // a market saved on the old 8-hour schedule settles at the next hour instead
            if m.next_funding_ts > ts + m.interval() {
                m.next_funding_ts = crate::market::next_boundary(ts, m.interval());
            }
            m.update_mark(now);
            m.step_index(dt);
            m.touch_candles(ts, 0.0);
            m.prune(ts);
        }
        self.run_liquidations();
        self.unwind_insurance();
        self.apply_funding(ts, false);
    }

    /// Σ balances + Σ unrealized PnL. Must equal total deposits.
    pub fn ledger_total(&self) -> Decimal {
        let bal: Decimal = self.accounts.values().map(|a| a.balance).sum();
        let upnl: Decimal = self.positions.keys().map(|id| self.upnl(*id)).sum();
        bal + upnl
    }

    // -----------------------------------------------------------------------
    // oracle
    // -----------------------------------------------------------------------

    /// A team's open player markets in one league: the pro "MIA" and Miami (FL) share a code.
    pub fn team_players(&self, team: &str, league: League) -> Vec<&MarketState> {
        let mut v: Vec<&MarketState> = self.markets.values().filter(|m| m.kind == Kind::Player && m.team == team && m.league == league && !m.delisted).collect();
        v.sort_by(|a, b| a.symbol.cmp(&b.symbol));
        v
    }

    /// A college player's symbol: LAST-SCHOOL, then FLAST-SCHOOL, then C{espn id}. Pro symbols are
    /// letters only (or P + digits), so the hyphen and the C prefix can never collide with one.
    pub fn college_symbol(&self, name: &str, school: &str, espn_id: &str) -> String {
        let clean = |s: &str| s.chars().filter(|c| c.is_ascii_alphabetic()).collect::<String>().to_uppercase();
        let school: String = school.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_uppercase();
        let parts: Vec<&str> = name
            .split_whitespace()
            .filter(|w| !matches!(w.trim_end_matches('.').to_ascii_lowercase().as_str(), "jr" | "sr" | "ii" | "iii" | "iv" | "v"))
            .collect();
        let last = clean(parts.last().copied().unwrap_or(name));
        let first = clean(parts.first().copied().unwrap_or(""));
        let taken = |s: &str| self.markets.get(s).map(|m| m.espn_id != espn_id).unwrap_or(false);
        if !last.is_empty() && !school.is_empty() {
            for o in [format!("{last}-{school}"), format!("{}{last}-{school}", first.chars().next().unwrap_or('X'))] {
                if !taken(&o) {
                    return o;
                }
            }
        }
        format!("C{espn_id}")
    }

    fn player_symbol(&self, name: &str, team: &str, espn_id: &str) -> String {
        let clean = |s: &str| s.chars().filter(|c| c.is_ascii_alphabetic()).collect::<String>().to_uppercase();
        let parts: Vec<&str> = name
            .split_whitespace()
            .filter(|w| !matches!(w.trim_end_matches('.').to_ascii_lowercase().as_str(), "jr" | "sr" | "ii" | "iii" | "iv" | "v"))
            .collect();
        let last = clean(parts.last().copied().unwrap_or(name));
        let first = clean(parts.first().copied().unwrap_or(""));
        let taken = |s: &str| self.markets.get(s).map(|m| m.espn_id != espn_id).unwrap_or(false) || s.len() < 3;
        let options = [last.clone(), format!("{}{}", first.chars().next().unwrap_or('X'), last), format!("{last}{team}")];
        for o in options {
            if !taken(&o) {
                return o;
            }
        }
        format!("P{espn_id}")
    }

    /// Feed → anchors. Lists new starters, refreshes everyone's fair value,
    /// injury status and game-day flag.
    pub fn apply_feed(&mut self, feed: &FeedData) {
        let now = now_ts();
        for t in &feed.teams {
            let st = feed.standings.get(&t.abbr).cloned().unwrap_or_default();
            let val = valuation::value_team(&TeamInputs {
                base: t.base,
                wins: st.wins,
                losses: st.losses,
                ties: st.ties,
                point_diff: st.point_diff,
                streak: st.streak,
                playoff_seed: st.seed,
                live_win_prob: feed.live_win_prob(&t.abbr),
            });
            let m = self
                .markets
                .entry(t.abbr.clone())
                .or_insert_with(|| MarketState::new_team(&t.abbr, &t.name, &t.espn_id, &t.logo, val.value, now));
            m.name = t.name.clone();
            m.image = t.logo.clone();
            m.set_anchor(val.value, now);
            m.game_window = feed.in_game_window(&t.abbr, now);
            m.valuation = serde_json::to_value(&val).unwrap_or(Value::Null);
        }

        let mut players = feed.players.clone();
        players.sort_by(|a, b| a.pos.rank().cmp(&b.pos.rank()).then(a.name.cmp(&b.name)));
        // pro markets only: a college market can share an ESPN id with a pro player (once drafted)
        let by_id: HashMap<String, String> = self
            .markets
            .values()
            .filter(|m| m.kind == Kind::Player && m.league == League::Pro)
            .map(|m| (m.espn_id.clone(), m.symbol.clone()))
            .collect();
        for p in &players {
            let val = valuation::value_player(&PlayerInputs { pos: p.pos, age: p.age, season: p.season.clone(), last5: p.last5.clone(), status: p.status });
            let sym = match by_id.get(&p.espn_id) {
                Some(s) => s.clone(),
                None if p.starter => {
                    let s = self.player_symbol(&p.name, &p.team, &p.espn_id);
                    let m = MarketState::new(&s, Kind::Player, &p.name, &p.team, &p.espn_id, Some(p.pos), &p.slot, &p.headshot, val.value, now);
                    self.markets.insert(s.clone(), m);
                    s
                }
                None => continue,
            };
            let m = self.markets.get_mut(&sym).unwrap();
            m.name = p.name.clone();
            m.team = p.team.clone();
            m.slot = p.slot.clone();
            m.image = p.headshot.clone();
            m.status = p.status;
            m.set_anchor(val.value, now);
            m.game_window = feed.in_game_window(&p.team, now);
            m.valuation = serde_json::to_value(&val).unwrap_or(Value::Null);
        }
        // drafted: a college player the pro feed now lists closes his college market
        let pro_ids: BTreeSet<&str> = feed.players.iter().map(|p| p.espn_id.as_str()).collect();
        let drafted: Vec<String> = self
            .markets
            .values()
            .filter(|m| m.league == League::College && !m.delisted && pro_ids.contains(m.espn_id.as_str()))
            .map(|m| m.symbol.clone())
            .collect();
        for sym in drafted {
            self.settle_market(&sym, now);
        }
        self.feed_meta = json!({
            "source": feed.source, "fetchedTs": feed.fetched_ts, "scoresTs": feed.scores_ts,
            "season": feed.season, "seasonType": feed.season_type, "week": feed.week,
        });
    }

    /// College feed → markets: lists new starters, reprices everyone, follows transfers, and
    /// closes the market of a player on none of the 68 rosters — only when every roster came back.
    pub fn apply_college_feed(&mut self, pull: &CollegePull) {
        let now = now_ts();
        let feed = &pull.feed;
        let by_id: HashMap<String, String> = self
            .markets
            .values()
            .filter(|m| m.league == League::College)
            .map(|m| (m.espn_id.clone(), m.symbol.clone()))
            .collect();
        // drafted: a player the pro side lists stays closed in college, even while ESPN's college
        // roster still carries him (otherwise each pro pull closes him and each college pull reopens him)
        let pro_ids: BTreeSet<String> = self.markets.values().filter(|m| m.league == League::Pro && m.kind == Kind::Player).map(|m| m.espn_id.clone()).collect();
        let mut reopen = Vec::new();
        for p in &feed.players {
            if pro_ids.contains(&p.espn_id) {
                continue;
            }
            let val = valuation::value_college_player(&CollegeInputs { pos: p.pos, season: p.season.clone(), last5: p.last5.clone(), prior: p.prior.clone(), status: p.status });
            let sym = match by_id.get(&p.espn_id) {
                Some(s) => s.clone(),
                None if p.starter => {
                    let s = self.college_symbol(&p.name, &p.team, &p.espn_id);
                    let mut m = MarketState::new(&s, Kind::Player, &p.name, &p.team, &p.espn_id, Some(p.pos), &p.slot, &p.headshot, val.value, now);
                    m.league = League::College;
                    self.markets.insert(s.clone(), m);
                    s
                }
                None => continue,
            };
            let m = self.markets.get_mut(&sym).unwrap();
            if m.delisted {
                reopen.push(sym.clone());
            }
            // college prices run down to $0.1M: a $0.001M step keeps a tick under 1% of the price
            m.tick = COLLEGE_PLAYER_TICK;
            m.price_dp = 3;
            m.name = p.name.clone();
            m.team = p.team.clone();
            m.pos = Some(p.pos);
            m.slot = p.slot.clone();
            m.image = p.headshot.clone();
            m.status = p.status;
            m.set_anchor(val.value, now);
            m.game_window = feed.in_game_window(&p.team, now);
            m.valuation = serde_json::to_value(&val).unwrap_or(Value::Null);
        }
        for sym in reopen {
            self.reopen_market(&sym);
        }
        if pull.rosters_current {
            let gone: Vec<String> = self
                .markets
                .values()
                .filter(|m| m.league == League::College && !m.delisted && !pull.roster_ids.contains(&m.espn_id))
                .map(|m| m.symbol.clone())
                .collect();
            for sym in gone {
                self.settle_market(&sym, now);
            }
        }
    }

    /// A Spanish player's symbol: LAST-CLUB (accents folded), then FLAST-CLUB, then S{espn id}.
    pub fn spain_symbol(&self, name: &str, club: &str, espn_id: &str) -> String {
        let folded = crate::util::fold_ascii(name);
        let clean = |s: &str| s.chars().filter(|c| c.is_ascii_alphabetic()).collect::<String>().to_uppercase();
        let club: String = club.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_uppercase();
        let parts: Vec<&str> = folded.split_whitespace().filter(|w| !matches!(w.trim_end_matches('.').to_ascii_lowercase().as_str(), "jr" | "sr" | "ii" | "iii")).collect();
        let last = clean(parts.last().copied().unwrap_or(&folded));
        let first = clean(parts.first().copied().unwrap_or(""));
        let taken = |s: &str| self.markets.get(s).map(|m| m.espn_id != espn_id || m.league != League::Spain).unwrap_or(false);
        if !last.is_empty() && !club.is_empty() {
            let mut options = vec![format!("{last}-{club}")];
            if parts.len() > 1 {
                options.push(format!("{}{last}-{club}", first.chars().next().unwrap_or('X')));
            }
            for o in options {
                if !taken(&o) {
                    return o;
                }
            }
        }
        format!("S{espn_id}")
    }

    /// A club's market: listed under its code, or CODE-CF when another league holds the code.
    pub fn club_symbol(&self, abbr: &str) -> Option<String> {
        self.markets.values().find(|m| m.league == League::Spain && m.kind == Kind::Team && m.team == abbr).map(|m| m.symbol.clone())
    }

    fn club_inputs(base: f64, st: &crate::feed::Standing, clubs: u32, live_share: Option<f64>) -> ClubInputs {
        ClubInputs { base, wins: st.wins, draws: st.ties, losses: st.losses, goal_diff: st.point_diff, streak: st.streak, rank: st.seed, clubs, live_share }
    }

    /// Spanish feed → markets: prices every club, lists each club's usual eleven, reprices
    /// everyone listed, follows moves between clubs, and — on a complete pull only — closes the
    /// market of a player in none of the squads and of a club that left the division.
    pub fn apply_spain_feed(&mut self, pull: &SpainPull) {
        let now = now_ts();
        let feed = &pull.feed;
        let clubs = feed.teams.len() as u32;
        for t in &feed.teams {
            let st = feed.standings.get(&t.abbr).cloned().unwrap_or_default();
            let val = valuation::value_club(&Self::club_inputs(t.base, &st, clubs, spain::live_share(feed, &t.abbr, now)));
            let sym = match self.club_symbol(&t.abbr) {
                Some(s) => s,
                None => {
                    let s = if self.markets.contains_key(&t.abbr) { format!("{}-CF", t.abbr) } else { t.abbr.clone() };
                    let mut m = MarketState::new(&s, Kind::Team, &t.name, &t.abbr, &t.espn_id, None, "", &t.logo, val.value, now);
                    m.league = League::Spain;
                    self.markets.insert(s.clone(), m);
                    s
                }
            };
            let m = self.markets.get_mut(&sym).unwrap();
            if m.delisted {
                self.reopen_market(&sym);
            }
            let m = self.markets.get_mut(&sym).unwrap();
            m.name = t.name.clone();
            m.image = t.logo.clone();
            m.set_anchor(val.value, now);
            m.game_window = feed.in_game_window(&t.abbr, now);
            m.valuation = serde_json::to_value(&val).unwrap_or(Value::Null);
        }

        let by_id: HashMap<String, String> = self.markets.values().filter(|m| m.league == League::Spain && m.kind == Kind::Player).map(|m| (m.espn_id.clone(), m.symbol.clone())).collect();
        let mut reopen = Vec::new();
        for p in &feed.players {
            let st = feed.standings.get(&p.team).cloned().unwrap_or_default();
            let val = valuation::value_soccer_player(&SoccerInputs {
                pos: p.pos,
                age: p.age,
                season: p.season.clone(),
                club_base: spain::club_base(&p.team),
                club_games: st.games(),
                club_conceded: st.points_against,
                status: p.status,
            });
            let sym = match by_id.get(&p.espn_id) {
                Some(s) => s.clone(),
                None if p.starter => {
                    let s = self.spain_symbol(&p.name, &p.team, &p.espn_id);
                    let mut m = MarketState::new(&s, Kind::Player, &p.name, &p.team, &p.espn_id, Some(p.pos), &p.slot, &p.headshot, val.value, now);
                    m.league = League::Spain;
                    self.markets.insert(s.clone(), m);
                    s
                }
                None => continue,
            };
            let m = self.markets.get_mut(&sym).unwrap();
            if m.delisted {
                reopen.push(sym.clone());
            }
            m.name = p.name.clone();
            m.team = p.team.clone();
            m.pos = Some(p.pos);
            m.slot = p.slot.clone();
            m.image = p.headshot.clone();
            m.status = p.status;
            m.set_anchor(val.value, now);
            m.game_window = feed.in_game_window(&p.team, now);
            m.valuation = serde_json::to_value(&val).unwrap_or(Value::Null);
        }
        for sym in reopen {
            self.reopen_market(&sym);
        }
        if pull.rosters_current {
            let codes: BTreeSet<&str> = feed.teams.iter().map(|t| t.abbr.as_str()).collect();
            let gone: Vec<String> = self
                .markets
                .values()
                .filter(|m| m.league == League::Spain && !m.delisted)
                .filter(|m| match m.kind {
                    Kind::Player => !pull.roster_ids.contains(&m.espn_id),
                    Kind::Team => !codes.contains(m.team.as_str()),
                })
                .map(|m| m.symbol.clone())
                .collect();
            for sym in gone {
                self.settle_market(&sym, now);
            }
        }
    }

    /// Between Spanish pulls: game-day flags, and each club's live-game term.
    pub fn apply_spain_scores(&mut self, feed: &FeedData) {
        let now = now_ts();
        let clubs = feed.teams.len() as u32;
        for m in self.markets.values_mut().filter(|m| m.league == League::Spain) {
            m.game_window = feed.in_game_window(&m.team, now);
            if m.kind == Kind::Team {
                if let Ok(old) = serde_json::from_value::<valuation::TeamValuation>(m.valuation.clone()) {
                    let st = feed.standings.get(&m.team).cloned().unwrap_or_default();
                    let val = valuation::value_club(&Self::club_inputs(old.base, &st, clubs, spain::live_share(feed, &m.team, now)));
                    m.set_anchor(val.value, now);
                    m.valuation = serde_json::to_value(&val).unwrap_or(Value::Null);
                }
            }
        }
    }

    /// Between college pulls: game-day flags from the college scoreboard, college markets only.
    pub fn apply_college_scores(&mut self, feed: &FeedData) {
        let now = now_ts();
        for m in self.markets.values_mut().filter(|m| m.league == League::College) {
            m.game_window = feed.in_game_window(&m.team, now);
        }
    }

    /// Cheap live update between full pulls: game-day flags and the live
    /// win-probability term of the franchise anchors.
    pub fn apply_scores(&mut self, feed: &FeedData) {
        let now = now_ts();
        // the pro feed's team codes mean pro teams: Miami (FL) "MIA" is not the pro "MIA"
        for m in self.markets.values_mut().filter(|m| m.league == League::Pro) {
            m.game_window = feed.in_game_window(&m.team, now);
            if m.kind == Kind::Team {
                if let Ok(mut val) = serde_json::from_value::<valuation::TeamValuation>(m.valuation.clone()) {
                    let st = feed.standings.get(&m.team).cloned().unwrap_or_default();
                    let fresh = valuation::value_team(&TeamInputs {
                        base: val.base,
                        wins: st.wins,
                        losses: st.losses,
                        ties: st.ties,
                        point_diff: st.point_diff,
                        streak: st.streak,
                        playoff_seed: st.seed,
                        live_win_prob: feed.live_win_prob(&m.team),
                    });
                    val = fresh;
                    m.set_anchor(val.value, now);
                    m.valuation = serde_json::to_value(&val).unwrap_or(Value::Null);
                }
            }
        }
        if let Some(obj) = self.feed_meta.as_object_mut() {
            obj.insert("scoresTs".into(), json!(feed.scores_ts));
            obj.insert("week".into(), json!(feed.week));
            obj.insert("source".into(), json!(feed.source));
        }
    }

    // -----------------------------------------------------------------------
    // views
    // -----------------------------------------------------------------------

    pub fn market_summary(&self, m: &MarketState, now: i64) -> Value {
        self.market_summary_with(m, now, self.open_interest(&m.symbol), self.trader_skew(&m.symbol))
    }

    /// Open interest and the traders' net/gross skew for every market, in one pass over the
    /// positions (the markets snapshot needs all 576 every second).
    fn position_stats(&self) -> HashMap<&str, (Decimal, Decimal, Decimal)> {
        let mut out: HashMap<&str, (Decimal, Decimal, Decimal)> = HashMap::new();
        for (id, ps) in &self.positions {
            let trader = matches!(self.kind_of(*id), Some(AcctKind::Human | AcctKind::Bot));
            for (sym, p) in ps {
                let e = out.entry(sym.as_str()).or_default();
                if p.size > Decimal::ZERO {
                    e.0 += p.size;
                }
                if trader {
                    e.1 += p.size;
                    e.2 += p.size.abs();
                }
            }
        }
        out
    }

    fn market_summary_with(&self, m: &MarketState, now: i64, oi: Decimal, skew: f64) -> Value {
        let (open, hi, lo) = m.stats_24h(now);
        let legs = m.funding_legs(skew);
        json!({
            "symbol": m.symbol,
            "kind": m.kind,
            "name": m.name,
            "team": m.team,
            "pos": m.pos.map(|p| p.as_str()),
            "slot": m.slot,
            "espnId": m.espn_id,
            "image": m.image,
            "mark": m.mark,
            "index": m.index,
            "anchor": m.anchor,
            "last": m.last,
            // an RFQ market shows the desk's standing price where a book shows its best bid and ask
            "bid": match (m.venue, m.desk_quote) { (crate::market::Venue::Rfq, Some(q)) => Some(to_tick(q.bid, m.tick, Round::Down)), (crate::market::Venue::Rfq, None) => None, _ => m.book.best_bid() },
            "ask": match (m.venue, m.desk_quote) { (crate::market::Venue::Rfq, Some(q)) => Some(to_tick(q.ask, m.tick, Round::Up)), (crate::market::Venue::Rfq, None) => None, _ => m.book.best_ask() },
            "venue": m.venue.as_str(),
            "open24h": open,
            "high24h": hi,
            "low24h": lo,
            "change24h": if open > 0.0 { (m.mark - open) / open } else { 0.0 },
            "volume24h": m.volume_24h(),
            "openInterest": oi,
            "openInterestUsd": d2f(oi * m.mark_dec() * m.mult),
            "funding": {
                "predicted": legs.rate,
                "intervalSecs": legs.interval_secs,
                "nextTs": m.next_funding_ts,
                "last": m.last_funding.as_ref().map(|l| l.rate),
                "skew": legs.skew,
                "cap": legs.cap,
                "oracle": legs.oracle,
                "wInternal": legs.w_internal,
            },
            "maxLeverage": m.max_leverage(),
            "maintRate": d2f(m.maint_rate()),
            "mult": m.mult,
            "tick": m.tick,
            "priceDp": m.price_dp,
            "status": m.status.label(),
            "gameWindow": m.game_window,
            "delisted": m.delisted,
            "delistedTs": m.delisted_ts,
            "league": m.league.as_str(),
        })
    }

    pub fn markets_snapshot(&self) -> Value {
        let now = now_ts();
        let stats = self.position_stats();
        let list: Vec<Value> = self
            .markets
            .values()
            .map(|m| {
                let (oi, net, gross) = stats.get(m.symbol.as_str()).copied().unwrap_or_default();
                let skew = if gross.is_zero() { 0.0 } else { d2f(net / gross) };
                self.market_summary_with(m, now, oi, skew)
            })
            .collect();
        let ins = self.accounts.get(&self.insurance_id).map(|a| a.balance).unwrap_or_default();
        json!({ "ts": now, "markets": list, "insurance": ins, "feed": self.feed_meta, "liquidations": self.liquidations.iter().take(20).collect::<Vec<_>>() })
    }

    pub fn market_detail(&self, sym: &str) -> Option<Value> {
        let m = self.markets.get(sym)?;
        let now = now_ts();
        let (bids, asks) = m.book.depth(40);
        let legs = m.funding_legs(self.trader_skew(sym));
        let history: Vec<&FundingEvent> = self.funding_events.iter().filter(|e| e.market == sym).take(48).collect();
        Some(json!({
            "summary": self.market_summary(m, now),
            "book": { "bids": bids, "asks": asks },
            "deskQuote": m.desk_quote.map(|q| json!({ "bid": q.bid, "ask": q.ask, "depthUsd": q.depth_usd })),
            "trades": m.trades,
            "valuation": m.valuation,
            "fundingLegs": legs,
            "fundingHistory": history,
            "anchorHistory": m.anchor_hist,
            "premiumAvg": if m.premium_t > 0.0 { m.premium_acc / m.premium_t } else { 0.0 },
        }))
    }

    pub fn book_view(&self, sym: &str) -> Option<Value> {
        let m = self.markets.get(sym)?;
        let (bids, asks) = m.book.depth(40);
        Some(json!({
            "market": sym,
            "venue": m.venue.as_str(),
            "deskQuote": m.desk_quote.map(|q| json!({ "bid": q.bid, "ask": q.ask, "depthUsd": q.depth_usd })),
            "mark": m.mark,
            "index": m.index,
            "anchor": m.anchor,
            "bids": bids,
            "asks": asks,
            "trades": m.trades.iter().take(30).collect::<Vec<_>>(),
            "fundingLegs": m.funding_legs(self.trader_skew(sym)),
        }))
    }

    /// The live order flow since `since` (a sequence number), with the current depth, for
    /// the book pane; None when nothing new happened. The first call sends the last 60.
    pub fn book_flow(&self, sym: &str, since: Option<u64>) -> Option<(u64, Value)> {
        let m = self.markets.get(sym)?;
        let from = since.unwrap_or_else(|| m.flow_seq.saturating_sub(60));
        if since.is_some() && m.flow_seq <= from {
            return None;
        }
        let events: Vec<&crate::market::FlowEvent> = m.flow.iter().filter(|e| e.seq > from).collect();
        let (bids, asks) = m.book.depth(40);
        Some((m.flow_seq, json!({ "market": sym, "venue": m.venue.as_str(), "seq": m.flow_seq, "mark": m.mark, "bids": bids, "asks": asks, "events": events })))
    }

    pub fn account_view(&self, id: i64) -> Value {
        let Some(a) = self.accounts.get(&id) else { return Value::Null };
        let equity = self.equity(id);
        let upnl = self.upnl(id);
        let used = self.margin_used(id);
        let mut gross = Decimal::ZERO;
        let positions: Vec<Value> = self
            .positions
            .get(&id)
            .into_iter()
            .flatten()
            .filter_map(|(sym, p)| {
                let m = self.markets.get(sym)?;
                let mark = m.mark_dec();
                let notional = p.size.abs() * mark * m.mult;
                gross += notional;
                let lev = self.leverage_of(id, sym);
                let u = p.size * (mark - p.entry) * m.mult;
                let cost = p.size.abs() * p.entry * m.mult;
                Some(json!({
                    "market": sym, "kind": m.kind, "name": m.name, "team": m.team, "image": m.image,
                    "size": p.size, "entry": p.entry, "mark": m.mark, "notional": notional.round_dp(2),
                    "margin": (notional / Decimal::from(lev)).round_dp(2), "leverage": lev,
                    "upnl": u.round_dp(2), "upnlPct": if cost.is_zero() { 0.0 } else { d2f(u / cost * Decimal::from(lev)) },
                    "realized": p.realized.round_dp(2), "funding": p.funding.round_dp(4),
                    "liqPrice": self.liq_price(id, sym), "openedTs": p.opened_ts,
                    "nextFundingTs": m.next_funding_ts, "predictedFunding": m.funding_legs(self.trader_skew(sym)).rate,
                    "priceDp": m.price_dp,
                }))
            })
            .collect();
        let orders: Vec<Value> = self
            .acct_orders
            .get(&id)
            .into_iter()
            .flatten()
            .filter_map(|oid| {
                let sym = self.order_market.get(oid)?;
                let o = self.markets.get(sym)?.book.get(*oid)?;
                Some(json!({ "id": o.id, "market": sym, "side": o.side, "price": o.price, "qty": o.qty, "remaining": o.remaining, "ts": o.ts / 1000 }))
            })
            .collect();
        let leverage: BTreeMap<&String, u32> = self.markets.keys().filter(|s| a.leverage.contains_key(*s)).map(|s| (s, self.leverage_of(id, s))).collect();
        json!({
            "account": { "id": a.id, "username": a.username, "balance": a.balance.round_dp(2), "isAdmin": a.is_admin, "kind": a.kind, "createdTs": a.created_ts },
            "equity": equity.round_dp(2),
            "upnl": upnl.round_dp(2),
            "marginUsed": used.round_dp(2),
            "freeCollateral": (equity - used).max(Decimal::ZERO).round_dp(2),
            "maintenance": self.maintenance(id).round_dp(2),
            "grossNotional": gross.round_dp(2),
            "accountLeverage": if equity > Decimal::ZERO { d2f(gross / equity) } else { 0.0 },
            "deposits": a.deposits.round_dp(2),
            "pnl": (equity - a.deposits).round_dp(2),
            "defaultLeverage": DEFAULT_LEVERAGE,
            "leverage": leverage,
            "positions": positions,
            "orders": orders,
            "fills": self.fills.get(&id).map(|f| f.iter().take(100).collect::<Vec<_>>()).unwrap_or_default(),
            "fundingPayments": self.payments.get(&id).map(|f| f.iter().take(100).collect::<Vec<_>>()).unwrap_or_default(),
        })
    }

    pub fn leaderboard(&self) -> Value {
        let mut rows: Vec<(Decimal, Value)> = self
            .accounts
            .values()
            .filter(|a| matches!(a.kind, AcctKind::Human | AcctKind::Bot))
            .map(|a| {
                let eq = self.equity(a.id);
                let pnl = eq - a.deposits;
                let top = self.positions.get(&a.id).and_then(|ps| {
                    ps.iter()
                        .max_by_key(|(s, p)| (p.size.abs() * self.mark_of(s) * self.markets.get(*s).map(|m| m.mult).unwrap_or(Decimal::ONE)).round_dp(0))
                        .map(|(s, p)| json!({ "market": s, "size": p.size }))
                });
                (
                    pnl,
                    json!({
                        "username": a.username, "kind": a.kind, "style": a.style, "equity": eq.round_dp(2),
                        "pnl": pnl.round_dp(2), "pnlPct": if a.deposits.is_zero() { 0.0 } else { d2f(pnl / a.deposits) },
                        "positions": self.positions.get(&a.id).map(|p| p.len()).unwrap_or(0), "top": top,
                    }),
                )
            })
            .collect();
        rows.sort_by(|a, b| b.0.cmp(&a.0));
        json!({ "rows": rows.into_iter().take(25).map(|(_, v)| v).collect::<Vec<_>>() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::market::MarketState;

    fn setup() -> (Exchange, i64, i64) {
        let mut ex = Exchange::new();
        ex.markets.insert("DAL".into(), MarketState::new_team("DAL", "Dallas Cowboys", "6", "", 17.0, now_ts()));
        let a = ex.create_account("alice", "", AcctKind::Human, STARTING_BALANCE, false).unwrap();
        let b = ex.create_account("bob", "", AcctKind::Human, STARTING_BALANCE, false).unwrap();
        (ex, a, b)
    }

    /// a college QB market
    fn college_market(sym: &str, espn_id: &str, school: &str) -> MarketState {
        let mut m = MarketState::new(sym, Kind::Player, "College Player", school, espn_id, Some(valuation::Pos::QB), "QB1", "", 2.0, now_ts());
        m.league = crate::market::League::College;
        m
    }

    #[test]
    fn college_symbols_never_clash() {
        let mut ex = Exchange::new();
        assert_eq!(ex.college_symbol("Keelon Russell", "ALA", "1"), "RUSSELL-ALA");
        ex.markets.insert("RUSSELL-ALA".into(), college_market("RUSSELL-ALA", "1", "ALA"));
        // the same player keeps his symbol
        assert_eq!(ex.college_symbol("Keelon Russell", "ALA", "1"), "RUSSELL-ALA");
        assert_eq!(ex.college_symbol("Kendall Russell", "ALA", "2"), "KRUSSELL-ALA");
        ex.markets.insert("KRUSSELL-ALA".into(), college_market("KRUSSELL-ALA", "2", "ALA"));
        assert_eq!(ex.college_symbol("Kai Russell", "ALA", "3"), "C3");
        assert_eq!(ex.college_symbol("Cam Ward Jr.", "MIA", "4"), "WARD-MIA");
    }

    #[test]
    fn pro_score_updates_leave_college_markets_alone() {
        let mut ex = Exchange::new();
        ex.markets.insert("WARD-MIA".into(), college_market("WARD-MIA", "4", "MIA"));
        let now = now_ts();
        let feed = FeedData {
            games: vec![crate::feed::Game {
                id: "g".into(),
                ts: now - 600,
                state: "in".into(),
                home: crate::feed::GameSide { abbr: "MIA".into(), ..Default::default() },
                away: crate::feed::GameSide { abbr: "BUF".into(), ..Default::default() },
                ..Default::default()
            }],
            ..Default::default()
        };
        ex.apply_scores(&feed);
        assert!(!ex.markets["WARD-MIA"].game_window, "a pro MIA game must not touch Miami (FL)");
        ex.apply_feed(&feed);
        assert!(!ex.markets["WARD-MIA"].game_window);
    }

    /// alice long 6, bob short 6, carol resting a buy; fair value moved away from the mark
    fn settle_setup() -> (Exchange, i64, i64, i64) {
        let (mut ex, a, b) = setup();
        let c = ex.create_account("carol", "", AcctKind::Human, STARTING_BALANCE, false).unwrap();
        ex.markets.insert("RUSSELL-ALA".into(), college_market("RUSSELL-ALA", "1", "ALA"));
        // settlement with resting orders: the market trades on a book
        ex.markets.get_mut("RUSSELL-ALA").unwrap().venue = crate::market::Venue::Book;
        ex.place_order(b, PlaceParams::limit("RUSSELL-ALA", Side::Sell, dec!(10), dec!(2.0))).unwrap();
        ex.place_order(a, PlaceParams::market("RUSSELL-ALA", Side::Buy, dec!(6))).unwrap();
        ex.place_order(c, PlaceParams::limit("RUSSELL-ALA", Side::Buy, dec!(10), dec!(1.5))).unwrap();
        let m = ex.markets.get_mut("RUSSELL-ALA").unwrap();
        m.anchor = 2.5;
        m.mark = 2.2;
        (ex, a, b, c)
    }

    #[test]
    fn settling_closes_everyone_at_fair_value_and_conserves_money() {
        let (mut ex, a, b, c) = settle_setup();
        let total = ex.ledger_total();
        let now = now_ts();
        let n = ex.settle_market("RUSSELL-ALA", now);
        assert_eq!(n, 2);
        assert_eq!(ex.ledger_total(), total, "settlement only moves money between holders");
        assert!(ex.positions.values().all(|book| !book.contains_key("RUSSELL-ALA")));
        assert_eq!(ex.markets["RUSSELL-ALA"].book.orders().count(), 0);
        assert_eq!(ex.open_order_count(c), 0);
        let f = &ex.fills[&a][0];
        assert_eq!((f.role.as_str(), f.fee, f.side, f.qty), ("settlement", Decimal::ZERO, Side::Sell, dec!(6)));
        assert_eq!(f.price, dec!(2.5));
        // alice bought at 2.0 and settles at 2.5: +0.5 × 6 contracts × the contract multiplier
        assert_eq!(f.realized, dec!(0.5) * dec!(6) * ex.markets["RUSSELL-ALA"].mult);
        assert_eq!(ex.fills[&b][0].side, Side::Buy);
        let m = &ex.markets["RUSSELL-ALA"];
        assert!(m.delisted);
        assert_eq!(m.delisted_ts, Some(now));
    }

    #[test]
    fn settled_market_refuses_new_orders_and_reopens() {
        let (mut ex, a, _, _) = settle_setup();
        ex.settle_market("RUSSELL-ALA", now_ts());
        assert!(ex.place_order(a, PlaceParams::market("RUSSELL-ALA", Side::Buy, dec!(1))).is_err());
        ex.reopen_market("RUSSELL-ALA");
        let m = &ex.markets["RUSSELL-ALA"];
        assert!(!m.delisted);
        assert_eq!(m.delisted_ts, None);
        assert!(ex.positions.values().all(|book| !book.contains_key("RUSSELL-ALA")), "no positions carried");
    }

    fn cplayer(id: &str, name: &str, school: &str, pos: valuation::Pos, starter: bool) -> crate::feed::PlayerInfo {
        crate::feed::PlayerInfo {
            espn_id: id.into(),
            name: name.into(),
            team: school.into(),
            pos,
            slot: if starter { "QB1".into() } else { "—".into() },
            age: 0.0,
            jersey: String::new(),
            headshot: String::new(),
            status: valuation::Injury::Active,
            injury_note: None,
            season: valuation::StatLine { gp: 10.0, pass_yds: 2500.0, pass_td: 20.0, ints: 5.0, rush_yds: 300.0, rush_td: 3.0, ..Default::default() },
            last5: valuation::StatLine::default(),
            game_log: vec![],
            stat_labels: vec![],
            stat_values: vec![],
            news: None,
            starter,
            prior: None,
        }
    }

    fn pull(players: Vec<crate::feed::PlayerInfo>, games: Vec<crate::feed::Game>, current: bool) -> crate::cfb::CollegePull {
        let roster_ids = players.iter().map(|p| p.espn_id.clone()).collect();
        crate::cfb::CollegePull { feed: FeedData { players, games, ..Default::default() }, roster_ids, rosters_current: current }
    }

    fn live_game(home: &str, away: &str) -> crate::feed::Game {
        crate::feed::Game {
            id: format!("{home}-{away}"),
            ts: now_ts() - 600,
            state: "in".into(),
            home: crate::feed::GameSide { abbr: home.into(), ..Default::default() },
            away: crate::feed::GameSide { abbr: away.into(), ..Default::default() },
            ..Default::default()
        }
    }

    #[test]
    fn college_feed_lists_and_prices_starters() {
        let mut ex = Exchange::new();
        let p = cplayer("1", "Keelon Russell", "ALA", valuation::Pos::QB, true);
        let want = valuation::value_college_player(&valuation::CollegeInputs { pos: p.pos, season: p.season.clone(), last5: p.last5.clone(), prior: None, status: p.status }).value;
        ex.apply_college_feed(&pull(vec![p, cplayer("2", "Backup Guy", "ALA", valuation::Pos::QB, false)], vec![], true));
        let m = &ex.markets["RUSSELL-ALA"];
        assert_eq!((m.league, m.pos, m.team.as_str()), (League::College, Some(valuation::Pos::QB), "ALA"));
        assert!((m.anchor - want).abs() < 1e-9);
        assert!(!ex.markets.values().any(|m| m.espn_id == "2"), "only starters get a new market");
    }

    #[test]
    fn college_feed_leaves_pro_alone() {
        let (mut ex, _, _) = setup();
        let before = ex.markets["DAL"].anchor;
        ex.apply_college_feed(&pull(vec![cplayer("1", "Keelon Russell", "DAL", valuation::Pos::QB, true)], vec![live_game("DAL", "UGA")], true));
        assert_eq!(ex.markets["DAL"].anchor, before);
        assert!(!ex.markets["DAL"].game_window, "a college DAL game must not touch the pro DAL");
        assert!(ex.markets["RUSSELL-DAL"].game_window);
    }

    #[test]
    fn college_scores_only_touch_college_markets() {
        let (mut ex, _, _) = setup();
        ex.markets.insert("WARD-MIA".into(), college_market("WARD-MIA", "4", "MIA"));
        let mut pro = MarketState::new("TUA", Kind::Player, "Pro Player", "MIA", "99", Some(valuation::Pos::QB), "QB1", "", 20.0, now_ts());
        pro.game_window = false;
        ex.markets.insert("TUA".into(), pro);
        ex.apply_college_scores(&FeedData { games: vec![live_game("MIA", "FSU")], ..Default::default() });
        assert!(ex.markets["WARD-MIA"].game_window);
        assert!(!ex.markets["TUA"].game_window);
    }

    #[test]
    fn a_transfer_between_schools_keeps_the_market() {
        let mut ex = Exchange::new();
        ex.apply_college_feed(&pull(vec![cplayer("1", "Keelon Russell", "ALA", valuation::Pos::QB, true)], vec![], true));
        ex.apply_college_feed(&pull(vec![cplayer("1", "Keelon Russell", "UGA", valuation::Pos::QB, false)], vec![], true));
        assert_eq!(ex.markets["RUSSELL-ALA"].team, "UGA");
        assert!(!ex.markets["RUSSELL-ALA"].delisted);
    }

    #[test]
    fn leaving_the_rosters_closes_only_after_a_complete_pull() {
        let mut ex = Exchange::new();
        ex.apply_college_feed(&pull(vec![cplayer("1", "Keelon Russell", "ALA", valuation::Pos::QB, true)], vec![], true));
        ex.apply_college_feed(&pull(vec![], vec![], false));
        assert!(!ex.markets["RUSSELL-ALA"].delisted, "a partial pull must never close a market");
        ex.apply_college_feed(&pull(vec![], vec![], true));
        assert!(ex.markets["RUSSELL-ALA"].delisted);
        // back on a roster: the same market opens again
        ex.apply_college_feed(&pull(vec![cplayer("1", "Keelon Russell", "ALA", valuation::Pos::QB, false)], vec![], true));
        assert!(!ex.markets["RUSSELL-ALA"].delisted);
    }

    #[test]
    fn a_drafted_player_closes_his_college_market() {
        let mut ex = Exchange::new();
        ex.apply_college_feed(&pull(vec![cplayer("1", "Keelon Russell", "ALA", valuation::Pos::QB, true)], vec![], true));
        let mut pro = cplayer("1", "Keelon Russell", "KC", valuation::Pos::QB, true);
        pro.age = 22.0;
        ex.apply_feed(&FeedData { players: vec![pro], ..Default::default() });
        assert!(ex.markets["RUSSELL-ALA"].delisted, "drafted: the college market closes");
        assert!(ex.markets.values().any(|m| m.league == League::Pro && m.espn_id == "1"), "and a pro market lists him");
    }

    #[test]
    fn a_pro_team_lists_only_its_pro_players() {
        let mut ex = Exchange::new();
        ex.markets.insert("MIA".into(), MarketState::new_team("MIA", "Miami Dolphins", "15", "", 9.0, now_ts()));
        ex.markets.insert("TUA".into(), MarketState::new("TUA", Kind::Player, "Pro Player", "MIA", "99", Some(valuation::Pos::QB), "QB1", "", 20.0, now_ts()));
        ex.markets.insert("WARD-MIA".into(), college_market("WARD-MIA", "4", "MIA"));
        let pro: Vec<&str> = ex.team_players("MIA", League::Pro).iter().map(|m| m.symbol.as_str()).collect();
        assert_eq!(pro, vec!["TUA"]);
        let college: Vec<&str> = ex.team_players("MIA", League::College).iter().map(|m| m.symbol.as_str()).collect();
        assert_eq!(college, vec!["WARD-MIA"]);
    }

    #[test]
    fn a_drafted_player_still_on_a_college_roster_stays_closed() {
        let mut ex = Exchange::new();
        ex.apply_college_feed(&pull(vec![cplayer("1", "Keelon Russell", "ALA", valuation::Pos::QB, true)], vec![], true));
        let mut pro = cplayer("1", "Keelon Russell", "KC", valuation::Pos::QB, true);
        pro.age = 22.0;
        ex.apply_feed(&FeedData { players: vec![pro], ..Default::default() });
        assert!(ex.markets["RUSSELL-ALA"].delisted);
        // ESPN's college roster still lists him: the college pull must not reopen him
        ex.apply_college_feed(&pull(vec![cplayer("1", "Keelon Russell", "ALA", valuation::Pos::QB, false)], vec![], true));
        assert!(ex.markets["RUSSELL-ALA"].delisted, "a player with a pro market never reopens in college");
        // nor list a new college market for someone the pro side already lists
        ex.apply_college_feed(&pull(vec![cplayer("1", "Keelon Russell", "ALA", valuation::Pos::QB, true)], vec![], true));
        assert_eq!(ex.markets.values().filter(|m| m.league == League::College && m.espn_id == "1").count(), 1);
    }

    #[test]
    fn college_players_price_in_finer_steps() {
        let mut ex = Exchange::new();
        // a market listed before the finer step existed is brought up to it too
        let mut old = college_market("OLD-UGA", "7", "UGA");
        old.tick = crate::market::PLAYER_TICK;
        old.price_dp = 2;
        ex.markets.insert("OLD-UGA".into(), old);
        let mut p = cplayer("7", "Old Guy", "UGA", valuation::Pos::QB, false);
        p.team = "UGA".into();
        ex.apply_college_feed(&pull(vec![p, cplayer("1", "Keelon Russell", "ALA", valuation::Pos::QB, true)], vec![], true));
        for sym in ["RUSSELL-ALA", "OLD-UGA"] {
            let m = &ex.markets[sym];
            assert_eq!((m.tick, m.price_dp), (crate::market::COLLEGE_PLAYER_TICK, 3), "{sym}");
        }
        assert_eq!(crate::market::COLLEGE_PLAYER_TICK, dec!(0.001));
    }

    fn spain_pull(players: Vec<crate::feed::PlayerInfo>, complete: bool) -> crate::spain::SpainPull {
        let club = |abbr: &str, name: &str, base: f64| crate::feed::TeamInfo { abbr: abbr.into(), name: name.into(), espn_id: format!("e{abbr}"), base, ..Default::default() };
        let mut standings = std::collections::HashMap::new();
        standings.insert("RMA".to_string(), crate::feed::Standing { wins: 10.0, ties: 0.0, losses: 2.0, points_against: 10.0, point_diff: 21.0, seed: Some(2), ..Default::default() });
        standings.insert("GET".to_string(), crate::feed::Standing { wins: 3.0, ties: 3.0, losses: 6.0, points_against: 18.0, point_diff: -8.0, seed: Some(16), ..Default::default() });
        let roster_ids = players.iter().map(|p| p.espn_id.clone()).collect();
        crate::spain::SpainPull {
            feed: FeedData { teams: vec![club("RMA", "Real Madrid", 6.75), club("GET", "Getafe", 0.26)], standings, players, ..Default::default() },
            roster_ids,
            rosters_current: complete,
        }
    }

    fn splayer(id: &str, name: &str, club: &str, pos: valuation::Pos, starter: bool) -> crate::feed::PlayerInfo {
        let mut p = cplayer(id, name, club, pos, starter);
        p.age = 25.0;
        p.slot = pos.as_str().into();
        p.season = valuation::StatLine { gp: 12.0, starts: 12.0, goals: 6.0, assists: 2.0, ..Default::default() };
        p
    }

    #[test]
    fn spain_lists_clubs_and_starters_in_its_own_league() {
        let mut ex = Exchange::new();
        ex.apply_spain_feed(&spain_pull(vec![splayer("231388", "Kylian Mbappé", "RMA", valuation::Pos::FWD, true), splayer("9", "Bench Guy", "GET", valuation::Pos::MID, false)], true));
        let rma = &ex.markets["RMA"];
        assert_eq!((rma.kind, rma.league, rma.max_leverage()), (Kind::Team, League::Spain, 5));
        assert!(rma.anchor > 6.75, "second with a +21 goal difference: {}", rma.anchor);
        assert!(ex.markets["GET"].anchor < 0.26);
        let p = &ex.markets["MBAPPE-RMA"];
        assert_eq!((p.league, p.pos, p.team.as_str()), (League::Spain, Some(valuation::Pos::FWD), "RMA"));
        assert!(p.anchor > 50.0, "{}", p.anchor);
        assert!(!ex.markets.values().any(|m| m.espn_id == "9"), "a non-starter isn't listed");
        assert_eq!(ex.team_players("RMA", League::Spain).len(), 1);
    }

    #[test]
    fn spain_never_takes_another_leagues_symbol() {
        let mut ex = Exchange::new();
        // a pro market already called ATM, and a college player called RUSSELL-ALA
        ex.markets.insert("ATM".into(), MarketState::new("ATM", Kind::Player, "A T M", "DAL", "77", Some(valuation::Pos::WR), "WR1", "", 3.0, now_ts()));
        ex.markets.insert("RUSSELL-ALA".into(), college_market("RUSSELL-ALA", "1", "ALA"));
        let mut pull = spain_pull(vec![splayer("1", "Tom Russell", "ALA", valuation::Pos::DEF, true)], true);
        pull.feed.teams.push(crate::feed::TeamInfo { abbr: "ATM".into(), name: "Atlético Madrid".into(), base: 2.65, ..Default::default() });
        ex.apply_spain_feed(&pull);
        assert_eq!(ex.club_symbol("ATM").as_deref(), Some("ATM-CF"));
        assert_eq!(ex.markets["ATM"].league, League::Pro, "the pro market is untouched");
        assert!(ex.markets.contains_key("TRUSSELL-ALA"), "same name, same code, other league: the next symbol");
        assert_eq!(ex.markets["RUSSELL-ALA"].league, League::College);
        // a second pull finds the same markets
        ex.apply_spain_feed(&pull);
        assert_eq!(ex.markets.values().filter(|m| m.league == League::Spain).count(), 4);
    }

    #[test]
    fn spain_closes_only_on_a_complete_pull() {
        let mut ex = Exchange::new();
        ex.apply_spain_feed(&spain_pull(vec![splayer("231388", "Kylian Mbappé", "RMA", valuation::Pos::FWD, true)], true));
        ex.apply_spain_feed(&spain_pull(vec![], false));
        assert!(!ex.markets["MBAPPE-RMA"].delisted, "a partial pull closes nothing");
        ex.apply_spain_feed(&spain_pull(vec![], true));
        assert!(ex.markets["MBAPPE-RMA"].delisted, "gone from every squad: closed");
        assert!(!ex.markets["RMA"].delisted, "the club is still in the division");
        ex.apply_spain_feed(&spain_pull(vec![splayer("231388", "Kylian Mbappé", "RMA", valuation::Pos::FWD, false)], true));
        assert!(!ex.markets["MBAPPE-RMA"].delisted, "back in a squad: reopened");
    }

    #[test]
    fn spain_scores_leave_the_other_leagues_alone() {
        let mut ex = Exchange::new();
        ex.markets.insert("DAL".into(), MarketState::new_team("DAL", "Dallas Cowboys", "6", "", 10.0, now_ts()));
        ex.markets.insert("WARD-MIA".into(), college_market("WARD-MIA", "4", "MIA"));
        ex.apply_spain_feed(&spain_pull(vec![], true));
        ex.apply_spain_scores(&FeedData { games: vec![live_game("DAL", "MIA")], ..Default::default() });
        assert!(!ex.markets["DAL"].game_window && !ex.markets["WARD-MIA"].game_window);
        let s = ex.markets_snapshot().to_string();
        assert!(s.contains("\"league\":\"spain\""));
    }

    #[test]
    fn markets_json_carries_the_league() {
        let mut ex = Exchange::new();
        ex.markets.insert("WARD-MIA".into(), college_market("WARD-MIA", "4", "MIA"));
        let v = ex.markets_snapshot();
        let s = v.to_string();
        assert!(s.contains("\"league\":\"college\""), "{s}");
    }

    #[test]
    fn trade_moves_money_between_accounts_and_conserves_it() {
        let (mut ex, a, b) = setup();
        let before = ex.ledger_total();
        ex.place_order(a, PlaceParams::limit("DAL", Side::Sell, dec!(100), dec!(17.000))).unwrap();
        let ack = ex.place_order(b, PlaceParams::market("DAL", Side::Buy, dec!(100))).unwrap();
        assert_eq!(ack.status, "filled");
        assert_eq!(ex.position(b, "DAL").size, dec!(100));
        assert_eq!(ex.position(a, "DAL").size, dec!(-100));
        // b closes higher → a pays b
        ex.place_order(a, PlaceParams::limit("DAL", Side::Buy, dec!(100), dec!(17.500))).unwrap();
        ex.place_order(b, PlaceParams::market("DAL", Side::Sell, dec!(100))).unwrap();
        assert!(ex.position(b, "DAL").size.is_zero());
        let fills = &ex.fills[&b];
        assert_eq!(fills[0].realized, dec!(500)); // 100 × 0.5 × $10
        assert_eq!(ex.ledger_total(), before);
    }

    #[test]
    fn margin_check_rejects_oversized_orders() {
        let (mut ex, a, b) = setup();
        ex.place_order(b, PlaceParams::limit("DAL", Side::Sell, dec!(10000), dec!(17.0))).ok();
        // 10,000 × 17 × $10 = $1.7M at 3x needs ~$567k > $100k
        let err = ex.place_order(a, PlaceParams::market("DAL", Side::Buy, dec!(10000))).unwrap_err();
        assert!(err.contains("insufficient margin"), "{err}");
    }

    #[test]
    fn self_trade_prevention_cancels_own_resting_order() {
        let (mut ex, a, _) = setup();
        ex.place_order(a, PlaceParams::limit("DAL", Side::Sell, dec!(5), dec!(17.0))).unwrap();
        let ack = ex.place_order(a, PlaceParams::limit("DAL", Side::Buy, dec!(5), dec!(17.1))).unwrap();
        assert_eq!(ack.status, "resting");
        assert!(ex.position(a, "DAL").size.is_zero());
        assert_eq!(ex.open_order_count(a), 1);
    }

    #[test]
    fn liquidation_hands_position_to_insurance_and_conserves_money() {
        let (mut ex, a, b) = setup();
        ex.set_leverage(a, "DAL", 10).unwrap();
        ex.set_leverage(b, "DAL", 10).unwrap();
        ex.place_order(b, PlaceParams::limit("DAL", Side::Sell, dec!(5000), dec!(17.0))).unwrap();
        ex.place_order(a, PlaceParams::market("DAL", Side::Buy, dec!(5000))).unwrap();
        let before = ex.ledger_total();
        // crash the mark 12%: a's 10x long is under water
        ex.markets.get_mut("DAL").unwrap().mark = 17.0 * 0.88;
        assert!(ex.equity(a) < ex.maintenance(a));
        ex.run_liquidations();
        assert!(ex.position(a, "DAL").size.is_zero());
        assert_eq!(ex.position(ex.insurance_id, "DAL").size, dec!(5000));
        assert!(ex.accounts[&a].balance >= Decimal::ZERO);
        assert_eq!(ex.ledger_total(), before);
    }

    #[test]
    fn funding_is_zero_sum() {
        let (mut ex, a, b) = setup();
        ex.place_order(b, PlaceParams::limit("DAL", Side::Sell, dec!(20), dec!(17.0))).unwrap();
        ex.place_order(a, PlaceParams::market("DAL", Side::Buy, dec!(20))).unwrap();
        {
            let m = ex.markets.get_mut("DAL").unwrap();
            m.premium_acc = 0.002 * 100.0;
            m.premium_t = 100.0;
        }
        let before = ex.ledger_total();
        let bal_a = ex.accounts[&a].balance;
        ex.apply_funding(now_ts(), true);
        assert!(ex.accounts[&a].balance < bal_a, "longs pay when mark > index");
        assert_eq!(ex.ledger_total(), before);
    }

    #[test]
    fn reduce_only_cannot_flip() {
        let (mut ex, a, b) = setup();
        ex.place_order(b, PlaceParams::limit("DAL", Side::Sell, dec!(5), dec!(17.0))).unwrap();
        ex.place_order(a, PlaceParams::market("DAL", Side::Buy, dec!(5))).unwrap();
        ex.place_order(b, PlaceParams::limit("DAL", Side::Buy, dec!(50), dec!(16.9))).unwrap();
        let mut p = PlaceParams::market("DAL", Side::Sell, dec!(50));
        p.reduce_only = true;
        let ack = ex.place_order(a, p).unwrap();
        assert_eq!(ack.filled, dec!(5));
        assert!(ex.position(a, "DAL").size.is_zero());
    }

    // --- regressions from the risk review --------------------------------

    fn drift(ex: &Exchange) -> Decimal {
        (ex.total_deposits - ex.ledger_total()).abs()
    }

    #[test]
    fn insurance_unwind_conserves_money() {
        let (mut ex, a, b) = setup();
        ex.set_leverage(a, "DAL", 10).unwrap();
        ex.set_leverage(b, "DAL", 10).unwrap();
        ex.place_order(b, PlaceParams::limit("DAL", Side::Sell, dec!(500), dec!(17.0))).unwrap();
        ex.place_order(a, PlaceParams::market("DAL", Side::Buy, dec!(500))).unwrap();
        ex.markets.get_mut("DAL").unwrap().mark = 17.0 * 0.88;
        ex.run_liquidations();
        ex.place_order(b, PlaceParams::limit("DAL", Side::Buy, dec!(500), dec!(14.9))).unwrap();
        ex.unwind_insurance();
        assert!(ex.position(ex.insurance_id, "DAL").size < dec!(500), "insurance should have unwound a slice");
        assert!(drift(&ex) < dec!(0.000000000001), "ledger drifted by {}", drift(&ex));
    }

    #[test]
    fn far_from_mark_fill_must_be_collateralised() {
        let (mut ex, a, b) = setup();
        ex.set_leverage(a, "DAL", 10).unwrap();
        ex.set_leverage(b, "DAL", 10).unwrap();
        // a rests an offer 20% above the 17.0 mark; lifting 5,000 of it would
        // be an instant $170k loss for b against $100k of equity
        ex.place_order(a, PlaceParams::limit("DAL", Side::Sell, dec!(5000), dec!(20.4))).unwrap();
        let err = ex.place_order(b, PlaceParams::limit("DAL", Side::Buy, dec!(5000), dec!(20.4))).unwrap_err();
        assert!(err.contains("insufficient margin"), "{err}");
        assert!(ex.position(b, "DAL").size.is_zero());
        // a small lift is still fine
        assert!(ex.place_order(b, PlaceParams::limit("DAL", Side::Buy, dec!(50), dec!(20.4))).is_ok());
    }

    #[test]
    fn average_entry_does_not_leak_money() {
        let (mut ex, a, b) = setup();
        let c = ex.create_account("carol", "", AcctKind::Human, STARTING_BALANCE, false).unwrap();
        ex.place_order(b, PlaceParams::limit("DAL", Side::Sell, dec!(1), dec!(17.000))).unwrap();
        ex.place_order(c, PlaceParams::limit("DAL", Side::Sell, dec!(2), dec!(17.001))).unwrap();
        ex.place_order(a, PlaceParams::limit("DAL", Side::Buy, dec!(3), dec!(17.001))).unwrap();
        ex.place_order(b, PlaceParams::limit("DAL", Side::Buy, dec!(1), dec!(17.002))).unwrap();
        ex.place_order(c, PlaceParams::limit("DAL", Side::Buy, dec!(2), dec!(17.002))).unwrap();
        ex.place_order(a, PlaceParams::limit("DAL", Side::Sell, dec!(3), dec!(17.002))).unwrap();
        assert!(ex.position(a, "DAL").size.is_zero());
        assert!(drift(&ex) < dec!(0.000000000001), "ledger drifted by {}", drift(&ex));
    }

    #[test]
    fn absurd_prices_are_rejected_not_panicked() {
        let (mut ex, a, _) = setup();
        let r = ex.place_order(a, PlaceParams::limit("DAL", Side::Buy, dec!(1), dec!(10000000000000000000000000000)));
        assert!(r.is_err());
    }

    #[test]
    fn fok_rejection_leaves_own_orders_alone() {
        let (mut ex, a, b) = setup();
        ex.place_order(a, PlaceParams::limit("DAL", Side::Sell, dec!(5), dec!(17.0))).unwrap();
        ex.place_order(b, PlaceParams::limit("DAL", Side::Sell, dec!(2), dec!(17.0))).unwrap();
        let mut p = PlaceParams::limit("DAL", Side::Buy, dec!(5), dec!(17.0));
        p.tif = Tif::Fok;
        let ack = ex.place_order(a, p).unwrap();
        assert_eq!(ack.status, "cancelled");
        assert_eq!(ex.open_order_count(a), 1, "a's own resting offer must survive a rejected FOK");
    }

    #[test]
    fn under_margined_accounts_lose_resting_orders() {
        let (mut ex, a, b) = setup();
        ex.set_leverage(a, "DAL", 10).unwrap();
        ex.set_leverage(b, "DAL", 10).unwrap();
        ex.place_order(b, PlaceParams::limit("DAL", Side::Sell, dec!(3000), dec!(17.0))).unwrap();
        ex.place_order(a, PlaceParams::market("DAL", Side::Buy, dec!(3000))).unwrap();
        ex.place_order(a, PlaceParams::limit("DAL", Side::Buy, dec!(1000), dec!(16.0))).unwrap();
        // a 10% drop: equity ≈ $48.7k, below the $61k initial margin of the
        // position + resting bid, but above the $23k maintenance
        ex.markets.get_mut("DAL").unwrap().mark = 17.0 * 0.90;
        ex.run_liquidations();
        assert_eq!(ex.position(a, "DAL").size, dec!(3000), "not liquidated");
        assert_eq!(ex.open_order_count(a), 0, "resting bid cancelled");
    }
}

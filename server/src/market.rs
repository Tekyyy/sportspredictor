//! Per-market state: order book, mark, index, candles and the funding legs.

use crate::util::{d2f, f2d};
use crate::valuation::{params, Injury, Pos};
use engine::{Book, Side};
use rust_decimal::Decimal;
use rust_decimal_macros::dec;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::VecDeque;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Team,
    Player,
}

/// Which side of the app a market belongs to. Markets saved before college existed read as pro.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum League {
    #[default]
    Pro,
    College,
    /// soccer: the clubs and players of the Spanish first division
    Spain,
}

impl League {
    pub fn as_str(self) -> &'static str {
        match self {
            League::Pro => "pro",
            League::College => "college",
            League::Spain => "spain",
        }
    }
}

/// How a market trades: on a central order book, or by asking the desk for a price (RFQ).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Venue {
    #[default]
    Book,
    Rfq,
}

impl Venue {
    pub fn as_str(self) -> &'static str {
        match self {
            Venue::Book => "book",
            Venue::Rfq => "rfq",
        }
    }
}

/// The desk's standing two-way price in an RFQ market, for an impact-sized trade: it stands in
/// for the book in the mark, the index and funding. `depth_usd` is the smaller side's room.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DeskQuote {
    pub bid: f64,
    pub ask: f64,
    pub depth_usd: f64,
}

/// Spanish players: as pro players, but one level less while hurt or suspended
pub const SPAIN_PLAYER_MAX_LEVERAGE: u32 = 4;
pub const SPAIN_INJURED_LEVERAGE: u32 = 2;
/// clubs: smaller and jumpier than franchises, so half the leverage
pub const SPAIN_CLUB_MAX_LEVERAGE: u32 = 5;

/// college player markets: thinner and jumpier than pro, so less leverage
pub const COLLEGE_MAX_LEVERAGE: u32 = 3;
/// … and less again under any injury designation
pub const COLLEGE_INJURED_LEVERAGE: u32 = 2;

// contract specs
/// 1 contract = $10 × price ($B): a franchise at 9.3 is $93 a contract. It was $100 × price
/// until 2026-11-20; persist::migrate_team_contracts converts exchanges saved before.
pub const TEAM_MULT: Decimal = dec!(10);
pub const PLAYER_MULT: Decimal = dec!(1); // 1 contract = $1 × price ($M)
pub const TEAM_TICK: Decimal = dec!(0.001);
pub const PLAYER_TICK: Decimal = dec!(0.01);
/// college players: prices from $0.1M, so a finer step (pro players start at $0.5M)
pub const COLLEGE_PLAYER_TICK: Decimal = dec!(0.001);
pub const TEAM_MAX_LEVERAGE: u32 = 10;

// funding
/// every market funds hourly (as Entropy's pre-IPO perps)
pub const TEAM_FUNDING_INTERVAL: i64 = 3600;
pub const PLAYER_FUNDING_INTERVAL: i64 = 3600;
// Funding, Entropy / Polymarket style: the impact premium over the oracle, averaged over the
// interval, through the 8-hour formula  F = P + clamp(r − P, ±0.05%)  at the non-crypto scale
// (0.5), then cut to the interval; capped at ±4% an hour. Kept gentle on purpose: a hard pull
// to an outside reference would charge traders for information the market found first.
const FUNDING_INTEREST_8H: f64 = 0.0001; // r: 0.01% per 8h
const FUNDING_CLAMP_8H: f64 = 0.0005; // ±0.05% on r − P
pub const FUNDING_SCALE: f64 = 0.5;
const FUNDING_CAP_PER_HOUR: f64 = 0.04;

// The oracle (index), Entropy style:  P = w_I·I + (1 − w_I)·E
//   I  a 5-minute EMA of this book's mid
//   E  the outside reference: the model's fair value (stats, Forbes values, Polymarket, Kalshi)
//   w_I from 5% to 95% with the two-sided depth resting within 200 bps of the mid; each level
//      counts less the further it sits (its fill odds), new depth counts only once it has stood
//      for a while and pulled depth drops out at once, so a spoofed wall buys no weight
const INTERNAL_EMA_TAU: f64 = 300.0;
const DEPTH_BAND: f64 = 0.02;
const DEPTH_RISE_TAU: f64 = 60.0;
pub const W_INTERNAL_MIN: f64 = 0.05;
pub const W_INTERNAL_MAX: f64 = 0.95;
/// two-sided depth (USD) at which the book earns half the weight
const TEAM_DEPTH_HALF: f64 = 1_000_000.0;
const PLAYER_DEPTH_HALF: f64 = 100_000.0;
/// the oracle never strays more than this from the outside reference
pub const ORACLE_BOUND: f64 = 0.35;
pub const GAME_DAY_RISK: f64 = 1.5;

// mark price (same construction as private-perps)
const MARK_LAMBDA_MIN: f64 = 0.08;
const MARK_LAMBDA_MAX: f64 = 0.92;
const MARK_GAIN: f64 = 40.0;
const MARK_MAX_STEP_PER_SEC: f64 = 0.02;
pub const TEAM_IMPACT_NOTIONAL: f64 = 50_000.0;
pub const PLAYER_IMPACT_NOTIONAL: f64 = 5_000.0;
/// the window real traders' volume is counted over, for moving markets between RFQ and the book
pub const ORGANIC_WINDOW: i64 = 7 * 86_400;

// index = ½·anchor + ½·EMA₂ₕ(mark)

pub const CANDLES_1M_CAP: usize = 1440;
pub const CANDLES_1H_CAP: usize = 24 * 30;
/// a year of days, with a margin: the chart's 1Y and Lifetime ranges
pub const CANDLES_1D_CAP: usize = 400;
const TRADES_CAP: usize = 60;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Candle {
    pub ts: i64,
    pub o: f64,
    pub h: f64,
    pub l: f64,
    pub c: f64,
    /// index close
    pub i: f64,
    /// contracts traded
    pub v: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PublicTrade {
    pub ts_ms: i64,
    pub price: Decimal,
    pub qty: Decimal,
    /// taker side
    pub side: Side,
}

/// One event of the live order flow the book pane streams: an order resting, an order
/// leaving the book (cancelled or requoted), or a fill (side = the taker's).
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FlowEvent {
    pub seq: u64,
    pub ts_ms: i64,
    /// "add", "cancel" or "fill"
    pub kind: &'static str,
    pub side: Side,
    pub price: Decimal,
    pub qty: Decimal,
    /// who placed it: "house", "bot" or "trader"
    pub src: &'static str,
}

pub const FLOW_CAP: usize = 400;

/// One funding computation, leg by leg — published so traders can see why.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct FundingLegs {
    /// the oracle's parts: I (5-minute EMA of the book mid), E (fair value), w_I, the depth
    /// that earned it, and P = w_I·I + (1 − w_I)·E
    pub internal: f64,
    pub external: f64,
    pub w_internal: f64,
    pub depth_usd: f64,
    pub oracle: f64,
    /// time-weighted impact premium over the oracle this interval
    pub premium_avg: f64,
    /// r, and clamp(r − P, ±0.05%), per 8h
    pub interest: f64,
    pub clamp_term: f64,
    /// P + clamp(r − P, ±0.05%), per 8h
    pub funding_8h: f64,
    /// the non-crypto scale
    pub scale: f64,
    /// trader net / gross positioning, −1 (all short) … +1 (all long); shown, not charged
    pub skew: f64,
    pub cap: f64,
    pub raw: f64,
    /// the rate actually charged this interval; longs pay when positive
    pub rate: f64,
    pub interval_secs: i64,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct MarketState {
    pub symbol: String,
    pub kind: Kind,
    pub name: String,
    pub team: String,
    pub espn_id: String,
    pub pos: Option<Pos>,
    pub slot: String,
    pub image: String,
    pub mult: Decimal,
    pub tick: Decimal,
    pub price_dp: u32,
    pub listed_ts: i64,
    pub delisted: bool,
    /// when the market was closed and settled (college players who left the 68 schools)
    #[serde(default)]
    pub delisted_ts: Option<i64>,
    #[serde(default)]
    pub league: League,

    /// model fair value (oracle anchor)
    pub anchor: f64,
    /// the oracle: P = w_I·I + (1 − w_I)·E
    pub index: f64,
    /// I: a 5-minute EMA of the book mid
    #[serde(default)]
    pub mid_ema: f64,
    /// two-sided depth within 200 bps (USD), slow to rise and quick to fall
    #[serde(default)]
    pub depth_ema: f64,
    /// w_I
    #[serde(default)]
    pub w_internal: f64,
    pub mark: f64,
    #[serde(default)]
    pub mark_ts_ms: i64,
    pub last: Option<Decimal>,
    pub last_trade_ts: i64,

    pub premium_acc: f64,
    pub premium_t: f64,
    pub next_funding_ts: i64,
    pub last_funding: Option<FundingLegs>,

    pub status: Injury,
    pub game_window: bool,
    pub valuation: Value,

    /// candles persist in their own file (data/candles.json); `default`
    /// still reads them from older state.json files
    #[serde(default, skip_serializing)]
    pub candles_1m: VecDeque<Candle>,
    #[serde(default, skip_serializing)]
    pub candles_1h: VecDeque<Candle>,
    #[serde(default, skip_serializing)]
    pub candles_1d: VecDeque<Candle>,
    pub trades: VecDeque<PublicTrade>,
    /// (minute ts, notional USD)
    pub vol24: VecDeque<(i64, f64)>,
    /// (ts, anchor) sampled when the oracle moves
    pub anchor_hist: VecDeque<(i64, f64)>,

    /// order book or RFQ; markets saved before the desk read as order book until re-tiered
    #[serde(default)]
    pub venue: Venue,
    /// an admin's choice that overrides the rule
    #[serde(default)]
    pub venue_pin: Option<Venue>,
    /// when the market last changed venue (unix seconds)
    #[serde(default)]
    pub venue_ts: i64,
    /// (hour ts, notional USD) traded by real traders (people and API keys), the last 7 days
    #[serde(default)]
    pub organic: VecDeque<(i64, f64)>,
    /// real traders who traded here, by account id, with their last trade (unix seconds)
    #[serde(default)]
    pub organic_traders: std::collections::BTreeMap<i64, i64>,
    /// the desk's curve (curve.rs), which sets its RFQ and book prices; None until the desk
    /// first prices this market
    #[serde(default)]
    pub curve: Option<crate::curve::Curve>,
    /// RFQ markets: the desk's standing price, refreshed every engine second
    #[serde(skip)]
    pub desk_quote: Option<DeskQuote>,

    #[serde(skip)]
    pub book: Book,
    #[serde(skip)]
    pub mm_orders: Vec<u64>,
    #[serde(skip)]
    pub mm_ref: f64,
    #[serde(skip)]
    pub mm_ts: i64,
    /// the live order flow, newest last; not persisted
    #[serde(skip)]
    pub flow: VecDeque<FlowEvent>,
    #[serde(skip)]
    pub flow_seq: u64,
}

pub fn next_boundary(now: i64, interval: i64) -> i64 {
    (now / interval + 1) * interval
}

impl MarketState {
    pub fn new_team(abbr: &str, name: &str, espn_id: &str, logo: &str, anchor: f64, now: i64) -> Self {
        Self::new(abbr, Kind::Team, name, abbr, espn_id, None, "", logo, anchor, now)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn new(symbol: &str, kind: Kind, name: &str, team: &str, espn_id: &str, pos: Option<Pos>, slot: &str, image: &str, anchor: f64, now: i64) -> Self {
        let (mult, tick, dp, interval) = match kind {
            Kind::Team => (TEAM_MULT, TEAM_TICK, 3, TEAM_FUNDING_INTERVAL),
            Kind::Player => (PLAYER_MULT, PLAYER_TICK, 2, PLAYER_FUNDING_INTERVAL),
        };
        Self {
            symbol: symbol.to_string(),
            kind,
            name: name.to_string(),
            team: team.to_string(),
            espn_id: espn_id.to_string(),
            pos,
            slot: slot.to_string(),
            image: image.to_string(),
            mult,
            tick,
            price_dp: dp,
            listed_ts: now,
            delisted: false,
            delisted_ts: None,
            league: League::Pro,
            anchor,
            index: anchor,
            mid_ema: 0.0,
            depth_ema: 0.0,
            w_internal: W_INTERNAL_MIN,
            mark: anchor,
            mark_ts_ms: now * 1000,
            last: None,
            last_trade_ts: 0,
            premium_acc: 0.0,
            premium_t: 0.0,
            next_funding_ts: next_boundary(now, interval),
            last_funding: None,
            status: Injury::Active,
            game_window: false,
            valuation: Value::Null,
            candles_1m: VecDeque::new(),
            candles_1h: VecDeque::new(),
            candles_1d: VecDeque::new(),
            trades: VecDeque::new(),
            vol24: VecDeque::new(),
            anchor_hist: VecDeque::from(vec![(now, anchor)]),
            // franchises and clubs open with an order book, players by quote (desk.rs re-tiers)
            venue: if kind == Kind::Team { Venue::Book } else { Venue::Rfq },
            venue_pin: None,
            venue_ts: now,
            organic: VecDeque::new(),
            organic_traders: std::collections::BTreeMap::new(),
            curve: None,
            desk_quote: None,
            book: Book::new(),
            mm_orders: Vec::new(),
            mm_ref: 0.0,
            mm_ts: 0,
            flow: VecDeque::new(),
            flow_seq: 0,
        }
    }

    pub fn interval(&self) -> i64 {
        match self.kind {
            Kind::Team => TEAM_FUNDING_INTERVAL,
            Kind::Player => PLAYER_FUNDING_INTERVAL,
        }
    }

    pub fn vol_class(&self) -> f64 {
        self.pos.map(|p| params(p).vol_class).unwrap_or(1.0)
    }

    pub fn max_leverage(&self) -> u32 {
        if self.league == League::College {
            return if self.status == Injury::Active { COLLEGE_MAX_LEVERAGE } else { COLLEGE_INJURED_LEVERAGE };
        }
        if self.league == League::Spain {
            return match self.kind {
                Kind::Team => SPAIN_CLUB_MAX_LEVERAGE,
                Kind::Player if self.status.leverage_cap().is_some() => SPAIN_INJURED_LEVERAGE,
                Kind::Player => SPAIN_PLAYER_MAX_LEVERAGE,
            };
        }
        match (self.kind, self.pos) {
            (Kind::Player, Some(p)) => {
                let base = params(p).max_leverage;
                self.status.leverage_cap().map(|c| c.min(base)).unwrap_or(base)
            }
            _ => TEAM_MAX_LEVERAGE,
        }
    }

    /// leverage cap before any injury designation
    pub fn base_max_leverage(&self) -> u32 {
        if self.league == League::College {
            return COLLEGE_MAX_LEVERAGE;
        }
        if self.league == League::Spain {
            return if self.kind == Kind::Team { SPAIN_CLUB_MAX_LEVERAGE } else { SPAIN_PLAYER_MAX_LEVERAGE };
        }
        match (self.kind, self.pos) {
            (Kind::Player, Some(p)) => params(p).max_leverage,
            _ => TEAM_MAX_LEVERAGE,
        }
    }

    /// maintenance margin rate = 1 / (2 × base max leverage). An injury
    /// designation caps new leverage at 2× but does not move maintenance —
    /// otherwise the news alone would liquidate everyone at 5× instantly;
    /// the price move it causes still can.
    pub fn maint_rate(&self) -> Decimal {
        Decimal::ONE / Decimal::from(2 * self.base_max_leverage())
    }

    pub fn mark_dec(&self) -> Decimal {
        f2d(self.mark).round_dp(self.price_dp + 2)
    }

    /// characteristic risk multiplier used by the funding legs
    pub fn risk_parts(&self) -> (f64, f64, f64) {
        let game = if self.game_window { GAME_DAY_RISK } else { 1.0 };
        match self.kind {
            Kind::Team => (1.0, 1.0, game),
            Kind::Player => (self.vol_class(), self.status.risk(), game),
        }
    }

    pub fn funding_legs(&self, skew: f64) -> FundingLegs {
        let premium_avg = if self.premium_t > 0.0 { self.premium_acc / self.premium_t } else { 0.0 };
        let clamp_term = (FUNDING_INTEREST_8H - premium_avg).clamp(-FUNDING_CLAMP_8H, FUNDING_CLAMP_8H);
        let funding_8h = premium_avg + clamp_term;
        let hours = self.interval() as f64 / 3600.0;
        let raw = funding_8h * FUNDING_SCALE * hours / 8.0;
        let cap = FUNDING_CAP_PER_HOUR * hours;
        let rate = (raw.clamp(-cap, cap) * 1e7).round() / 1e7;
        FundingLegs {
            internal: self.mid_ema,
            external: self.anchor,
            w_internal: self.w_internal,
            depth_usd: self.depth_ema,
            oracle: self.index,
            premium_avg,
            interest: FUNDING_INTEREST_8H,
            clamp_term,
            funding_8h,
            scale: FUNDING_SCALE,
            skew,
            cap,
            raw,
            rate,
            interval_secs: self.interval(),
        }
    }

    /// Two-sided depth (USD) resting within 200 bps of `mid`, each level discounted by its
    /// distance from the mid (a far order is less likely to fill): the smaller side counts.
    fn band_depth_usd(&self, mid: f64) -> f64 {
        if mid <= 0.0 {
            return 0.0;
        }
        let mult = d2f(self.mult);
        let (bids, asks) = self.book.depth(80);
        let side = |levels: &[(Decimal, Decimal)]| -> f64 {
            levels
                .iter()
                .map(|(p, q)| (d2f(*p), d2f(*q)))
                .take_while(|(p, _)| (p - mid).abs() / mid <= DEPTH_BAND)
                .map(|(p, q)| q * p * mult * (1.0 - (p - mid).abs() / mid / DEPTH_BAND))
                .sum()
        };
        side(&bids).min(side(&asks))
    }

    /// The impact premium over the oracle: how far an impact-sized buy (or sell) clears above
    /// (or below) it, as a fraction; zero while the oracle sits inside the impact spread.
    fn impact_premium(&self) -> f64 {
        if self.index <= 0.0 {
            return 0.0;
        }
        if self.venue == Venue::Rfq {
            // the desk's standing price is the market's only depth
            let Some(q) = self.desk_quote else { return 0.0 };
            return ((q.bid - self.index).max(0.0) - (self.index - q.ask).max(0.0)) / self.index;
        }
        let q = self.impact_qty();
        let big = Decimal::from(1_000_000_000u64);
        let (_, bid) = self.book.sweep_price(Side::Sell, Decimal::ZERO, q);
        let (_, ask) = self.book.sweep_price(Side::Buy, big, q);
        let up = bid.map(|b| (d2f(b) - self.index).max(0.0)).unwrap_or(0.0);
        let down = ask.map(|a| (self.index - d2f(a)).max(0.0)).unwrap_or(0.0);
        (up - down) / self.index
    }

    fn impact_qty(&self) -> Decimal {
        let notional = match self.kind {
            Kind::Team => TEAM_IMPACT_NOTIONAL,
            Kind::Player => PLAYER_IMPACT_NOTIONAL,
        };
        f2d((notional / (self.mark.max(0.01) * d2f(self.mult))).max(1.0)).round_dp(0)
    }

    /// ImpactPx = midpoint of the average fill prices for an impact-sized
    /// sweep of each side; one-sided books use the side that exists.
    pub fn impact_price(&self) -> Option<f64> {
        if self.venue == Venue::Rfq {
            return self.desk_quote.map(|q| (q.bid + q.ask) / 2.0);
        }
        let q = self.impact_qty();
        let big = Decimal::from(1_000_000_000u64);
        let (_, bid) = self.book.sweep_price(Side::Sell, Decimal::ZERO, q);
        let (_, ask) = self.book.sweep_price(Side::Buy, big, q);
        match (bid, ask) {
            (Some(b), Some(a)) => Some(d2f((b + a) / dec!(2))),
            (Some(b), None) => Some(d2f(b)),
            (None, Some(a)) => Some(d2f(a)),
            _ => None,
        }
    }

    /// MarkPx_t = (1 − k)·MarkPx_{t−1} + k·ImpactPx_t, k = 1 − e^(−λ·dt),
    /// λ rising with |impact − mark|, step capped at 2%/s.
    pub fn update_mark(&mut self, now_ms: i64) {
        let impact = self.impact_price().unwrap_or(self.index);
        let dt = ((now_ms - self.mark_ts_ms) as f64 / 1000.0).clamp(0.0, 5.0);
        if dt <= 0.0 {
            return;
        }
        self.mark_ts_ms = now_ms;
        let prev = if self.mark > 0.0 { self.mark } else { impact };
        let deviation = ((impact - prev) / prev).abs();
        let lambda = (MARK_LAMBDA_MIN + deviation * MARK_GAIN).min(MARK_LAMBDA_MAX);
        let k = 1.0 - (-lambda * dt).exp();
        let cap = prev * MARK_MAX_STEP_PER_SEC * dt;
        self.mark = (prev * (1.0 - k) + impact * k).clamp(prev - cap, prev + cap);
    }

    /// Once per tick: republish the oracle, P = w_I·I + (1 − w_I)·E, and sample the
    /// impact premium over it for funding.
    pub fn step_index(&mut self, dt: f64) {
        if dt <= 0.0 {
            return;
        }
        // I: a 5-minute EMA of the book mid (the mark while the book is one-sided)
        let mid = match (self.venue, self.desk_quote, self.book.best_bid(), self.book.best_ask()) {
            (Venue::Rfq, Some(q), _, _) => (q.bid + q.ask) / 2.0,
            (Venue::Rfq, None, _, _) => self.mark,
            (_, _, Some(b), Some(a)) if a > b => d2f((b + a) / dec!(2)),
            _ => self.mark,
        };
        if self.mid_ema <= 0.0 {
            self.mid_ema = mid;
        }
        self.mid_ema += (mid - self.mid_ema) * (1.0 - (-dt / INTERNAL_EMA_TAU).exp());
        // w_I: depth that has stood earns weight slowly; pulled depth loses it at once
        let depth = match self.venue {
            Venue::Rfq => self.desk_quote.map(|q| q.depth_usd).unwrap_or(0.0),
            Venue::Book => self.band_depth_usd(mid),
        };
        if depth < self.depth_ema {
            self.depth_ema = depth;
        } else {
            self.depth_ema += (depth - self.depth_ema) * (1.0 - (-dt / DEPTH_RISE_TAU).exp());
        }
        let half = match self.kind {
            Kind::Team => TEAM_DEPTH_HALF,
            Kind::Player => PLAYER_DEPTH_HALF,
        };
        self.w_internal = (W_INTERNAL_MIN + (W_INTERNAL_MAX - W_INTERNAL_MIN) * self.depth_ema / (self.depth_ema + half)).clamp(W_INTERNAL_MIN, W_INTERNAL_MAX);
        // E: the outside reference
        let external = self.anchor;
        let oracle = self.w_internal * self.mid_ema + (1.0 - self.w_internal) * external;
        self.index = oracle.clamp(external * (1.0 - ORACLE_BOUND), external * (1.0 + ORACLE_BOUND));
        let p = self.impact_premium();
        self.premium_acc += p * dt;
        self.premium_t += dt;
    }

    /// Update the 1m, 1h and 1d candles with the current mark.
    pub fn touch_candles(&mut self, now: i64, traded_qty: f64) {
        let mark = self.mark;
        let idx = self.index;
        for (series, tf, cap) in [
            (&mut self.candles_1m, 60, CANDLES_1M_CAP),
            (&mut self.candles_1h, 3600, CANDLES_1H_CAP),
            (&mut self.candles_1d, 86_400, CANDLES_1D_CAP),
        ] {
            let bucket = now - now.rem_euclid(tf);
            match series.back_mut() {
                Some(c) if c.ts == bucket => {
                    c.h = c.h.max(mark);
                    c.l = c.l.min(mark);
                    c.c = mark;
                    c.i = idx;
                    c.v += traded_qty;
                }
                _ => {
                    let open = series.back().map(|c| c.c).unwrap_or(mark);
                    series.push_back(Candle { ts: bucket, o: open, h: open.max(mark), l: open.min(mark), c: mark, i: idx, v: traded_qty });
                    while series.len() > cap {
                        series.pop_front();
                    }
                }
            }
        }
    }

    pub fn push_flow(&mut self, ts_ms: i64, kind: &'static str, side: Side, price: Decimal, qty: Decimal, src: &'static str) {
        self.flow_seq += 1;
        self.flow.push_back(FlowEvent { seq: self.flow_seq, ts_ms, kind, side, price, qty, src });
        while self.flow.len() > FLOW_CAP {
            self.flow.pop_front();
        }
    }

    pub fn record_trade(&mut self, now_ms: i64, price: Decimal, qty: Decimal, side: Side) {
        self.last = Some(price);
        self.last_trade_ts = now_ms / 1000;
        self.trades.push_front(PublicTrade { ts_ms: now_ms, price, qty, side });
        self.trades.truncate(TRADES_CAP);
        let notional = d2f(price * qty * self.mult);
        let minute = now_ms / 1000 / 60 * 60;
        match self.vol24.back_mut() {
            Some((ts, v)) if *ts == minute => *v += notional,
            _ => self.vol24.push_back((minute, notional)),
        }
        self.touch_candles(now_ms / 1000, d2f(qty));
    }

    pub fn prune(&mut self, now: i64) {
        while self.vol24.front().map(|(ts, _)| *ts < now - 86400).unwrap_or(false) {
            self.vol24.pop_front();
        }
        while self.anchor_hist.len() > 2000 {
            self.anchor_hist.pop_front();
        }
        while self.organic.front().map(|(ts, _)| *ts < now - ORGANIC_WINDOW).unwrap_or(false) {
            self.organic.pop_front();
        }
        self.organic_traders.retain(|_, ts| *ts >= now - ORGANIC_WINDOW);
    }

    /// Count a real trader's trade toward the market's 7-day volume (`now` in unix seconds).
    pub fn note_organic(&mut self, now: i64, account: i64, notional: f64) {
        let hour = now - now.rem_euclid(3600);
        match self.organic.back_mut() {
            Some((ts, v)) if *ts == hour => *v += notional,
            _ => self.organic.push_back((hour, notional)),
        }
        self.organic_traders.insert(account, now);
    }

    /// Real traders' volume (USD) and how many of them traded, over the last 7 days.
    pub fn organic_7d(&self, now: i64) -> (f64, usize) {
        let vol = self.organic.iter().filter(|(ts, _)| *ts >= now - ORGANIC_WINDOW).map(|(_, v)| v).sum();
        let traders = self.organic_traders.values().filter(|ts| **ts >= now - ORGANIC_WINDOW).count();
        (vol, traders)
    }

    pub fn volume_24h(&self) -> f64 {
        self.vol24.iter().map(|(_, v)| v).sum()
    }

    /// (open 24h ago, high, low) from the 1m series, falling back to the
    /// oldest point we have.
    pub fn stats_24h(&self, now: i64) -> (f64, f64, f64) {
        let mut open = None;
        let mut hi = self.mark;
        let mut lo = self.mark;
        for c in self.candles_1m.iter().filter(|c| c.ts >= now - 86400) {
            if open.is_none() {
                open = Some(c.o);
            }
            hi = hi.max(c.h);
            lo = lo.min(c.l);
        }
        (open.unwrap_or(self.mark), hi, lo)
    }

    pub fn set_anchor(&mut self, value: f64, now: i64) {
        if !(value.is_finite() && value > 0.0) {
            return;
        }
        let changed = (value - self.anchor).abs() / self.anchor.max(1e-9) > 0.0005;
        self.anchor = value;
        let stale = self.anchor_hist.back().map(|(ts, _)| now - ts > 3600).unwrap_or(true);
        if changed || stale {
            self.anchor_hist.push_back((now, value));
        }
    }
}

/// Candles merged into wider buckets of `tf` seconds: the first open, the high and low,
/// the last close and index, the summed volume.
pub fn rollup(series: &VecDeque<Candle>, tf: i64) -> VecDeque<Candle> {
    let mut out: VecDeque<Candle> = VecDeque::new();
    for c in series {
        let bucket = c.ts - c.ts.rem_euclid(tf);
        match out.back_mut() {
            Some(last) if last.ts == bucket => {
                last.h = last.h.max(c.h);
                last.l = last.l.min(c.l);
                last.c = c.c;
                last.i = c.i;
                last.v += c.v;
            }
            _ => out.push_back(Candle { ts: bucket, ..c.clone() }),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn player(status: Injury) -> MarketState {
        let mut m = MarketState::new("TEST", Kind::Player, "Test", "KC", "1", Some(Pos::RB), "RB1", "", 100.0, 0);
        m.status = status;
        m
    }

    #[test]
    fn a_team_contract_is_ten_dollars_times_price() {
        // small enough for a $2,000 desk to quote a franchise more than one contract deep
        let kc = MarketState::new_team("KC", "Kansas City Chiefs", "12", "", 9.3, 0);
        assert_eq!(kc.mult, dec!(10));
        assert_eq!(player(Injury::Active).mult, dec!(1), "players stay $1 × price");
    }

    #[test]
    fn injury_cuts_leverage() {
        let healthy = player(Injury::Active);
        let hurt = player(Injury::Out);
        assert_eq!(healthy.max_leverage(), 4);
        assert_eq!(hurt.max_leverage(), 2);
    }

    #[test]
    fn funding_follows_the_eight_hour_formula_at_half_scale() {
        let mut m = player(Injury::Active);
        // no premium: only the interest leg, 0.01%/8h × 0.5 × 1h/8h
        let legs = m.funding_legs(0.0);
        assert!((legs.rate - 0.0001 * 0.5 / 8.0).abs() < 1e-7, "{}", legs.rate);
        // a 0.3% premium for the hour: the clamp holds r − P at −0.05%
        m.premium_acc = 0.003 * 3600.0;
        m.premium_t = 3600.0;
        let legs = m.funding_legs(0.0);
        assert!((legs.funding_8h - (0.003 - 0.0005)).abs() < 1e-9);
        assert!((legs.rate - (0.003 - 0.0005) * 0.5 / 8.0).abs() < 1e-7, "{}", legs.rate);
        assert_eq!(legs.interval_secs, 3600);
    }

    #[test]
    fn funding_is_capped() {
        let mut m = player(Injury::Active);
        m.premium_acc = 1.0 * 3600.0; // +100% premium for an hour
        m.premium_t = 3600.0;
        let legs = m.funding_legs(0.0);
        assert!((legs.rate - legs.cap).abs() < 1e-9);
    }

    #[test]
    fn oracle_leans_on_the_book_only_as_far_as_its_depth() {
        use engine::Order;
        // an empty book: the oracle is (almost) the outside reference
        let mut m = player(Injury::Active);
        m.venue = Venue::Book;
        m.anchor = 120.0;
        m.step_index(1.0);
        assert!((m.w_internal - W_INTERNAL_MIN).abs() < 1e-9);
        assert!((m.index - (0.05 * 100.0 + 0.95 * 120.0)).abs() < 0.01, "{}", m.index);

        // a deep two-sided book at 100 that has stood for minutes: the book carries the weight
        let mut d = player(Injury::Active);
        d.venue = Venue::Book;
        d.anchor = 120.0;
        let mut id = 1;
        for (side, px) in [(Side::Buy, dec!(99.9)), (Side::Sell, dec!(100.1))] {
            d.book.insert(Order { id, account: 7, side, price: px, qty: dec!(20000), remaining: dec!(20000), ts: 0 });
            id += 1;
        }
        for _ in 0..600 {
            d.step_index(1.0);
        }
        assert!(d.w_internal > 0.8, "w_I {}", d.w_internal);
        assert!(d.index < 105.0, "the oracle should sit near the book, got {}", d.index);

        // the wall is pulled: its weight goes with it at once
        d.book = engine::Book::new();
        d.step_index(1.0);
        assert!((d.w_internal - W_INTERNAL_MIN).abs() < 1e-9, "w_I {}", d.w_internal);
    }

    #[test]
    fn league_defaults_to_pro_in_old_snapshots() {
        let m = MarketState::new_team("DAL", "Dallas Cowboys", "6", "", 17.0, 0);
        let mut v = serde_json::to_value(&m).unwrap();
        v.as_object_mut().unwrap().remove("league");
        v.as_object_mut().unwrap().remove("delisted_ts");
        let back: MarketState = serde_json::from_value(v).unwrap();
        assert_eq!(back.league, League::Pro);
        assert_eq!(back.delisted_ts, None);
    }

    #[test]
    fn college_players_lever_three_or_two_when_hurt() {
        let mut m = MarketState::new("RUSSELL-ALA", Kind::Player, "Keelon Russell", "ALA", "5141629", Some(Pos::QB), "QB1", "", 2.0, 0);
        m.league = League::College;
        assert_eq!(m.max_leverage(), COLLEGE_MAX_LEVERAGE);
        assert_eq!(COLLEGE_MAX_LEVERAGE, 3);
        m.status = Injury::Questionable;
        assert_eq!(m.max_leverage(), COLLEGE_INJURED_LEVERAGE);
        assert_eq!(COLLEGE_INJURED_LEVERAGE, 2);
    }

    #[test]
    fn college_maintenance_follows_the_three_times_limit() {
        // a quarterback in the pros levers 5× (10% maintenance); in college the cap is 3×, so 1/6
        let mut m = MarketState::new("RUSSELL-ALA", Kind::Player, "Keelon Russell", "ALA", "5141629", Some(Pos::QB), "QB1", "", 2.0, 0);
        m.league = League::College;
        assert_eq!(m.base_max_leverage(), COLLEGE_MAX_LEVERAGE);
        assert_eq!(m.maint_rate(), Decimal::ONE / Decimal::from(6));
        m.status = Injury::Out;
        assert_eq!((m.max_leverage(), m.base_max_leverage()), (2, 3), "maintenance stays on the base");
    }

    #[test]
    fn spanish_clubs_lever_five_and_players_four_or_two_when_out() {
        let mut club = MarketState::new_team("RMA", "Real Madrid", "86", "", 6.8, 0);
        club.league = League::Spain;
        assert_eq!((club.max_leverage(), club.base_max_leverage()), (5, 5));
        let mut p = MarketState::new("MBAPPE-RMA", Kind::Player, "Kylian Mbappé", "RMA", "231388", Some(Pos::FWD), "FWD", "", 180.0, 0);
        p.league = League::Spain;
        assert_eq!(p.max_leverage(), 4);
        p.status = Injury::Questionable;
        assert_eq!(p.max_leverage(), 4, "a doubt is not a cap");
        p.status = Injury::Out;
        assert_eq!((p.max_leverage(), p.base_max_leverage()), (2, 4), "maintenance stays on the base");
        let back: League = serde_json::from_str("\"spain\"").unwrap();
        assert_eq!(back, League::Spain);
    }

    #[test]
    fn candles_roll_daily() {
        let mut m = player(Injury::Active);
        m.touch_candles(86_400 * 3 + 10, 1.0);
        m.mark = 102.0;
        m.touch_candles(86_400 * 3 + 7_200, 1.0);
        m.mark = 98.0;
        m.touch_candles(86_400 * 4 + 5, 2.0);
        assert_eq!(m.candles_1d.len(), 2);
        assert_eq!((m.candles_1d[0].ts, m.candles_1d[0].h, m.candles_1d[0].c, m.candles_1d[0].v), (86_400 * 3, 102.0, 102.0, 2.0));
        assert_eq!((m.candles_1d[1].ts, m.candles_1d[1].o, m.candles_1d[1].c), (86_400 * 4, 102.0, 98.0));
    }

    #[test]
    fn candles_daily_keep_a_year() {
        assert!(CANDLES_1D_CAP >= 366, "a year of days, got {CANDLES_1D_CAP}");
        let mut m = player(Injury::Active);
        for day in 0..(CANDLES_1D_CAP as i64 + 5) {
            m.touch_candles(day * 86_400, 0.0);
        }
        assert_eq!(m.candles_1d.len(), CANDLES_1D_CAP);
        assert_eq!(m.candles_1d[0].ts, 5 * 86_400);
    }

    #[test]
    fn candles_rollup_hours_into_days() {
        let c = |ts, o, h, l, cl, v| Candle { ts, o, h, l, c: cl, i: cl, v };
        let hourly: VecDeque<Candle> = [c(0, 10.0, 12.0, 9.0, 11.0, 1.0), c(3_600, 11.0, 15.0, 10.0, 14.0, 2.0), c(86_400, 14.0, 14.0, 8.0, 9.0, 3.0)].into_iter().collect();
        let d = rollup(&hourly, 86_400);
        assert_eq!(d.len(), 2);
        assert_eq!((d[0].ts, d[0].o, d[0].h, d[0].l, d[0].c, d[0].v), (0, 10.0, 15.0, 9.0, 14.0, 3.0));
        assert_eq!((d[1].ts, d[1].o, d[1].c), (86_400, 14.0, 9.0));
    }

    #[test]
    fn candles_roll() {
        let mut m = player(Injury::Active);
        m.touch_candles(60, 1.0);
        m.mark = 101.0;
        m.touch_candles(90, 2.0);
        m.mark = 99.0;
        m.touch_candles(130, 0.0);
        assert_eq!(m.candles_1m.len(), 2);
        assert_eq!(m.candles_1m[0].h, 101.0);
        assert_eq!(m.candles_1m[0].v, 3.0);
        assert_eq!(m.candles_1m[1].o, 101.0);
    }
}

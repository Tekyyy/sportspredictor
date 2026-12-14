//! Liquidity and life: the house market maker, a swarm of trader bots, a
//! thousand quoting bots and a desk of master market makers.
//!
//! The house quotes a ladder around a blend of index and mark, widening for
//! volatile positions, injured players and game days, and leaning its quotes
//! against its own inventory. Trader bots trade with distinct styles; the
//! "value" bots chase the oracle anchor, which is what makes the perp price
//! discover news before the index fully absorbs it — and what makes funding
//! move. The quoting swarm puts about fourteen independent two-sided books
//! into every market, each bot with its own valuation, spread, depth, size,
//! inventory aversion, trend lean and refresh speed. The master desks price
//! every team and player from game performance (recent form, season
//! production, streaks, point differential, health, win odds), quote heavy
//! size around their own number and take liquidity when the market sits far
//! from it — they are what moves prices after a game.

use crate::exchange::{AcctKind, Exchange, PlaceParams, Tif};
use crate::market::{Kind, League, MarketState, Venue};
use crate::util::{d2f, f2d, now_ms, to_tick, Round};
use engine::Side;
use rand::seq::SliceRandom;
use rand::Rng;
use rust_decimal::Decimal;
use rust_decimal_macros::dec;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};

pub const BOT_COUNT: usize = 200;
/// Test traffic: the coverage sweep walks every listed market once per this period, so each
/// one trades about once a minute (volume, candles, open interest and funding everywhere).
pub const COVERAGE_PERIOD_MS: i64 = 20_000;
static COVERAGE_CURSOR: AtomicUsize = AtomicUsize::new(0);
pub const BOT_BALANCE: Decimal = dec!(150000);

/// The quoting swarm: this many bots, each with this much play money.
pub const QUOTER_COUNT: usize = 1000;
pub const QUOTER_BALANCE: Decimal = dec!(100000);
/// every listed market gets at least this many quoting bots
const QUOTERS_PER_MARKET_MIN: usize = 10;
/// … a college market fewer, so ~400 more markets don't slow the engine
const COLLEGE_QUOTERS_PER_MARKET_MIN: usize = 4;
/// the coverage sweep turns college markets over once a minute (pro: COVERAGE_PERIOD_MS)
const COLLEGE_COVERAGE_PERIOD_MS: i64 = 60_000;
static COLLEGE_COVERAGE_CURSOR: AtomicUsize = AtomicUsize::new(0);
/// Spanish soccer: ~240 markets, quoted a little more than college (the clubs carry real size)
const SPAIN_QUOTERS_PER_MARKET_MIN: usize = 6;
const SPAIN_COVERAGE_PERIOD_MS: i64 = 40_000;
static SPAIN_COVERAGE_CURSOR: AtomicUsize = AtomicUsize::new(0);

pub fn quoters_wanted(m: &MarketState) -> usize {
    match m.league {
        League::Pro => QUOTERS_PER_MARKET_MIN,
        League::College => COLLEGE_QUOTERS_PER_MARKET_MIN,
        League::Spain => SPAIN_QUOTERS_PER_MARKET_MIN,
    }
}

pub fn coverage_period_ms(league: League) -> i64 {
    match league {
        League::Pro => COVERAGE_PERIOD_MS,
        League::College => COLLEGE_COVERAGE_PERIOD_MS,
        League::Spain => SPAIN_COVERAGE_PERIOD_MS,
    }
}
/// quoter turns allowed in one engine second, so a burst never stalls the exchange
const QUOTER_TURNS_PER_TICK: usize = 160;

/// The master desks: twelve at $25M, the four oldest at $100M with three times the size.
pub const MASTER_COUNT: usize = 12;
pub const MASTER_BALANCE: Decimal = dec!(25000000);
const MASTER_BIG: usize = 4;
const MASTER_BIG_BALANCE: Decimal = dec!(100000000);
/// no single trader-bot order is bigger than this (a $10M bot would otherwise clear a book)
const TRADER_MAX_NOTIONAL: f64 = 400_000.0;

/// Account tiers, by account id so a bot keeps its tier across restarts: most quoting bots
/// run $100K, 30% run $1M, 10% $10M and 3% $100M; trader bots run $150K, 12% $1M and 3% $10M.
pub fn quoter_balance(id: i64) -> Decimal {
    match id.rem_euclid(100) {
        0..=2 => dec!(100000000),
        3..=12 => dec!(10000000),
        13..=42 => dec!(1000000),
        _ => QUOTER_BALANCE,
    }
}

pub fn trader_balance(id: i64) -> Decimal {
    match id.rem_euclid(100) {
        0..=2 => dec!(10000000),
        3..=14 => dec!(1000000),
        _ => BOT_BALANCE,
    }
}

/// The equity a bot sizes its orders from: its own up to $100K, then growing with the 0.7
/// power of the rest, so a $1M book quotes 5 times a $100K one, $10M 25 times and $100M
/// about 126 times, not a thousand.
fn sizing_equity(eq: f64) -> f64 {
    if eq <= 100_000.0 {
        eq
    } else {
        100_000.0 * (eq / 100_000.0).powf(0.7)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Style {
    Value,
    Momentum,
    Noise,
    Fader,
    Whale,
    Maker,
    Quoter,
    Master,
}

impl Style {
    fn label(self) -> &'static str {
        match self {
            Style::Value => "value",
            Style::Momentum => "momentum",
            Style::Noise => "noise",
            Style::Fader => "fader",
            Style::Whale => "whale",
            Style::Maker => "maker",
            Style::Quoter => "quoter",
            Style::Master => "master",
        }
    }
    /// Quoting accounts re-quote from scratch, so their resting orders are not saved.
    pub fn requotes(self) -> bool {
        matches!(self, Style::Quoter | Style::Master)
    }
    /// Takes positions with a planned hold (the coverage sweep borrows these).
    fn is_trader(self) -> bool {
        matches!(self, Style::Momentum | Style::Noise | Style::Fader | Style::Whale | Style::Maker)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BotState {
    pub style: Style,
    pub next_act_ms: i64,
    /// market → time the bot plans to be out by
    pub holds: HashMap<String, i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quoter: Option<Quoter>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub master: Option<Master>,
}

const ADJ: &[&str] = &[
    "Blitz", "Nickel", "RedZone", "Audible", "Shotgun", "Pistol", "Wildcat", "Hurry", "Gunslinger", "Trenches", "Dime", "Pylon", "Goalline", "Sideline", "Primetime",
    "Hashmark", "Endzone", "Flexbone", "Spread", "Option", "Screen", "Draw", "Bootleg", "Fade", "Slant", "Post", "Seam", "Hitch", "Curl", "Flat",
    "Zone", "Cover2", "Cover3", "Tampa2", "Bump", "Press", "Mike", "Will", "Sam", "Nose",
];
const NOUN: &[&str] = &[
    "Capital", "Trader", "Fund", "Desk", "Partners", "Quant", "Scout", "Bettor", "Sharp", "Whale",
    "Liquidity", "Markets", "Book", "Flow", "Quotes", "Maker", "Spreads", "Ladder", "Tape", "Edge",
];

fn unique_name(ex: &Exchange, rng: &mut impl Rng) -> String {
    loop {
        let n = format!("{}{}{:02}", ADJ.choose(rng).unwrap(), NOUN.choose(rng).unwrap(), rng.gen_range(1..99));
        if !ex.by_name.contains_key(&n.to_lowercase()) {
            return n;
        }
    }
}

pub fn ensure_bots(ex: &mut Exchange) {
    ensure_traders(ex);
    ensure_quoters(ex, QUOTER_COUNT);
    ensure_masters(ex);
    ensure_tiers(ex);
}

/// Bring every bot up to its tier (once: a bot already at half its tier or more is left
/// alone, so losses are not refilled here). Booked as deposits.
pub fn ensure_tiers(ex: &mut Exchange) {
    // quoters saved before they had an aggression draw one now
    let mut rng = rand::thread_rng();
    for b in ex.bots.values_mut() {
        if let Some(q) = b.quoter.as_mut() {
            if q.aggression == 0.0 && !matches!(q.archetype, Archetype::Deep | Archetype::Arb) {
                q.aggression = draw_aggression(q.archetype, &mut rng);
            }
        }
    }
    let plan: Vec<(i64, Decimal)> = ex
        .bots
        .iter()
        .filter_map(|(id, b)| match b.style {
            Style::Master => None,
            Style::Quoter => Some((*id, quoter_balance(*id))),
            _ => Some((*id, trader_balance(*id))),
        })
        .collect();
    for (id, target) in plan {
        let bal = ex.accounts.get(&id).map(|a| a.balance).unwrap_or_default();
        if bal < target * dec!(0.5) {
            let _ = ex.deposit(id, target - bal);
        }
    }
    let mut masters: Vec<i64> = ex.bots.iter().filter(|(_, b)| b.style == Style::Master).map(|(id, _)| *id).collect();
    masters.sort_unstable();
    for id in masters.into_iter().take(MASTER_BIG) {
        let bal = ex.accounts.get(&id).map(|a| a.balance).unwrap_or_default();
        if bal < MASTER_BIG_BALANCE * dec!(0.5) {
            let _ = ex.deposit(id, MASTER_BIG_BALANCE - bal);
            if let Some(d) = ex.bots.get_mut(&id).and_then(|b| b.master.as_mut()) {
                d.big = true;
                for v in [&mut d.team_size, &mut d.player_size, &mut d.team_take, &mut d.player_take, &mut d.team_cap, &mut d.player_cap] {
                    *v *= 3.0;
                }
            }
        }
    }
}

fn ensure_traders(ex: &mut Exchange) {
    let have = ex.bots.values().filter(|b| b.style.is_trader() || b.style == Style::Value).count();
    let mut rng = rand::thread_rng();
    let styles = [Style::Value, Style::Value, Style::Momentum, Style::Noise, Style::Noise, Style::Fader, Style::Maker, Style::Maker, Style::Whale];
    for i in have..BOT_COUNT {
        let style = styles[i % styles.len()];
        let name = unique_name(ex, &mut rng);
        if let Ok(id) = ex.create_account(&name, "", AcctKind::Bot, BOT_BALANCE, false) {
            ex.accounts.get_mut(&id).unwrap().style = Some(style.label().to_string());
            ex.bots.insert(id, BotState { style, next_act_ms: 0, holds: HashMap::new(), quoter: None, master: None });
        }
    }
}

// ---------------------------------------------------------------------------
// market maker
// ---------------------------------------------------------------------------

/// The house's quotes are the desk's (desk.rs): a ladder in every order-book market, sized from
/// its capital; RFQ markets are priced on request.
pub fn mm_tick(ex: &mut Exchange) {
    ex.desk_requote_books();
}

// ---------------------------------------------------------------------------
// trader bots
// ---------------------------------------------------------------------------

/// The markets the trader bots and master desks work: pro only, exactly as before college —
/// college markets get their flow from their quoters, the house and the coverage sweep.
pub fn trader_market(m: &MarketState) -> bool {
    !m.delisted && m.league == League::Pro
}

fn pick_market(ex: &Exchange, rng: &mut impl Rng) -> Option<String> {
    let mut weighted: Vec<(String, f64)> = ex
        .markets
        .values()
        .filter(|m| trader_market(m))
        .map(|m| {
            let mut w = match m.kind {
                Kind::Team => 1.6,
                Kind::Player => 1.0,
            };
            if m.game_window {
                w *= 3.0;
            }
            let gap = ((m.anchor - m.mark) / m.mark).abs();
            w *= 1.0 + gap * 120.0;
            (m.symbol.clone(), w)
        })
        .collect();
    let total: f64 = weighted.iter().map(|(_, w)| w).sum();
    if total <= 0.0 {
        return None;
    }
    let mut r = rng.gen::<f64>() * total;
    for (s, w) in weighted.drain(..) {
        r -= w;
        if r <= 0.0 {
            return Some(s);
        }
    }
    None
}

fn ret_over(ex: &Exchange, sym: &str, minutes: usize) -> f64 {
    let m = &ex.markets[sym];
    let n = m.candles_1m.len();
    if n <= minutes {
        return 0.0;
    }
    let past = m.candles_1m[n - 1 - minutes].c;
    if past > 0.0 { m.mark / past - 1.0 } else { 0.0 }
}

pub fn sim_tick(ex: &mut Exchange) {
    if !ex.sim_enabled {
        // the swarm is off: the quoting bots and the masters take their quotes down
        let quoting: Vec<i64> = ex.bots.iter().filter(|(id, b)| b.style.requotes() && ex.open_order_count(**id) > 0).map(|(id, _)| *id).collect();
        for id in quoting {
            ex.cancel_all(id, None);
        }
        return;
    }
    let now = now_ms();
    let mut rng = rand::thread_rng();
    let mut due: Vec<(i64, Style)> = ex.bots.iter().filter(|(_, b)| now >= b.next_act_ms).map(|(id, b)| (*id, b.style)).collect();
    due.shuffle(&mut rng);
    let mut quoter_turns = 0;
    for (id, style) in due {
        match style {
            Style::Quoter => {
                // the rest stay due and go next second
                if quoter_turns >= QUOTER_TURNS_PER_TICK {
                    continue;
                }
                quoter_turns += 1;
                quoter_turn(ex, id, &mut rng, now);
            }
            Style::Master => master_turn(ex, id, &mut rng, now),
            _ => {
                // keep the swarm solvent: refill busted bots (tracked as a deposit)
                let tier = trader_balance(id);
                topup(ex, id, tier, tier * dec!(0.3));
                let delay = match style {
                    Style::Whale => rng.gen_range(45_000..150_000),
                    Style::Maker => rng.gen_range(5_000..15_000),
                    Style::Value => rng.gen_range(3_000..12_000),
                    _ => rng.gen_range(3_000..20_000),
                };
                ex.bots.get_mut(&id).unwrap().next_act_ms = now + delay;
                bot_act(ex, id, style, &mut rng, now);
            }
        }
    }
}

/// Refill a flat bot whose equity fell under `below` back to `to` (booked as a deposit).
fn topup(ex: &mut Exchange, id: i64, to: Decimal, below: Decimal) {
    if ex.equity(id) < below && !ex.positions.contains_key(&id) {
        let bal = ex.accounts[&id].balance;
        if to > bal {
            let _ = ex.deposit(id, to - bal);
        }
    }
}

/// The coverage sweep (runs with the swarm, every second): takes the next few markets in
/// symbol order so the whole list turns over once per COVERAGE_PERIOD_MS, and has a random bot
/// take a small position in each, leaning toward fair value, held 5 to 20 minutes. The bot's
/// own exit pass closes it when the hold is due.
pub fn coverage_tick(ex: &mut Exchange) {
    if !ex.sim_enabled || ex.bots.is_empty() {
        return;
    }
    // value bots exit as soon as the mark sits on fair value, so they would close a coverage
    // position at their next turn; the other styles keep it for its planned hold
    let bot_ids: Vec<i64> = ex.bots.iter().filter(|(_, b)| b.style.is_trader()).map(|(id, _)| *id).collect();
    if bot_ids.is_empty() {
        return;
    }
    let mut rng = rand::thread_rng();
    let now = now_ms();
    // each league turns over on its own clock and cursor, so pro coverage is exactly as before
    for (league, cursor) in [(League::Pro, &COVERAGE_CURSOR), (League::College, &COLLEGE_COVERAGE_CURSOR), (League::Spain, &SPAIN_COVERAGE_CURSOR)] {
        let syms: Vec<String> = ex.markets.values().filter(|m| !m.delisted && m.league == league).map(|m| m.symbol.clone()).collect();
        if syms.is_empty() {
            continue;
        }
        let per_tick = (syms.len() as i64 * 1000 / coverage_period_ms(league)).max(0) as usize + 1;
        for _ in 0..per_tick {
            let i = cursor.fetch_add(1, Ordering::Relaxed) % syms.len();
            let id = *bot_ids.choose(&mut rng).unwrap();
            coverage_trade(ex, id, &syms[i], &mut rng, now);
        }
    }
}

fn coverage_trade(ex: &mut Exchange, id: i64, sym: &str, rng: &mut impl Rng, now: i64) {
    if ex.position(id, sym).size != Decimal::ZERO {
        return;
    }
    let Some(m) = ex.markets.get(sym) else { return };
    let gap = (m.anchor - m.mark) / m.mark;
    let p_buy = (0.5 + gap * 40.0).clamp(0.2, 0.8);
    let side = if rng.gen_bool(p_buy) { Side::Buy } else { Side::Sell };
    let (mark, mult, max_lev) = (m.mark, d2f(m.mult), m.max_leverage());
    let lev = rng.gen_range(1..=max_lev.min(3));
    let eq = sizing_equity(d2f(ex.equity(id)));
    let qty = (eq * rng.gen_range(0.01..0.04) * lev as f64).min(TRADER_MAX_NOTIONAL) / (mark * mult);
    let qty = qty.floor().max(1.0);
    let _ = ex.set_leverage(id, sym, lev);
    if ex.place_order(id, PlaceParams::market(sym, side, f2d(qty))).map(|a| a.filled > Decimal::ZERO).unwrap_or(false) {
        if let Some(b) = ex.bots.get_mut(&id) {
            b.holds.insert(sym.to_string(), now + rng.gen_range(300_000..1_200_000));
        }
    }
}

fn bot_act(ex: &mut Exchange, id: i64, style: Style, rng: &mut impl Rng, now: i64) {
    // 1. exits: anything past its planned hold, or a value trade whose gap closed
    let held: Vec<(String, Decimal)> = ex.positions.get(&id).map(|p| p.iter().map(|(k, v)| (k.clone(), v.size)).collect()).unwrap_or_default();
    for (sym, size) in held {
        let due = ex.bots.get(&id).and_then(|b| b.holds.get(&sym)).map(|t| now >= *t).unwrap_or(true);
        let m = &ex.markets[&sym];
        let gap = (m.anchor - m.mark) / m.mark;
        let gap_closed = style == Style::Value && gap * d2f(size).signum() < 0.0005;
        if due || gap_closed {
            let side = if size > Decimal::ZERO { Side::Sell } else { Side::Buy };
            let mut p = PlaceParams::market(&sym, side, size.abs());
            p.reduce_only = true;
            let _ = ex.place_order(id, p);
            if let Some(b) = ex.bots.get_mut(&id) {
                b.holds.remove(&sym);
            }
        }
    }

    // 2. makers refresh passive orders instead of taking
    if style == Style::Maker {
        ex.cancel_all(id, None);
        for _ in 0..3 {
            let Some(sym) = pick_market(ex, rng) else { return };
            let m = &ex.markets[&sym];
            let (mark, tick, mult) = (m.mark, m.tick, d2f(m.mult));
            let eq = sizing_equity(d2f(ex.equity(id)));
            for side in [Side::Buy, Side::Sell] {
                let off = rng.gen_range(0.002..0.012);
                let px = match side {
                    Side::Buy => to_tick(mark * (1.0 - off), tick, Round::Down),
                    Side::Sell => to_tick(mark * (1.0 + off), tick, Round::Up),
                };
                let qty = (eq * rng.gen_range(0.03..0.08) / (d2f(px) * mult)).floor().max(1.0);
                let _ = ex.place_order(id, PlaceParams::limit(&sym, side, f2d(qty), px));
            }
        }
        return;
    }

    // 3. entries
    let Some(sym) = pick_market(ex, rng) else { return };
    if ex.position(id, &sym).size != Decimal::ZERO {
        return;
    }
    let m = &ex.markets[&sym];
    let gap = (m.anchor - m.mark) / m.mark;
    let side = match style {
        Style::Value if gap.abs() > 0.004 => Some(if gap > 0.0 { Side::Buy } else { Side::Sell }),
        Style::Value => None,
        Style::Momentum => {
            let r = ret_over(ex, &sym, 5);
            if r.abs() > 0.0015 { Some(if r > 0.0 { Side::Buy } else { Side::Sell }) } else { None }
        }
        Style::Fader => {
            let r = ret_over(ex, &sym, 1);
            if r.abs() > 0.001 { Some(if r > 0.0 { Side::Sell } else { Side::Buy }) } else { None }
        }
        Style::Noise | Style::Whale => Some(if rng.gen_bool(0.5) { Side::Buy } else { Side::Sell }),
        Style::Maker | Style::Quoter | Style::Master => None,
    };
    let Some(side) = side else { return };
    let (mark, mult) = (m.mark, d2f(m.mult));
    let max_lev = m.max_leverage();
    let eq = sizing_equity(d2f(ex.equity(id)));
    let frac = match style {
        Style::Whale => rng.gen_range(0.6..1.4),
        Style::Value => (gap.abs() * 25.0).clamp(0.1, 0.6),
        _ => rng.gen_range(0.05..0.35),
    };
    let lev = rng.gen_range(1..=max_lev.min(3));
    let _ = ex.set_leverage(id, &sym, lev);
    let qty = ((eq * frac * lev as f64 * 0.8).min(TRADER_MAX_NOTIONAL) / (mark * mult)).floor();
    if qty < 1.0 {
        return;
    }
    let hold_ms: i64 = match style {
        Style::Noise => rng.gen_range(120_000..900_000),
        Style::Momentum => rng.gen_range(180_000..600_000),
        Style::Fader => rng.gen_range(60_000..300_000),
        Style::Value => 1_800_000,
        Style::Whale => rng.gen_range(600_000..2_400_000),
        Style::Maker | Style::Quoter | Style::Master => 0,
    };
    if ex.place_order(id, PlaceParams::market(&sym, side, f2d(qty))).map(|a| a.filled > Decimal::ZERO).unwrap_or(false) {
        if let Some(b) = ex.bots.get_mut(&id) {
            b.holds.insert(sym, now + hold_ms);
        }
    }
}

// ---------------------------------------------------------------------------
// the quoting swarm: a thousand bots, each with its own logic
// ---------------------------------------------------------------------------

/// The family a quoting bot's logic comes from; its numbers are its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Archetype {
    /// values the market mostly at the oracle's fair value
    Anchor,
    /// tracks the slow index
    Index,
    /// follows the mark and refreshes fast
    Tape,
    /// leans its quotes with the last five minutes
    Momentum,
    /// leans against the last five minutes
    Reversion,
    /// hates inventory: small caps, hard skew
    Hawk,
    /// wide, deep, slow: the backstop at the edge of the book
    Deep,
    /// one tight level, small size, fast
    Scalper,
    /// widens hard for game days, injuries and volatile positions
    GameDay,
    /// quotes, and takes any quote that sits through its own fair
    Arb,
}

const ARCHETYPES: [Archetype; 10] = [
    Archetype::Anchor,
    Archetype::Index,
    Archetype::Tape,
    Archetype::Momentum,
    Archetype::Reversion,
    Archetype::Hawk,
    Archetype::Deep,
    Archetype::Scalper,
    Archetype::GameDay,
    Archetype::Arb,
];

impl Archetype {
    fn label(self) -> &'static str {
        match self {
            Archetype::Anchor => "anchor",
            Archetype::Index => "index",
            Archetype::Tape => "tape",
            Archetype::Momentum => "momentum",
            Archetype::Reversion => "reversion",
            Archetype::Hawk => "hawk",
            Archetype::Deep => "deep",
            Archetype::Scalper => "scalper",
            Archetype::GameDay => "gameday",
            Archetype::Arb => "arb",
        }
    }
}

/// One quoting bot's own logic. Every number is drawn for that bot.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Quoter {
    pub archetype: Archetype,
    /// the markets it makes (about eight; every market gets ten or more quoters)
    pub markets: Vec<String>,
    /// how it values a market: a blend of the oracle's fair value, the index and the mark
    pub w_anchor: f64,
    pub w_index: f64,
    pub w_mark: f64,
    /// base half-spread, as a fraction of price
    pub half_spread: f64,
    /// how much volatility, injury and game day widen it (an exponent on the risk multiplier)
    pub risk_k: f64,
    /// levels a side, and the gap between them in half-spreads
    pub levels: u8,
    pub step: f64,
    /// notional per level, as a fraction of equity
    pub size_frac: f64,
    /// how hard it leans against its own inventory
    pub skew_k: f64,
    /// inventory cap per market, as a fraction of equity
    pub inv_frac: f64,
    /// lean with (+) or against (−) the five-minute move
    pub trend_k: f64,
    /// takes a quote this far through its fair (0: never takes)
    pub take_edge: f64,
    /// how often, on a turn, it crosses the spread toward the side its fair leans
    #[serde(default)]
    pub aggression: f64,
    /// how often it refreshes, and the fair move that forces a refresh before then
    pub requote_ms: i64,
    pub tol: f64,
    pub leverage: u32,
    /// the fair it last quoted around, per market
    #[serde(default)]
    pub refs: HashMap<String, f64>,
}

fn u(rng: &mut impl Rng, a: f64, b: f64) -> f64 {
    rng.gen_range(a..b)
}

fn draw_quoter(arch: Archetype, rng: &mut impl Rng) -> Quoter {
    let mut q = Quoter {
        archetype: arch,
        markets: Vec::new(),
        w_anchor: u(rng, 0.2, 0.5),
        w_index: u(rng, 0.2, 0.5),
        w_mark: u(rng, 0.1, 0.4),
        half_spread: u(rng, 0.0010, 0.0030),
        risk_k: u(rng, 0.6, 1.2),
        levels: rng.gen_range(1..=3),
        step: u(rng, 0.6, 1.4),
        size_frac: u(rng, 0.003, 0.010),
        skew_k: u(rng, 0.8, 2.0),
        inv_frac: u(rng, 0.04, 0.10),
        trend_k: 0.0,
        take_edge: 0.0,
        aggression: 0.0,
        requote_ms: rng.gen_range(4_000..12_000),
        tol: u(rng, 0.0004, 0.0015),
        leverage: rng.gen_range(2..=5),
        refs: HashMap::new(),
    };
    match arch {
        Archetype::Anchor => {
            q.w_anchor = u(rng, 0.6, 0.9);
            q.w_index = u(rng, 0.05, 0.25);
            q.w_mark = u(rng, 0.0, 0.15);
        }
        Archetype::Index => {
            q.w_index = u(rng, 0.7, 0.95);
            q.w_anchor = u(rng, 0.0, 0.15);
            q.w_mark = u(rng, 0.0, 0.15);
        }
        Archetype::Tape => {
            q.w_mark = u(rng, 0.7, 0.95);
            q.w_anchor = u(rng, 0.0, 0.1);
            q.w_index = u(rng, 0.0, 0.2);
            q.requote_ms = rng.gen_range(2_000..5_000);
            q.half_spread = u(rng, 0.0006, 0.0015);
        }
        Archetype::Momentum => q.trend_k = u(rng, 1.5, 5.0),
        Archetype::Reversion => q.trend_k = -u(rng, 1.5, 5.0),
        Archetype::Hawk => {
            q.skew_k = u(rng, 2.5, 5.0);
            q.inv_frac = u(rng, 0.015, 0.04);
        }
        Archetype::Deep => {
            q.half_spread = u(rng, 0.004, 0.012);
            q.levels = 3;
            q.step = u(rng, 1.0, 2.0);
            q.size_frac = u(rng, 0.010, 0.020);
            q.requote_ms = rng.gen_range(15_000..30_000);
            q.tol = u(rng, 0.002, 0.005);
        }
        Archetype::Scalper => {
            q.half_spread = u(rng, 0.0003, 0.0008);
            q.levels = 1;
            q.size_frac = u(rng, 0.002, 0.005);
            q.requote_ms = rng.gen_range(2_000..5_000);
            q.tol = u(rng, 0.0002, 0.0006);
        }
        Archetype::GameDay => q.risk_k = u(rng, 1.6, 2.6),
        Archetype::Arb => {
            q.take_edge = u(rng, 0.002, 0.006);
            q.half_spread = u(rng, 0.0015, 0.004);
        }
    }
    q.aggression = draw_aggression(arch, rng);
    q
}

/// How often a family crosses the spread on a turn: the tape readers and scalpers most, the
/// deep backstops and the arbs (who take only on an edge) never.
fn draw_aggression(arch: Archetype, rng: &mut impl Rng) -> f64 {
    match arch {
        Archetype::Deep | Archetype::Arb => 0.0,
        Archetype::Hawk => u(rng, 0.005, 0.03),
        Archetype::Tape | Archetype::Scalper => u(rng, 0.10, 0.25),
        Archetype::Momentum | Archetype::Reversion => u(rng, 0.06, 0.18),
        _ => u(rng, 0.03, 0.12),
    }
}

/// Deal `k` distinct markets, the least-quoted first, so the swarm covers every market evenly.
fn least_loaded(listed: &[String], load: &mut HashMap<String, usize>, k: usize, rng: &mut impl Rng) -> Vec<String> {
    let mut pool: Vec<&String> = listed.iter().collect();
    pool.shuffle(rng);
    pool.sort_by_key(|s| load.get(*s).copied().unwrap_or(0));
    let out: Vec<String> = pool.into_iter().take(k).cloned().collect();
    for s in &out {
        *load.entry(s.clone()).or_default() += 1;
    }
    out
}

/// After a league refresh lists new markets: deal them quoters from the simulated crowd, if this
/// exchange has one. A launch exchange has none (the desk is its only market maker), so it gets
/// none here.
pub fn top_up_quoters(ex: &mut Exchange, count: usize) {
    if ex.bots.is_empty() {
        return;
    }
    ensure_quoters(ex, count);
}

pub fn ensure_quoters(ex: &mut Exchange, count: usize) {
    let mut rng = rand::thread_rng();
    let listed: Vec<String> = ex.markets.values().filter(|m| !m.delisted).map(|m| m.symbol.clone()).collect();
    if listed.is_empty() {
        return;
    }
    let mut load: HashMap<String, usize> = listed.iter().map(|s| (s.clone(), 0)).collect();
    for b in ex.bots.values() {
        for s in b.quoter.iter().flat_map(|q| q.markets.iter()) {
            if let Some(n) = load.get_mut(s) {
                *n += 1;
            }
        }
    }
    let have = ex.bots.values().filter(|b| b.style == Style::Quoter).count();
    let now = now_ms();
    for i in have..count {
        let arch = ARCHETYPES[i % ARCHETYPES.len()];
        let mut q = draw_quoter(arch, &mut rng);
        // a new swarm is dealt the pro markets; college markets get their lighter minimum below
        let pool: Vec<String> = listed.iter().filter(|s| ex.markets[*s].league == League::Pro).cloned().collect();
        let pool = if pool.is_empty() { listed.clone() } else { pool };
        let k = rng.gen_range(6..=10).min(pool.len());
        q.markets = least_loaded(&pool, &mut load, k, &mut rng);
        let name = unique_name(ex, &mut rng);
        let Ok(id) = ex.create_account(&name, "", AcctKind::Bot, QUOTER_BALANCE, false) else { continue };
        ex.accounts.get_mut(&id).unwrap().style = Some(format!("quoter · {}", arch.label()));
        for s in &q.markets {
            let lev = q.leverage.min(ex.markets[s].max_leverage());
            let _ = ex.set_leverage(id, s, lev);
        }
        // first turns spread over 30 seconds, so a thousand bots never quote in one burst
        let first = now + rng.gen_range(0..30_000);
        ex.bots.insert(id, BotState { style: Style::Quoter, next_act_ms: first, holds: HashMap::new(), quoter: Some(q), master: None });
    }
    // a market listed after the swarm was dealt (a new starter) still gets its quoters
    let ids: Vec<i64> = ex.bots.iter().filter(|(_, b)| b.style == Style::Quoter).map(|(id, _)| *id).collect();
    if ids.is_empty() {
        return;
    }
    let wanted: HashMap<String, usize> = listed.iter().map(|s| (s.clone(), quoters_wanted(&ex.markets[s]))).collect();
    for s in &listed {
        let mut tries = 0;
        while load[s] < wanted[s].min(ids.len()) && tries < 200 {
            tries += 1;
            let id = *ids.choose(&mut rng).unwrap();
            let q = ex.bots.get_mut(&id).and_then(|b| b.quoter.as_mut()).unwrap();
            if !q.markets.contains(s) {
                q.markets.push(s.clone());
                *load.get_mut(s).unwrap() += 1;
            }
        }
    }
}

fn quoter_turn(ex: &mut Exchange, id: i64, rng: &mut impl Rng, now: i64) {
    let Some(mut q) = ex.bots.get_mut(&id).and_then(|b| b.quoter.take()) else { return };
    let tier = quoter_balance(id);
    topup(ex, id, tier, tier * dec!(0.4));
    let eq = sizing_equity(d2f(ex.equity(id)));
    if eq > 0.0 {
        for i in 0..q.markets.len() {
            let sym = q.markets[i].clone();
            quote_one(ex, id, &mut q, &sym, eq, rng);
        }
    }
    let wait = (q.requote_ms as f64 * rng.gen_range(0.8..1.25)) as i64;
    if let Some(b) = ex.bots.get_mut(&id) {
        b.next_act_ms = now + wait;
        b.quoter = Some(q);
    }
}

fn quote_one(ex: &mut Exchange, id: i64, q: &mut Quoter, sym: &str, eq: f64, rng: &mut impl Rng) {
    let Some(m) = ex.markets.get(sym) else { return };
    // an RFQ market has no book to quote: the desk prices it
    if m.delisted || m.venue == Venue::Rfq {
        ex.cancel_all(id, Some(sym));
        return;
    }
    let (anchor, index, mark, tick, mult, kind) = (m.anchor, m.index, m.mark, m.tick, d2f(m.mult), m.kind);
    if mark <= 0.0 || mult <= 0.0 {
        return;
    }
    let (vol, inj, game) = m.risk_parts();
    let (best_bid, best_ask) = (m.book.best_bid(), m.book.best_ask());

    let wsum = (q.w_anchor + q.w_index + q.w_mark).max(1e-9);
    let mut fair = (q.w_anchor * anchor + q.w_index * index + q.w_mark * mark) / wsum;
    if q.trend_k != 0.0 {
        fair *= 1.0 + (q.trend_k * ret_over(ex, sym, 5)).clamp(-0.01, 0.01);
    }
    // its own read of the tape this turn: a little noise inside its tolerance, so a thousand
    // books never sit on the same ticks
    fair *= 1.0 + (rng.gen::<f64>() - 0.5) * q.tol;
    let kind_k = if kind == Kind::Team { 0.5 } else { 1.0 };
    let hs = (q.half_spread * kind_k * (vol * inj * game).powf(q.risk_k)).max(d2f(tick) / mark);
    let pos_usd = d2f(ex.position(id, sym).size) * mark * mult;
    let inv = pos_usd / (eq * q.inv_frac).max(1.0);

    // taking: a bot whose fair sits through the touch (by its edge, for the arbs) lifts or
    // hits it; the rest also cross now and then, by their own aggression, toward the side
    // their fair leans. This is most of the swarm's fills.
    if let (Some(b), Some(a)) = (best_bid, best_ask) {
        let (bf, af) = (d2f(b), d2f(a));
        let mid = (bf + af) / 2.0;
        let urge = q.aggression > 0.0 && rng.gen_bool(q.aggression.min(1.0));
        let clip = f2d((eq * q.size_frac * rng.gen_range(0.3..1.0) / (mark * mult)).floor().max(1.0));
        let buy = (fair * (1.0 - q.take_edge) > af || (urge && fair > mid)) && inv < 0.8;
        let sell = (fair * (1.0 + q.take_edge) < bf || (urge && fair < mid)) && inv > -0.8;
        let take = match (buy, sell) {
            (true, false) => Some((Side::Buy, a)),
            (false, true) => Some((Side::Sell, b)),
            _ => None,
        };
        if let Some((side, px)) = take {
            let mut p = PlaceParams::limit(sym, side, clip, px);
            p.tif = Tif::Ioc;
            let _ = ex.place_order(id, p);
        }
    }

    // every family re-prices each turn; the deep backstops only when their fair moved past
    // their tolerance or their quotes were hit
    let expected = q.levels as usize * 2;
    let moved = q.refs.get(sym).map(|r| (fair - r).abs() / fair > q.tol).unwrap_or(true);
    if q.archetype == Archetype::Deep && !moved && ex.resting_in(id, sym) + 1 >= expected {
        return;
    }
    ex.cancel_all(id, Some(sym));
    let lean_inv = inv.clamp(-1.0, 1.0);
    let center = fair * (1.0 - lean_inv * hs * q.skew_k);
    for k in 0..q.levels {
        let off = hs * (1.0 + k as f64 * q.step);
        for side in [Side::Buy, Side::Sell] {
            // never add to a position already at its cap
            if (side == Side::Buy && inv >= 1.0) || (side == Side::Sell && inv <= -1.0) {
                continue;
            }
            let lean = match side {
                Side::Buy => 1.0 - lean_inv * 0.7,
                Side::Sell => 1.0 + lean_inv * 0.7,
            };
            let px = match side {
                Side::Buy => to_tick(center * (1.0 - off), tick, Round::Down),
                Side::Sell => to_tick(center * (1.0 + off), tick, Round::Up),
            };
            if px <= Decimal::ZERO {
                continue;
            }
            let qty = (eq * q.size_frac * (1.0 + 0.5 * k as f64) * lean.max(0.2) / (d2f(px) * mult)).floor().max(1.0);
            let mut p = PlaceParams::limit(sym, side, f2d(qty), px);
            // a quoting bot makes; its bid never lifts another bot's offer
            p.post_only = true;
            let _ = ex.place_order(id, p);
        }
    }
    q.refs.insert(sym.to_string(), fair);
}

// ---------------------------------------------------------------------------
// the master desks: price from game performance, quote heavy, move the market
// ---------------------------------------------------------------------------

/// How a master desk turns game performance into a price.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Model {
    /// the last five games against the season: hot players and teams on a run go up
    Recency,
    /// season-long production and the standings
    Season,
    /// talent: elite production for players, point differential for teams
    Ceiling,
    /// availability: marks down anyone on the injury report
    Health,
    /// winning and losing streaks
    Streak,
    /// live and season win probability
    WinProb,
    /// a blend of recency, talent and win odds
    Blend,
    /// fades hot streaks and big form numbers
    Contrarian,
}

impl Model {
    fn label(self) -> &'static str {
        match self {
            Model::Recency => "recency",
            Model::Season => "season",
            Model::Ceiling => "ceiling",
            Model::Health => "health",
            Model::Streak => "streak",
            Model::WinProb => "winprob",
            Model::Blend => "blend",
            Model::Contrarian => "contrarian",
        }
    }
    fn title(self) -> &'static str {
        match self {
            Model::Recency => "Recency",
            Model::Season => "Season",
            Model::Ceiling => "Ceiling",
            Model::Health => "Health",
            Model::Streak => "Streak",
            Model::WinProb => "WinProb",
            Model::Blend => "Blend",
            Model::Contrarian => "Contra",
        }
    }
}

/// A master desk's own numbers.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Master {
    pub model: Model,
    /// how hard it leans on its model (scales every adjustment)
    pub conviction: f64,
    pub half_spread: f64,
    pub levels: u8,
    /// notional per quote level
    pub team_size: f64,
    pub player_size: f64,
    /// gap between the mark and its price (fraction) that makes it take
    pub trigger: f64,
    /// notional it takes per market per turn at a 4% gap
    pub team_take: f64,
    pub player_take: f64,
    /// inventory cap per market
    pub team_cap: f64,
    pub player_cap: f64,
    pub takes_per_turn: usize,
    pub quotes_per_turn: usize,
    pub turn_ms: i64,
    #[serde(default)]
    pub cursor: usize,
    /// the markets it keeps a ladder in (where it disagrees most, plus where it holds inventory)
    #[serde(default)]
    pub active: Vec<String>,
    /// one of the four $100M desks
    #[serde(default)]
    pub big: bool,
}

/// how many markets a master keeps a ladder in besides the ones it holds
const MASTER_ACTIVE: usize = 48;

pub fn ensure_masters(ex: &mut Exchange) {
    let have = ex.bots.values().filter(|b| b.style == Style::Master).count();
    let models = [
        Model::Recency,
        Model::Season,
        Model::Ceiling,
        Model::Health,
        Model::Streak,
        Model::WinProb,
        Model::Blend,
        Model::Contrarian,
        Model::Recency,
        Model::Streak,
        Model::WinProb,
        Model::Blend,
    ];
    let mut rng = rand::thread_rng();
    let now = now_ms();
    for i in have..MASTER_COUNT {
        let model = models[i % models.len()];
        let mut n = 1;
        let name = loop {
            let cand = if n == 1 { format!("MasterDesk{}", model.title()) } else { format!("MasterDesk{}{}", model.title(), n) };
            if !ex.by_name.contains_key(&cand.to_lowercase()) {
                break cand;
            }
            n += 1;
        };
        let d = Master {
            model,
            conviction: u(&mut rng, 0.8, 1.4),
            half_spread: u(&mut rng, 0.0006, 0.0016),
            levels: rng.gen_range(2..=3),
            team_size: u(&mut rng, 25_000.0, 60_000.0),
            player_size: u(&mut rng, 4_000.0, 10_000.0),
            trigger: u(&mut rng, 0.003, 0.008),
            team_take: u(&mut rng, 150_000.0, 400_000.0),
            player_take: u(&mut rng, 20_000.0, 60_000.0),
            team_cap: u(&mut rng, 1_500_000.0, 3_000_000.0),
            player_cap: u(&mut rng, 150_000.0, 400_000.0),
            takes_per_turn: rng.gen_range(6..=12),
            quotes_per_turn: rng.gen_range(18..=30),
            turn_ms: rng.gen_range(2_000..4_500),
            cursor: rng.gen_range(0..1_000),
            active: Vec::new(),
            big: false,
        };
        let Ok(id) = ex.create_account(&name, "", AcctKind::Bot, MASTER_BALANCE, false) else { continue };
        ex.accounts.get_mut(&id).unwrap().style = Some(format!("master · {}", model.label()));
        let syms: Vec<(String, u32)> = ex.markets.values().map(|m| (m.symbol.clone(), m.max_leverage().min(5))).collect();
        for (s, lev) in syms {
            let _ = ex.set_leverage(id, &s, lev);
        }
        ex.bots.insert(id, BotState { style: Style::Master, next_act_ms: now + rng.gen_range(0..5_000), holds: HashMap::new(), quoter: None, master: Some(d) });
    }
}

fn vf(v: &serde_json::Value, k: &str) -> f64 {
    v.get(k).and_then(|x| x.as_f64()).unwrap_or(0.0)
}

/// The desk's price for one market: the oracle's fair value, re-weighted by its model of
/// game performance, never more than 15% from the oracle.
fn desk_fair(ex: &Exchange, d: &Master, m: &MarketState) -> f64 {
    let v = &m.valuation;
    let adj = match m.kind {
        Kind::Player => {
            let season = vf(v, "ppgSeason").max(1.0);
            let hot = (vf(v, "ppgLast5") / season - 1.0).clamp(-0.6, 0.6);
            let blend = vf(v, "ppgBlend").max(1.0);
            let z = vf(v, "z");
            let avail = v.get("availability").and_then(|x| x.as_f64()).unwrap_or(1.0);
            let injured = m.status.label() != "Active";
            let team = ex.markets.get(&m.team).map(|t| &t.valuation);
            let streak = team.map(|t| vf(t, "streakAdj")).unwrap_or(0.0);
            let live = team.map(|t| vf(t, "liveAdj")).unwrap_or(0.0);
            let win = team.and_then(|t| t.get("winPct")).and_then(|x| x.as_f64()).unwrap_or(0.5);
            match d.model {
                Model::Recency => 0.30 * hot,
                Model::Season => 0.15 * (season / blend - 1.0),
                Model::Ceiling => 0.12 * (z - 0.6),
                Model::Health => 0.5 * (avail - 1.0) + if injured { -0.05 } else { 0.01 },
                Model::Streak => 2.0 * streak + 0.10 * hot,
                Model::WinProb => 0.6 * live + 0.10 * (win - 0.5),
                Model::Blend => 0.15 * hot + 0.06 * (z - 0.6) + 0.05 * (win - 0.5),
                Model::Contrarian => -0.12 * hot,
            }
        }
        Kind::Team => {
            let (form, streak, live) = (vf(v, "form"), vf(v, "streakAdj"), vf(v, "liveAdj"));
            let (record, pd, playoff) = (vf(v, "recordAdj"), vf(v, "pointDiffAdj"), vf(v, "playoffAdj"));
            let win = v.get("winPct").and_then(|x| x.as_f64()).unwrap_or(0.5);
            // the oracle already counts form once; each desk re-weights the parts it believes in
            match d.model {
                Model::Recency => 0.8 * streak + 1.5 * live + 0.3 * form,
                Model::Season => 0.6 * record + playoff,
                Model::Ceiling => 1.2 * pd + 0.04 * (win - 0.5),
                Model::Health => 0.0,
                Model::Streak => 3.0 * streak,
                Model::WinProb => 2.5 * live + 0.06 * (win - 0.5),
                Model::Blend => 0.5 * form + live + streak,
                Model::Contrarian => -0.6 * form,
            }
        }
    };
    let fair = m.anchor * (1.0 + (d.conviction * adj).clamp(-0.15, 0.15));
    if fair.is_finite() && fair > 0.0 {
        fair
    } else {
        m.anchor
    }
}

fn master_turn(ex: &mut Exchange, id: i64, rng: &mut impl Rng, now: i64) {
    let Some(mut d) = ex.bots.get_mut(&id).and_then(|b| b.master.take()) else { return };
    let tier = if d.big { MASTER_BIG_BALANCE } else { MASTER_BALANCE };
    topup(ex, id, tier, tier * dec!(0.4));
    let vals: Vec<(String, f64, f64)> = ex
        .markets
        .values()
        .filter(|m| trader_market(m) && m.mark > 0.0)
        .map(|m| {
            let f = desk_fair(ex, &d, m);
            (m.symbol.clone(), f, f / m.mark - 1.0)
        })
        .collect();
    let n = vals.len();
    if n > 0 {
        // 1. push the markets it disagrees with most toward its own price
        let mut order: Vec<usize> = (0..n).collect();
        order.sort_by(|a, b| vals[*b].2.abs().partial_cmp(&vals[*a].2.abs()).unwrap_or(std::cmp::Ordering::Equal));
        let mut touched: Vec<usize> = Vec::new();
        for &i in order.iter().take(d.takes_per_turn) {
            let (sym, fair, gap) = &vals[i];
            if gap.abs() < d.trigger {
                break;
            }
            master_push(ex, id, &d, sym, *fair, *gap);
            touched.push(i);
        }
        // 2. the markets it keeps a ladder in: where it disagrees most, plus where it holds
        //    inventory (so it can lean out of it); it pulls the ladder from the rest
        let mut want: Vec<usize> = order.iter().take(MASTER_ACTIVE).copied().collect();
        if let Some(ps) = ex.positions.get(&id) {
            want.extend(vals.iter().enumerate().filter(|(_, v)| ps.contains_key(&v.0)).map(|(i, _)| i));
        }
        want.sort_unstable();
        want.dedup();
        let keep: std::collections::HashSet<&str> = want.iter().map(|i| vals[*i].0.as_str()).collect();
        for s in std::mem::take(&mut d.active) {
            if !keep.contains(s.as_str()) {
                ex.cancel_all(id, Some(&s));
            }
        }
        // 3. re-quote what it pushed, plus the next slice of its markets in turn
        let wn = want.len();
        for k in 0..d.quotes_per_turn.min(wn) {
            touched.push(want[(d.cursor + k) % wn]);
        }
        d.cursor = if wn > 0 { (d.cursor + d.quotes_per_turn) % wn } else { 0 };
        touched.sort_unstable();
        touched.dedup();
        for i in touched {
            let (sym, fair, _) = &vals[i];
            master_quote(ex, id, &d, sym, *fair);
        }
        d.active = want.iter().map(|i| vals[*i].0.clone()).collect();
    }
    let wait = (d.turn_ms as f64 * rng.gen_range(0.8..1.25)) as i64;
    if let Some(b) = ex.bots.get_mut(&id) {
        b.next_act_ms = now + wait;
        b.master = Some(d);
    }
}

/// Take liquidity toward the desk's price: an IOC limit at its own number lifts every offer
/// below it (or hits every bid above), sized to the gap and capped by its inventory limit.
fn master_push(ex: &mut Exchange, id: i64, d: &Master, sym: &str, fair: f64, gap: f64) {
    let Some(m) = ex.markets.get(sym) else { return };
    let (mark, mult, tick, team) = (m.mark, d2f(m.mult), m.tick, m.kind == Kind::Team);
    let (take, cap) = if team { (d.team_take, d.team_cap) } else { (d.player_take, d.player_cap) };
    let side = if gap > 0.0 { Side::Buy } else { Side::Sell };
    let pos_usd = d2f(ex.position(id, sym).size) * mark * mult;
    let room = match side {
        Side::Buy => cap - pos_usd,
        Side::Sell => cap + pos_usd,
    };
    if room <= 0.0 {
        return;
    }
    let usd = (take * (gap.abs() / 0.04).min(1.5)).min(room);
    let qty = (usd / (mark * mult)).floor();
    if qty < 1.0 {
        return;
    }
    let px = match side {
        Side::Buy => to_tick(fair, tick, Round::Down),
        Side::Sell => to_tick(fair, tick, Round::Up),
    };
    let mut p = PlaceParams::limit(sym, side, f2d(qty), px);
    p.tif = Tif::Ioc;
    let _ = ex.place_order(id, p);
}

/// Rest a heavy ladder around the desk's price, leaning against its inventory.
fn master_quote(ex: &mut Exchange, id: i64, d: &Master, sym: &str, fair: f64) {
    let Some(m) = ex.markets.get(sym) else { return };
    // RFQ markets have no book: a desk only takes the house's price there (master_push)
    if m.venue == Venue::Rfq {
        return;
    }
    let (mark, tick, mult, team) = (m.mark, m.tick, d2f(m.mult), m.kind == Kind::Team);
    let (vol, inj, game) = m.risk_parts();
    let (size, cap) = if team { (d.team_size, d.team_cap) } else { (d.player_size, d.player_cap) };
    let hs = (d.half_spread * if team { 0.6 } else { 1.0 } * vol * inj * game).max(d2f(tick) / mark);
    let inv = (d2f(ex.position(id, sym).size) * mark * mult / cap).clamp(-1.0, 1.0);
    let center = fair * (1.0 - inv * hs * 2.0);
    ex.cancel_all(id, Some(sym));
    for k in 0..d.levels {
        let off = hs * (1.0 + 1.2 * k as f64);
        for side in [Side::Buy, Side::Sell] {
            if (side == Side::Buy && inv >= 0.98) || (side == Side::Sell && inv <= -0.98) {
                continue;
            }
            let lean = match side {
                Side::Buy => 1.0 - 0.8 * inv,
                Side::Sell => 1.0 + 0.8 * inv,
            };
            let px = match side {
                Side::Buy => to_tick(center * (1.0 - off), tick, Round::Down),
                Side::Sell => to_tick(center * (1.0 + off), tick, Round::Up),
            };
            if px <= Decimal::ZERO {
                continue;
            }
            let qty = (size * (1.0 + 0.6 * k as f64) * lean.max(0.15) / (d2f(px) * mult)).floor().max(1.0);
            let mut p = PlaceParams::limit(sym, side, f2d(qty), px);
            p.post_only = true;
            let _ = ex.place_order(id, p);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::market::MarketState;
    use crate::util::now_ts;

    #[test]
    fn college_markets_get_lighter_quoting() {
        let pro = MarketState::new("MAHOMES", Kind::Player, "Patrick Mahomes", "KC", "1", Some(crate::valuation::Pos::QB), "QB1", "", 160.0, now_ts());
        let mut college = MarketState::new("RUSSELL-ALA", Kind::Player, "Keelon Russell", "ALA", "2", Some(crate::valuation::Pos::QB), "QB1", "", 2.0, now_ts());
        college.league = League::College;
        assert_eq!(quoters_wanted(&pro), 10);
        assert_eq!(quoters_wanted(&college), 4);
        assert_eq!(coverage_period_ms(League::Pro), COVERAGE_PERIOD_MS);
        assert_eq!(coverage_period_ms(League::College), 60_000);
    }

    #[test]
    fn traders_and_desks_keep_to_pro_markets() {
        let mut ex = Exchange::new();
        ex.markets.insert("DAL".into(), MarketState::new_team("DAL", "Dallas Cowboys", "6", "", 17.0, now_ts()));
        // a college market that would otherwise draw almost every pick: game day and far off fair value
        let mut college = MarketState::new("RUSSELL-ALA", Kind::Player, "Keelon Russell", "ALA", "2", Some(crate::valuation::Pos::QB), "QB1", "", 2.0, now_ts());
        college.league = League::College;
        college.game_window = true;
        college.anchor = 3.0;
        ex.markets.insert("RUSSELL-ALA".into(), college);
        let mut rng = rand::thread_rng();
        for _ in 0..300 {
            assert_eq!(pick_market(&ex, &mut rng).as_deref(), Some("DAL"));
        }
        assert!(!trader_market(&ex.markets["RUSSELL-ALA"]));
        assert!(trader_market(&ex.markets["DAL"]));
    }

    #[test]
    fn a_new_college_market_gets_its_quoters() {
        let mut ex = Exchange::new();
        ex.markets.insert("DAL".into(), MarketState::new_team("DAL", "Dallas Cowboys", "6", "", 17.0, now_ts()));
        ensure_quoters(&mut ex, 40);
        let mut college = MarketState::new("RUSSELL-ALA", Kind::Player, "Keelon Russell", "ALA", "2", Some(crate::valuation::Pos::QB), "QB1", "", 2.0, now_ts());
        college.league = League::College;
        ex.markets.insert("RUSSELL-ALA".into(), college);
        ensure_quoters(&mut ex, 40);
        let on = |s: &str| ex.bots.values().filter(|b| b.quoter.as_ref().is_some_and(|q| q.markets.iter().any(|m| m == s))).count();
        assert_eq!(on("RUSSELL-ALA"), 4);
        assert!(on("DAL") >= 10);
    }

    #[test]
    fn a_refresh_adds_no_quoters_where_there_is_no_crowd() {
        // launch mode: the house desk is the only market maker, and a league refresh must not
        // bring a simulated swarm into the launch exchange
        let mut ex = Exchange::with_house(dec!(2000));
        ex.markets.insert("DAL".into(), MarketState::new_team("DAL", "Dallas Cowboys", "6", "", 17.0, now_ts()));
        let accounts = ex.accounts.len();
        top_up_quoters(&mut ex, 40);
        assert!(ex.bots.is_empty());
        assert_eq!(ex.accounts.len(), accounts);
    }

    #[test]
    fn a_refresh_gives_a_new_market_quoters_from_the_crowd() {
        let mut ex = Exchange::new();
        ex.markets.insert("DAL".into(), MarketState::new_team("DAL", "Dallas Cowboys", "6", "", 17.0, now_ts()));
        ensure_quoters(&mut ex, 40);
        let mut college = MarketState::new("RUSSELL-ALA", Kind::Player, "Keelon Russell", "ALA", "2", Some(crate::valuation::Pos::QB), "QB1", "", 2.0, now_ts());
        college.league = League::College;
        ex.markets.insert("RUSSELL-ALA".into(), college);
        top_up_quoters(&mut ex, 40);
        let on = |s: &str| ex.bots.values().filter(|b| b.quoter.as_ref().is_some_and(|q| q.markets.iter().any(|m| m == s))).count();
        assert_eq!(on("RUSSELL-ALA"), 4);
    }

    #[test]
    fn mm_quotes_both_sides_and_bots_trade_without_breaking_conservation() {
        let mut ex = Exchange::new();
        ex.markets.insert("DAL".into(), MarketState::new_team("DAL", "Dallas Cowboys", "6", "", 17.0, now_ts()));
        let mut p = MarketState::new("MAHOMES", Kind::Player, "Patrick Mahomes", "KC", "3139477", Some(crate::valuation::Pos::QB), "QB1", "", 160.0, now_ts());
        p.anchor = 170.0; // fresh news: value bots should buy
        ex.markets.insert("MAHOMES".into(), p);
        ensure_traders(&mut ex);
        let before = ex.ledger_total();
        let deposits_before = ex.total_deposits;
        mm_tick(&mut ex);
        assert!(ex.markets["DAL"].book.best_bid().is_some());
        assert!(ex.markets["DAL"].book.best_ask().is_some());
        for _ in 0..30 {
            for b in ex.bots.values_mut() {
                b.next_act_ms = 0;
            }
            sim_tick(&mut ex);
            mm_tick(&mut ex);
            ex.run_liquidations();
        }
        let added = ex.total_deposits - deposits_before;
        let drift = (ex.ledger_total() - before - added).abs();
        assert!(drift < dec!(0.001), "ledger drifted by {drift}");
        assert!(!ex.markets["MAHOMES"].trades.is_empty() || !ex.markets["DAL"].trades.is_empty());
    }

    #[test]
    fn coverage_sweep_trades_every_market_and_keeps_the_ledger() {
        let mut ex = Exchange::new();
        let syms = ["BUF", "DAL", "KC", "SF"];
        for (i, s) in syms.iter().enumerate() {
            ex.markets.insert((*s).into(), MarketState::new_team(s, s, &i.to_string(), "", 9.0 + i as f64, now_ts()));
        }
        ex.markets.insert("MAHOMES".into(), MarketState::new("MAHOMES", Kind::Player, "Patrick Mahomes", "KC", "3139477", Some(crate::valuation::Pos::QB), "QB1", "", 160.0, now_ts()));
        ensure_traders(&mut ex);
        let before = ex.ledger_total();
        let deposits_before = ex.total_deposits;
        mm_tick(&mut ex);
        for _ in 0..10 {
            coverage_tick(&mut ex);
            mm_tick(&mut ex);
            ex.run_liquidations();
        }
        for s in syms.iter().chain(["MAHOMES"].iter()) {
            assert!(!ex.markets[*s].trades.is_empty(), "{s} never traded");
        }
        let held: usize = ex.bots.values().map(|b| b.holds.len()).sum();
        assert!(held >= 5, "coverage positions should carry a planned exit");
        let drift = (ex.ledger_total() - before - (ex.total_deposits - deposits_before)).abs();
        assert!(drift < dec!(0.001), "ledger drifted by {drift}");
    }

    fn drift(ex: &Exchange, before: Decimal, deposits_before: Decimal) -> Decimal {
        (ex.ledger_total() - before - (ex.total_deposits - deposits_before)).abs()
    }

    #[test]
    fn quoting_swarm_covers_every_market_with_its_own_logic() {
        let mut ex = Exchange::new();
        let syms = ["BUF", "DAL", "KC", "SF"];
        for (i, s) in syms.iter().enumerate() {
            ex.markets.insert((*s).into(), MarketState::new_team(s, s, &i.to_string(), "", 9.0 + i as f64, now_ts()));
        }
        let mut star = MarketState::new("MAHOMES", Kind::Player, "Patrick Mahomes", "KC", "3139477", Some(crate::valuation::Pos::QB), "QB1", "", 160.0, now_ts());
        // a player that graduated to the order book
        star.venue = Venue::Book;
        ex.markets.insert("MAHOMES".into(), star);
        // … and one still traded by quote: no quoting bot rests there, the desk prices it
        ex.markets.insert("KELCE".into(), MarketState::new("KELCE", Kind::Player, "Travis Kelce", "KC", "15847", Some(crate::valuation::Pos::TE), "TE1", "", 60.0, now_ts()));
        ensure_traders(&mut ex);
        ensure_quoters(&mut ex, 40);
        let (before, deposits) = (ex.ledger_total(), ex.total_deposits);
        mm_tick(&mut ex);
        for _ in 0..6 {
            for b in ex.bots.values_mut() {
                b.next_act_ms = 0;
            }
            sim_tick(&mut ex);
            coverage_tick(&mut ex);
            mm_tick(&mut ex);
            ex.run_liquidations();
        }
        let quoters: Vec<i64> = ex.bots.iter().filter(|(_, b)| b.style == Style::Quoter).map(|(id, _)| *id).collect();
        assert_eq!(quoters.len(), 40);
        for s in syms.iter().chain(["MAHOMES"].iter()) {
            let n = quoters.iter().filter(|id| ex.resting_in(**id, s) > 0).count();
            assert!(n >= 10, "{s} has only {n} quoting bots");
            let m = &ex.markets[*s];
            if let (Some(b), Some(a)) = (m.book.best_bid(), m.book.best_ask()) {
                assert!(b < a, "{s} book is crossed");
            }
            assert!(!m.flow.is_empty(), "{s} has no order flow");
        }
        // the RFQ market: nobody rests orders, yet it trades (with the desk)
        let rfq = &ex.markets["KELCE"];
        assert_eq!(rfq.book.orders().count(), 0, "an RFQ market has no book");
        assert!(rfq.desk_quote.is_some() || !rfq.trades.is_empty());
        assert!(!rfq.trades.is_empty(), "the coverage sweep trades KELCE through the desk");
        // every bot drew its own numbers
        let mut spreads: Vec<u64> = ex.bots.values().filter_map(|b| b.quoter.as_ref()).map(|q| (q.half_spread * 1e12) as u64).collect();
        spreads.sort_unstable();
        spreads.dedup();
        assert_eq!(spreads.len(), 40);
        let d = drift(&ex, before, deposits);
        assert!(d < dec!(0.001), "ledger drifted by {d}");
    }

    #[test]
    fn master_desks_bid_up_a_hot_player() {
        let mut ex = Exchange::new();
        ex.markets.insert("KC".into(), MarketState::new_team("KC", "Kansas City Chiefs", "12", "", 9.3, now_ts()));
        let mut p = MarketState::new("HOTWR", Kind::Player, "Hot Receiver", "KC", "1", Some(crate::valuation::Pos::WR), "WR1", "", 40.0, now_ts());
        // eighteen points a game over the last five against twelve on the season
        p.valuation = serde_json::json!({ "ppgSeason": 12.0, "ppgLast5": 18.0, "ppgBlend": 14.0, "z": 0.9, "availability": 1.0 });
        ex.markets.insert("HOTWR".into(), p);
        ensure_masters(&mut ex);
        assert_eq!(ex.bots.values().filter(|b| b.style == Style::Master).count(), MASTER_COUNT);
        let start = ex.markets["HOTWR"].mark;
        let (before, deposits) = (ex.ledger_total(), ex.total_deposits);
        for _ in 0..12 {
            mm_tick(&mut ex);
            for b in ex.bots.values_mut() {
                b.next_act_ms = 0;
            }
            sim_tick(&mut ex);
            ex.run_liquidations();
        }
        let masters: Vec<i64> = ex.bots.iter().filter(|(_, b)| b.style == Style::Master).map(|(id, _)| *id).collect();
        let net: Decimal = masters.iter().map(|id| ex.position(*id, "HOTWR").size).sum();
        assert!(net > Decimal::ZERO, "the desks should end net long a hot player, got {net}");
        let high = ex.markets["HOTWR"].trades.iter().map(|t| d2f(t.price)).fold(0.0, f64::max);
        assert!(high > start * 1.01, "the desks should have paid up: {start} → {high}");
        let d = drift(&ex, before, deposits);
        assert!(d < dec!(0.001), "ledger drifted by {d}");
    }

    #[test]
    fn tiers_fund_big_bots_once_and_keep_the_ledger() {
        let mut ex = Exchange::new();
        for (i, s) in ["BUF", "DAL", "KC", "SF"].iter().enumerate() {
            ex.markets.insert((*s).into(), MarketState::new_team(s, s, &i.to_string(), "", 9.0 + i as f64, now_ts()));
        }
        ensure_traders(&mut ex);
        ensure_quoters(&mut ex, 200);
        ensure_masters(&mut ex);
        let (before, deposits) = (ex.ledger_total(), ex.total_deposits);
        ensure_tiers(&mut ex);
        let big = ex.bots.iter().filter(|(id, b)| b.style == Style::Quoter && ex.accounts[*id].balance >= dec!(1000000)).count();
        assert!((70..=100).contains(&big), "about two fifths of quoters should run $1M or more, got {big}");
        let hundred = ex.bots.iter().filter(|(id, b)| b.style == Style::Master && ex.accounts[*id].balance >= dec!(100000000)).count();
        assert_eq!(hundred, MASTER_BIG);
        // the second pass changes nothing: tiers are funded once
        let after_first = ex.total_deposits;
        ensure_tiers(&mut ex);
        assert_eq!(ex.total_deposits, after_first);
        assert!(drift(&ex, before, deposits) < dec!(0.001));
        // a $100M book quotes about 126 times a $100K one, not a thousand
        assert!((sizing_equity(100_000_000.0) / 100_000.0 - 125.9).abs() < 1.0);
    }
}

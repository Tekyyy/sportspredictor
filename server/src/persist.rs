//! Atomic JSON snapshots of the whole exchange (write temp file, rename).
//!
//! Play money only, so a crash may lose the last few seconds of trading —
//! the same trade-off private-perps makes for its trading journal, minus
//! the database.

use crate::exchange::{Account, Exchange, Fill, FundingEvent, FundingPayment, LiqEvent, Position, AcctKind};
use crate::market::{rollup, Candle, Kind, MarketState, TEAM_MULT};
use crate::sim::BotState;
use crate::util::{now_ms, now_ts};
use anyhow::Result;
use engine::{Book, Order};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::path::Path;

#[derive(Serialize, Deserialize)]
pub struct Snapshot {
    pub version: u32,
    pub saved_ts: i64,
    pub accounts: Vec<Account>,
    pub positions: Vec<(i64, String, Position)>,
    pub orders: Vec<(String, Order)>,
    pub fills: Vec<(i64, VecDeque<Fill>)>,
    pub payments: Vec<(i64, VecDeque<FundingPayment>)>,
    pub funding_events: VecDeque<FundingEvent>,
    pub liquidations: VecDeque<LiqEvent>,
    pub sessions: Vec<(String, i64)>,
    /// API keys; files from before the trading API have none
    #[serde(default)]
    pub api_keys: Vec<crate::gateway::ApiKey>,
    /// the desk's settings and totals; files from before the desk have the defaults
    #[serde(default)]
    pub desk: crate::desk::DeskConfig,
    #[serde(default)]
    pub desk_stats: crate::desk::DeskStats,
    pub next_order_id: u64,
    pub next_account_id: i64,
    pub house_id: i64,
    pub insurance_id: i64,
    pub mm_enabled: bool,
    pub sim_enabled: bool,
    pub registration_open: bool,
    pub total_deposits: Decimal,
    pub markets: Vec<MarketState>,
    pub bots: Vec<(i64, BotState)>,
}

/// Candle history, kept apart from the main snapshot because it is two
/// orders of magnitude bigger. Rows are [ts, o, h, l, c, index, volume].
#[derive(Serialize, Deserialize, Default)]
pub struct CandleFile {
    pub saved_ts: i64,
    pub markets: Vec<(String, Vec<[f64; 7]>, Vec<[f64; 7]>)>,
    /// daily candles, a year of them; files from before have none and rebuild them from the hours
    #[serde(default)]
    pub daily: Vec<(String, Vec<[f64; 7]>)>,
}

fn rows(series: &std::collections::VecDeque<Candle>) -> Vec<[f64; 7]> {
    series.iter().map(|c| [c.ts as f64, c.o, c.h, c.l, c.c, c.i, c.v]).collect()
}

fn unrows(rows: Vec<[f64; 7]>) -> std::collections::VecDeque<Candle> {
    rows.into_iter().map(|r| Candle { ts: r[0] as i64, o: r[1], h: r[2], l: r[3], c: r[4], i: r[5], v: r[6] }).collect()
}

pub fn candle_snapshot(ex: &Exchange) -> CandleFile {
    CandleFile {
        saved_ts: now_ts(),
        markets: ex.markets.values().map(|m| (m.symbol.clone(), rows(&m.candles_1m), rows(&m.candles_1h))).collect(),
        daily: ex.markets.values().map(|m| (m.symbol.clone(), rows(&m.candles_1d))).collect(),
    }
}

pub fn restore_candles(ex: &mut Exchange, file: CandleFile) {
    for (sym, m1, h1) in file.markets {
        if let Some(m) = ex.markets.get_mut(&sym) {
            m.candles_1m = unrows(m1);
            m.candles_1h = unrows(h1);
        }
    }
    for (sym, d1) in file.daily {
        if let Some(m) = ex.markets.get_mut(&sym) {
            m.candles_1d = unrows(d1);
        }
    }
    // a market with no days yet (a file from before daily candles): its hours make them
    for m in ex.markets.values_mut() {
        if m.candles_1d.is_empty() && !m.candles_1h.is_empty() {
            m.candles_1d = rollup(&m.candles_1h, 86_400);
        }
    }
}

pub fn load_candles(path: &Path) -> Option<CandleFile> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

pub fn save_candles(path: &Path, file: &CandleFile) -> Result<()> {
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec(file)?)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

/// Clone a market for the snapshot without copying its candle history.
fn market_without_candles(m: &mut MarketState) -> MarketState {
    let m1 = std::mem::take(&mut m.candles_1m);
    let h1 = std::mem::take(&mut m.candles_1h);
    let d1 = std::mem::take(&mut m.candles_1d);
    let out = m.clone();
    m.candles_1m = m1;
    m.candles_1h = h1;
    m.candles_1d = d1;
    out
}

pub fn snapshot(ex: &mut Exchange) -> Snapshot {
    let mut orders = Vec::new();
    for m in ex.markets.values() {
        for o in m.book.orders() {
            // the house, the quoting swarm and the master desks re-quote from scratch after a
            // restart (tens of thousands of orders that would only be cancelled on their first turn)
            let requotes = o.account == ex.house_id || ex.bots.get(&o.account).map(|b| b.style.requotes()).unwrap_or(false);
            if !requotes {
                orders.push((m.symbol.clone(), o.clone()));
            }
        }
    }
    Snapshot {
        version: 1,
        saved_ts: now_ts(),
        accounts: ex.accounts.values().cloned().collect(),
        positions: ex.positions.iter().flat_map(|(id, ps)| ps.iter().map(move |(s, p)| (*id, s.clone(), *p))).collect(),
        orders,
        fills: ex.fills.iter().map(|(k, v)| (*k, v.clone())).collect(),
        payments: ex.payments.iter().map(|(k, v)| (*k, v.clone())).collect(),
        funding_events: ex.funding_events.clone(),
        liquidations: ex.liquidations.clone(),
        sessions: ex.sessions.iter().map(|(k, v)| (k.clone(), *v)).collect(),
        api_keys: ex.api_keys.values().cloned().collect(),
        desk: ex.desk.clone(),
        desk_stats: ex.desk_stats.clone(),
        next_order_id: ex.next_order_id,
        next_account_id: ex.next_account_id,
        house_id: ex.house_id,
        insurance_id: ex.insurance_id,
        mm_enabled: ex.mm_enabled,
        sim_enabled: ex.sim_enabled,
        registration_open: ex.registration_open,
        total_deposits: ex.total_deposits,
        markets: ex.markets.values_mut().map(market_without_candles).collect(),
        bots: ex.bots.iter().map(|(k, v)| (*k, v.clone())).collect(),
    }
}

pub fn restore(s: Snapshot) -> Exchange {
    let mut ex = Exchange::new();
    ex.accounts.clear();
    ex.by_name.clear();
    for a in s.accounts {
        ex.by_name.insert(a.username.to_lowercase(), a.id);
        ex.accounts.insert(a.id, a);
    }
    for (id, sym, p) in s.positions {
        ex.positions.entry(id).or_default().insert(sym, p);
    }
    let now = now_ms();
    for mut m in s.markets {
        m.mark_ts_ms = now;
        ex.markets.insert(m.symbol.clone(), m);
    }
    let mut by_market: HashMap<String, Vec<Order>> = HashMap::new();
    for (sym, o) in s.orders {
        ex.index_order(o.account, o.id, &sym);
        by_market.entry(sym).or_default().push(o);
    }
    for (sym, orders) in by_market {
        if let Some(m) = ex.markets.get_mut(&sym) {
            m.book = Book::from_orders(orders);
        }
    }
    ex.fills = s.fills.into_iter().collect();
    ex.payments = s.payments.into_iter().collect();
    ex.funding_events = s.funding_events;
    ex.liquidations = s.liquidations;
    ex.sessions = s.sessions.into_iter().collect();
    ex.api_keys = s.api_keys.into_iter().map(|k| (k.id.clone(), k)).collect();
    ex.desk = s.desk;
    ex.desk_stats = s.desk_stats;
    ex.next_order_id = s.next_order_id;
    ex.next_account_id = s.next_account_id;
    ex.house_id = s.house_id;
    ex.insurance_id = s.insurance_id;
    ex.mm_enabled = s.mm_enabled;
    ex.sim_enabled = s.sim_enabled;
    ex.registration_open = s.registration_open;
    ex.total_deposits = s.total_deposits;
    ex.bots = s.bots.into_iter().filter(|(id, _)| ex.accounts.get(id).map(|a| a.kind == AcctKind::Bot).unwrap_or(false)).collect();
    ex.last_tick_ms = now;
    ex
}

/// Team and club contracts were $100 × price until 2026-11-20 and are $10 × price since, so a
/// $2,000 desk can quote a franchise more than one contract deep. An exchange saved before is
/// converted as it loads: every position, order, fill, payment, liquidation and trade in those
/// markets grows by the same factor while prices stay, so every dollar amount is unchanged.
/// Returns the markets converted with their factor; empty once converted.
pub fn migrate_team_contracts(s: &mut Snapshot) -> Vec<(String, Decimal)> {
    let mut moved: HashMap<String, Decimal> = HashMap::new();
    for m in s.markets.iter_mut().filter(|m| m.kind == Kind::Team && m.mult != TEAM_MULT) {
        let f = m.mult / TEAM_MULT;
        // only a whole shrink keeps every size a whole number of contracts
        if f <= Decimal::ONE || !f.fract().is_zero() {
            continue;
        }
        m.mult = TEAM_MULT;
        for t in m.trades.iter_mut() {
            t.qty *= f;
        }
        moved.insert(m.symbol.clone(), f);
    }
    if moved.is_empty() {
        return Vec::new();
    }
    for (_, sym, p) in s.positions.iter_mut() {
        if let Some(f) = moved.get(sym) {
            p.size *= *f;
        }
    }
    for (sym, o) in s.orders.iter_mut() {
        if let Some(f) = moved.get(sym) {
            o.qty *= *f;
            o.remaining *= *f;
        }
    }
    for (_, fills) in s.fills.iter_mut() {
        for x in fills.iter_mut() {
            if let Some(f) = moved.get(&x.market) {
                x.qty *= *f;
            }
        }
    }
    for (_, pays) in s.payments.iter_mut() {
        for x in pays.iter_mut() {
            if let Some(f) = moved.get(&x.market) {
                x.size *= *f;
            }
        }
    }
    for x in s.liquidations.iter_mut() {
        if let Some(f) = moved.get(&x.market) {
            x.qty *= *f;
        }
    }
    let mut out: Vec<(String, Decimal)> = moved.into_iter().collect();
    out.sort();
    out
}

/// Candle volume counts contracts: it grows with the markets just converted.
pub fn scale_candle_volume(ex: &mut Exchange, moved: &[(String, Decimal)]) {
    for (sym, f) in moved {
        let f = crate::util::d2f(*f);
        if let Some(m) = ex.markets.get_mut(sym) {
            for c in m.candles_1m.iter_mut().chain(m.candles_1h.iter_mut()).chain(m.candles_1d.iter_mut()) {
                c.v *= f;
            }
        }
    }
}

pub fn load(path: &Path) -> Option<Snapshot> {
    let raw = std::fs::read(path).ok()?;
    match serde_json::from_slice::<Snapshot>(&raw) {
        Ok(s) => Some(s),
        Err(e) => {
            eprintln!("[persist] could not read {}: {e} — starting fresh", path.display());
            let bad = path.with_extension(format!("corrupt-{}.json", now_ts()));
            let _ = std::fs::rename(path, bad);
            None
        }
    }
}

pub fn save(path: &Path, snap: &Snapshot) -> Result<()> {
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec(snap)?)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exchange::{PlaceParams, STARTING_BALANCE};
    use engine::Side;
    use rust_decimal_macros::dec;

    #[test]
    fn old_team_contracts_convert_without_moving_a_dollar() {
        let mut ex = Exchange::new();
        let now = now_ts();
        // a franchise saved when one contract was $100 × price, beside a player that never changes
        let mut kc = MarketState::new_team("KC", "Kansas City Chiefs", "12", "", 9.3, now);
        kc.mult = dec!(100);
        ex.markets.insert("KC".into(), kc);
        ex.markets.insert("STAR".into(), {
            let mut m = MarketState::new("STAR", crate::market::Kind::Player, "Star", "KC", "1", Some(crate::valuation::Pos::QB), "QB1", "", 50.0, now);
            m.venue = crate::market::Venue::Book;
            m
        });
        let a = ex.create_account("alice", "h", AcctKind::Human, STARTING_BALANCE, false).unwrap();
        let b = ex.create_account("bob", "h", AcctKind::Human, STARTING_BALANCE, false).unwrap();
        ex.place_order(b, PlaceParams::limit("KC", Side::Sell, dec!(4), dec!(9.3))).unwrap();
        ex.place_order(a, PlaceParams::market("KC", Side::Buy, dec!(4))).unwrap();
        ex.place_order(a, PlaceParams::limit("KC", Side::Buy, dec!(2), dec!(9.2))).unwrap();
        ex.place_order(b, PlaceParams::limit("STAR", Side::Sell, dec!(3), dec!(50))).unwrap();
        ex.place_order(a, PlaceParams::market("STAR", Side::Buy, dec!(3))).unwrap();
        let (eq_a, eq_b, ledger) = (ex.equity(a), ex.equity(b), ex.ledger_total());

        let mut snap = snapshot(&mut ex);
        let moved = migrate_team_contracts(&mut snap);
        assert_eq!(moved, vec![("KC".to_string(), dec!(10))]);
        let ex = restore(snap);
        assert_eq!(ex.markets["KC"].mult, crate::market::TEAM_MULT);
        assert_eq!((ex.position(a, "KC").size, ex.position(b, "KC").size), (dec!(40), dec!(-40)));
        assert_eq!(ex.position(a, "STAR").size, dec!(3), "players keep their contracts");
        assert_eq!((ex.equity(a), ex.equity(b), ex.ledger_total()), (eq_a, eq_b, ledger), "nobody's money moves");
        let rest: Vec<Decimal> = ex.markets["KC"].book.orders().filter(|o| o.account == a).map(|o| o.remaining).collect();
        assert_eq!(rest, vec![dec!(20)], "a resting order keeps its dollar size");
        let kc_fill = ex.fills[&a].iter().find(|f| f.market == "KC").unwrap();
        assert_eq!(kc_fill.qty, dec!(40), "history reads in the new contracts");
        assert_eq!(ex.markets["KC"].trades[0].qty, dec!(40));

        // once converted, a second pass changes nothing
        let mut again = snapshot(&mut { ex });
        assert!(migrate_team_contracts(&mut again).is_empty());
    }

    #[test]
    fn round_trip_keeps_money_and_orders() {
        let mut ex = Exchange::new();
        ex.markets.insert("DAL".into(), MarketState::new_team("DAL", "Dallas Cowboys", "6", "", 17.0, now_ts()));
        let a = ex.create_account("alice", "h", AcctKind::Human, STARTING_BALANCE, false).unwrap();
        let b = ex.create_account("bob", "h", AcctKind::Human, STARTING_BALANCE, false).unwrap();
        ex.place_order(a, PlaceParams::limit("DAL", Side::Sell, dec!(10), dec!(17.0))).unwrap();
        ex.place_order(b, PlaceParams::market("DAL", Side::Buy, dec!(4))).unwrap();
        let total = ex.ledger_total();
        let json = serde_json::to_vec(&snapshot(&mut ex)).unwrap();
        let back = restore(serde_json::from_slice(&json).unwrap());
        assert_eq!(back.ledger_total(), total);
        assert_eq!(back.position(b, "DAL").size, dec!(4));
        assert_eq!(back.markets["DAL"].book.best_ask(), Some(dec!(17.0)));
        assert_eq!(back.open_order_count(a), 1);
    }

    fn dal() -> Exchange {
        let mut ex = Exchange::new();
        ex.markets.insert("DAL".into(), MarketState::new_team("DAL", "Dallas Cowboys", "6", "", 17.0, now_ts()));
        ex
    }

    #[test]
    fn candle_file_keeps_daily_history() {
        let mut ex = dal();
        let m = ex.markets.get_mut("DAL").unwrap();
        m.touch_candles(86_400 * 10 + 5, 0.0);
        m.touch_candles(86_400 * 11 + 5, 0.0);
        let json = serde_json::to_vec(&candle_snapshot(&ex)).unwrap();
        let mut back = dal();
        restore_candles(&mut back, serde_json::from_slice(&json).unwrap());
        assert_eq!(back.markets["DAL"].candles_1d.len(), 2);
        // the main snapshot never carries candles
        let snap = serde_json::to_string(&snapshot(&mut ex)).unwrap();
        assert!(!snap.contains("candles_1d"));
    }

    #[test]
    fn candle_file_from_before_daily_rebuilds_days_from_hours() {
        let old = br#"{"saved_ts":0,"markets":[["DAL",[],[[0,1,2,0.5,1.5,1,0],[3600,1.5,3,1,2.5,1,0],[86400,2.5,3,1,2,1,0]]]]}"#;
        let mut back = dal();
        restore_candles(&mut back, serde_json::from_slice(old).unwrap());
        let d = &back.markets["DAL"].candles_1d;
        assert_eq!(d.len(), 2);
        assert_eq!((d[0].ts, d[0].h, d[0].c), (0, 3.0, 2.5));
    }
}

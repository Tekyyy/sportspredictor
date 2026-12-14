//! Read-only window onto the prediction markets that list NFL games:
//! Polymarket and Kalshi. Both are normalised to one shape so the game page
//! can switch between them:
//!
//! ```json
//! { "source", "url", "title", "updatedTs",
//!   "home": {"abbr","prob","bid","ask"}, "away": {...},
//!   "volume", "volume24h", "liquidity", "openInterest",
//!   "history": [[ts, homeProb], ...],
//!   "spreads": [{"team","line","prob"}], "totals": [{"line","over"}] }
//! ```
//!
//! Nothing here places orders; it only reads public market data.

use crate::cfb::norm_school;
use crate::feed::{espn_to_kalshi, kalshi_prob, kalshi_to_espn, num, parse_ts, s, Client, Game, TeamInfo, KALSHI};
use crate::util::now_ts;
use anyhow::{anyhow, Result};
use serde_json::{json, Value};

const GAMMA: &str = "https://gamma-api.polymarket.com";
const CLOB: &str = "https://clob.polymarket.com";

fn json_list(v: &Value) -> Vec<String> {
    match v {
        Value::String(raw) => serde_json::from_str::<Vec<Value>>(raw).unwrap_or_default().iter().map(s).collect(),
        Value::Array(a) => a.iter().map(s).collect(),
        _ => vec![],
    }
}

fn round4(x: f64) -> f64 {
    (x * 10000.0).round() / 10000.0
}

/// The 8 lines priced closest to 50/50 (the informative part of a ladder),
/// ordered by line.
fn nearest_coin_flip(mut rows: Vec<Value>, key: &str) -> Vec<Value> {
    rows.sort_by(|a, b| {
        let da = (a[key].as_f64().unwrap_or(0.0) - 0.5).abs();
        let db = (b[key].as_f64().unwrap_or(0.0) - 0.5).abs();
        da.partial_cmp(&db).unwrap_or(std::cmp::Ordering::Equal)
    });
    rows.truncate(8);
    rows.sort_by(|a, b| a["line"].as_f64().partial_cmp(&b["line"].as_f64()).unwrap_or(std::cmp::Ordering::Equal));
    rows
}

fn abbr_for(nick: &str, teams: &[TeamInfo]) -> Option<String> {
    let n = nick.to_lowercase();
    teams.iter().find(|t| t.short.to_lowercase() == n).map(|t| t.abbr.clone())
}

pub async fn polymarket(client: &Client, g: &Game, teams: &[TeamInfo]) -> Result<Value> {
    let slug = g.polymarket.as_ref().map(|p| p.slug.clone()).ok_or_else(|| anyhow!("Polymarket doesn't list this game"))?;
    let v = client.get(&format!("{GAMMA}/events?slug={slug}")).await?;
    let e = v.as_array().and_then(|a| a.first()).ok_or_else(|| anyhow!("Polymarket event {slug} not found"))?;
    let markets = e["markets"].as_array().cloned().unwrap_or_default();
    let ml = markets
        .iter()
        .find(|m| m["sportsMarketType"].as_str() == Some("moneyline"))
        .ok_or_else(|| anyhow!("no moneyline market for this game"))?;

    let outcomes = json_list(&ml["outcomes"]);
    let prices: Vec<f64> = json_list(&ml["outcomePrices"]).iter().filter_map(|p| p.parse().ok()).collect();
    let tokens = json_list(&ml["clobTokenIds"]);
    if outcomes.len() != 2 || prices.len() != 2 {
        return Err(anyhow!("unexpected moneyline shape"));
    }
    let abbrs: Vec<Option<String>> = outcomes.iter().map(|o| abbr_for(o, teams)).collect();
    let home_idx = if abbrs[0].as_deref() == Some(g.home.abbr.as_str()) { 0 } else { 1 };
    let away_idx = 1 - home_idx;
    // best bid / ask are quoted for the first outcome's token
    let (b0, a0) = (num(&ml["bestBid"]), num(&ml["bestAsk"]));
    let side = |i: usize| -> (Option<f64>, Option<f64>) {
        if i == 0 {
            (b0, a0)
        } else {
            (a0.map(|a| round4(1.0 - a)), b0.map(|b| round4(1.0 - b)))
        }
    };
    let (hb, ha) = side(home_idx);
    let (ab, aa) = side(away_idx);

    // price history of "home team wins", hourly over the last week
    let history: Vec<Value> = match tokens.get(home_idx) {
        Some(tok) => client
            .get(&format!("{CLOB}/prices-history?market={tok}&interval=1w&fidelity=60"))
            .await
            .ok()
            .and_then(|h| h["history"].as_array().cloned())
            .unwrap_or_default()
            .iter()
            .filter_map(|p| Some(json!([p["t"].as_i64()?, round4(num(&p["p"])?)])))
            .collect(),
        None => vec![],
    };

    let mut spreads: Vec<Value> = markets
        .iter()
        .filter(|m| m["sportsMarketType"].as_str() == Some("spreads"))
        .filter_map(|m| {
            let outs = json_list(&m["outcomes"]);
            let p: f64 = json_list(&m["outcomePrices"]).first()?.parse().ok()?;
            let line = num(&m["line"])?;
            let team = abbr_for(outs.first()?, teams)?;
            // skip stale ladders: no bid or next to no liquidity
            let live = num(&m["bestBid"]).is_some() && num(&m["liquidityNum"]).unwrap_or(0.0) >= 500.0;
            (live && (0.05..=0.95).contains(&p)).then(|| json!({ "team": team, "line": line, "prob": round4(p) }))
        })
        .collect();
    spreads.sort_by(|a, b| a["line"].as_f64().partial_cmp(&b["line"].as_f64()).unwrap_or(std::cmp::Ordering::Equal));
    let totals: Vec<Value> = markets
        .iter()
        .filter(|m| m["sportsMarketType"].as_str() == Some("totals"))
        .filter_map(|m| {
            let outs = json_list(&m["outcomes"]);
            let prices: Vec<f64> = json_list(&m["outcomePrices"]).iter().filter_map(|p| p.parse().ok()).collect();
            let over_idx = outs.iter().position(|o| o.eq_ignore_ascii_case("over"))?;
            let p = *prices.get(over_idx)?;
            let line = num(&m["line"])?;
            let live = num(&m["bestBid"]).is_some() && num(&m["liquidityNum"]).unwrap_or(0.0) >= 500.0;
            (live && (0.05..=0.95).contains(&p)).then(|| json!({ "line": line, "over": round4(p) }))
        })
        .collect();
    let spreads = nearest_coin_flip(spreads, "prob");
    let totals = nearest_coin_flip(totals, "over");

    Ok(json!({
        "source": "polymarket",
        "url": format!("https://polymarket.com/event/{slug}"),
        "title": s(&e["title"]),
        "updatedTs": now_ts(),
        "home": { "abbr": g.home.abbr, "prob": round4(prices[home_idx]), "bid": hb, "ask": ha },
        "away": { "abbr": g.away.abbr, "prob": round4(prices[away_idx]), "bid": ab, "ask": aa },
        "volume": num(&e["volume"]).unwrap_or(0.0),
        "volume24h": num(&e["volume24hr"]),
        "liquidity": num(&e["liquidity"]),
        "openInterest": Value::Null,
        "history": history,
        "spreads": spreads,
        "totals": totals,
    }))
}

/// Kalshi event tickers look like KXNFLGAME-26NOV19INDHOU: the game's date
/// in US Eastern time, then away and home codes.
fn kalshi_suffixes(g: &Game) -> Vec<String> {
    let away = espn_to_kalshi(&g.away.abbr);
    let home = espn_to_kalshi(&g.home.abbr);
    // EST (−5) for most of the season, EDT (−4) in September/October
    [5, 4]
        .iter()
        .filter_map(|h| chrono::DateTime::from_timestamp(g.ts - h * 3600, 0))
        .map(|d| format!("{}{}{}", d.format("%y%b%d").to_string().to_uppercase(), away, home))
        .collect()
}

/// Soccer tickers put the home club first: KXLALIGAGAME-26NOV20ATHESP (Eastern date).
fn soccer_suffixes(g: &Game) -> Vec<String> {
    let home = crate::spain::to_kalshi(&g.home.abbr);
    let away = crate::spain::to_kalshi(&g.away.abbr);
    [5, 4]
        .iter()
        .filter_map(|h| chrono::DateTime::from_timestamp(g.ts - h * 3600, 0))
        .map(|d| format!("{}{}{}", d.format("%y%b%d").to_string().to_uppercase(), home, away))
        .collect()
}

/// A soccer game on Polymarket: three result markets (home, draw, away) on one event, each a
/// Yes/No market whose Yes price is the outcome's probability. Spreads and totals live on a
/// side event, left to Kalshi here.
pub async fn polymarket_soccer(client: &Client, g: &Game) -> Result<Value> {
    let slug = g.polymarket.as_ref().map(|p| p.slug.clone()).ok_or_else(|| anyhow!("Polymarket doesn't list this game"))?;
    let v = client.get(&format!("{GAMMA}/events?slug={slug}")).await?;
    let e = v.as_array().and_then(|a| a.first()).ok_or_else(|| anyhow!("Polymarket event {slug} not found"))?;
    let markets = e["markets"].as_array().cloned().unwrap_or_default();
    let parts: Vec<&str> = slug.split('-').collect();
    let (hc, ac) = (parts.get(1).copied().unwrap_or(""), parts.get(2).copied().unwrap_or(""));
    let by_end = |end: &str| markets.iter().find(|m| s(&m["slug"]).ends_with(&format!("-{end}"))).cloned();
    let (hm, am) = (by_end(hc).ok_or_else(|| anyhow!("no home market"))?, by_end(ac).ok_or_else(|| anyhow!("no away market"))?);
    let dm = by_end("draw");
    let yes = |m: &Value| json_list(&m["outcomePrices"]).first().and_then(|p| p.parse::<f64>().ok()).map(round4);
    let leg = |m: &Value, abbr: &str| json!({ "abbr": abbr, "prob": yes(m), "bid": num(&m["bestBid"]), "ask": num(&m["bestAsk"]) });
    let history: Vec<Value> = match json_list(&hm["clobTokenIds"]).first() {
        Some(tok) => client
            .get(&format!("{CLOB}/prices-history?market={tok}&interval=1w&fidelity=60"))
            .await
            .ok()
            .and_then(|h| h["history"].as_array().cloned())
            .unwrap_or_default()
            .iter()
            .filter_map(|p| Some(json!([p["t"].as_i64()?, round4(num(&p["p"])?)])))
            .collect(),
        None => vec![],
    };
    Ok(json!({
        "source": "polymarket",
        "url": format!("https://polymarket.com/event/{slug}"),
        "title": s(&e["title"]),
        "updatedTs": now_ts(),
        "home": leg(&hm, &g.home.abbr),
        "away": leg(&am, &g.away.abbr),
        "draw": dm.as_ref().map(|m| leg(m, "DRAW")),
        "volume": num(&e["volume"]).unwrap_or(0.0),
        "volume24h": num(&e["volume24hr"]),
        "liquidity": num(&e["liquidity"]),
        "openInterest": Value::Null,
        "history": history,
        "spreads": [],
        "totals": [],
    }))
}

async fn kalshi_event(client: &Client, series: &str, suffixes: &[String], known: Option<&str>) -> Option<Value> {
    let mut tried = vec![];
    // a known event ticker is SERIES-SUFFIX; the suffix is shared by the game, spread and total events
    if let Some((_, k)) = known.and_then(|k| k.split_once('-')) {
        tried.push(k.to_string());
    }
    tried.extend(suffixes.iter().cloned());
    tried.dedup();
    for sfx in tried {
        if let Ok(v) = client.get(&format!("{KALSHI}/events/{series}-{sfx}?with_nested_markets=true")).await {
            if v["event"].is_object() {
                return Some(v);
            }
        }
    }
    None
}

fn markets_of(ev: &Value) -> Vec<Value> {
    // nested markets live on the event in newer responses, alongside it in older ones
    ev["event"]["markets"].as_array().or_else(|| ev["markets"].as_array()).cloned().unwrap_or_default()
}

/// A league's Kalshi series: the game winner, the spread and the total.
pub struct KalshiSeries {
    pub game: &'static str,
    pub spread: &'static str,
    pub total: &'static str,
    pub url: &'static str,
}

pub const PRO_KALSHI: KalshiSeries = KalshiSeries { game: "KXNFLGAME", spread: "KXNFLSPREAD", total: "KXNFLTOTAL", url: "https://kalshi.com/markets/kxnflgame" };
/// Spanish soccer: three-way games (a TIE market beside the clubs), Kalshi's own club codes,
/// and the home club first in the ticker.
pub const SPAIN_KALSHI: KalshiSeries = KalshiSeries { game: "KXLALIGAGAME", spread: "KXLALIGASPREAD", total: "KXLALIGATOTAL", url: "https://kalshi.com/markets/kxlaligagame" };
pub const COLLEGE_KALSHI: KalshiSeries = KalshiSeries { game: "KXNCAAFGAME", spread: "KXNCAAFSPREAD", total: "KXNCAAFTOTAL", url: "https://kalshi.com/markets/kxncaafgame" };

pub async fn kalshi(client: &Client, g: &Game) -> Result<Value> {
    kalshi_in(client, g, &PRO_KALSHI, None).await
}

/// A game's Kalshi page in one league's series. `schools` (college) lets a side match by school
/// name when Kalshi's code differs from ESPN's ("Iowa St." ⇔ ISU).
pub async fn kalshi_in(client: &Client, g: &Game, series: &KalshiSeries, schools: Option<&[TeamInfo]>) -> Result<Value> {
    let soccer = series.game == SPAIN_KALSHI.game;
    let suffixes = if soccer { soccer_suffixes(g) } else { kalshi_suffixes(g) };
    let known = g.kalshi.as_ref().map(|k| k.event_ticker.as_str());
    let game_ev = kalshi_event(client, series.game, &suffixes, known).await.ok_or_else(|| anyhow!("Kalshi doesn't list this game"))?;
    let ticker = s(&game_ev["event"]["event_ticker"]);
    let suffix = ticker.split_once('-').map(|x| x.1.to_string()).unwrap_or_default();
    let markets = markets_of(&game_ev);
    let code_of = |m: &Value| s(&m["ticker"]).rsplit('-').next().unwrap_or("").to_string();
    let is_side = |m: &Value, abbr: &str| {
        let code = code_of(m);
        (if soccer { crate::spain::from_kalshi(&code) } else { kalshi_to_espn(&code) }) == abbr
            || schools.and_then(|ts| ts.iter().find(|t| t.abbr == abbr)).is_some_and(|t| code == t.abbr || norm_school(&s(&m["yes_sub_title"])) == norm_school(&t.location))
    };
    let side = |abbr: &str| markets.iter().find(|m| is_side(m, abbr)).cloned();
    let home_m = side(&g.home.abbr).ok_or_else(|| anyhow!("no Kalshi market for {}", g.home.abbr))?;
    let away_m = side(&g.away.abbr).ok_or_else(|| anyhow!("no Kalshi market for {}", g.away.abbr))?;
    let leg = |m: &Value, abbr: &str| {
        json!({ "abbr": abbr, "prob": kalshi_prob(m).map(round4), "bid": num(&m["yes_bid_dollars"]), "ask": num(&m["yes_ask_dollars"]) })
    };
    let vol = |m: &Value, k: &str| num(&m[k]).unwrap_or(0.0);

    let now = now_ts();
    let home_ticker = s(&home_m["ticker"]);
    let hist_url = format!("{KALSHI}/series/{}/markets/{home_ticker}/candlesticks?start_ts={}&end_ts={now}&period_interval=60", series.game, now - 7 * 86400);
    let sfx = [suffix.clone()];
    let (hist, spread_ev, total_ev) = tokio::join!(
        client.get(&hist_url),
        kalshi_event(client, series.spread, &sfx, None),
        kalshi_event(client, series.total, &sfx, None),
    );
    // spread tickers carry the team's Kalshi code: the game's own two markets say which side it is
    let (home_code, away_code) = (code_of(&home_m), code_of(&away_m));
    let team_for = |code: &str| {
        if code == home_code {
            g.home.abbr.clone()
        } else if code == away_code {
            g.away.abbr.clone()
        } else if soccer {
            crate::spain::from_kalshi(code).to_string()
        } else {
            kalshi_to_espn(code).to_string()
        }
    };
    let draw_m = markets.iter().find(|m| code_of(m) == "TIE").cloned();
    let history: Vec<Value> = hist
        .ok()
        .and_then(|h| h["candlesticks"].as_array().cloned())
        .unwrap_or_default()
        .iter()
        .filter_map(|c| {
            let ts = c["end_period_ts"].as_i64()?;
            let close = num(&c["price"]["close_dollars"]).or_else(|| {
                let b = num(&c["yes_bid"]["close_dollars"])?;
                let a = num(&c["yes_ask"]["close_dollars"])?;
                Some((a + b) / 2.0)
            })?;
            Some(json!([ts, round4(close)]))
        })
        .collect();

    let mut spreads: Vec<Value> = spread_ev
        .map(|e| markets_of(&e))
        .unwrap_or_default()
        .iter()
        .filter_map(|m| {
            // KXNFLSPREAD-…-HOU31: "Houston wins by over 30.5" ⇔ HOU −30.5
            let code: String = s(&m["ticker"]).rsplit('-').next()?.chars().filter(|c| c.is_ascii_alphabetic()).collect();
            let strike = num(&m["floor_strike"])?;
            let p = kalshi_prob(m)?;
            let live = num(&m["yes_bid_dollars"]).unwrap_or(0.0) > 0.0;
            (live && (0.05..=0.95).contains(&p)).then(|| json!({ "team": team_for(&code), "line": -strike, "prob": round4(p) }))
        })
        .collect();
    spreads.sort_by(|a, b| a["line"].as_f64().partial_cmp(&b["line"].as_f64()).unwrap_or(std::cmp::Ordering::Equal));
    let totals: Vec<Value> = total_ev
        .map(|e| markets_of(&e))
        .unwrap_or_default()
        .iter()
        .filter_map(|m| {
            let line = num(&m["floor_strike"])?;
            let p = kalshi_prob(m)?;
            let live = num(&m["yes_bid_dollars"]).unwrap_or(0.0) > 0.0;
            (live && (0.05..=0.95).contains(&p)).then(|| json!({ "line": line, "over": round4(p) }))
        })
        .collect();
    let spreads = nearest_coin_flip(spreads, "prob");
    let totals = nearest_coin_flip(totals, "over");

    Ok(json!({
        "source": "kalshi",
        "url": series.url,
        "title": s(&game_ev["event"]["title"]),
        "updatedTs": now,
        "home": leg(&home_m, &g.home.abbr),
        "away": leg(&away_m, &g.away.abbr),
        "draw": draw_m.as_ref().map(|m| leg(m, "DRAW")),
        "volume": vol(&home_m, "volume_fp") + vol(&away_m, "volume_fp") + draw_m.as_ref().map(|m| vol(m, "volume_fp")).unwrap_or(0.0),
        "volume24h": vol(&home_m, "volume_24h_fp") + vol(&away_m, "volume_24h_fp") + draw_m.as_ref().map(|m| vol(m, "volume_24h_fp")).unwrap_or(0.0),
        "liquidity": Value::Null,
        "openInterest": vol(&home_m, "open_interest_fp") + vol(&away_m, "open_interest_fp") + draw_m.as_ref().map(|m| vol(m, "open_interest_fp")).unwrap_or(0.0),
        "history": history,
        "spreads": spreads,
        "totals": totals,
        "ticker": ticker,
        "closes": parse_ts(&s(&home_m["close_time"])),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::feed::GameSide;

    #[test]
    fn kalshi_ticker_suffix_uses_eastern_date_and_codes() {
        let g = Game {
            ts: 1795137300, // 2026-11-20 01:15 UTC = Nov 19, 8:15pm ET
            home: GameSide { abbr: "HOU".into(), ..Default::default() },
            away: GameSide { abbr: "JAX".into(), ..Default::default() },
            ..Default::default()
        };
        let s = kalshi_suffixes(&g);
        assert_eq!(s[0], "26NOV19JACHOU");
    }

    #[test]
    fn soccer_suffix_puts_home_first_in_kalshis_codes() {
        let g = Game {
            ts: 1795204800, // 2026-11-20 20:00 UTC = 3pm ET
            home: GameSide { abbr: "BET".into(), ..Default::default() },
            away: GameSide { abbr: "ESP".into(), ..Default::default() },
            ..Default::default()
        };
        assert_eq!(soccer_suffixes(&g)[0], "26NOV20RBBESP");
    }
}

//! Soccer: the twenty clubs of the Spanish first division, each club's regular starters, the
//! table, the fixtures and the match odds (home, draw, away) from Kalshi and Polymarket.
//!
//! Everything lands in the pro feed's own shapes (FeedData, TeamInfo, Standing, Game,
//! PlayerInfo) so the exchange and the API treat every league alike. A draw counts as a tie on
//! the Standing; a club's place in the table rides on its `seed`. The site never names the
//! league: ESPN's season names are cleaned before they are served.

use crate::feed::{self, merge_games, num, parse_ts, s, Client, FeedData, Game, GameSide, KalshiOdds, PlayerInfo, PolyOdds, Standing, TeamInfo, KALSHI};
use crate::valuation::{Injury, Pos, StatLine};
use anyhow::{anyhow, Result};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

pub const SITE: &str = "https://site.api.espn.com/apis/site/v2/sports/soccer/esp.1";
const STANDINGS: &str = "https://site.api.espn.com/apis/v2/sports/soccer/esp.1/standings";
/// ESPN's player pages (the match log) for the division
pub const COMMON: &str = "https://site.web.api.espn.com/apis/common/v3/sports/soccer/esp.1";
/// ESPN's code for the division, on events that carry their competition
const LEAGUE_SLUG: &str = "esp.1";
pub const KALSHI_SERIES: &str = "KXLALIGAGAME";
/// Polymarket's series for the division's games
pub const POLY_SERIES: u32 = 10193;

/// Each club lists its usual starting eleven: the eleven with the most starts.
pub const STARTERS_PER_CLUB: usize = 11;
/// A full pull has at least this many clubs (20 today) …
const MIN_CLUBS: usize = 18;
/// … each with a real squad (a first-team squad carries 25–40).
pub const MIN_SQUAD: usize = 18;

/// Base valuations, $B: what each club would sell for, before this season's form. The three
/// giants from published club valuations, the rest estimated from revenue and stadium; edited
/// here like data/franchises.json is for the franchises.
pub const CLUB_BASE: &[(&str, f64)] = &[
    ("RMA", 6.75),
    ("BAR", 5.65),
    ("ATM", 2.65),
    ("ATH", 0.95),
    ("VAL", 0.60),
    ("SEV", 0.55),
    ("BET", 0.60),
    ("RSO", 0.55),
    ("VIL", 0.50),
    ("CEL", 0.32),
    ("ESP", 0.32),
    ("GIR", 0.32),
    ("MLL", 0.28),
    ("GET", 0.26),
    ("OSA", 0.26),
    ("RAY", 0.22),
    ("DEP", 0.22),
    ("MCF", 0.22),
    ("ALA", 0.19),
    ("LEV", 0.19),
    ("ELC", 0.17),
    ("LPA", 0.18),
    ("VLL", 0.17),
    ("RAC", 0.14),
];
/// a club that comes up and isn't in the table above
pub const DEFAULT_BASE: f64 = 0.15;

pub fn club_base(abbr: &str) -> f64 {
    CLUB_BASE.iter().find(|(a, _)| *a == abbr).map(|(_, b)| *b).unwrap_or(DEFAULT_BASE)
}

/// Clubs whose ESPN colour is white (it would vanish on a light page): their crest's colour.
const CLUB_COLOR: &[(&str, &str)] = &[("RMA", "#00529F"), ("SEV", "#D81022"), ("VAL", "#EE7E1A"), ("RAY", "#E53027"), ("RAC", "#00764B")];

/// Kalshi's club codes where they differ from ESPN's.
const KALSHI_CODES: &[(&str, &str)] = &[("BET", "RBB"), ("CEL", "RCC"), ("RAY", "RVC"), ("RAC", "SAN"), ("VAL", "VCF")];

pub fn to_kalshi(abbr: &str) -> &str {
    KALSHI_CODES.iter().find(|(e, _)| *e == abbr).map(|(_, k)| *k).unwrap_or(abbr)
}

pub fn from_kalshi(code: &str) -> &str {
    KALSHI_CODES.iter().find(|(_, k)| *k == code).map(|(e, _)| *e).unwrap_or(code)
}

/// Polymarket's slug codes ("lal-bil-esp-2026-11-20") to ESPN's.
const POLY_CODES: &[(&str, &str)] = &[
    ("ala", "ALA"),
    ("bar", "BAR"),
    ("bet", "BET"),
    ("bil", "ATH"),
    ("cel", "CEL"),
    ("dep", "DEP"),
    ("elc", "ELC"),
    ("esp", "ESP"),
    ("get", "GET"),
    ("gir", "GIR"),
    ("lev", "LEV"),
    ("mad", "ATM"),
    ("mala", "MCF"),
    ("mal", "MLL"),
    ("osa", "OSA"),
    ("ray", "RAY"),
    ("rea", "RMA"),
    ("rrc", "RAC"),
    ("rso", "RSO"),
    ("sev", "SEV"),
    ("val", "VAL"),
    ("vil", "VIL"),
    ("lpa", "LPA"),
    ("vll", "VLL"),
];

pub fn from_poly(code: &str) -> String {
    POLY_CODES.iter().find(|(p, _)| *p == code).map(|(_, e)| e.to_string()).unwrap_or_else(|| code.to_uppercase())
}

/// ESPN text with the division's name taken out ("2026-27 Spanish LALIGA" → "2026-27").
pub fn clean_name(text: &str) -> String {
    let mut out = text.to_string();
    for name in ["Spanish LALIGA", "Spanish LaLiga", "Spanish La Liga", "LALIGA", "LaLiga", "La Liga"] {
        out = out.replace(name, "");
    }
    let out = out.split_whitespace().collect::<Vec<_>>().join(" ");
    out.trim_matches(|c: char| c == '-' || c == '·' || c.is_whitespace()).to_string()
}

// ---------------------------------------------------------------------------
// parsing (pure)
// ---------------------------------------------------------------------------

fn hex(v: &Value) -> String {
    let c = s(v);
    if c.is_empty() { String::new() } else { format!("#{}", c.trim_start_matches('#')) }
}

/// The clubs from the division's team list.
pub fn parse_clubs(v: &Value) -> Vec<TeamInfo> {
    let teams = v["sports"][0]["leagues"][0]["teams"].as_array().cloned().unwrap_or_default();
    teams
        .iter()
        .filter_map(|t| {
            let t = &t["team"];
            let abbr = s(&t["abbreviation"]);
            if abbr.is_empty() {
                return None;
            }
            let logo = t["logos"].as_array().and_then(|l| l.first()).map(|l| s(&l["href"])).unwrap_or_default();
            let espn_color = hex(&t["color"]);
            let color = CLUB_COLOR.iter().find(|(a, _)| *a == abbr).map(|(_, c)| c.to_string()).unwrap_or(espn_color);
            Some(TeamInfo {
                espn_id: s(&t["id"]),
                name: s(&t["displayName"]),
                short: { let x = s(&t["shortDisplayName"]); if x.is_empty() { s(&t["displayName"]) } else { x } },
                location: s(&t["location"]),
                color,
                alt_color: hex(&t["alternateColor"]),
                logo,
                base: club_base(&abbr),
                abbr,
            })
        })
        .collect()
}

#[derive(Clone, Debug)]
pub struct SquadPlayer {
    pub espn_id: String,
    pub name: String,
    pub pos: Pos,
    pub age: f64,
    pub jersey: String,
    pub headshot: String,
    pub status: Injury,
    /// this season in the division: appearances (gp), starts, goals, assists, shots, saves…
    pub line: StatLine,
}

pub fn listed_pos(code: &str) -> Option<Pos> {
    match code {
        "G" | "GK" => Some(Pos::GK),
        "D" | "DF" => Some(Pos::DEF),
        "M" | "MF" => Some(Pos::MID),
        "F" | "FW" => Some(Pos::FWD),
        _ => None,
    }
}

/// One stat from a roster entry's season totals, by ESPN's name.
fn stat(a: &Value, name: &str) -> f64 {
    for cat in a["statistics"]["splits"]["categories"].as_array().into_iter().flatten() {
        for st in cat["stats"].as_array().into_iter().flatten() {
            if st["name"].as_str() == Some(name) {
                return num(&st["value"]).unwrap_or(0.0);
            }
        }
    }
    0.0
}

/// Every player in a club's squad with his season so far.
pub fn parse_squad(roster: &Value) -> Vec<SquadPlayer> {
    let mut out = Vec::new();
    for a in roster["athletes"].as_array().into_iter().flatten() {
        let id = s(&a["id"]);
        let Some(pos) = listed_pos(&s(&a["position"]["abbreviation"])) else { continue };
        if id.is_empty() {
            continue;
        }
        let reported = a["injuries"].as_array().and_then(|i| i.first()).map(|i| s(&i["status"])).filter(|x| !x.is_empty());
        let roster_status = s(&a["status"]["type"]);
        let status = match reported {
            Some(r) => Injury::parse(&r),
            None if !roster_status.is_empty() && roster_status != "active" => Injury::parse(&s(&a["status"]["name"])),
            None => Injury::Active,
        };
        let apps = stat(a, "appearances");
        let subs = stat(a, "subIns");
        let line = StatLine {
            gp: apps,
            starts: (apps - subs).max(0.0),
            goals: stat(a, "totalGoals"),
            assists: stat(a, "goalAssists"),
            shots: stat(a, "totalShots"),
            shots_on: stat(a, "shotsOnTarget"),
            saves: stat(a, "saves"),
            conceded: if pos == Pos::GK { stat(a, "goalsConceded") } else { 0.0 },
            yellow: stat(a, "yellowCards"),
            red: stat(a, "redCards"),
            ..Default::default()
        };
        let headshot = s(&a["headshot"]["href"]);
        out.push(SquadPlayer {
            name: s(&a["fullName"]),
            pos,
            age: num(&a["age"]).unwrap_or(0.0),
            jersey: s(&a["jersey"]),
            headshot: if headshot.is_empty() { format!("https://a.espncdn.com/i/headshots/soccer/players/full/{id}.png") } else { headshot },
            status,
            line,
            espn_id: id,
        });
    }
    out
}

/// A club's usual eleven: most starts, then most appearances, then most goals. Players who
/// haven't played yet don't count.
pub fn pick_starters(squad: &[SquadPlayer]) -> Vec<String> {
    let mut v: Vec<&SquadPlayer> = squad.iter().filter(|p| p.line.gp > 0.0).collect();
    v.sort_by(|a, b| {
        b.line.starts.total_cmp(&a.line.starts).then(b.line.gp.total_cmp(&a.line.gp)).then(b.line.goals.total_cmp(&a.line.goals)).then(a.espn_id.cmp(&b.espn_id))
    });
    v.into_iter().take(STARTERS_PER_CLUB).map(|p| p.espn_id.clone()).collect()
}

/// The table: wins, draws (as ties), losses, goals for and against, and the place (as `seed`).
pub fn parse_table(v: &Value) -> HashMap<String, Standing> {
    let mut out = HashMap::new();
    let mut groups: Vec<&Value> = vec![v];
    groups.extend(v["children"].as_array().into_iter().flatten());
    for g in groups {
        for e in g["standings"]["entries"].as_array().into_iter().flatten() {
            let abbr = s(&e["team"]["abbreviation"]);
            if abbr.is_empty() {
                continue;
            }
            let mut st = Standing::default();
            for x in e["stats"].as_array().into_iter().flatten() {
                let val = num(&x["value"]).or_else(|| num(&x["displayValue"])).unwrap_or(0.0);
                match s(&x["name"]).as_str() {
                    "wins" => st.wins = val,
                    "ties" => st.ties = val,
                    "losses" => st.losses = val,
                    "pointsFor" => st.points_for = val,
                    "pointsAgainst" => st.points_against = val,
                    "pointDifferential" => st.point_diff = val,
                    "rank" if val >= 1.0 => st.seed = Some(val as u32),
                    _ => {}
                }
            }
            out.insert(abbr, st);
        }
    }
    out
}

/// "W-D-L", the way a soccer record reads.
pub fn record(st: &Standing) -> String {
    format!("{}-{}-{}", st.wins, st.ties, st.losses)
}

pub fn points(st: &Standing) -> f64 {
    3.0 * st.wins + st.ties
}

/// One match from a scoreboard or a club's schedule (whose scores are objects and whose status
/// sits on the competition). Games of other competitions are left out.
pub fn parse_match(e: &Value) -> Option<Game> {
    let league = s(&e["league"]["slug"]);
    if !league.is_empty() && league != LEAGUE_SLUG {
        return None;
    }
    let c = &e["competitions"][0];
    let status = if e["status"].is_object() { &e["status"] } else { &c["status"] };
    let mut g = Game {
        id: s(&e["id"]),
        ts: parse_ts(&s(&e["date"]))?,
        state: s(&status["type"]["state"]),
        detail: s(&status["type"]["detail"]),
        short_detail: s(&status["type"]["shortDetail"]),
        ..Default::default()
    };
    if g.id.is_empty() {
        return None;
    }
    for comp in c["competitors"].as_array()? {
        let score = num(&comp["score"]).or_else(|| num(&comp["score"]["value"])).map(|x| x as i32);
        let side = GameSide {
            abbr: s(&comp["team"]["abbreviation"]),
            score: if g.state == "pre" { None } else { score },
            record: comp["records"][0]["summary"].as_str().map(str::to_string),
        };
        if comp["homeAway"].as_str() == Some("home") {
            g.home = side;
        } else {
            g.away = side;
        }
    }
    if g.home.abbr.is_empty() || g.away.abbr.is_empty() {
        return None;
    }
    g.tv = c["broadcasts"].as_array().into_iter().flatten().flat_map(|b| b["names"].as_array().into_iter().flatten()).filter_map(Value::as_str).next().map(str::to_string);
    g.venue = c["venue"]["fullName"].as_str().map(str::to_string);
    g.city = c["venue"]["address"]["city"].as_str().map(str::to_string);
    Some(g)
}

pub fn parse_matches(v: &Value) -> Vec<Game> {
    v["events"].as_array().into_iter().flatten().filter_map(parse_match).collect()
}

/// Matchweeks: ESPN gives none, so a game's round is the later of the two clubs' game counts at
/// that point (a postponed game keeps the round it was played in, close enough for a page).
pub fn assign_rounds(games: &mut [Game]) {
    games.sort_by_key(|g| (g.ts, g.id.clone()));
    let mut played: HashMap<String, i32> = HashMap::new();
    for g in games.iter_mut() {
        let h = played.entry(g.home.abbr.clone()).or_insert(0);
        *h += 1;
        let hn = *h;
        let a = played.entry(g.away.abbr.clone()).or_insert(0);
        *a += 1;
        g.week = hn.max(*a);
    }
}

/// The round on now: the earliest round with a game still to finish, else the last one.
pub fn current_round(games: &[Game]) -> i32 {
    games.iter().filter(|g| g.state != "post").map(|g| g.week).min().or_else(|| games.iter().map(|g| g.week).max()).unwrap_or(0)
}

/// A club's run: +n = unbeaten in its last n, −n = n without a win.
pub fn form_streak(games: &[Game], abbr: &str) -> i32 {
    let mut done: Vec<&Game> = games.iter().filter(|g| g.state == "post" && (g.home.abbr == abbr || g.away.abbr == abbr)).collect();
    done.sort_by_key(|g| -g.ts);
    let outcome = |g: &Game| -> i32 {
        let (us, them) = if g.home.abbr == abbr { (g.home.score, g.away.score) } else { (g.away.score, g.home.score) };
        match (us, them) {
            (Some(a), Some(b)) if a > b => 1,
            (Some(a), Some(b)) if a < b => -1,
            _ => 0,
        }
    };
    let Some(first) = done.first() else { return 0 };
    let unbeaten = outcome(first) >= 0;
    let mut n = 0;
    for g in &done {
        let o = outcome(g);
        if unbeaten && o >= 0 {
            n += 1;
        } else if !unbeaten && o <= 0 {
            n -= 1;
        } else {
            break;
        }
    }
    n
}

/// One Kalshi match: home, away and draw sides as (ESPN code or "TIE", prob, bid, ask, volume, open interest).
#[derive(Clone, Debug)]
pub struct KalshiMatch {
    pub ticker: String,
    pub occurs_ts: i64,
    pub sides: Vec<(String, f64, Option<f64>, Option<f64>, f64, f64)>,
}

pub fn parse_kalshi(v: &Value) -> Vec<KalshiMatch> {
    let mut out = Vec::new();
    for e in v["events"].as_array().into_iter().flatten() {
        let mut ev = KalshiMatch { ticker: s(&e["event_ticker"]), occurs_ts: 0, sides: vec![] };
        for m in e["markets"].as_array().into_iter().flatten() {
            let ticker = s(&m["ticker"]);
            let Some(code) = ticker.rsplit('-').next() else { continue };
            let Some(p) = feed::kalshi_prob(m) else { continue };
            ev.occurs_ts = parse_ts(&s(&m["occurrence_datetime"])).or_else(|| parse_ts(&s(&m["expected_expiration_time"]))).unwrap_or(0);
            ev.sides.push((from_kalshi(code).to_string(), p, num(&m["yes_bid_dollars"]), num(&m["yes_ask_dollars"]), num(&m["volume_fp"]).unwrap_or(0.0), num(&m["open_interest_fp"]).unwrap_or(0.0)));
        }
        if ev.sides.len() >= 2 {
            out.push(ev);
        }
    }
    out
}

/// Pin Kalshi's three-way odds on the fixtures; games that left Kalshi's open list keep their last.
pub fn attach_kalshi(games: &mut [Game], prev: &[Game], events: Option<&[KalshiMatch]>) {
    for g in games.iter_mut() {
        if g.kalshi.is_none() {
            g.kalshi = prev.iter().find(|p| p.id == g.id).and_then(|p| p.kalshi.clone());
        }
    }
    let Some(events) = events else { return };
    let now = crate::util::now_ts();
    for e in events {
        for g in games.iter_mut() {
            let home = e.sides.iter().find(|x| x.0 == g.home.abbr);
            let away = e.sides.iter().find(|x| x.0 == g.away.abbr);
            let (Some(h), Some(a)) = (home, away) else { continue };
            // Kalshi times a match off its expected end, a few hours after kick-off
            if e.occurs_ts != 0 && (e.occurs_ts - (g.ts + 3 * 3600)).abs() > 18 * 3600 {
                continue;
            }
            let draw = e.sides.iter().find(|x| x.0 == "TIE");
            g.kalshi = Some(KalshiOdds {
                event_ticker: e.ticker.clone(),
                home_prob: h.1,
                away_prob: a.1,
                draw_prob: draw.map(|d| d.1),
                home_bid: h.2,
                home_ask: h.3,
                volume: h.4 + a.4 + draw.map(|d| d.4).unwrap_or(0.0),
                open_interest: h.5 + a.5 + draw.map(|d| d.5).unwrap_or(0.0),
                updated_ts: now,
            });
        }
    }
}

/// One Polymarket match: its three result markets.
#[derive(Clone, Debug)]
pub struct PolyMatch {
    pub slug: String,
    pub start_ts: i64,
    pub home: String,
    pub away: String,
    pub home_prob: f64,
    pub away_prob: f64,
    pub draw_prob: Option<f64>,
    pub home_bid: Option<f64>,
    pub home_ask: Option<f64>,
    pub volume: f64,
    pub ml_volume: f64,
    pub liquidity: f64,
}

fn yes_price(m: &Value) -> Option<f64> {
    let raw = &m["outcomePrices"];
    let list: Vec<Value> = match raw {
        Value::String(x) => serde_json::from_str(x).ok()?,
        Value::Array(a) => a.clone(),
        _ => return None,
    };
    num(list.first()?)
}

/// The division's match events ("lal-bil-esp-2026-11-20"); the side events (halftime, exact
/// score, corners…) are skipped.
pub fn parse_poly(v: &Value) -> Vec<PolyMatch> {
    let mut out = Vec::new();
    for e in v.as_array().into_iter().flatten() {
        let slug = s(&e["slug"]);
        let parts: Vec<&str> = slug.split('-').collect();
        // lal, home, away, yyyy, mm, dd
        if parts.len() != 6 || parts[0] != "lal" || parts[3].len() != 4 || !parts[3].chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        let (hc, ac) = (parts[1], parts[2]);
        let ms: Vec<&Value> = e["markets"].as_array().into_iter().flatten().filter(|m| m["sportsMarketType"].as_str() == Some("moneyline")).collect();
        let by_end = |end: &str| ms.iter().find(|m| s(&m["slug"]).ends_with(&format!("-{end}"))).copied();
        let (Some(hm), Some(am)) = (by_end(hc), by_end(ac)) else { continue };
        let (Some(hp), Some(ap)) = (yes_price(hm), yes_price(am)) else { continue };
        let dm = by_end("draw");
        let Some(start_ts) = parse_ts(&s(&e["startTime"])) else { continue };
        out.push(PolyMatch {
            slug: slug.clone(),
            start_ts,
            home: from_poly(hc),
            away: from_poly(ac),
            home_prob: hp,
            away_prob: ap,
            draw_prob: dm.and_then(yes_price),
            home_bid: num(&hm["bestBid"]),
            home_ask: num(&hm["bestAsk"]),
            volume: num(&e["volume"]).unwrap_or(0.0),
            ml_volume: ms.iter().map(|m| num(&m["volumeNum"]).unwrap_or(0.0)).sum(),
            liquidity: num(&e["liquidity"]).unwrap_or(0.0),
        });
    }
    out
}

pub fn attach_poly(games: &mut [Game], prev: &[Game], events: Option<&[PolyMatch]>) {
    for g in games.iter_mut() {
        if g.polymarket.is_none() {
            g.polymarket = prev.iter().find(|p| p.id == g.id).and_then(|p| p.polymarket.clone());
        }
    }
    let Some(events) = events else { return };
    let now = crate::util::now_ts();
    for e in events {
        for g in games.iter_mut() {
            if g.home.abbr != e.home || g.away.abbr != e.away || (g.ts - e.start_ts).abs() > 12 * 3600 {
                continue;
            }
            g.polymarket = Some(PolyOdds {
                slug: e.slug.clone(),
                home_prob: e.home_prob,
                away_prob: e.away_prob,
                draw_prob: e.draw_prob,
                home_bid: e.home_bid,
                home_ask: e.home_ask,
                volume: e.volume,
                moneyline_volume: e.ml_volume,
                liquidity: e.liquidity,
                updated_ts: now,
            });
        }
    }
}

/// Share of the points a club's live game is heading for — P(win) + P(draw)/3 — from fresh
/// Polymarket or Kalshi odds; None when it isn't playing.
pub fn live_share(feed: &FeedData, abbr: &str, now: i64) -> Option<f64> {
    let g = feed.games.iter().find(|g| g.state == "in" && (g.home.abbr == abbr || g.away.abbr == abbr))?;
    let home = g.home.abbr == abbr;
    let three = |hp: f64, ap: f64, dp: Option<f64>| {
        let (w, d) = if home { (hp, dp) } else { (ap, dp) };
        w + d.unwrap_or(0.0) / 3.0
    };
    g.polymarket
        .as_ref()
        .filter(|o| now - o.updated_ts < 300)
        .map(|o| three(o.home_prob, o.away_prob, o.draw_prob))
        .or_else(|| g.kalshi.as_ref().filter(|o| now - o.updated_ts < 300).map(|o| three(o.home_prob, o.away_prob, o.draw_prob)))
}

/// True only for a complete pull — a player's market closes for good on the strength of it:
/// every club's squad came back with a real squad, and enough clubs.
pub fn pull_complete(squads: &[Option<usize>]) -> bool {
    squads.len() >= MIN_CLUBS && squads.iter().all(|n| n.is_some_and(|k| k >= MIN_SQUAD))
}

// ---------------------------------------------------------------------------
// pulling
// ---------------------------------------------------------------------------

pub struct SpainPull {
    pub feed: FeedData,
    /// every player id in the twenty squads
    pub roster_ids: HashSet<String>,
    /// only a complete pull may close a player's market
    pub rosters_current: bool,
}

async fn fetch_poly(client: &Client) -> Result<Vec<PolyMatch>> {
    let mut out = Vec::new();
    for page in 0..8 {
        let v = client.get(&format!("https://gamma-api.polymarket.com/events?series_id={POLY_SERIES}&closed=false&limit=50&offset={}", page * 50)).await?;
        let n = v.as_array().map(|a| a.len()).unwrap_or(0);
        out.extend(parse_poly(&v));
        if n < 50 {
            break;
        }
    }
    Ok(out)
}

async fn fetch_kalshi(client: &Client) -> Result<Vec<KalshiMatch>> {
    let v = client.get(&format!("{KALSHI}/events?series_ticker={KALSHI_SERIES}&status=open&with_nested_markets=true&limit=200")).await?;
    Ok(parse_kalshi(&v))
}

/// Yesterday's, today's and tomorrow's scoreboards (UTC days), the live part of the schedule.
async fn recent_matches(client: &Client, now: i64) -> Vec<Game> {
    let days: Vec<String> = [-1i64, 0, 1].iter().filter_map(|d| chrono::DateTime::from_timestamp(now + d * 86400, 0)).map(|t| t.format("%Y%m%d").to_string()).collect();
    let got = client.get_many(days.iter().map(|d| format!("{SITE}/scoreboard?dates={d}")).collect()).await;
    got.iter().flatten().flat_map(parse_matches).collect()
}

fn finish(mut f: FeedData, now: i64) -> FeedData {
    assign_rounds(&mut f.games);
    f.week = current_round(&f.games);
    f.season_type = 1;
    for (abbr, st) in f.standings.iter_mut() {
        st.streak = form_streak(&f.games, abbr);
    }
    f.scores_ts = now;
    f
}

/// Scores and odds only, between full pulls.
pub async fn refresh_scores(client: &Client, prev: &FeedData) -> Result<FeedData> {
    let now = crate::util::now_ts();
    let recent = recent_matches(client, now).await;
    if recent.is_empty() && prev.games.is_empty() {
        return Err(anyhow!("no fixtures"));
    }
    let (kal, poly) = tokio::join!(fetch_kalshi(client), fetch_poly(client));
    let mut f = prev.clone();
    let clubs: HashSet<&str> = prev.teams.iter().map(|t| t.abbr.as_str()).collect();
    merge_games(&mut f.games, recent.into_iter().filter(|g| clubs.is_empty() || (clubs.contains(g.home.abbr.as_str()) && clubs.contains(g.away.abbr.as_str()))));
    attach_kalshi(&mut f.games, &prev.games, kal.ok().as_deref());
    attach_poly(&mut f.games, &prev.games, poly.ok().as_deref());
    f.source = "espn".into();
    Ok(finish(f, now))
}

/// Everything: the clubs, their squads, the table, every fixture of the season, and the odds.
/// `tracked` = ESPN ids that already have a market here (priced while they're in a squad).
pub async fn refresh_full(client: &Client, prev: &FeedData, tracked: &HashSet<String>) -> Result<SpainPull> {
    let now = crate::util::now_ts();
    let clubs = parse_clubs(&client.get(&format!("{SITE}/teams")).await?);
    if clubs.len() < MIN_CLUBS {
        return Err(anyhow!("only {} clubs in the team list", clubs.len()));
    }
    let ids: Vec<&str> = clubs.iter().map(|t| t.espn_id.as_str()).collect();
    let mut urls: Vec<String> = ids.iter().map(|id| format!("{SITE}/teams/{id}/roster")).collect();
    urls.extend(ids.iter().map(|id| format!("{SITE}/teams/{id}/schedule")));
    urls.extend(ids.iter().map(|id| format!("{SITE}/teams/{id}/schedule?fixture=true")));
    urls.push(STANDINGS.to_string());
    let got = client.get_many(urls).await;
    let n = clubs.len();
    let (rosters, played, fixtures, table) = (&got[..n], &got[n..2 * n], &got[2 * n..3 * n], &got[3 * n]);

    let mut squads: Vec<Option<usize>> = Vec::new();
    let mut roster_ids = HashSet::new();
    let mut players = Vec::new();
    let mut season = prev.season;
    for (club, r) in clubs.iter().zip(rosters) {
        let Some(r) = r else {
            squads.push(None);
            continue;
        };
        if let Some(y) = r["season"]["year"].as_i64() {
            season = y as i32;
        }
        let squad = parse_squad(r);
        squads.push(Some(squad.len()));
        let starters: HashSet<String> = pick_starters(&squad).into_iter().collect();
        for p in squad {
            roster_ids.insert(p.espn_id.clone());
            let starter = starters.contains(&p.espn_id);
            if !starter && !tracked.contains(&p.espn_id) {
                continue;
            }
            players.push(PlayerInfo {
                espn_id: p.espn_id.clone(),
                name: p.name,
                team: club.abbr.clone(),
                pos: p.pos,
                slot: p.pos.as_str().to_string(),
                age: p.age,
                jersey: p.jersey,
                headshot: p.headshot,
                status: p.status,
                injury_note: None,
                season: p.line,
                last5: StatLine::default(),
                game_log: vec![],
                stat_labels: vec![],
                stat_values: vec![],
                news: None,
                starter,
                prior: None,
            });
        }
    }
    players.sort_by(|a, b| a.team.cmp(&b.team).then(a.pos.rank().cmp(&b.pos.rank())).then(a.name.cmp(&b.name)));

    let recent = recent_matches(client, now).await;
    let codes: HashSet<&str> = clubs.iter().map(|t| t.abbr.as_str()).collect();
    let mut games = prev.games.clone();
    let mut fresh: Vec<Game> = Vec::new();
    for v in played.iter().chain(fixtures.iter()).flatten() {
        fresh.extend(parse_matches(v));
    }
    fresh.extend(recent);
    fresh.retain(|g| codes.contains(g.home.abbr.as_str()) && codes.contains(g.away.abbr.as_str()));
    if fresh.is_empty() {
        return Err(anyhow!("no fixtures for the season"));
    }
    // a new season starts its schedule afresh
    if prev.season != season {
        games.clear();
    }
    merge_games(&mut games, fresh);
    let (kal, poly) = tokio::join!(fetch_kalshi(client), fetch_poly(client));
    attach_kalshi(&mut games, &prev.games, kal.ok().as_deref());
    attach_poly(&mut games, &prev.games, poly.ok().as_deref());

    let standings = table.as_ref().map(parse_table).filter(|t| !t.is_empty()).unwrap_or_else(|| prev.standings.clone());
    let feed = FeedData {
        fetched_ts: now,
        scores_ts: now,
        source: "espn".into(),
        season,
        season_type: 1,
        week: 0,
        teams: clubs,
        standings,
        games,
        players,
        overviews_ts: now,
    };
    Ok(SpainPull { feed: finish(feed, now), roster_ids, rosters_current: pull_complete(&squads) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn squad_entry(id: &str, name: &str, pos: &str, age: f64, apps: f64, subs: f64, goals: f64, assists: f64) -> Value {
        json!({
            "id": id, "fullName": name, "age": age, "jersey": "9", "position": { "abbreviation": pos },
            "injuries": [], "status": { "type": "active", "name": "Active" },
            "statistics": { "splits": { "categories": [
                { "name": "general", "stats": [ { "name": "appearances", "value": apps }, { "name": "subIns", "value": subs } ] },
                { "name": "offensive", "stats": [ { "name": "totalGoals", "value": goals }, { "name": "goalAssists", "value": assists } ] },
                { "name": "goalKeeping", "stats": [ { "name": "saves", "value": 3.0 }, { "name": "goalsConceded", "value": 10.0 } ] }
            ] } }
        })
    }

    #[test]
    fn squad_reads_positions_starts_and_goals() {
        let roster = json!({ "athletes": [
            squad_entry("231388", "Kylian Mbappé", "F", 27.0, 12.0, 0.0, 13.0, 2.0),
            squad_entry("134283", "Thibaut Courtois", "G", 34.0, 12.0, 0.0, 0.0, 0.0),
            squad_entry("1", "Coach Person", "", 50.0, 0.0, 0.0, 0.0, 0.0)
        ] });
        let sq = parse_squad(&roster);
        assert_eq!(sq.len(), 2, "no position, no listing");
        assert_eq!((sq[0].pos, sq[0].line.gp, sq[0].line.starts, sq[0].line.goals, sq[0].line.assists), (Pos::FWD, 12.0, 12.0, 13.0, 2.0));
        assert_eq!(sq[0].line.conceded, 0.0, "goals against count for keepers only");
        assert_eq!((sq[1].pos, sq[1].line.conceded, sq[1].line.saves), (Pos::GK, 10.0, 3.0));
        assert_eq!(sq[0].headshot, "https://a.espncdn.com/i/headshots/soccer/players/full/231388.png");
    }

    #[test]
    fn starters_are_the_eleven_who_start_most() {
        let mut entries: Vec<Value> = (0..14).map(|i| squad_entry(&format!("{i}"), &format!("P{i}"), "M", 25.0, 12.0, i as f64, 0.0, 0.0)).collect();
        entries.push(squad_entry("99", "Unused", "D", 25.0, 0.0, 0.0, 0.0, 0.0));
        let sq = parse_squad(&json!({ "athletes": entries }));
        let xi = pick_starters(&sq);
        assert_eq!(xi.len(), STARTERS_PER_CLUB);
        assert_eq!(xi[0], "0", "12 starts first");
        assert!(!xi.contains(&"13".to_string()) && !xi.contains(&"99".to_string()));
    }

    #[test]
    fn clubs_take_a_base_and_a_colour_that_shows() {
        let v = json!({ "sports": [ { "leagues": [ { "teams": [
            { "team": { "id": "86", "abbreviation": "RMA", "displayName": "Real Madrid", "shortDisplayName": "Real Madrid", "location": "Real Madrid", "color": "ffffff", "alternateColor": "1B4D3E", "logos": [ { "href": "https://a.espncdn.com/i/teamlogos/soccer/500/86.png" } ] } },
            { "team": { "id": "83", "abbreviation": "BAR", "displayName": "Barcelona", "location": "Barcelona", "color": "990000", "logos": [] } },
            { "team": { "id": "9999", "abbreviation": "NEW", "displayName": "Promoted", "color": "" } }
        ] } ] } ] });
        let clubs = parse_clubs(&v);
        assert_eq!(clubs.len(), 3);
        assert_eq!((clubs[0].base, clubs[0].color.as_str(), clubs[0].logo.as_str()), (6.75, "#00529F", "https://a.espncdn.com/i/teamlogos/soccer/500/86.png"));
        assert_eq!((clubs[1].color.as_str(), clubs[1].short.as_str()), ("#990000", "Barcelona"));
        assert_eq!(clubs[2].base, DEFAULT_BASE);
    }

    #[test]
    fn table_reads_place_and_goals() {
        let v = json!({ "children": [ { "standings": { "entries": [
            { "team": { "abbreviation": "BAR" }, "stats": [ { "name": "wins", "value": 11 }, { "name": "ties", "value": 0 }, { "name": "losses", "value": 1 }, { "name": "pointsFor", "value": 48 }, { "name": "pointsAgainst", "value": 13 }, { "name": "pointDifferential", "value": 35 }, { "name": "rank", "value": 1 } ] }
        ] } } ] });
        let t = parse_table(&v);
        let b = &t["BAR"];
        assert_eq!((b.wins, b.ties, b.losses, b.point_diff, b.seed), (11.0, 0.0, 1.0, 35.0, Some(1)));
        assert_eq!((record(b), points(b)), ("11-0-1".to_string(), 33.0));
    }

    fn game(id: &str, ts: i64, home: &str, away: &str, hs: Option<i32>, as_: Option<i32>, state: &str) -> Game {
        Game {
            id: id.into(),
            ts,
            state: state.into(),
            home: GameSide { abbr: home.into(), score: hs, ..Default::default() },
            away: GameSide { abbr: away.into(), score: as_, ..Default::default() },
            ..Default::default()
        }
    }

    #[test]
    fn rounds_count_each_clubs_games() {
        let mut g = vec![
            game("1", 100, "RMA", "BAR", Some(2), Some(1), "post"),
            game("2", 100, "ATM", "SEV", Some(0), Some(0), "post"),
            game("3", 200, "BAR", "ATM", None, None, "pre"),
            game("4", 200, "SEV", "RMA", None, None, "pre"),
            // a game postponed from round 1, played later: still counts as each club's next
            game("5", 300, "VAL", "VIL", None, None, "pre"),
        ];
        assign_rounds(&mut g);
        let week = |id: &str| g.iter().find(|x| x.id == id).unwrap().week;
        assert_eq!((week("1"), week("2"), week("3"), week("4"), week("5")), (1, 1, 2, 2, 1));
        assert_eq!(current_round(&g), 1, "the earliest round with a game to play");
    }

    #[test]
    fn form_runs_unbeaten_or_winless() {
        let g = vec![
            game("1", 100, "RMA", "BAR", Some(0), Some(1), "post"),
            game("2", 200, "RMA", "ATM", Some(1), Some(1), "post"),
            game("3", 300, "SEV", "RMA", Some(0), Some(2), "post"),
            game("4", 400, "RMA", "VAL", None, None, "pre"),
        ];
        assert_eq!(form_streak(&g, "RMA"), 2, "a win and a draw since the defeat");
        assert_eq!(form_streak(&g, "SEV"), -1);
        assert_eq!(form_streak(&g, "VAL"), 0);
    }

    #[test]
    fn schedule_matches_parse_with_object_scores() {
        let e = json!({ "id": "401882808", "date": "2026-11-07T20:00Z", "league": { "slug": "esp.1" }, "competitions": [ {
            "status": { "type": { "state": "post", "detail": "FT", "shortDetail": "FT" } },
            "competitors": [
                { "homeAway": "home", "team": { "abbreviation": "VAL" }, "score": { "value": 0.0, "displayValue": "0" } },
                { "homeAway": "away", "team": { "abbreviation": "RMA" }, "score": { "value": 3.0, "displayValue": "3" } }
            ] } ] });
        let g = parse_match(&e).unwrap();
        assert_eq!((g.home.abbr.as_str(), g.home.score, g.away.score, g.state.as_str()), ("VAL", Some(0), Some(3), "post"));
        let cup = json!({ "id": "1", "date": "2026-11-07T20:00Z", "league": { "slug": "esp.copa_del_rey" }, "competitions": [ { "competitors": [] } ] });
        assert!(parse_match(&cup).is_none(), "cup games stay out");
        let sb = json!({ "id": "401882805", "date": "2026-11-20T20:00Z", "status": { "type": { "state": "pre", "detail": "Fri, November 20th at 3:00 PM EST" } }, "competitions": [ {
            "competitors": [
                { "homeAway": "home", "team": { "abbreviation": "ATH" }, "score": "0", "records": [ { "summary": "6-3-3" } ] },
                { "homeAway": "away", "team": { "abbreviation": "ESP" }, "score": "0" }
            ] } ] });
        let g = parse_match(&sb).unwrap();
        assert_eq!((g.home.score, g.home.record.as_deref()), (None, Some("6-3-3")), "no score before kick-off");
    }

    #[test]
    fn kalshi_three_way_with_espn_codes() {
        let v = json!({ "events": [ { "event_ticker": "KXLALIGAGAME-26NOV21SEVRBB", "markets": [
            { "ticker": "KXLALIGAGAME-26NOV21SEVRBB-SEV", "last_price_dollars": "0.31", "yes_bid_dollars": "0.30", "yes_ask_dollars": "0.32", "occurrence_datetime": "2026-11-21T20:30:00Z", "volume_fp": "100" },
            { "ticker": "KXLALIGAGAME-26NOV21SEVRBB-RBB", "last_price_dollars": "0.41", "occurrence_datetime": "2026-11-21T20:30:00Z", "volume_fp": "50" },
            { "ticker": "KXLALIGAGAME-26NOV21SEVRBB-TIE", "last_price_dollars": "0.28", "occurrence_datetime": "2026-11-21T20:30:00Z", "volume_fp": "10" }
        ] } ] });
        let ev = parse_kalshi(&v);
        let mut games = vec![game("g", parse_ts("2026-11-21T17:30:00Z").unwrap(), "SEV", "BET", None, None, "pre")];
        attach_kalshi(&mut games, &[], Some(&ev));
        let k = games[0].kalshi.as_ref().expect("odds attached");
        assert_eq!((k.home_prob, k.away_prob, k.draw_prob, k.volume), (0.31, 0.41, Some(0.28), 160.0));
        assert_eq!((to_kalshi("BET"), from_kalshi("RBB"), to_kalshi("RMA")), ("RBB", "BET", "RMA"));
    }

    #[test]
    fn polymarket_three_way_from_the_slug() {
        let v = json!([
            { "slug": "lal-sev-bet-2026-11-21", "startTime": "2026-11-21T17:30:00Z", "volume": 900.0, "liquidity": 5000.0, "markets": [
                { "slug": "lal-sev-bet-2026-11-21-sev", "sportsMarketType": "moneyline", "outcomePrices": "[\"0.315\", \"0.685\"]", "bestBid": 0.31, "bestAsk": 0.32, "volumeNum": 400.0 },
                { "slug": "lal-sev-bet-2026-11-21-draw", "sportsMarketType": "moneyline", "outcomePrices": "[\"0.275\", \"0.725\"]", "volumeNum": 100.0 },
                { "slug": "lal-sev-bet-2026-11-21-bet", "sportsMarketType": "moneyline", "outcomePrices": "[\"0.405\", \"0.595\"]", "volumeNum": 300.0 }
            ] },
            { "slug": "lal-sev-bet-2026-11-21-exact-score", "startTime": "2026-11-21T17:30:00Z", "markets": [] },
            { "slug": "lal-rea-mad-2026-11-29", "startTime": "2026-11-29T20:00:00Z", "markets": [
                { "slug": "lal-rea-mad-2026-11-29-rea", "sportsMarketType": "moneyline", "outcomePrices": "[\"0.5\", \"0.5\"]" },
                { "slug": "lal-rea-mad-2026-11-29-mad", "sportsMarketType": "moneyline", "outcomePrices": "[\"0.25\", \"0.75\"]" }
            ] }
        ]);
        let ev = parse_poly(&v);
        assert_eq!(ev.len(), 2, "side events skipped");
        assert_eq!((ev[1].home.as_str(), ev[1].away.as_str(), ev[1].draw_prob), ("RMA", "ATM", None));
        let mut games = vec![game("g", parse_ts("2026-11-21T17:30:00Z").unwrap(), "SEV", "BET", None, None, "pre")];
        attach_poly(&mut games, &[], Some(&ev));
        let p = games[0].polymarket.as_ref().expect("odds attached");
        assert_eq!((p.home_prob, p.away_prob, p.draw_prob, p.moneyline_volume), (0.315, 0.405, Some(0.275), 800.0));
    }

    #[test]
    fn live_share_counts_a_draw_as_a_third() {
        let now = 1_000_000;
        let mut g = game("g", now - 1800, "SEV", "BET", Some(0), Some(0), "in");
        g.polymarket = Some(PolyOdds { home_prob: 0.3, away_prob: 0.4, draw_prob: Some(0.3), updated_ts: now, ..Default::default() });
        let feed = FeedData { games: vec![g], ..Default::default() };
        assert!((live_share(&feed, "SEV", now).unwrap() - 0.4).abs() < 1e-9);
        assert!((live_share(&feed, "BET", now).unwrap() - 0.5).abs() < 1e-9);
        assert!(live_share(&feed, "RMA", now).is_none());
    }

    #[test]
    fn the_division_is_never_named() {
        assert_eq!(clean_name("2026-27 Spanish LALIGA"), "2026-27");
        assert_eq!(clean_name("2026-27 LALIGA Stats"), "2026-27 Stats");
        assert_eq!(clean_name("Copa del Rey"), "Copa del Rey");
    }

    #[test]
    fn only_full_squads_make_a_complete_pull() {
        assert!(pull_complete(&vec![Some(30); 20]));
        let mut one_failed = vec![Some(30); 20];
        one_failed[4] = None;
        assert!(!pull_complete(&one_failed));
        let mut thin = vec![Some(30); 20];
        thin[2] = Some(MIN_SQUAD - 1);
        assert!(!pull_complete(&thin));
        assert!(!pull_complete(&vec![Some(30); 10]));
    }

    /// Live: the whole pull against ESPN, Kalshi and Polymarket. Run with `--ignored`.
    #[tokio::test]
    #[ignore]
    async fn live_spain_pull() {
        let client = Client::new().unwrap();
        let pull = refresh_full(&client, &FeedData::default(), &HashSet::new()).await.unwrap();
        let f = &pull.feed;
        println!(
            "clubs {} · complete {} · squad ids {} · players {} · games {} (kalshi {}, poly {}) · season {} round {}",
            f.teams.len(),
            pull.rosters_current,
            pull.roster_ids.len(),
            f.players.len(),
            f.games.len(),
            f.games.iter().filter(|g| g.kalshi.is_some()).count(),
            f.games.iter().filter(|g| g.polymarket.is_some()).count(),
            f.season,
            f.week
        );
        let mut vals: Vec<(f64, String)> = f
            .players
            .iter()
            .map(|p| {
                let st = f.standings.get(&p.team).cloned().unwrap_or_default();
                let v = crate::valuation::value_soccer_player(&crate::valuation::SoccerInputs {
                    pos: p.pos,
                    age: p.age,
                    season: p.season.clone(),
                    club_base: club_base(&p.team),
                    club_games: st.games(),
                    club_conceded: st.points_against,
                    status: p.status,
                });
                (v.value, format!("{} {} {:?} age {} apps {} st {} g {} a {}", p.team, p.name, p.pos, p.age, p.season.gp, p.season.starts, p.season.goals, p.season.assists))
            })
            .collect();
        vals.sort_by(|a, b| b.0.total_cmp(&a.0));
        for (v, who) in vals.iter().take(15) {
            println!("  ${v:.1}M {who}");
        }
        println!("  median ${:.1}M · bottom ${:.1}M", vals[vals.len() / 2].0, vals[vals.len() - 1].0);
        assert!(f.teams.len() >= 20);
        assert!(f.players.len() >= 200);
    }
}

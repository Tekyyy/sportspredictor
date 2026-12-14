//! NFL data feed — the oracle's eyes.
//!
//! Pulls ESPN's public JSON endpoints (standings, scoreboard, rosters, depth
//! charts, per-athlete overviews) and condenses them into a `FeedData`
//! value. Every successful full pull is cached to disk so the venue boots
//! offline with the last good data. Nothing user-related is ever sent out.

use crate::valuation::{fantasy_points, Injury, Pos, StatLine};
use anyhow::{anyhow, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

const SITE: &str = "https://site.api.espn.com/apis/site/v2/sports/football/nfl";
/// Polymarket's public market-data API; series 12185 is the NFL game series
const POLY_EVENTS: &str = "https://gamma-api.polymarket.com/events?series_id=12185&closed=false&limit=50";
const STANDINGS: &str = "https://site.api.espn.com/apis/v2/sports/football/nfl/standings";
const COMMON: &str = "https://site.web.api.espn.com/apis/common/v3/sports/football/nfl";
const SEASON_GAMES: f64 = 17.0;
const CONCURRENCY: usize = 8;
/// Kickoff to settled numbers: ESPN's box scores and season lines are final by then.
pub const SETTLE_SECS: i64 = 4 * 3600;

// ---------------------------------------------------------------------------
// data model
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct TeamInfo {
    pub abbr: String,
    pub espn_id: String,
    pub name: String,
    pub short: String,
    pub location: String,
    pub color: String,
    pub alt_color: String,
    pub logo: String,
    /// base valuation, $B (from data/franchises.json)
    pub base: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Standing {
    pub conference: String,
    pub wins: f64,
    pub losses: f64,
    pub ties: f64,
    pub points_for: f64,
    pub points_against: f64,
    pub point_diff: f64,
    pub streak: i32,
    pub seed: Option<u32>,
}

impl Standing {
    pub fn games(&self) -> f64 {
        self.wins + self.losses + self.ties
    }
    pub fn record(&self) -> String {
        if self.ties > 0.0 {
            format!("{}-{}-{}", self.wins, self.losses, self.ties)
        } else {
            format!("{}-{}", self.wins, self.losses)
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct GameSide {
    pub abbr: String,
    pub score: Option<i32>,
    pub record: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Game {
    pub id: String,
    pub ts: i64,
    pub week: i32,
    /// "pre" | "in" | "post"
    pub state: String,
    pub detail: String,
    pub short_detail: String,
    pub home: GameSide,
    pub away: GameSide,
    pub spread_text: Option<String>,
    /// home team's spread (negative = home favoured)
    pub spread_home: Option<f64>,
    pub over_under: Option<f64>,
    pub tv: Option<String>,
    pub venue: Option<String>,
    pub city: Option<String>,
    /// live in-game home win probability, 0..1
    pub home_win_prob: Option<f64>,
    pub situation: Option<String>,
    /// Polymarket moneyline for this game, when one is listed
    pub polymarket: Option<PolyOdds>,
    /// Kalshi moneyline for this game, when one is listed
    pub kalshi: Option<KalshiOdds>,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct KalshiOdds {
    pub event_ticker: String,
    /// last traded (or mid) price of "home team wins", 0..1
    pub home_prob: f64,
    pub away_prob: f64,
    /// soccer: the draw's price (None where a game can't end level)
    #[serde(default)]
    pub draw_prob: Option<f64>,
    pub home_bid: Option<f64>,
    pub home_ask: Option<f64>,
    /// contracts traded on both team markets
    pub volume: f64,
    pub open_interest: f64,
    pub updated_ts: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PolyOdds {
    pub slug: String,
    /// moneyline price of the home team winning, 0..1
    pub home_prob: f64,
    pub away_prob: f64,
    /// soccer: the draw's price
    #[serde(default)]
    pub draw_prob: Option<f64>,
    pub home_bid: Option<f64>,
    pub home_ask: Option<f64>,
    /// total traded volume across all of the event's markets, USD
    pub volume: f64,
    pub moneyline_volume: f64,
    pub liquidity: f64,
    pub updated_ts: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct GameLogEntry {
    pub event_id: String,
    pub ts: i64,
    pub opp: String,
    pub at_vs: String,
    pub result: String,
    pub score: String,
    pub fpts: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlayerInfo {
    pub espn_id: String,
    pub name: String,
    pub team: String,
    pub pos: Pos,
    /// depth-chart slot it was picked from, e.g. "QB1", "WR1", "EDGE"
    pub slot: String,
    pub age: f64,
    pub jersey: String,
    pub headshot: String,
    pub status: Injury,
    pub injury_note: Option<String>,
    pub season: StatLine,
    pub last5: StatLine,
    pub game_log: Vec<GameLogEntry>,
    pub stat_labels: Vec<String>,
    pub stat_values: Vec<String>,
    pub news: Option<String>,
    /// true when picked as a starter by this pull (false = tracked because
    /// a market already exists for them)
    pub starter: bool,
    /// last season's line, carried into a new season (college only; pro leaves it empty)
    #[serde(default)]
    pub prior: Option<StatLine>,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct FeedData {
    pub fetched_ts: i64,
    pub scores_ts: i64,
    pub source: String,
    pub season: i32,
    pub season_type: i32,
    pub week: i32,
    pub teams: Vec<TeamInfo>,
    pub standings: HashMap<String, Standing>,
    pub games: Vec<Game>,
    pub players: Vec<PlayerInfo>,
    /// when the players' overviews (season lines, game logs, news) were last pulled
    #[serde(default)]
    pub overviews_ts: i64,
}

impl FeedData {
    /// When the latest final game's numbers settled (kickoff + 4h). Anything taken from
    /// ESPN that depends on games and was fetched before this is out of date; anything
    /// fetched after it stays good until the next game settles.
    pub fn settled_ts(&self, now: i64) -> i64 {
        self.games.iter().filter(|g| g.state == "post").map(|g| g.ts + SETTLE_SECS).filter(|t| *t <= now).max().unwrap_or(0)
    }

    pub fn team(&self, abbr: &str) -> Option<&TeamInfo> {
        self.teams.iter().find(|t| t.abbr == abbr)
    }

    /// The next not-yet-final game for a team, or the live one.
    pub fn next_game(&self, abbr: &str) -> Option<&Game> {
        self.games
            .iter()
            .filter(|g| g.state != "post" && (g.home.abbr == abbr || g.away.abbr == abbr))
            .min_by_key(|g| g.ts)
    }

    pub fn last_game(&self, abbr: &str) -> Option<&Game> {
        self.games
            .iter()
            .filter(|g| g.state == "post" && (g.home.abbr == abbr || g.away.abbr == abbr))
            .max_by_key(|g| g.ts)
    }

    /// Live win probability of `abbr` if they are playing right now: the
    /// Polymarket moneyline when it is fresh, ESPN's model otherwise.
    pub fn live_win_prob(&self, abbr: &str) -> Option<f64> {
        let g = self.games.iter().find(|g| g.state == "in" && (g.home.abbr == abbr || g.away.abbr == abbr))?;
        let now = crate::util::now_ts();
        let p = g
            .polymarket
            .as_ref()
            .filter(|o| now - o.updated_ts < 300)
            .map(|o| o.home_prob)
            .or(g.home_win_prob)?;
        Some(if g.home.abbr == abbr { p } else { 1.0 - p })
    }

    /// Game-day window: from 3h before kickoff until 1h after the final
    /// whistle (we approximate the end as kickoff + 4h for finished games).
    pub fn in_game_window(&self, abbr: &str, now: i64) -> bool {
        self.games.iter().any(|g| {
            (g.home.abbr == abbr || g.away.abbr == abbr)
                && match g.state.as_str() {
                    "in" => true,
                    "pre" => now >= g.ts - 3 * 3600 && now < g.ts + 4 * 3600,
                    _ => now >= g.ts && now < g.ts + 5 * 3600,
                }
        })
    }

    pub fn load_cache(path: &Path) -> Option<FeedData> {
        let raw = std::fs::read_to_string(path).ok()?;
        let mut f: FeedData = serde_json::from_str(&raw).ok()?;
        f.source = "cache".into();
        f.drop_league_name();
        Some(f)
    }

    /// A cache written before the site stopped naming the league: the same clean-up the
    /// live pull does (no league channel as the game's TV, no league name in notes).
    fn drop_league_name(&mut self) {
        for g in &mut self.games {
            if g.tv.as_deref().is_some_and(crate::util::names_league) {
                g.tv = None;
            }
        }
        for p in &mut self.players {
            for t in [&mut p.news, &mut p.injury_note].into_iter().flatten() {
                if crate::util::names_league(t) {
                    *t = crate::util::no_league(t);
                }
            }
        }
    }

    pub fn save_cache(&self, path: &Path) -> Result<()> {
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec(self)?)?;
        std::fs::rename(&tmp, path)?;
        Ok(())
    }
}

pub fn load_franchises(path: &Path) -> Result<Vec<TeamInfo>> {
    let raw = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let v: Value = serde_json::from_str(&raw)?;
    let teams: Vec<TeamInfo> = serde_json::from_value(v["teams"].clone())?;
    if teams.len() != 32 {
        return Err(anyhow!("expected 32 franchises, found {}", teams.len()));
    }
    Ok(teams)
}

// ---------------------------------------------------------------------------
// http
// ---------------------------------------------------------------------------

#[derive(Clone)]
pub struct Client {
    http: reqwest::Client,
}

impl Client {
    pub fn new() -> Result<Self> {
        let http = reqwest::Client::builder()
            .user_agent("Mozilla/5.0 (compatible; gridiron-perps/0.1)")
            .timeout(Duration::from_secs(20))
            .build()?;
        Ok(Self { http })
    }

    pub async fn get(&self, url: &str) -> Result<Value> {
        let mut last = None;
        for attempt in 0..3 {
            match self.http.get(url).send().await {
                Ok(r) if r.status().is_success() => return Ok(r.json::<Value>().await?),
                Ok(r) => last = Some(anyhow!("{} -> HTTP {}", url, r.status())),
                Err(e) => last = Some(anyhow!("{} -> {}", url, e)),
            }
            tokio::time::sleep(Duration::from_millis(400 * (attempt + 1))).await;
        }
        Err(last.unwrap_or_else(|| anyhow!("request failed")))
    }

    /// Raw bytes (pictures), one attempt: a missing picture is common and not worth retrying.
    pub async fn get_bytes(&self, url: &str) -> Result<axum::body::Bytes> {
        let r = self.http.get(url).send().await?;
        if !r.status().is_success() {
            return Err(anyhow!("{} -> HTTP {}", url, r.status()));
        }
        Ok(r.bytes().await?)
    }

    /// Fetch many URLs with bounded concurrency; failures come back as None.
    pub(crate) async fn get_many(&self, urls: Vec<String>) -> Vec<Option<Value>> {
        let sem = Arc::new(tokio::sync::Semaphore::new(CONCURRENCY));
        let mut set = tokio::task::JoinSet::new();
        for (i, url) in urls.into_iter().enumerate() {
            let me = self.clone();
            let sem = sem.clone();
            set.spawn(async move {
                let _permit = sem.acquire_owned().await.ok();
                (i, me.get(&url).await.ok())
            });
        }
        let mut out: Vec<(usize, Option<Value>)> = Vec::new();
        while let Some(r) = set.join_next().await {
            if let Ok(x) = r {
                out.push(x);
            }
        }
        out.sort_by_key(|(i, _)| *i);
        out.into_iter().map(|(_, v)| v).collect()
    }
}

// ---------------------------------------------------------------------------
// parsing helpers
// ---------------------------------------------------------------------------

pub(crate) fn s(v: &Value) -> String {
    match v {
        Value::String(x) => x.clone(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}

pub(crate) fn num(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(x) => x.replace(',', "").trim().parse::<f64>().ok(),
        _ => None,
    }
}

pub fn parse_ts(raw: &str) -> Option<i64> {
    if let Ok(d) = chrono::DateTime::parse_from_rfc3339(raw) {
        return Some(d.timestamp());
    }
    for fmt in ["%Y-%m-%dT%H:%MZ", "%Y-%m-%dT%H:%M:%SZ"] {
        if let Ok(d) = chrono::NaiveDateTime::parse_from_str(raw, fmt) {
            return Some(d.and_utc().timestamp());
        }
    }
    None
}

fn parse_streak(display: &str) -> i32 {
    let d = display.trim();
    let n: i32 = d.chars().filter(|c| c.is_ascii_digit()).collect::<String>().parse().unwrap_or(0);
    if d.starts_with('L') {
        -n
    } else {
        n
    }
}

fn parse_standings(v: &Value) -> HashMap<String, Standing> {
    let mut out = HashMap::new();
    for conf in v["children"].as_array().into_iter().flatten() {
        let conf_name = s(&conf["abbreviation"]);
        for e in conf["standings"]["entries"].as_array().into_iter().flatten() {
            let abbr = s(&e["team"]["abbreviation"]);
            let mut st = Standing { conference: conf_name.clone(), ..Default::default() };
            for stat in e["stats"].as_array().into_iter().flatten() {
                let name = s(&stat["name"]);
                let val = num(&stat["value"]).or_else(|| num(&stat["displayValue"]));
                match name.as_str() {
                    "wins" => st.wins = val.unwrap_or(0.0),
                    "losses" => st.losses = val.unwrap_or(0.0),
                    "ties" => st.ties = val.unwrap_or(0.0),
                    "pointsFor" => st.points_for = val.unwrap_or(0.0),
                    "pointsAgainst" => st.points_against = val.unwrap_or(0.0),
                    "pointDifferential" => st.point_diff = val.unwrap_or(0.0),
                    "playoffSeed" => st.seed = val.filter(|x| *x >= 1.0).map(|x| x as u32),
                    "streak" => st.streak = parse_streak(&s(&stat["displayValue"])),
                    _ => {}
                }
            }
            if !abbr.is_empty() {
                out.insert(abbr, st);
            }
        }
    }
    out
}

pub fn parse_event(e: &Value, week: i32) -> Option<Game> {
    let c = &e["competitions"][0];
    let mut g = Game {
        id: s(&e["id"]),
        ts: parse_ts(&s(&e["date"]))?,
        week,
        state: s(&e["status"]["type"]["state"]),
        detail: s(&e["status"]["type"]["detail"]),
        short_detail: s(&e["status"]["type"]["shortDetail"]),
        ..Default::default()
    };
    for comp in c["competitors"].as_array()? {
        let side = GameSide {
            abbr: s(&comp["team"]["abbreviation"]),
            score: if g.state == "pre" { None } else { num(&comp["score"]).map(|x| x as i32) },
            record: comp["records"][0]["summary"].as_str().map(str::to_string),
        };
        if comp["homeAway"].as_str() == Some("home") {
            g.home = side;
        } else {
            g.away = side;
        }
    }
    if let Some(o) = c["odds"].as_array().and_then(|a| a.first()) {
        g.spread_text = o["details"].as_str().map(str::to_string);
        g.spread_home = num(&o["spread"]);
        g.over_under = num(&o["overUnder"]);
    }
    // the first network that isn't the league's own channel (the site never names the league)
    g.tv = c["broadcasts"].as_array().into_iter().flatten().flat_map(|b| b["names"].as_array().into_iter().flatten()).filter_map(Value::as_str).find(|n| !crate::util::names_league(n)).map(str::to_string);
    g.venue = c["venue"]["fullName"].as_str().map(str::to_string);
    g.city = c["venue"]["address"]["city"].as_str().map(str::to_string);
    let sit = &c["situation"];
    if !sit.is_null() {
        g.home_win_prob = num(&sit["lastPlay"]["probability"]["homeWinPercentage"]);
        let dd = s(&sit["downDistanceText"]);
        let play = s(&sit["lastPlay"]["text"]);
        let txt = [dd, play].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ");
        if !txt.is_empty() {
            g.situation = Some(txt);
        }
    }
    Some(g)
}

pub(crate) fn parse_scoreboard(v: &Value) -> (i32, i32, i32, Vec<Game>) {
    let week = v["week"]["number"].as_i64().unwrap_or(0) as i32;
    let season = v["season"]["year"].as_i64().unwrap_or(0) as i32;
    let stype = v["season"]["type"].as_i64().unwrap_or(2) as i32;
    let games = v["events"].as_array().into_iter().flatten().filter_map(|e| parse_event(e, week)).collect();
    (season, stype, week, games)
}

/// Map an ESPN stat name onto a StatLine field.
pub(crate) fn apply_stat(line: &mut StatLine, name: &str, val: f64, defensive: bool) {
    match name {
        "passingYards" => line.pass_yds = val,
        "passingTouchdowns" => line.pass_td = val,
        "interceptions" if defensive => line.def_int = val,
        "interceptions" => line.ints = val,
        "rushingYards" => line.rush_yds = val,
        "rushingTouchdowns" => line.rush_td = val,
        "receptions" => line.rec = val,
        "receivingYards" => line.rec_yds = val,
        "receivingTouchdowns" => line.rec_td = val,
        "totalTackles" => line.tackles = val,
        "sacks" if defensive => line.sacks = val,
        "fumblesForced" => line.ff = val,
        "fumblesRecovered" => line.fr = val,
        "passesDefended" => line.pd = val,
        "stuffs" => line.tfl = val,
        _ => {}
    }
}

/// Volume stats used to back out games played from ESPN's 17-game projection.
const VOLUME: &[&str] = &["passingAttempts", "rushingAttempts", "receptions", "receivingTargets", "totalTackles", "soloTackles"];

struct Overview {
    season: StatLine,
    last5: StatLine,
    labels: Vec<String>,
    values: Vec<String>,
    log: Vec<GameLogEntry>,
    news: Option<String>,
}

fn parse_overview(v: &Value, team_gp: f64, pos: Pos) -> Overview {
    let st = &v["statistics"];
    let defensive = pos.is_defense() || s(&st["displayName"]).to_lowercase().contains("defense");
    let names: Vec<String> = st["names"].as_array().into_iter().flatten().map(s).collect();
    let labels: Vec<String> = st["labels"].as_array().into_iter().flatten().map(s).collect();
    let split = |label: &str| -> Option<Vec<f64>> {
        st["splits"].as_array()?.iter().find(|x| x["displayName"].as_str() == Some(label)).map(|x| {
            x["stats"].as_array().into_iter().flatten().map(|y| num(y).unwrap_or(0.0)).collect()
        })
    };
    let regular = split("Regular Season").unwrap_or_default();
    let projected = split("Projected").unwrap_or_default();
    let last5v = split("Last 5 Games").unwrap_or_default();
    let values: Vec<String> = st["splits"]
        .as_array()
        .and_then(|a| a.iter().find(|x| x["displayName"].as_str() == Some("Regular Season")))
        .map(|x| x["stats"].as_array().into_iter().flatten().map(s).collect())
        .unwrap_or_default();

    let mut season = StatLine::default();
    let mut last5 = StatLine::default();
    let mut gp_est: Option<f64> = None;
    let mut best_vol = 0.0;
    for (i, name) in names.iter().enumerate() {
        if let Some(&r) = regular.get(i) {
            apply_stat(&mut season, name, r, defensive);
            if VOLUME.contains(&name.as_str()) && r > best_vol {
                if let Some(&p) = projected.get(i) {
                    if p > 0.0 {
                        best_vol = r;
                        gp_est = Some((SEASON_GAMES * r / p).round());
                    }
                }
            }
        }
        if let Some(&l) = last5v.get(i) {
            apply_stat(&mut last5, name, l, defensive);
        }
    }
    let any_stats = regular.iter().any(|x| *x != 0.0);
    season.gp = match gp_est {
        Some(g) if g > 0.0 => if team_gp > 0.0 { g.min(team_gp) } else { g },
        _ if any_stats => team_gp,
        _ => 0.0,
    };
    last5.gp = if last5v.iter().any(|x| *x != 0.0) { season.gp.min(5.0) } else { 0.0 };

    // per-game fantasy points from the recent game log
    let mut per_event: BTreeMap<String, StatLine> = BTreeMap::new();
    for cat in v["gameLog"]["statistics"].as_array().into_iter().flatten() {
        let cnames: Vec<String> = cat["names"].as_array().into_iter().flatten().map(s).collect();
        let cat_def = defensive || s(&cat["displayName"]).to_lowercase().contains("defense");
        for ev in cat["events"].as_array().into_iter().flatten() {
            let line = per_event.entry(s(&ev["eventId"])).or_default();
            for (i, val) in ev["stats"].as_array().into_iter().flatten().enumerate() {
                if let (Some(n), Some(x)) = (cnames.get(i), num(val)) {
                    // the game log mixes categories; add rather than overwrite
                    let mut tmp = StatLine::default();
                    apply_stat(&mut tmp, n, x, cat_def);
                    add_line(line, &tmp);
                }
            }
        }
    }
    let evmeta = &v["gameLog"]["events"];
    let mut log: Vec<GameLogEntry> = per_event
        .into_iter()
        .map(|(id, line)| {
            let m = &evmeta[&id];
            GameLogEntry {
                ts: parse_ts(&s(&m["gameDate"])).unwrap_or(0),
                opp: s(&m["opponent"]["abbreviation"]),
                at_vs: s(&m["atVs"]),
                result: s(&m["gameResult"]),
                score: s(&m["score"]),
                fpts: (fantasy_points(pos, &line) * 10.0).round() / 10.0,
                event_id: id,
            }
        })
        .collect();
    log.sort_by_key(|g| -g.ts);

    Overview {
        season,
        last5,
        labels,
        values,
        log,
        news: v["rotowire"]["headline"].as_str().map(crate::util::no_league),
    }
}

pub(crate) fn add_line(a: &mut StatLine, b: &StatLine) {
    a.pass_yds += b.pass_yds;
    a.pass_td += b.pass_td;
    a.ints += b.ints;
    a.rush_yds += b.rush_yds;
    a.rush_td += b.rush_td;
    a.rec += b.rec;
    a.rec_yds += b.rec_yds;
    a.rec_td += b.rec_td;
    a.tackles += b.tackles;
    a.sacks += b.sacks;
    a.ff += b.ff;
    a.fr += b.fr;
    a.def_int += b.def_int;
    a.pd += b.pd;
    a.tfl += b.tfl;
}

#[derive(Clone, Debug, Default)]
struct RosterEntry {
    team: String,
    name: String,
    age: f64,
    jersey: String,
    headshot: String,
    injury: Option<String>,
}

fn parse_roster(v: &Value, team: &str, out: &mut HashMap<String, RosterEntry>) {
    for group in v["athletes"].as_array().into_iter().flatten() {
        for a in group["items"].as_array().into_iter().flatten() {
            let id = s(&a["id"]);
            if id.is_empty() {
                continue;
            }
            out.insert(
                id.clone(),
                RosterEntry {
                    team: team.to_string(),
                    name: s(&a["fullName"]),
                    age: num(&a["age"]).unwrap_or(27.0),
                    jersey: s(&a["jersey"]),
                    headshot: a["headshot"]["href"].as_str().map(str::to_string).unwrap_or_else(|| {
                        format!("https://a.espncdn.com/i/headshots/nfl/players/full/{id}.png")
                    }),
                    injury: a["injuries"][0]["status"].as_str().map(str::to_string),
                },
            );
        }
    }
}

#[derive(Clone, Debug)]
struct Candidate {
    id: String,
    team: String,
    pos: Pos,
    slot: String,
    injury_note: Option<String>,
    injury_status: Option<String>,
}

fn parse_depth(v: &Value, team: &str) -> Vec<Candidate> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    // every starter with box-score stats. In a 3-4 the outside linebackers
    // are the edge rushers and the ends + nose tackle play inside.
    const OFFENSE: &[(&str, Pos, &str)] = &[
        ("qb", Pos::QB, "QB1"),
        ("rb", Pos::RB, "RB1"),
        ("wr1", Pos::WR, "WR1"),
        ("wr2", Pos::WR, "WR2"),
        ("wr3", Pos::WR, "WR3"),
        ("wr", Pos::WR, "WR"),
        ("te", Pos::TE, "TE1"),
    ];
    const DEF_43: &[(&str, Pos, &str)] = &[
        ("lde", Pos::EDGE, "EDGE"),
        ("rde", Pos::EDGE, "EDGE"),
        ("ldt", Pos::DL, "DT"),
        ("rdt", Pos::DL, "DT"),
        ("nt", Pos::DL, "NT"),
        ("wlb", Pos::LB, "WLB"),
        ("mlb", Pos::LB, "MLB"),
        ("slb", Pos::LB, "SLB"),
        ("lcb", Pos::CB, "CB"),
        ("rcb", Pos::CB, "CB"),
        ("ss", Pos::S, "SS"),
        ("fs", Pos::S, "FS"),
    ];
    const DEF_34: &[(&str, Pos, &str)] = &[
        ("wlb", Pos::EDGE, "OLB"),
        ("slb", Pos::EDGE, "OLB"),
        ("lolb", Pos::EDGE, "OLB"),
        ("rolb", Pos::EDGE, "OLB"),
        ("lde", Pos::DL, "DE"),
        ("rde", Pos::DL, "DE"),
        ("nt", Pos::DL, "NT"),
        ("lilb", Pos::LB, "ILB"),
        ("rilb", Pos::LB, "ILB"),
        ("lcb", Pos::CB, "CB"),
        ("rcb", Pos::CB, "CB"),
        ("ss", Pos::S, "SS"),
        ("fs", Pos::S, "FS"),
    ];
    for formation in v["depthchart"].as_array().into_iter().flatten() {
        let name = s(&formation["name"]);
        let wanted: &[(&str, Pos, &str)] = if name.contains("3-4") {
            DEF_34
        } else if name.contains("4-3") || name.contains(" D") {
            DEF_43
        } else if name.to_lowercase().contains("special") {
            &[]
        } else {
            OFFENSE
        };
        for (key, pos, slot) in wanted {
            let a = &formation["positions"][*key]["athletes"][0];
            let id = s(&a["id"]);
            if id.is_empty() || !seen.insert(id.clone()) {
                continue;
            }
            out.push(Candidate {
                id,
                team: team.to_string(),
                pos: *pos,
                slot: slot.to_string(),
                injury_status: a["injuries"][0]["status"].as_str().map(str::to_string),
                injury_note: a["injuries"][0]["shortComment"].as_str().map(crate::util::no_league),
            });
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Polymarket game odds
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct PolyEvent {
    slug: String,
    start_ts: i64,
    outcomes: [String; 2],
    prices: [f64; 2],
    /// best bid / ask of the first outcome's token
    bid: Option<f64>,
    ask: Option<f64>,
    volume: f64,
    ml_volume: f64,
    liquidity: f64,
}

fn json_list(v: &Value) -> Vec<String> {
    // Polymarket encodes these lists as JSON strings: "[\"Colts\", \"Texans\"]"
    match v {
        Value::String(raw) => serde_json::from_str::<Vec<Value>>(raw).unwrap_or_default().iter().map(s).collect(),
        Value::Array(a) => a.iter().map(s).collect(),
        _ => vec![],
    }
}

pub(crate) fn parse_poly_events(v: &Value) -> Vec<PolyEvent> {
    let mut out = Vec::new();
    for e in v.as_array().into_iter().flatten() {
        let Some(ml) = e["markets"].as_array().and_then(|ms| ms.iter().find(|m| m["sportsMarketType"].as_str() == Some("moneyline"))) else { continue };
        let outcomes = json_list(&ml["outcomes"]);
        let prices: Vec<f64> = json_list(&ml["outcomePrices"]).iter().filter_map(|p| p.parse().ok()).collect();
        if outcomes.len() != 2 || prices.len() != 2 {
            continue;
        }
        let Some(start_ts) = parse_ts(&s(&e["startTime"])).or_else(|| parse_ts(&s(&ml["gameStartTime"]).replace(' ', "T").replace("+00", "Z"))) else { continue };
        out.push(PolyEvent {
            slug: s(&e["slug"]),
            start_ts,
            outcomes: [outcomes[0].clone(), outcomes[1].clone()],
            prices: [prices[0], prices[1]],
            bid: num(&ml["bestBid"]),
            ask: num(&ml["bestAsk"]),
            volume: num(&e["volume"]).unwrap_or(0.0),
            ml_volume: num(&ml["volumeNum"]).or_else(|| num(&ml["volume"])).unwrap_or(0.0),
            liquidity: num(&e["liquidity"]).unwrap_or(0.0),
        });
    }
    out
}

/// Every open NFL game event on Polymarket (paged 50 at a time).
pub async fn fetch_polymarket(client: &Client) -> Result<Vec<PolyEvent>> {
    fetch_polymarket_url(client, POLY_EVENTS).await
}

/// Every open game event of another Polymarket series (college: 10002).
pub async fn fetch_polymarket_series(client: &Client, series_id: u32) -> Result<Vec<PolyEvent>> {
    fetch_polymarket_url(client, &format!("https://gamma-api.polymarket.com/events?series_id={series_id}&closed=false&limit=50")).await
}

async fn fetch_polymarket_url(client: &Client, base: &str) -> Result<Vec<PolyEvent>> {
    let mut out = Vec::new();
    for page in 0..6 {
        let v = client.get(&format!("{base}&offset={}", page * 50)).await?;
        let n = v.as_array().map(|a| a.len()).unwrap_or(0);
        out.extend(parse_poly_events(&v));
        if n < 50 {
            break;
        }
    }
    Ok(out)
}

/// Pin Polymarket odds onto the ESPN schedule, matching on kickoff time and
/// team nicknames. Games that just dropped off Polymarket's open list keep
/// their last odds.
pub fn attach_polymarket(games: &mut [Game], prev: &[Game], events: Option<&[PolyEvent]>, teams: &[TeamInfo]) {
    for g in games.iter_mut() {
        if g.polymarket.is_none() {
            g.polymarket = prev.iter().find(|p| p.id == g.id).and_then(|p| p.polymarket.clone());
        }
    }
    let Some(events) = events else { return };
    let by_nick: HashMap<String, &str> = teams.iter().map(|t| (t.short.to_lowercase(), t.abbr.as_str())).collect();
    let now = crate::util::now_ts();
    for e in events {
        let (Some(a0), Some(a1)) = (by_nick.get(&e.outcomes[0].to_lowercase()), by_nick.get(&e.outcomes[1].to_lowercase())) else { continue };
        for g in games.iter_mut() {
            let teams_match = (g.home.abbr == *a0 && g.away.abbr == *a1) || (g.home.abbr == *a1 && g.away.abbr == *a0);
            if !teams_match || (g.ts - e.start_ts).abs() > 12 * 3600 {
                continue;
            }
            let home_first = g.home.abbr == *a0;
            let (hp, ap) = if home_first { (e.prices[0], e.prices[1]) } else { (e.prices[1], e.prices[0]) };
            let (hb, ha) = if home_first { (e.bid, e.ask) } else { (e.ask.map(|a| 1.0 - a), e.bid.map(|b| 1.0 - b)) };
            g.polymarket = Some(PolyOdds {
                slug: e.slug.clone(),
                home_prob: hp,
                away_prob: ap,
                draw_prob: None,
                home_bid: hb,
                home_ask: ha,
                volume: e.volume,
                moneyline_volume: e.ml_volume,
                liquidity: e.liquidity,
                updated_ts: now,
            });
        }
    }
}

// ---------------------------------------------------------------------------
// Kalshi game odds
// ---------------------------------------------------------------------------

pub const KALSHI: &str = "https://api.elections.kalshi.com/trade-api/v2";

/// Kalshi team codes differ from ESPN's in a couple of places.
pub fn kalshi_to_espn(code: &str) -> &str {
    match code {
        "JAC" => "JAX",
        "WAS" => "WSH",
        "LA" => "LAR",
        other => other,
    }
}

pub fn espn_to_kalshi(abbr: &str) -> &str {
    match abbr {
        "JAX" => "JAC",
        "WSH" => "WAS",
        other => other,
    }
}

/// A Kalshi binary market's probability: last trade, else bid/ask mid.
pub fn kalshi_prob(m: &Value) -> Option<f64> {
    let bid = num(&m["yes_bid_dollars"]);
    let ask = num(&m["yes_ask_dollars"]);
    num(&m["last_price_dollars"]).filter(|p| *p > 0.0).or(match (bid, ask) {
        (Some(b), Some(a)) if a > 0.0 => Some((b + a) / 2.0),
        _ => None,
    })
}

#[derive(Clone, Debug)]
pub struct KalshiEvent {
    ticker: String,
    occurs_ts: i64,
    /// (ESPN abbr, prob, bid, ask, volume, open interest)
    sides: Vec<(String, f64, Option<f64>, Option<f64>, f64, f64)>,
}

fn parse_kalshi_events(v: &Value) -> Vec<KalshiEvent> {
    let mut out = Vec::new();
    for e in v["events"].as_array().into_iter().flatten() {
        let mut ev = KalshiEvent { ticker: s(&e["event_ticker"]), occurs_ts: 0, sides: vec![] };
        for m in e["markets"].as_array().into_iter().flatten() {
            let ticker = s(&m["ticker"]);
            let Some(code) = ticker.rsplit('-').next() else { continue };
            let Some(p) = kalshi_prob(m) else { continue };
            ev.occurs_ts = parse_ts(&s(&m["occurrence_datetime"])).or_else(|| parse_ts(&s(&m["expected_expiration_time"]))).unwrap_or(0);
            ev.sides.push((
                kalshi_to_espn(code).to_string(),
                p,
                num(&m["yes_bid_dollars"]),
                num(&m["yes_ask_dollars"]),
                num(&m["volume_fp"]).unwrap_or(0.0),
                num(&m["open_interest_fp"]).unwrap_or(0.0),
            ));
        }
        if ev.sides.len() == 2 {
            out.push(ev);
        }
    }
    out
}

pub async fn fetch_kalshi(client: &Client) -> Result<Vec<KalshiEvent>> {
    let v = client.get(&format!("{KALSHI}/events?series_ticker=KXNFLGAME&status=open&with_nested_markets=true&limit=100")).await?;
    Ok(parse_kalshi_events(&v))
}

pub fn attach_kalshi(games: &mut [Game], prev: &[Game], events: Option<&[KalshiEvent]>) {
    for g in games.iter_mut() {
        if g.kalshi.is_none() {
            g.kalshi = prev.iter().find(|p| p.id == g.id).and_then(|p| p.kalshi.clone());
        }
    }
    let Some(events) = events else { return };
    let now = crate::util::now_ts();
    for e in events {
        for g in games.iter_mut() {
            let home = e.sides.iter().find(|s| s.0 == g.home.abbr);
            let away = e.sides.iter().find(|s| s.0 == g.away.abbr);
            let (Some(h), Some(a)) = (home, away) else { continue };
            // Kalshi times the market off the expected end of the game
            if e.occurs_ts != 0 && (e.occurs_ts - (g.ts + 3 * 3600)).abs() > 18 * 3600 {
                continue;
            }
            g.kalshi = Some(KalshiOdds {
                event_ticker: e.ticker.clone(),
                home_prob: h.1,
                away_prob: a.1,
                draw_prob: None,
                home_bid: h.2,
                home_ask: h.3,
                volume: h.4 + a.4,
                open_interest: h.5 + a.5,
                updated_ts: now,
            });
        }
    }
}

// ---------------------------------------------------------------------------
// refreshes
// ---------------------------------------------------------------------------

/// Current-week scoreboard (plus next week): cheap, run every minute.
pub async fn refresh_scores(client: &Client, prev: &FeedData) -> Result<FeedData> {
    let cur = client.get(&format!("{SITE}/scoreboard")).await?;
    let (season, stype, week, games) = parse_scoreboard(&cur);
    let next = client
        .get(&format!("{SITE}/scoreboard?seasontype={stype}&week={}&dates={season}", week + 1))
        .await
        .ok()
        .map(|v| parse_scoreboard(&v).3)
        .unwrap_or_default();
    let (poly, kal) = tokio::join!(fetch_polymarket(client), fetch_kalshi(client));
    let mut f = prev.clone();
    merge_games(&mut f.games, games.into_iter().chain(next));
    attach_polymarket(&mut f.games, &prev.games, poly.ok().as_deref(), &prev.teams);
    attach_kalshi(&mut f.games, &prev.games, kal.ok().as_deref());
    f.season = season;
    f.season_type = stype;
    f.week = week;
    f.scores_ts = crate::util::now_ts();
    f.source = "espn".into();
    Ok(f)
}

pub(crate) fn merge_games(into: &mut Vec<Game>, fresh: impl IntoIterator<Item = Game>) {
    let mut by_id: BTreeMap<String, Game> = into.drain(..).map(|g| (g.id.clone(), g)).collect();
    for g in fresh {
        by_id.insert(g.id.clone(), g);
    }
    let mut v: Vec<Game> = by_id.into_values().collect();
    v.sort_by_key(|g| g.ts);
    *into = v;
}

/// Weeks already on file with every game final: their scoreboards can't change.
fn settled_weeks(prev: &FeedData, season: i32, stype: i32) -> HashSet<i32> {
    if prev.season != season || prev.season_type != stype {
        return HashSet::new();
    }
    let mut weeks: BTreeMap<i32, bool> = BTreeMap::new();
    for g in &prev.games {
        *weeks.entry(g.week).or_insert(true) &= g.state == "post";
    }
    weeks.into_iter().filter(|(_, done)| *done).map(|(w, _)| w).collect()
}

/// Everything: standings, season schedule, rosters, depth charts and stats
/// for the starters plus every already-listed player (`tracked`). With
/// `overviews` off, players already on file keep their season lines, game logs
/// and news, and only new players' overviews are pulled.
pub async fn refresh_full(client: &Client, teams: Vec<TeamInfo>, prev: &FeedData, tracked: &HashSet<String>, overviews: bool) -> Result<FeedData> {
    let standings = parse_standings(&client.get(STANDINGS).await?);
    if standings.len() < 30 {
        return Err(anyhow!("standings payload looked wrong ({} teams)", standings.len()));
    }

    // schedule: every week so far plus two ahead, less the weeks already final
    let cur = client.get(&format!("{SITE}/scoreboard")).await?;
    let (season, stype, week, cur_games) = parse_scoreboard(&cur);
    let done = settled_weeks(prev, season, stype);
    let weeks: Vec<i32> = (1..=(week + 2).min(18)).filter(|w| *w != week && !done.contains(w)).collect();
    let urls = weeks
        .iter()
        .map(|w| format!("{SITE}/scoreboard?seasontype={stype}&week={w}&dates={season}"))
        .collect();
    let mut games = prev.games.clone();
    merge_games(&mut games, cur_games);
    for (w, v) in weeks.iter().zip(client.get_many(urls).await) {
        if let Some(v) = v {
            let gs: Vec<Game> = v["events"].as_array().into_iter().flatten().filter_map(|e| parse_event(e, *w)).collect();
            merge_games(&mut games, gs);
        }
    }
    let (poly, kal) = tokio::join!(fetch_polymarket(client), fetch_kalshi(client));
    attach_polymarket(&mut games, &prev.games, poly.ok().as_deref(), &teams);
    attach_kalshi(&mut games, &prev.games, kal.ok().as_deref());

    // rosters + depth charts
    let roster_urls = teams.iter().map(|t| format!("{SITE}/teams/{}/roster", t.espn_id)).collect();
    let depth_urls = teams.iter().map(|t| format!("{SITE}/teams/{}/depthcharts", t.espn_id)).collect();
    let (rosters, depths) = tokio::join!(client.get_many(roster_urls), client.get_many(depth_urls));
    let mut roster: HashMap<String, RosterEntry> = HashMap::new();
    let mut candidates: Vec<Candidate> = Vec::new();
    for (t, (r, d)) in teams.iter().zip(rosters.into_iter().zip(depths)) {
        if let Some(r) = r {
            parse_roster(&r, &t.abbr, &mut roster);
        }
        if let Some(d) = d {
            candidates.extend(parse_depth(&d, &t.abbr));
        }
    }
    if candidates.len() < 100 {
        return Err(anyhow!("depth charts looked wrong ({} candidates)", candidates.len()));
    }
    // already-listed players we must keep tracking, wherever they play now
    let known: HashSet<String> = candidates.iter().map(|c| c.id.clone()).collect();
    for id in tracked {
        if known.contains(id) {
            continue;
        }
        let prev_p = prev.players.iter().find(|p| &p.espn_id == id);
        let (team, pos) = match (roster.get(id), prev_p) {
            (Some(r), Some(p)) => (r.team.clone(), p.pos),
            (None, Some(p)) => (p.team.clone(), p.pos),
            _ => continue,
        };
        candidates.push(Candidate { id: id.clone(), team, pos, slot: "—".into(), injury_note: None, injury_status: None });
    }

    // overviews: everyone's when asked, otherwise only players not on file yet
    let on_file: HashMap<&str, &PlayerInfo> = if overviews { HashMap::new() } else { prev.players.iter().map(|p| (p.espn_id.as_str(), p)).collect() };
    let fetch: Vec<usize> = (0..candidates.len()).filter(|i| !on_file.contains_key(candidates[*i].id.as_str())).collect();
    let ov_urls = fetch.iter().map(|i| format!("{COMMON}/athletes/{}/overview", candidates[*i].id)).collect();
    let mut fetched: HashMap<usize, Value> = fetch.into_iter().zip(client.get_many(ov_urls).await).filter_map(|(i, v)| Some((i, v?))).collect();

    let mut picked: Vec<PlayerInfo> = Vec::new();
    for (i, c) in candidates.iter().enumerate() {
        let team_gp = standings.get(&c.team).map(|s| s.games()).unwrap_or(0.0);
        let o = match (fetched.remove(&i), on_file.get(c.id.as_str())) {
            (Some(ov), _) => parse_overview(&ov, team_gp, c.pos),
            (None, Some(p)) => Overview {
                season: p.season.clone(),
                last5: p.last5.clone(),
                labels: p.stat_labels.clone(),
                values: p.stat_values.clone(),
                log: p.game_log.clone(),
                news: p.news.clone(),
            },
            (None, None) => continue,
        };
        let r = roster.get(&c.id).cloned().unwrap_or_default();
        let status_raw = c.injury_status.clone().or(r.injury.clone()).unwrap_or_default();
        picked.push(PlayerInfo {
            espn_id: c.id.clone(),
            name: if r.name.is_empty() { prev.players.iter().find(|p| p.espn_id == c.id).map(|p| p.name.clone()).unwrap_or_default() } else { r.name.clone() },
            team: if r.team.is_empty() { c.team.clone() } else { r.team.clone() },
            pos: c.pos,
            slot: c.slot.clone(),
            age: if r.age > 0.0 { r.age } else { 27.0 },
            jersey: r.jersey.clone(),
            headshot: if r.headshot.is_empty() { format!("https://a.espncdn.com/i/headshots/nfl/players/full/{}.png", c.id) } else { r.headshot.clone() },
            status: Injury::parse(&status_raw),
            injury_note: c.injury_note.clone(),
            season: o.season,
            last5: o.last5,
            game_log: o.log,
            stat_labels: o.labels,
            stat_values: o.values,
            news: o.news,
            starter: c.slot != "—",
            prior: None,
        });
    }

    // every starter gets a market (and anyone already listed keeps theirs)
    let players: Vec<PlayerInfo> = picked;

    Ok(FeedData {
        fetched_ts: crate::util::now_ts(),
        scores_ts: crate::util::now_ts(),
        source: "espn".into(),
        season,
        season_type: stype,
        week,
        teams,
        standings,
        games,
        players,
        overviews_ts: if overviews { crate::util::now_ts() } else { prev.overviews_ts },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streak_parsing() {
        assert_eq!(parse_streak("W5"), 5);
        assert_eq!(parse_streak("L2"), -2);
        assert_eq!(parse_streak("-"), 0);
    }

    #[test]
    fn timestamp_formats() {
        assert_eq!(parse_ts("2026-11-20T01:15Z"), Some(1795137300));
        assert!(parse_ts("2026-11-15T18:00:00.000+00:00").is_some());
    }

    #[test]
    fn polymarket_odds_attach_to_the_right_game() {
        let v: Value = serde_json::json!([{
            "slug": "nfl-ind-hou-2026-11-20", "startTime": "2026-11-20T01:15:00Z", "volume": 55810.3, "liquidity": 1601089.1,
            "markets": [
                { "sportsMarketType": "spreads", "outcomes": "[\"Colts\", \"Texans\"]", "outcomePrices": "[\"0.1\", \"0.9\"]" },
                { "sportsMarketType": "moneyline", "outcomes": "[\"Colts\", \"Texans\"]", "outcomePrices": "[\"0.155\", \"0.845\"]",
                  "bestBid": 0.15, "bestAsk": 0.16, "volumeNum": 28319.1 }
            ]
        }]);
        let events = parse_poly_events(&v);
        assert_eq!(events.len(), 1);
        let teams = vec![
            TeamInfo { abbr: "IND".into(), short: "Colts".into(), ..Default::default() },
            TeamInfo { abbr: "HOU".into(), short: "Texans".into(), ..Default::default() },
        ];
        let mut games = vec![Game {
            id: "1".into(),
            ts: 1795137300,
            home: GameSide { abbr: "HOU".into(), ..Default::default() },
            away: GameSide { abbr: "IND".into(), ..Default::default() },
            ..Default::default()
        }];
        attach_polymarket(&mut games, &[], Some(&events), &teams);
        let o = games[0].polymarket.as_ref().unwrap();
        assert!((o.home_prob - 0.845).abs() < 1e-9);
        assert!((o.away_prob - 0.155).abs() < 1e-9);
        // the first outcome is the away team, so the home bid/ask mirror it
        assert!((o.home_bid.unwrap() - 0.84).abs() < 1e-9);
        assert!((o.home_ask.unwrap() - 0.85).abs() < 1e-9);
        assert!((o.volume - 55810.3).abs() < 1e-6);
    }

    fn game_at(id: &str, week: i32, ts: i64, state: &str) -> Game {
        Game { id: id.into(), week, ts, state: state.into(), ..Default::default() }
    }

    #[test]
    fn numbers_settle_four_hours_after_kickoff() {
        let now = 1_000_000;
        let mut f = FeedData { games: vec![game_at("a", 1, now - 10 * 3600, "post"), game_at("b", 2, now - 3 * 3600, "post"), game_at("c", 3, now + 3600, "pre")], ..Default::default() };
        // b ended but hasn't settled yet, so a's settle time stands
        assert_eq!(f.settled_ts(now), now - 6 * 3600);
        // an hour later b has settled too
        assert_eq!(f.settled_ts(now + 3600), now + 3600);
        f.games.clear();
        assert_eq!(f.settled_ts(now), 0);
    }

    #[test]
    fn only_finished_weeks_are_skipped() {
        let prev = FeedData {
            season: 2026,
            season_type: 2,
            games: vec![game_at("a", 1, 0, "post"), game_at("b", 1, 0, "post"), game_at("c", 2, 0, "post"), game_at("d", 2, 0, "pre")],
            ..Default::default()
        };
        assert_eq!(settled_weeks(&prev, 2026, 2), HashSet::from([1]));
        // a new season or season type starts from scratch
        assert!(settled_weeks(&prev, 2026, 3).is_empty());
        assert!(settled_weeks(&prev, 2027, 2).is_empty());
    }

    #[test]
    fn event_parsing() {
        let e: Value = serde_json::json!({
            "id": "1", "date": "2026-11-20T01:15Z",
            "status": {"type": {"state": "pre", "detail": "Thu 8:15 PM", "shortDetail": "11/19"}},
            "competitions": [{
                "competitors": [
                    {"homeAway": "home", "team": {"abbreviation": "HOU"}, "score": "0", "records": [{"summary": "3-6"}]},
                    {"homeAway": "away", "team": {"abbreviation": "IND"}, "score": "0"}
                ],
                "odds": [{"details": "HOU -12.5", "spread": -12.5, "overUnder": 44.5}],
                "broadcasts": [{"names": ["Prime Video"]}],
                "venue": {"fullName": "NRG", "address": {"city": "Houston"}}
            }]
        });
        let g = parse_event(&e, 11).unwrap();
        assert_eq!(g.home.abbr, "HOU");
        assert_eq!(g.away.abbr, "IND");
        assert_eq!(g.home.score, None);
        assert_eq!(g.spread_home, Some(-12.5));
        assert_eq!(g.tv.as_deref(), Some("Prime Video"));
    }
}

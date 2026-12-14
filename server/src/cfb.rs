//! College football: the 68 schools of the four biggest conferences plus Notre Dame, their
//! starting quarterbacks, running backs and receivers, stats, games and odds.
//!
//! Everything lands in the pro feed's own shapes (FeedData, TeamInfo, Standing, Game,
//! PlayerInfo) so the exchange and the API treat both leagues alike. A school's conference
//! rides on its Standing.

use crate::feed::{self, add_line, apply_stat, merge_games, num, parse_scoreboard, parse_ts, s, Client, FeedData, Game, GameLogEntry, KalshiOdds, PlayerInfo, Standing, TeamInfo, KALSHI};
use crate::valuation::{fantasy_points, Injury, Pos, StatLine};
use anyhow::{anyhow, Result};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};

/// (conference, ESPN standings group)
pub const CONFERENCES: [(&str, u32); 4] = [("SEC", 8), ("Big Ten", 5), ("Big 12", 4), ("ACC", 1)];
/// Notre Dame plays as an independent
pub const NOTRE_DAME: &str = "87";
pub const NOTRE_DAME_CONFERENCE: &str = "Notre Dame";
/// Polymarket's college football series (game events appear here when listed)
pub const POLY_SERIES: u32 = 10002;
const KALSHI_SERIES: &str = "KXNCAAFGAME";

const SITE: &str = "https://site.api.espn.com/apis/site/v2/sports/football/college-football";
const STANDINGS: &str = "https://site.api.espn.com/apis/v2/sports/football/college-football/standings";
const CORE: &str = "https://sports.core.api.espn.com/v2/sports/football/leagues/college-football";
pub const COMMON: &str = "https://site.web.api.espn.com/apis/common/v3/sports/football/college-football";

/// Last season's line only matters while a player has fewer games than this this season.
const PRIOR_GAMES: f64 = 4.0;

// ---------------------------------------------------------------------------
// parsing (pure)
// ---------------------------------------------------------------------------

/// The ESPN team ids in one conference's standings.
pub fn parse_conference_ids(standings: &Value) -> Vec<String> {
    let mut entries: Vec<&Value> = standings["standings"]["entries"].as_array().into_iter().flatten().collect();
    for child in standings["children"].as_array().into_iter().flatten() {
        entries.extend(child["standings"]["entries"].as_array().into_iter().flatten());
    }
    let mut ids: Vec<String> = entries.iter().map(|e| s(&e["team"]["id"])).filter(|id| !id.is_empty()).collect();
    ids.dedup();
    ids
}

/// "9-1" (or "9-1-0") into a Standing for `conference`.
pub fn record_standing(record: &str, conference: &str) -> Standing {
    let parts: Vec<f64> = record.split('-').filter_map(|p| p.trim().parse::<f64>().ok()).collect();
    Standing {
        conference: conference.to_string(),
        wins: parts.first().copied().unwrap_or(0.0),
        losses: parts.get(1).copied().unwrap_or(0.0),
        ties: parts.get(2).copied().unwrap_or(0.0),
        ..Default::default()
    }
}

/// The school, from a roster response's "team".
pub fn parse_roster_team(roster: &Value) -> Option<(TeamInfo, String)> {
    let t = &roster["team"];
    let abbr = s(&t["abbreviation"]);
    if abbr.is_empty() {
        return None;
    }
    let hex = |v: &Value| {
        let c = s(v);
        if c.is_empty() { String::new() } else { format!("#{}", c.trim_start_matches('#')) }
    };
    let info = TeamInfo {
        abbr,
        espn_id: s(&t["id"]),
        name: s(&t["displayName"]),
        // people call a college team by its school: "Alabama", not "Crimson Tide"
        short: s(&t["location"]),
        location: s(&t["location"]),
        color: hex(&t["color"]),
        alt_color: hex(&t["alternateColor"]),
        logo: s(&t["logo"]),
        base: 0.0,
    };
    Some((info, s(&t["recordSummary"])))
}

#[derive(Clone, Debug)]
pub struct RosterPlayer {
    pub espn_id: String,
    pub name: String,
    /// the roster's own position code: "QB", "RB", "WR", "TE", "OL", …
    pub position: String,
    pub jersey: String,
    pub headshot: String,
    pub status: Injury,
}

/// Every player on a roster, with his injury status: the roster's own status, else his
/// latest injury report.
pub fn parse_roster_players(roster: &Value) -> Vec<RosterPlayer> {
    let mut out = Vec::new();
    for group in roster["athletes"].as_array().into_iter().flatten() {
        for a in group["items"].as_array().into_iter().flatten() {
            let id = s(&a["id"]);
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
            out.push(RosterPlayer {
                espn_id: id,
                name: s(&a["fullName"]),
                position: s(&a["position"]["abbreviation"]),
                jersey: s(&a["jersey"]),
                headshot: s(&a["headshot"]["href"]),
                status,
            });
        }
    }
    out
}

/// The positions we list, from a roster code.
pub fn listed_pos(code: &str) -> Option<Pos> {
    match code {
        "QB" => Some(Pos::QB),
        "RB" => Some(Pos::RB),
        "WR" => Some(Pos::WR),
        "TE" => Some(Pos::TE),
        _ => None,
    }
}

fn athlete_id(leader: &Value) -> String {
    let r = s(&leader["athlete"]["$ref"]);
    r.split("/athletes/").nth(1).map(|x| x.split('?').next().unwrap_or("").to_string()).unwrap_or_default()
}

/// A school's starters by this season's yards: the leading passer (QB1), the top two rushers
/// (RB1, RB2) and the top three receivers (REC1–REC3, wide receivers or tight ends). A player
/// fills one slot only; positions come from the roster.
pub fn pick_starters(leaders: &Value, positions: &HashMap<String, Pos>) -> Vec<(String, String)> {
    let list = |name: &str| -> Vec<String> {
        leaders["categories"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|c| c["name"].as_str() == Some(name))
            .and_then(|c| c["leaders"].as_array())
            .map(|ls| ls.iter().filter(|l| num(&l["value"]).unwrap_or(0.0) > 0.0).map(athlete_id).filter(|id| !id.is_empty()).collect())
            .unwrap_or_default()
    };
    let mut taken: HashSet<String> = HashSet::new();
    let mut out = Vec::new();
    let mut fill = |ids: Vec<String>, ok: &dyn Fn(Pos) -> bool, slots: &[&str]| {
        let mut n = 0;
        for id in ids {
            if n >= slots.len() {
                break;
            }
            let Some(&p) = positions.get(&id) else { continue };
            if ok(p) && taken.insert(id.clone()) {
                out.push((id, slots[n].to_string()));
                n += 1;
            }
        }
    };
    fill(list("passingYards"), &|p| p == Pos::QB, &["QB1"]);
    fill(list("rushingYards"), &|p| p == Pos::RB, &["RB1", "RB2"]);
    fill(list("receivingYards"), &|p| matches!(p, Pos::WR | Pos::TE), &["REC1", "REC2", "REC3"]);
    out
}

/// A season's game log: the season line (games played = games logged), the last five games,
/// and each game's fantasy points, newest first.
pub struct GameLog {
    pub season: StatLine,
    pub last5: StatLine,
    pub log: Vec<GameLogEntry>,
}

pub fn parse_gamelog(v: &Value, pos: Pos) -> GameLog {
    let names: Vec<String> = v["names"].as_array().into_iter().flatten().map(s).collect();
    let mut per_event: BTreeMap<String, StatLine> = BTreeMap::new();
    for st in v["seasonTypes"].as_array().into_iter().flatten() {
        for cat in st["categories"].as_array().into_iter().flatten() {
            for ev in cat["events"].as_array().into_iter().flatten() {
                let line = per_event.entry(s(&ev["eventId"])).or_default();
                for (i, val) in ev["stats"].as_array().into_iter().flatten().enumerate() {
                    if let (Some(n), Some(x)) = (names.get(i), num(val)) {
                        let mut tmp = StatLine::default();
                        apply_stat(&mut tmp, n, x, false);
                        add_line(line, &tmp);
                    }
                }
            }
        }
    }
    let meta = &v["events"];
    let mut games: Vec<(i64, GameLogEntry, StatLine)> = per_event
        .into_iter()
        .map(|(id, line)| {
            let m = &meta[&id];
            let ts = parse_ts(&s(&m["gameDate"])).unwrap_or(0);
            let entry = GameLogEntry {
                ts,
                opp: s(&m["opponent"]["abbreviation"]),
                at_vs: s(&m["atVs"]),
                result: s(&m["gameResult"]),
                score: s(&m["score"]),
                fpts: (fantasy_points(pos, &line) * 10.0).round() / 10.0,
                event_id: id,
            };
            (ts, entry, line)
        })
        .collect();
    games.sort_by_key(|g| -g.0);
    let mut season = StatLine::default();
    let mut last5 = StatLine::default();
    for (i, (_, _, line)) in games.iter().enumerate() {
        add_line(&mut season, line);
        if i < 5 {
            add_line(&mut last5, line);
        }
    }
    season.gp = games.len() as f64;
    last5.gp = games.len().min(5) as f64;
    GameLog { season, last5, log: games.into_iter().map(|g| g.1).collect() }
}

/// "Iowa St." and "Iowa State" alike: lowercase, "st." → "state", letters and digits only.
pub fn norm_school(name: &str) -> String {
    let lower = name.to_lowercase();
    let words: Vec<String> = lower.split_whitespace().map(|w| if w == "st." || w == "st" { "state".to_string() } else { w.to_string() }).collect();
    words.join("").chars().filter(|c| c.is_ascii_alphanumeric()).collect()
}

/// A roster counts only with at least this many players; a college roster carries about 100.
pub const MIN_ROSTER: usize = 40;
/// Fewer schools than this means a conference list came back short (68 today).
const MIN_SCHOOLS: usize = 60;

/// True only for a complete pull — a market closes for good on the strength of it:
/// every school's roster came back with a real roster (`athletes`, None = failed), at least
/// MIN_SCHOOLS of them, and no fewer than the last pull found this same season.
pub fn pull_complete(athletes: &[Option<usize>], schools_before: usize, same_season: bool) -> bool {
    let n = athletes.len();
    n >= MIN_SCHOOLS && athletes.iter().all(|a| a.is_some_and(|k| k >= MIN_ROSTER)) && (!same_season || n >= schools_before)
}

/// This week's games that involve at least one of the schools.
pub fn games_for(games: Vec<Game>, schools: &HashSet<String>) -> Vec<Game> {
    games.into_iter().filter(|g| schools.contains(&g.home.abbr) || schools.contains(&g.away.abbr)).collect()
}

/// One Kalshi college game: each side's (code, school name, prob, bid, ask, volume, open interest).
#[derive(Clone, Debug)]
pub struct KalshiGame {
    pub ticker: String,
    pub occurs_ts: i64,
    pub sides: Vec<(String, String, f64, Option<f64>, Option<f64>, f64, f64)>,
}

pub fn parse_kalshi_games(v: &Value) -> Vec<KalshiGame> {
    let mut out = Vec::new();
    for e in v["events"].as_array().into_iter().flatten() {
        let mut ev = KalshiGame { ticker: s(&e["event_ticker"]), occurs_ts: 0, sides: vec![] };
        for m in e["markets"].as_array().into_iter().flatten() {
            let ticker = s(&m["ticker"]);
            let Some(code) = ticker.rsplit('-').next() else { continue };
            let Some(p) = feed::kalshi_prob(m) else { continue };
            ev.occurs_ts = parse_ts(&s(&m["occurrence_datetime"])).or_else(|| parse_ts(&s(&m["expected_expiration_time"]))).unwrap_or(0);
            ev.sides.push((
                code.to_string(),
                s(&m["yes_sub_title"]),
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

/// Pin Kalshi odds onto college games: a side matches a school by code, else by name.
/// Games that dropped off Kalshi's open list keep their last odds.
pub fn attach_kalshi(games: &mut [Game], prev: &[Game], events: Option<&[KalshiGame]>, schools: &[TeamInfo]) {
    for g in games.iter_mut() {
        if g.kalshi.is_none() {
            g.kalshi = prev.iter().find(|p| p.id == g.id).and_then(|p| p.kalshi.clone());
        }
    }
    let Some(events) = events else { return };
    let by_abbr: HashMap<&str, &TeamInfo> = schools.iter().map(|t| (t.abbr.as_str(), t)).collect();
    let is = |side: &(String, String, f64, Option<f64>, Option<f64>, f64, f64), abbr: &str| {
        side.0 == abbr || by_abbr.get(abbr).is_some_and(|t| !side.1.is_empty() && norm_school(&side.1) == norm_school(&t.location))
    };
    let now = crate::util::now_ts();
    for e in events {
        for g in games.iter_mut() {
            let home = e.sides.iter().find(|x| is(x, &g.home.abbr));
            let away = e.sides.iter().find(|x| is(x, &g.away.abbr));
            let (Some(h), Some(a)) = (home, away) else { continue };
            if e.occurs_ts != 0 && (e.occurs_ts - (g.ts + 3 * 3600)).abs() > 18 * 3600 {
                continue;
            }
            g.kalshi = Some(KalshiOdds {
                event_ticker: e.ticker.clone(),
                home_prob: h.2,
                away_prob: a.2,
                draw_prob: None,
                home_bid: h.3,
                home_ask: h.4,
                volume: h.5 + a.5,
                open_interest: h.6 + a.6,
                updated_ts: now,
            });
        }
    }
}

// ---------------------------------------------------------------------------
// pulling
// ---------------------------------------------------------------------------

/// A full college pull: the feed, every player id on the 68 rosters, and whether every roster
/// came back (only then may a missing player's market close).
pub struct CollegePull {
    pub feed: FeedData,
    pub roster_ids: HashSet<String>,
    pub rosters_current: bool,
}

async fn games_and_odds(client: &Client, prev: &FeedData, schools: &[TeamInfo]) -> Result<(i32, i32, i32, Vec<Game>)> {
    let codes: HashSet<String> = schools.iter().map(|t| t.abbr.clone()).collect();
    let cur = client.get(&format!("{SITE}/scoreboard?groups=80&limit=300")).await?;
    let (season, stype, week, games) = parse_scoreboard(&cur);
    let next = client
        .get(&format!("{SITE}/scoreboard?groups=80&limit=300&seasontype={stype}&week={}&dates={season}", week + 1))
        .await
        .ok()
        .map(|v| parse_scoreboard(&v).3)
        .unwrap_or_default();
    let mut all = prev.games.clone();
    merge_games(&mut all, games_for(games.into_iter().chain(next).collect(), &codes));
    let kal = client.get(&format!("{KALSHI}/events?series_ticker={KALSHI_SERIES}&status=open&with_nested_markets=true&limit=200")).await.ok().map(|v| parse_kalshi_games(&v));
    let poly = feed::fetch_polymarket_series(client, POLY_SERIES).await.ok();
    attach_kalshi(&mut all, &prev.games, kal.as_deref(), schools);
    feed::attach_polymarket(&mut all, &prev.games, poly.as_deref(), schools);
    Ok((season, stype, week, all))
}

/// Scores and odds only, between full pulls.
pub async fn refresh_scores(client: &Client, prev: &FeedData) -> Result<FeedData> {
    let (season, stype, week, games) = games_and_odds(client, prev, &prev.teams).await?;
    let mut f = prev.clone();
    f.games = games;
    f.season = season;
    f.season_type = stype;
    f.week = week;
    f.scores_ts = crate::util::now_ts();
    f.source = "espn".into();
    Ok(f)
}

/// Everything: conferences, rosters, starters, games and odds; the players' game logs when
/// `overviews` (after a game, or every few hours), else the lines already on file.
/// `tracked` = ESPN ids that already have a college market.
pub async fn refresh_full(client: &Client, prev: &FeedData, tracked: &HashSet<String>, overviews: bool) -> Result<CollegePull> {
    // 1. who's in: the four conferences' standings, plus Notre Dame
    let mut conference_of: Vec<(String, String)> = Vec::new();
    for (name, group) in CONFERENCES {
        let v = client.get(&format!("{STANDINGS}?group={group}")).await?;
        let ids = parse_conference_ids(&v);
        if ids.is_empty() {
            return Err(anyhow!("no {name} schools in the standings"));
        }
        conference_of.extend(ids.into_iter().map(|id| (id, name.to_string())));
    }
    conference_of.push((NOTRE_DAME.to_string(), NOTRE_DAME_CONFERENCE.to_string()));

    // 2. rosters: the school itself, its record, and every player
    let rosters = client.get_many(conference_of.iter().map(|(id, _)| format!("{SITE}/teams/{id}/roster")).collect()).await;
    // players per school's roster (None = the fetch failed): only a complete pull may close markets
    let mut athletes: Vec<Option<usize>> = Vec::new();
    let mut teams = Vec::new();
    let mut standings = HashMap::new();
    let mut roster_ids = HashSet::new();
    let mut players: HashMap<String, (RosterPlayer, String)> = HashMap::new();
    for ((_, conf), r) in conference_of.iter().zip(rosters.iter()) {
        let Some((info, record)) = r.as_ref().and_then(parse_roster_team) else {
            athletes.push(None);
            continue;
        };
        let roster = r.as_ref().map(parse_roster_players).unwrap_or_default();
        athletes.push(Some(roster.len()));
        for p in roster {
            roster_ids.insert(p.espn_id.clone());
            players.insert(p.espn_id.clone(), (p, info.abbr.clone()));
        }
        standings.insert(info.abbr.clone(), record_standing(&record, conf));
        teams.push(info);
    }
    // 3. this season's games, odds, and the season year for the leaders
    let (season, stype, week, games) = games_and_odds(client, prev, &teams).await?;
    let current = pull_complete(&athletes, prev.teams.len(), prev.season == season);

    // 4. starters by yards, from each school's leaders
    let positions: HashMap<String, Pos> = players.iter().filter_map(|(id, (p, _))| listed_pos(&p.position).map(|pos| (id.clone(), pos))).collect();
    let leaders = client.get_many(teams.iter().map(|t| format!("{CORE}/seasons/{season}/types/2/teams/{}/leaders", t.espn_id)).collect()).await;
    let mut slots: HashMap<String, String> = HashMap::new();
    for l in leaders.iter().flatten() {
        for (id, slot) in pick_starters(l, &positions) {
            slots.insert(id, slot);
        }
    }

    // 5. everyone we price: this pull's starters and every listed player still on a roster
    let wanted: Vec<String> = players.keys().filter(|id| slots.contains_key(*id) || tracked.contains(*id)).cloned().collect();
    let have: HashMap<&str, &PlayerInfo> = prev.players.iter().map(|p| (p.espn_id.as_str(), p)).collect();
    let fetch: Vec<&String> = wanted.iter().filter(|id| overviews || !have.contains_key(id.as_str())).collect();
    let logs = client.get_many(fetch.iter().map(|id| format!("{COMMON}/athletes/{id}/gamelog?season={season}")).collect()).await;
    let mut fresh: HashMap<String, GameLog> = HashMap::new();
    for (id, v) in fetch.iter().zip(logs.iter()) {
        if let (Some(v), Some(pos)) = (v, positions.get(id.as_str())) {
            fresh.insert((*id).clone(), parse_gamelog(v, *pos));
        }
    }
    // last season, only while it still weighs in (fewer than four games this season)
    let need_prior: Vec<String> = wanted
        .iter()
        .filter(|id| {
            let gp = fresh.get(id.as_str()).map(|g| g.season.gp).or_else(|| have.get(id.as_str()).map(|p| p.season.gp)).unwrap_or(0.0);
            gp < PRIOR_GAMES && have.get(id.as_str()).and_then(|p| p.prior.as_ref()).is_none()
        })
        .cloned()
        .collect();
    let priors = client.get_many(need_prior.iter().map(|id| format!("{COMMON}/athletes/{id}/gamelog?season={}", season - 1)).collect()).await;
    let mut prior_of: HashMap<String, StatLine> = HashMap::new();
    for (id, v) in need_prior.iter().zip(priors.iter()) {
        if let (Some(v), Some(pos)) = (v, positions.get(id)) {
            let g = parse_gamelog(v, *pos);
            if g.season.gp > 0.0 {
                prior_of.insert(id.clone(), g.season);
            }
        }
    }

    let mut out_players = Vec::new();
    for id in &wanted {
        let (r, school) = &players[id];
        let Some(&pos) = positions.get(id) else { continue };
        let old = have.get(id.as_str());
        let (season_line, last5, log) = match fresh.remove(id) {
            Some(g) => (g.season, g.last5, g.log),
            None => old.map(|p| (p.season.clone(), p.last5.clone(), p.game_log.clone())).unwrap_or_default(),
        };
        let prior = if season_line.gp >= PRIOR_GAMES { None } else { prior_of.remove(id).or_else(|| old.and_then(|p| p.prior.clone())) };
        out_players.push(PlayerInfo {
            espn_id: id.clone(),
            name: r.name.clone(),
            team: school.clone(),
            pos,
            slot: slots.get(id).cloned().unwrap_or_else(|| "—".into()),
            age: 0.0,
            jersey: r.jersey.clone(),
            headshot: if r.headshot.is_empty() { format!("https://a.espncdn.com/i/headshots/college-football/players/full/{id}.png") } else { r.headshot.clone() },
            status: r.status,
            injury_note: None,
            season: season_line,
            last5,
            game_log: log,
            stat_labels: vec![],
            stat_values: vec![],
            news: None,
            starter: slots.contains_key(id),
            prior,
        });
    }
    out_players.sort_by(|a, b| a.team.cmp(&b.team).then(a.slot.cmp(&b.slot)));

    let now = crate::util::now_ts();
    let feed = FeedData {
        fetched_ts: now,
        scores_ts: now,
        source: "espn".into(),
        season,
        season_type: stype,
        week,
        teams,
        standings,
        games,
        players: out_players,
        overviews_ts: if overviews { now } else { prev.overviews_ts },
    };
    Ok(CollegePull { feed, roster_ids, rosters_current: current })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn conference_ids_from_standings() {
        let v = json!({ "standings": { "entries": [ { "team": { "id": "333", "abbreviation": "ALA" } }, { "team": { "id": "61", "abbreviation": "UGA" } } ] } });
        assert_eq!(parse_conference_ids(&v), vec!["333", "61"]);
        let nested = json!({ "children": [ { "standings": { "entries": [ { "team": { "id": "251" } } ] } } ] });
        assert_eq!(parse_conference_ids(&nested), vec!["251"]);
    }

    #[test]
    fn record_into_standing() {
        let st = record_standing("9-1", "SEC");
        assert_eq!((st.wins, st.losses, st.conference.as_str()), (9.0, 1.0, "SEC"));
    }

    fn roster() -> Value {
        json!({
            "team": { "id": "333", "abbreviation": "ALA", "location": "Alabama", "displayName": "Alabama Crimson Tide", "color": "9e1b32", "logo": "https://a.espncdn.com/i/teamlogos/ncaa/500/333.png", "recordSummary": "9-1" },
            "athletes": [
                { "position": "offense", "items": [
                    { "id": "1", "fullName": "Keelon Russell", "position": { "abbreviation": "QB" }, "jersey": "2", "headshot": { "href": "h1" }, "injuries": [], "status": { "type": "active", "name": "Active" } },
                    { "id": "2", "fullName": "Rusher One", "position": { "abbreviation": "RB" }, "injuries": [ { "status": "Questionable" } ], "status": { "type": "active" } },
                    { "id": "3", "fullName": "Big Tackle", "position": { "abbreviation": "OL" }, "injuries": [], "status": { "type": "active" } }
                ] }
            ]
        })
    }

    #[test]
    fn roster_gives_the_school_and_its_players() {
        let (t, record) = parse_roster_team(&roster()).unwrap();
        assert_eq!((t.abbr.as_str(), t.short.as_str(), t.color.as_str(), record.as_str()), ("ALA", "Alabama", "#9e1b32", "9-1"));
        let ps = parse_roster_players(&roster());
        assert_eq!(ps.len(), 3);
        assert_eq!(ps[0].status, Injury::Active);
        assert_eq!(ps[1].status, Injury::Questionable);
    }

    fn leader(id: &str, v: f64) -> Value {
        json!({ "value": v, "athlete": { "$ref": format!("http://sports.core.api.espn.com/v2/sports/football/leagues/college-football/seasons/2026/athletes/{id}?lang=en") } })
    }

    #[test]
    fn starters_one_slot_each_by_roster_position() {
        let leaders = json!({ "categories": [
            { "name": "passingYards", "leaders": [ leader("1", 2480.0) ] },
            { "name": "rushingYards", "leaders": [ leader("1", 500.0), leader("2", 436.0), leader("4", 363.0), leader("5", 100.0) ] },
            { "name": "receivingYards", "leaders": [ leader("6", 559.0), leader("3", 10.0), leader("7", 530.0), leader("8", 497.0), leader("9", 300.0) ] }
        ] });
        let positions: HashMap<String, Pos> = [("1", Pos::QB), ("2", Pos::RB), ("4", Pos::RB), ("5", Pos::RB), ("6", Pos::WR), ("7", Pos::TE), ("8", Pos::WR), ("9", Pos::WR)]
            .into_iter()
            .map(|(a, b)| (a.to_string(), b))
            .collect();
        let got = pick_starters(&leaders, &positions);
        assert_eq!(
            got,
            vec![("1".into(), "QB1".into()), ("2".into(), "RB1".into()), ("4".into(), "RB2".into()), ("6".into(), "REC1".into()), ("7".into(), "REC2".into()), ("8".into(), "REC3".into())]
        );
    }

    #[test]
    fn gamelog_season_and_last_five() {
        let mut events = serde_json::Map::new();
        let mut cat = Vec::new();
        for i in 0..6 {
            let id = format!("e{i}");
            events.insert(id.clone(), json!({ "gameDate": format!("2026-09-{:02}T16:00:00.000+00:00", 5 + i * 7), "opponent": { "abbreviation": "OPP" }, "atVs": "vs", "gameResult": "W", "score": "1-0" }));
            cat.push(json!({ "eventId": id, "stats": ["100", "1"] }));
        }
        let v = json!({ "names": ["passingYards", "passingTouchdowns"], "events": events, "seasonTypes": [ { "categories": [ { "events": cat } ] } ] });
        let g = parse_gamelog(&v, Pos::QB);
        assert_eq!((g.season.gp, g.season.pass_yds, g.season.pass_td), (6.0, 600.0, 6.0));
        assert_eq!((g.last5.gp, g.last5.pass_yds), (5.0, 500.0));
        assert_eq!(g.log.len(), 6);
        assert!(g.log[0].ts > g.log[5].ts, "newest first");
        assert_eq!(g.log[0].fpts, 8.0);
    }

    #[test]
    fn school_names_compare_loosely() {
        assert_eq!(norm_school("Iowa St."), norm_school("Iowa State"));
        assert_ne!(norm_school("Iowa"), norm_school("Iowa State"));
    }

    #[test]
    fn a_partial_pull_is_not_complete() {
        let full = |n: usize| vec![Some(100usize); n];
        assert!(pull_complete(&full(68), 68, true));
        // a roster that failed, or came back with the team but hardly any players
        let mut failed = full(68);
        failed[3] = None;
        assert!(!pull_complete(&failed, 68, true));
        let mut thin = full(68);
        thin[5] = Some(MIN_ROSTER - 1);
        assert!(!pull_complete(&thin, 68, true));
        // a shortened conference list: fewer schools than last time this season
        assert!(!pull_complete(&full(62), 68, true));
        // a new season may lose a school or two to realignment, but not most of them
        assert!(pull_complete(&full(66), 68, false));
        assert!(!pull_complete(&full(40), 0, false));
        assert!(!pull_complete(&[], 0, false));
    }

    #[test]
    fn only_games_with_one_of_the_schools() {
        let g = |h: &str, a: &str| Game { home: feed::GameSide { abbr: h.into(), ..Default::default() }, away: feed::GameSide { abbr: a.into(), ..Default::default() }, ..Default::default() };
        let schools: HashSet<String> = ["ALA".to_string()].into_iter().collect();
        assert_eq!(games_for(vec![g("ALA", "UTC"), g("RICE", "TEM")], &schools).len(), 1);
    }

    /// Live: the whole pull against ESPN, Kalshi and Polymarket. Run with `--ignored`.
    #[tokio::test]
    #[ignore]
    async fn live_college_pull() {
        let client = Client::new().unwrap();
        let t0 = std::time::Instant::now();
        let pull = refresh_full(&client, &FeedData::default(), &HashSet::new(), true).await.unwrap();
        let f = &pull.feed;
        let starters = f.players.iter().filter(|p| p.starter).count();
        let by_pos = |pos: Pos| f.players.iter().filter(|p| p.pos == pos).count();
        println!(
            "schools {} · current {} · roster ids {} · players {} (starters {}) · QB {} RB {} WR {} TE {} · games {} (kalshi {}, poly {}) · season {} type {} week {} · {:.0}s",
            f.teams.len(), pull.rosters_current, pull.roster_ids.len(), f.players.len(), starters,
            by_pos(Pos::QB), by_pos(Pos::RB), by_pos(Pos::WR), by_pos(Pos::TE),
            f.games.len(), f.games.iter().filter(|g| g.kalshi.is_some()).count(), f.games.iter().filter(|g| g.polymarket.is_some()).count(),
            f.season, f.season_type, f.week, t0.elapsed().as_secs_f64()
        );
        for p in f.players.iter().filter(|p| p.slot == "QB1").take(5) {
            let v = crate::valuation::value_college_player(&crate::valuation::CollegeInputs { pos: p.pos, season: p.season.clone(), last5: p.last5.clone(), prior: p.prior.clone(), status: p.status });
            println!("  {} {} {} gp {} pass {} · ${:.2}M", p.team, p.name, p.slot, p.season.gp, p.season.pass_yds, v.value);
        }
        let mut all = Vec::new();
        for pos in [Pos::QB, Pos::RB, Pos::WR, Pos::TE] {
            let mut v: Vec<f64> = f
                .players
                .iter()
                .filter(|p| p.pos == pos)
                .map(|p| crate::valuation::value_college_player(&crate::valuation::CollegeInputs { pos, season: p.season.clone(), last5: p.last5.clone(), prior: p.prior.clone(), status: p.status }).value)
                .collect();
            v.sort_by(|a, b| a.partial_cmp(b).unwrap());
            all.extend(v.iter().copied());
            let ppg: Vec<f64> = { let mut x: Vec<f64> = f.players.iter().filter(|p| p.pos == pos && p.season.gp > 0.0).map(|p| fantasy_points(pos, &p.season) / p.season.gp).collect(); x.sort_by(|a, b| a.partial_cmp(b).unwrap()); x };
            println!("  {:?}: n {} · price median ${:.2}M top ${:.2}M · ppg p25 {:.1} median {:.1} p90 {:.1} max {:.1}", pos, v.len(), v[v.len() / 2], v[v.len() - 1], ppg[ppg.len() / 4], ppg[ppg.len() / 2], ppg[ppg.len() * 9 / 10], ppg[ppg.len() - 1]);
        }
        all.sort_by(|a, b| a.partial_cmp(b).unwrap());
        println!("  all: median ${:.2}M", all[all.len() / 2]);
        assert_eq!(f.teams.len(), 68);
        assert!(pull.rosters_current);
        assert!(starters > 300, "{starters}");
    }

    #[test]
    fn kalshi_matches_by_code_or_name() {
        let v = json!({ "events": [ { "event_ticker": "KXNCAAFGAME-26NOV20ISUUCF", "markets": [
            { "ticker": "KXNCAAFGAME-26NOV20ISUUCF-UCF", "yes_sub_title": "UCF", "last_price_dollars": "0.51", "yes_bid_dollars": "0.51", "yes_ask_dollars": "0.52", "occurrence_datetime": "2026-11-21T02:00:00Z" },
            { "ticker": "KXNCAAFGAME-26NOV20ISUUCF-IOWST", "yes_sub_title": "Iowa St.", "last_price_dollars": "0.47", "yes_bid_dollars": "0.47", "yes_ask_dollars": "0.48", "occurrence_datetime": "2026-11-21T02:00:00Z" }
        ] } ] });
        let events = parse_kalshi_games(&v);
        assert_eq!(events.len(), 1, "both sides parsed");
        let schools = vec![
            TeamInfo { abbr: "ISU".into(), location: "Iowa State".into(), ..Default::default() },
            TeamInfo { abbr: "UCF".into(), location: "UCF".into(), ..Default::default() },
        ];
        let mut games = vec![Game {
            id: "g".into(),
            ts: parse_ts("2026-11-20T23:00:00Z").unwrap(),
            home: feed::GameSide { abbr: "UCF".into(), ..Default::default() },
            away: feed::GameSide { abbr: "ISU".into(), ..Default::default() },
            ..Default::default()
        }];
        attach_kalshi(&mut games, &[], Some(&events), &schools);
        let k = games[0].kalshi.as_ref().expect("odds attached");
        assert!((k.home_prob - 0.51).abs() < 1e-9 && (k.away_prob - 0.47).abs() < 1e-9);
    }
}

//! Advanced stats for one player, straight from ESPN and tidied for the app: every
//! career season by category, every game of this season with its full box score, and
//! ESPN's splits (home and away, by quarter, down, opponent, field position…).

use crate::feed::{s, Client};
use crate::valuation::{fantasy_points, value_player, Injury, PlayerInputs, Pos, StatLine};
use anyhow::{anyhow, Result};
use serde_json::{json, Value};

pub const PRO_COMMON: &str = "https://site.web.api.espn.com/apis/common/v3/sports/football/nfl";

fn strs(v: &Value) -> Vec<String> {
    v.as_array().map(|a| a.iter().map(|x| x.as_str().map(str::to_string).unwrap_or_else(|| x.to_string())).collect()).unwrap_or_default()
}

/// A player's career, game log and splits from a league's ESPN base (`PRO_COMMON`, or
/// `cfb::COMMON` for college).
pub async fn player_stats_at(client: &Client, base: &str, espn_id: &str) -> Result<Value> {
    if espn_id.is_empty() || !espn_id.chars().all(|c| c.is_ascii_digit()) {
        return Err(anyhow!("no ESPN id for this player"));
    }
    let (u_career, u_log, u_splits) = (
        format!("{base}/athletes/{espn_id}/stats"),
        format!("{base}/athletes/{espn_id}/gamelog"),
        format!("{base}/athletes/{espn_id}/splits"),
    );
    let (career, log, splits) = tokio::join!(client.get(&u_career), client.get(&u_log), client.get(&u_splits));
    if career.is_err() && log.is_err() && splits.is_err() {
        return Err(anyhow!("ESPN has no stats for this player right now"));
    }
    Ok(json!({
        "career": career.map(|v| parse_career(&v)).unwrap_or(Value::Null),
        "gameLog": log.map(|v| parse_gamelog(&v)).unwrap_or(Value::Null),
        "splits": splits.map(|v| parse_splits(&v)).unwrap_or(Value::Null),
    }))
}

/// One table per category (passing, rushing, receiving, defense, scoring…): a row per
/// season with the team, and the career totals.
pub(crate) fn parse_career(v: &Value) -> Value {
    let teams = &v["teams"];
    let team_abbr = |slug: &str, id: &str| -> String {
        teams.get(slug).and_then(|t| t["abbreviation"].as_str()).map(str::to_string).unwrap_or_else(|| {
            teams.as_object().and_then(|o| o.values().find(|t| s(&t["id"]) == id)).and_then(|t| t["abbreviation"].as_str()).unwrap_or("").to_string()
        })
    };
    let cats: Vec<Value> = v["categories"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| {
            let rows: Vec<Value> = c["statistics"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|r| {
                    json!({
                        "season": s(&r["season"]["displayName"]),
                        "team": team_abbr(&s(&r["teamSlug"]), &s(&r["teamId"])),
                        "stats": strs(&r["stats"]),
                    })
                })
                .collect();
            if rows.is_empty() {
                return None;
            }
            Some(json!({
                "name": s(&c["name"]),
                "title": s(&c["displayName"]),
                "labels": strs(&c["labels"]),
                "descriptions": strs(&c["displayNames"]),
                "rows": rows,
                "totals": strs(&c["totals"]),
            }))
        })
        .collect();
    json!(cats)
}

/// This season, game by game: the categories as column groups, a row per game (latest
/// first) with the opponent, result and score, and the season totals.
fn parse_gamelog(v: &Value) -> Value {
    let events = &v["events"];
    let season = v["seasonTypes"].as_array().and_then(|a| a.first());
    let block = season.and_then(|st| st["categories"].as_array()).and_then(|c| c.iter().find(|c| s(&c["type"]) == "event").or_else(|| c.first()));
    let games: Vec<Value> = block
        .and_then(|b| b["events"].as_array())
        .into_iter()
        .flatten()
        .map(|g| {
            let id = s(&g["eventId"]);
            let e = &events[id.as_str()];
            json!({
                "id": id,
                "week": e["week"],
                "date": s(&e["gameDate"]),
                "atVs": s(&e["atVs"]),
                "opp": s(&e["opponent"]["abbreviation"]),
                "result": s(&e["gameResult"]),
                "score": s(&e["score"]),
                "stats": strs(&g["stats"]),
            })
        })
        .collect();
    let groups: Vec<Value> = v["categories"].as_array().into_iter().flatten().map(|c| json!({ "title": s(&c["displayName"]), "span": c["count"] })).collect();
    json!({
        "season": season.map(|st| s(&st["displayName"])).unwrap_or_default(),
        "groups": groups,
        "labels": strs(&v["labels"]),
        "descriptions": strs(&v["displayNames"]),
        "games": games,
        "totals": block.map(|b| strs(&b["totals"])).unwrap_or_default(),
    })
}

/// ESPN's splits: every group that has rows (home and away, outcome, month, quarter,
/// down, score margin, field position, opponent…), all on the same columns.
fn parse_splits(v: &Value) -> Value {
    let groups: Vec<Value> = v["splitCategories"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| {
            let rows: Vec<Value> = c["splits"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|r| json!({ "name": s(&r["displayName"]), "stats": strs(&r["stats"]) }))
                .filter(|r| r["stats"].as_array().map(|a| !a.is_empty()).unwrap_or(false))
                .collect();
            if rows.is_empty() {
                return None;
            }
            Some(json!({ "name": s(&c["name"]), "title": s(&c["displayName"]), "rows": rows }))
        })
        .collect();
    json!({
        "season": s(&v["displayName"]),
        "labels": strs(&v["labels"]),
        "descriptions": strs(&v["displayNames"]),
        "groups": groups,
    })
}

/// What the model would have said each season: every career season's counting stats
/// (two teams in one year are added together, games too) run through the same valuation the market
/// anchors to, at the age he was that year, healthy. Oldest first.
pub fn season_values(career: &Value, pos: Pos, age_now: f64) -> Value {
    let num = |v: &str| v.replace(',', "").parse::<f64>().unwrap_or(0.0);
    // season → (teams, stat line, games per team: the most any category shows for that stint)
    type Season = (Vec<String>, StatLine, std::collections::HashMap<String, f64>);
    let mut by: std::collections::BTreeMap<i64, Season> = std::collections::BTreeMap::new();
    for c in career.as_array().into_iter().flatten() {
        let labels: Vec<String> = c["labels"].as_array().into_iter().flatten().map(|x| x.as_str().unwrap_or("").to_string()).collect();
        let col = |name: &str| labels.iter().position(|l| l == name);
        let cat = c["name"].as_str().unwrap_or("");
        for r in c["rows"].as_array().into_iter().flatten() {
            let Ok(year) = s(&r["season"]).parse::<i64>() else { continue };
            let stats: Vec<String> = r["stats"].as_array().into_iter().flatten().map(|x| x.as_str().unwrap_or("").to_string()).collect();
            let get = |name: &str| col(name).and_then(|i| stats.get(i)).map(|v| num(v)).unwrap_or(0.0);
            let e = by.entry(year).or_default();
            let team = s(&r["team"]);
            if !team.is_empty() && !e.0.contains(&team) {
                e.0.push(team.clone());
            }
            let g = e.2.entry(team).or_default();
            *g = g.max(get("GP"));
            let line = &mut e.1;
            match cat {
                "passing" => {
                    line.pass_yds += get("YDS");
                    line.pass_td += get("TD");
                    line.ints += get("INT");
                }
                "rushing" => {
                    line.rush_yds += get("YDS");
                    line.rush_td += get("TD");
                }
                "receiving" => {
                    line.rec += get("REC");
                    line.rec_yds += get("YDS");
                    line.rec_td += get("TD");
                }
                "defensive" => {
                    line.tackles += get("TOT");
                    line.sacks += get("SACK");
                    line.ff += get("FF");
                    line.fr += get("FR");
                    line.def_int += get("INT");
                    line.pd += get("PD");
                }
                _ => {}
            }
        }
    }
    let latest = by.keys().next_back().copied().unwrap_or(0);
    let out: Vec<Value> = by
        .into_iter()
        .map(|(year, (teams, mut line, games))| {
            line.gp = games.values().sum();
            (year, teams, line)
        })
        .filter(|(_, _, l)| l.gp > 0.0)
        .map(|(year, teams, line)| {
            let age = (age_now - (latest - year) as f64).max(20.0);
            let v = value_player(&PlayerInputs { pos, age, season: line.clone(), last5: StatLine::default(), status: Injury::Active });
            json!({
                "season": year.to_string(),
                "team": teams.join("/"),
                "gp": line.gp,
                "ppg": fantasy_points(pos, &line) / line.gp,
                "z": v.z,
                "age": age,
                "value": v.value,
            })
        })
        .collect();
    json!(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn espn_shapes_become_tables() {
        let career = json!({
            "teams": { "kansas-city-chiefs": { "id": "12", "abbreviation": "KC" } },
            "categories": [{ "name": "passing", "displayName": "Passing", "labels": ["GP", "YDS"], "displayNames": ["Games Played", "Passing Yards"],
                "statistics": [{ "teamId": "12", "teamSlug": "kansas-city-chiefs", "season": { "displayName": "2026" }, "stats": ["9", "2,385"] }],
                "totals": ["135", "38,324"] },
                { "name": "kicking", "displayName": "Kicking", "labels": [], "statistics": [] }]
        });
        let c = parse_career(&career);
        assert_eq!(c.as_array().unwrap().len(), 1, "empty categories are dropped");
        assert_eq!(c[0]["rows"][0]["team"], "KC");
        assert_eq!(c[0]["rows"][0]["stats"][1], "2,385");

        let log = json!({
            "labels": ["CMP", "YDS"], "displayNames": ["Completions", "Passing Yards"],
            "categories": [{ "displayName": "Passing", "count": 2 }],
            "events": { "1": { "week": 10, "gameDate": "2026-11-15T18:00:00Z", "atVs": "@", "opponent": { "abbreviation": "ATL" }, "gameResult": "W", "score": "35-13" } },
            "seasonTypes": [{ "displayName": "2026 Regular Season", "categories": [{ "type": "event", "events": [{ "eventId": "1", "stats": ["22", "348"] }], "totals": ["199", "2,385"] }] }]
        });
        let g = parse_gamelog(&log);
        assert_eq!(g["games"][0]["opp"], "ATL");
        assert_eq!(g["games"][0]["stats"][1], "348");
        assert_eq!(g["totals"][0], "199");

        let splits = json!({ "labels": ["CMP"], "splitCategories": [
            { "name": "split", "displayName": "Home/Away", "splits": [{ "displayName": "Home", "stats": ["93"] }] },
            { "name": "byWeather", "displayName": "Weather", "splits": [] }] });
        let s = parse_splits(&splits);
        assert_eq!(s["groups"].as_array().unwrap().len(), 1);
        assert_eq!(s["groups"][0]["rows"][0]["name"], "Home");
    }

    #[test]
    fn a_better_season_is_worth_more_and_trades_add_up() {
        let career = json!([
            { "name": "passing", "labels": ["GP", "YDS", "TD", "INT"], "rows": [
                { "season": "2024", "team": "KC", "stats": ["16", "3,000", "18", "12"] },
                { "season": "2025", "team": "KC", "stats": ["17", "4,800", "40", "8"] },
                { "season": "2026", "team": "KC", "stats": ["5", "1,000", "6", "2"] },
                { "season": "2026", "team": "LV", "stats": ["4", "900", "5", "1"] }] },
            { "name": "rushing", "labels": ["GP", "CAR", "YDS", "TD"], "rows": [
                { "season": "2025", "team": "KC", "stats": ["17", "60", "390", "4"] }] }
        ]);
        let h = season_values(&career, Pos::QB, 30.0);
        let rows = h.as_array().unwrap();
        assert_eq!(rows.len(), 3);
        assert!(rows[1]["value"].as_f64().unwrap() > rows[0]["value"].as_f64().unwrap(), "a 40-touchdown season is worth more");
        assert_eq!(rows[2]["team"], "KC/LV");
        assert_eq!(rows[2]["gp"], 9.0, "five games in Kansas City and four in Las Vegas");
        assert_eq!(rows[0]["age"], 28.0);
    }
}

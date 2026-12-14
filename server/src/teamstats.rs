//! Advanced stats for one franchise, from ESPN: every season since the 2002 realignment
//! (record, points, seed, splits and the playoff run), the titles those seasons add up to,
//! what the form model makes of each season, and the players listed here with their career
//! peaks and awards.

use crate::feed::{num, s};
use crate::valuation::{value_team, TeamInputs};
use serde_json::{json, Value};

pub const CORE: &str = "https://sports.core.api.espn.com/v2/sports/football/leagues/nfl";
pub const SITE: &str = "https://site.api.espn.com/apis/site/v2/sports/football/nfl";
/// the first season of the 32-team, eight-division league
pub const FIRST_SEASON: i32 = 2002;

pub fn record_url(team_id: &str, season: i32) -> String {
    format!("{CORE}/seasons/{season}/types/2/teams/{team_id}/record")
}

pub fn postseason_url(team_id: &str, season: i32) -> String {
    format!("{SITE}/teams/{team_id}/schedule?season={season}&seasontype=3")
}

/// One regular season from ESPN's core record: the overall line and the home, road,
/// division and conference records.
pub fn parse_record(v: &Value) -> Option<Value> {
    let items = v["items"].as_array()?;
    let overall = items.iter().find(|i| s(&i["name"]) == "overall" || s(&i["type"]) == "total")?;
    let stat = |n: &str| overall["stats"].as_array().and_then(|a| a.iter().find(|x| s(&x["name"]) == n)).and_then(|x| num(&x["value"]));
    let split = |name: &str| items.iter().find(|i| s(&i["name"]) == name).map(|i| s(&i["summary"])).unwrap_or_default();
    let wins = stat("wins")?;
    Some(json!({
        "wins": wins,
        "losses": stat("losses").unwrap_or(0.0),
        "ties": stat("ties").unwrap_or(0.0),
        "pf": stat("pointsFor").unwrap_or(0.0),
        "pa": stat("pointsAgainst").unwrap_or(0.0),
        "diff": stat("pointDifferential").or_else(|| stat("differential")).unwrap_or(0.0),
        "seed": stat("playoffSeed").unwrap_or(0.0),
        "streak": stat("streak").unwrap_or(0.0),
        "home": split("Home"),
        "road": split("Road"),
        "div": split("vs. Div."),
        "conf": split("vs. Conf."),
    }))
}

/// Some older ESPN headlines are in capitals ("AFC CHAMPIONSHIP", "SUPER BOWL LIII"): set
/// them in title case, keeping AFC, NFC and the Roman numerals.
fn tidy(h: &str) -> String {
    if h.chars().any(|c| c.is_lowercase()) {
        return h.to_string();
    }
    h.split(' ')
        .map(|w| {
            if w == "AFC" || w == "NFC" || (!w.is_empty() && w.chars().all(|c| "IVXLCDM".contains(c))) {
                w.to_string()
            } else {
                let mut cs = w.chars();
                cs.next().map(|f| f.to_string() + &cs.as_str().to_lowercase()).unwrap_or_default()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// One season's playoff games, in order, from this team's side.
pub fn parse_postseason(v: &Value, team_id: &str) -> Vec<Value> {
    let mut games: Vec<(String, Value)> = v["events"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| {
            let c = e["competitions"].as_array()?.first()?;
            if c["status"]["type"]["completed"].as_bool() == Some(false) {
                return None;
            }
            let teams = c["competitors"].as_array()?;
            let us = teams.iter().find(|t| s(&t["team"]["id"]) == team_id)?;
            let them = teams.iter().find(|t| s(&t["team"]["id"]) != team_id)?;
            let score = |t: &Value| if t["score"].is_object() { s(&t["score"]["displayValue"]) } else { s(&t["score"]) };
            let (a, b) = (score(us), score(them));
            if a.is_empty() || b.is_empty() {
                return None;
            }
            let won = us["winner"].as_bool().unwrap_or_else(|| num(&Value::String(a.clone())) > num(&Value::String(b.clone())));
            let headline = crate::util::no_league(&tidy(&c["notes"].as_array().and_then(|n| n.first()).map(|n| s(&n["headline"])).unwrap_or_default()));
            let neutral = c["neutralSite"].as_bool().unwrap_or(false);
            Some((
                s(&e["date"]),
                json!({
                    "round": s(&e["week"]["text"]),
                    "title": headline,
                    "opp": s(&them["team"]["abbreviation"]),
                    "atVs": if neutral { "vs" } else if s(&us["homeAway"]) == "home" { "vs" } else { "@" },
                    "result": if won { "W" } else { "L" },
                    "score": format!("{a}-{b}"),
                }),
            ))
        })
        .collect();
    games.sort_by(|x, y| x.0.cmp(&y.0));
    games.into_iter().map(|(_, g)| g).collect()
}

/// How far a playoff run went, in a few words: "Won Super Bowl LVIII", "Lost the AFC
/// Championship", "Lost in the Wild Card round". Empty when the team missed the playoffs.
pub fn run_summary(games: &[Value]) -> String {
    let Some(last) = games.last() else { return String::new() };
    let mut round = s(&last["round"]);
    // "Wild Card" reads as "the Wild Card round"; "Divisional Round" already says it
    if round.contains("Wild Card") && !round.to_lowercase().contains("round") {
        round.push_str(" round");
    }
    let title = s(&last["title"]);
    let super_bowl = round.contains("Super Bowl");
    let named = if super_bowl && !title.is_empty() { title.clone() } else { round.clone() };
    match (s(&last["result"]).as_str(), super_bowl) {
        ("W", true) => format!("Won {named}"),
        // a run still going (the season in progress)
        ("W", false) => format!("Through the {round}"),
        (_, true) => format!("Lost {named}"),
        _ if round.contains("Conference") => format!("Lost the {}", if title.is_empty() { round } else { title }),
        _ => format!("Lost in the {round}"),
    }
}

/// Every season, oldest first, with the form model's value on today's Forbes base, and
/// the titles and totals those seasons add up to. `seasons` holds (year, record, playoff
/// games); `live` replaces the model value of the season in progress with the market's own.
pub fn summarize(seasons: &[(i32, Value, Vec<Value>)], base: f64, live: Option<(i32, f64)>) -> (Value, Value) {
    let mut rows = vec![];
    let (mut w, mut l, mut t) = (0.0, 0.0, 0.0);
    let (mut pw, mut pl) = (0, 0);
    let mut super_bowls = vec![];
    let mut conference = vec![];
    let mut divisions = vec![];
    let mut playoffs = vec![];
    let mut best: Option<(f64, i32, String)> = None;
    for (year, rec, games) in seasons {
        let f = |k: &str| rec[k].as_f64().unwrap_or(0.0);
        let (wins, losses, ties) = (f("wins"), f("losses"), f("ties"));
        let gp = wins + losses + ties;
        if gp == 0.0 {
            continue;
        }
        w += wins;
        l += losses;
        t += ties;
        let made = !games.is_empty();
        let won_sb = games.iter().any(|g| s(&g["round"]).contains("Super Bowl") && s(&g["result"]) == "W");
        let won_conf = games.iter().any(|g| s(&g["round"]).contains("Conference") && s(&g["result"]) == "W");
        // ESPN's seeds for past seasons are unreliable (league ranks, zeros, wrong order), so
        // the finish comes from the playoff games: only division winners get a bye or host
        // a Wild Card game
        let first = games.first();
        let bye = first.map(|g| !s(&g["round"]).contains("Wild Card")).unwrap_or(false);
        let hosted = first.map(|g| s(&g["round"]).contains("Wild Card") && s(&g["atVs"]) == "vs").unwrap_or(false);
        let division = made && (bye || hosted);
        // the model's playoff term: a top seed (the only bye since 2020) or another playoff team
        let seed = if !made { None } else if bye && *year >= 2020 { Some(1) } else { Some(2) };
        pw += games.iter().filter(|g| s(&g["result"]) == "W").count();
        pl += games.iter().filter(|g| s(&g["result"]) == "L").count();
        if made {
            playoffs.push(*year);
        }
        if division {
            divisions.push(*year);
        }
        if won_conf {
            conference.push(*year);
        }
        if won_sb {
            let title = games.iter().find(|g| s(&g["round"]).contains("Super Bowl")).map(|g| s(&g["title"])).unwrap_or_default();
            super_bowls.push(json!({ "season": year, "title": title }));
        }
        let pct = (wins + 0.5 * ties) / gp;
        let record = if ties > 0.0 { format!("{wins}-{losses}-{ties}") } else { format!("{wins}-{losses}") };
        // a season counts for "best" once most of it is played
        if gp >= 12.0 && best.as_ref().map(|b| pct > b.0).unwrap_or(true) {
            best = Some((pct, *year, record.clone()));
        }
        let model = value_team(&TeamInputs {
            base,
            wins,
            losses,
            ties,
            point_diff: f("diff"),
            streak: f("streak") as i32,
            playoff_seed: seed,
            live_win_prob: None,
        });
        let value = match live {
            Some((y, v)) if y == *year => v,
            _ => model.value,
        };
        rows.push(json!({
            "season": year,
            "record": record,
            "wins": wins, "losses": losses, "ties": ties,
            "pct": pct,
            "pf": f("pf"), "pa": f("pa"), "diff": f("diff"),
            "finish": if division { json!("division") } else if made { json!("wildcard") } else { Value::Null },
            "bye": bye,
            "home": rec["home"], "road": rec["road"], "div": rec["div"], "conf": rec["conf"],
            "division": division,
            "playoffs": games,
            "run": run_summary(games),
            "form": model.form,
            "value": value,
        }));
    }
    let n = rows.len();
    let achievements = json!({
        "since": seasons.first().map(|x| x.0),
        "seasons": n,
        "record": if t > 0.0 { format!("{w}-{l}-{t}") } else { format!("{w}-{l}") },
        "pct": if w + l + t > 0.0 { (w + 0.5 * t) / (w + l + t) } else { 0.0 },
        "playoffRecord": format!("{pw}-{pl}"),
        "superBowls": super_bowls,
        "conference": conference,
        "divisions": divisions,
        "playoffs": playoffs,
        "best": best.map(|(pct, season, record)| json!({ "season": season, "record": record, "pct": pct })),
    });
    (json!(rows), achievements)
}

/// The awards ESPN lists for one player: (season, award id) pairs from the item refs.
pub fn award_refs(v: &Value) -> Vec<(String, String)> {
    v["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|i| {
            let r = i["$ref"].as_str()?;
            let season = r.split("/seasons/").nth(1)?.split('/').next()?.to_string();
            let id = r.split("/awards/").nth(1)?.split(['?', '/']).next()?.to_string();
            Some((season, id))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(w: f64, l: f64, diff: f64, seed: f64) -> Value {
        json!({ "items": [
            { "name": "overall", "type": "total", "summary": format!("{w}-{l}"), "stats": [
                { "name": "wins", "value": w }, { "name": "losses", "value": l }, { "name": "ties", "value": 0.0 },
                { "name": "pointsFor", "value": 400.0 }, { "name": "pointsAgainst", "value": 400.0 - diff },
                { "name": "pointDifferential", "value": diff }, { "name": "playoffSeed", "value": seed }, { "name": "streak", "value": 2.0 }] },
            { "name": "Home", "summary": "6-2" }, { "name": "Road", "summary": "5-4" }] })
    }

    fn game(round: &str, title: &str, result: &str) -> Value {
        json!({ "round": round, "title": title, "opp": "SF", "atVs": "vs", "result": result, "score": "25-22" })
    }

    fn away(round: &str, result: &str) -> Value {
        json!({ "round": round, "title": "", "opp": "IND", "atVs": "@", "result": result, "score": "44-45" })
    }

    #[test]
    fn seasons_add_up_to_titles() {
        // hosted its Wild Card game: a division winner
        let sb = vec![game("Wild Card", "AFC Wild Card Playoffs", "W"), game("Conference Championship", "AFC Championship", "W"), game("Super Bowl", "Super Bowl LVIII", "W")];
        // played its Wild Card game away: a wild card, whatever ESPN's seed says
        let lost = vec![away("Wild Card", "L")];
        let seasons = vec![
            (2021, parse_record(&rec(4.0, 13.0, -150.0, 30.0)).unwrap(), vec![]),
            (2022, parse_record(&rec(11.0, 6.0, 77.0, 3.0)).unwrap(), sb.clone()),
            (2023, parse_record(&rec(10.0, 7.0, 40.0, 1.0)).unwrap(), lost.clone()),
            (2024, parse_record(&rec(15.0, 2.0, 120.0, 0.0)).unwrap(), vec![game("Divisional Round", "AFC Divisional Playoffs", "L")]),
        ];
        let (rows, a) = summarize(&seasons, 10.0, None);
        assert_eq!(a["superBowls"][0]["title"], "Super Bowl LVIII");
        assert_eq!(a["conference"], json!([2022]));
        assert_eq!(a["divisions"], json!([2022, 2024]), "hosting a Wild Card game or a bye is a division title; a road Wild Card game is not");
        assert_eq!(a["playoffs"], json!([2022, 2023, 2024]));
        assert_eq!(a["playoffRecord"], "3-2");
        assert_eq!(a["record"], "40-28");
        assert_eq!(a["best"]["season"], 2024);
        assert_eq!(rows[0]["finish"], Value::Null);
        assert_eq!(rows[2]["finish"], "wildcard", "ESPN's seed of 1 is ignored");
        assert_eq!(rows[3]["finish"], "division");
        assert_eq!(rows[1]["run"], "Won Super Bowl LVIII");
        assert_eq!(rows[2]["run"], "Lost in the Wild Card round");
        assert!(rows[1]["value"].as_f64().unwrap() > rows[0]["value"].as_f64().unwrap(), "a title season is worth more than a 4-13 one");
        let (rows, _) = summarize(&seasons, 10.0, Some((2023, 12.5)));
        assert_eq!(rows[2]["value"], 12.5, "the season in progress shows the market's own model");
    }

    #[test]
    fn playoff_games_come_from_this_side() {
        let v = json!({ "events": [
            { "date": "2025-02-09T23:30Z", "week": { "text": "Super Bowl" }, "competitions": [{ "neutralSite": true, "notes": [{ "headline": "Super Bowl LIX" }], "status": { "type": { "completed": true } },
                "competitors": [ { "homeAway": "home", "winner": true, "team": { "id": "21", "abbreviation": "PHI" }, "score": { "value": 40, "displayValue": "40" } },
                                 { "homeAway": "away", "winner": false, "team": { "id": "12", "abbreviation": "KC" }, "score": { "value": 22, "displayValue": "22" } } ] }] },
            { "date": "2025-01-18T21:30Z", "week": { "text": "Divisional Round" }, "competitions": [{ "notes": [{ "headline": "AFC Divisional Playoffs" }], "status": { "type": { "completed": true } },
                "competitors": [ { "homeAway": "home", "winner": true, "team": { "id": "12", "abbreviation": "KC" }, "score": { "displayValue": "23" } },
                                 { "homeAway": "away", "winner": false, "team": { "id": "34", "abbreviation": "HOU" }, "score": { "displayValue": "14" } } ] }] }
        ]});
        let g = parse_postseason(&v, "12");
        assert_eq!(g.len(), 2);
        assert_eq!(g[0]["round"], "Divisional Round", "sorted by date");
        assert_eq!(g[0]["score"], "23-14");
        assert_eq!(g[1]["opp"], "PHI");
        assert_eq!(g[1]["result"], "L");
        assert_eq!(run_summary(&g), "Lost Super Bowl LIX");
    }

    #[test]
    fn capital_headlines_are_tidied() {
        assert_eq!(tidy("AFC CHAMPIONSHIP"), "AFC Championship");
        assert_eq!(tidy("SUPER BOWL LIII"), "Super Bowl LIII");
        assert_eq!(tidy("NFC Wild Card Playoffs"), "NFC Wild Card Playoffs");
    }

    #[test]
    fn award_refs_parse() {
        let v = json!({ "items": [{ "$ref": "http://sports.core.api.espn.com/v2/sports/football/leagues/nfl/seasons/2022/awards/477?lang=en&region=us" }] });
        assert_eq!(award_refs(&v), vec![("2022".to_string(), "477".to_string())]);
    }
}

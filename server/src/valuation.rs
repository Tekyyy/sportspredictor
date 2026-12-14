//! The oracle's valuation models — pure functions, no I/O.
//!
//! * Franchises: an editable base valuation ($B) nudged by on-field form.
//! * Players: market value ($M) = what the open market would pay per year
//!   × how many prime years are left × whether they are on the field.
//!
//! Every function returns a breakdown struct, not just a number, so the UI
//! can show exactly why a fair value is what it is.

use serde::{Deserialize, Serialize};

// ---------------------------------------------------------------------------
// positions & injuries
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Pos {
    QB,
    RB,
    WR,
    TE,
    EDGE,
    /// interior defensive line: 4-3 tackles, 3-4 ends and nose tackle
    DL,
    LB,
    CB,
    S,
    /// soccer (the Spanish first division): goalkeeper, defender, midfielder, forward
    GK,
    DEF,
    MID,
    FWD,
}

impl Pos {
    pub fn as_str(self) -> &'static str {
        match self {
            Pos::QB => "QB",
            Pos::RB => "RB",
            Pos::WR => "WR",
            Pos::TE => "TE",
            Pos::EDGE => "EDGE",
            Pos::DL => "DL",
            Pos::LB => "LB",
            Pos::CB => "CB",
            Pos::S => "S",
            Pos::GK => "GK",
            Pos::DEF => "DEF",
            Pos::MID => "MID",
            Pos::FWD => "FWD",
        }
    }

    pub fn is_defense(self) -> bool {
        matches!(self, Pos::EDGE | Pos::DL | Pos::LB | Pos::CB | Pos::S)
    }

    /// display / listing order
    pub fn rank(self) -> u8 {
        match self {
            Pos::QB => 0,
            Pos::WR => 1,
            Pos::RB => 2,
            Pos::TE => 3,
            Pos::EDGE => 4,
            Pos::DL => 5,
            Pos::LB => 6,
            Pos::CB => 7,
            Pos::S => 8,
            Pos::FWD => 9,
            Pos::MID => 10,
            Pos::DEF => 11,
            Pos::GK => 12,
        }
    }
}

pub struct PosParams {
    /// fantasy points per game of a replacement-level starter
    pub replacement: f64,
    /// fantasy points per game of an elite season
    pub elite: f64,
    /// $M per year for a replacement-level starter
    pub apy_floor: f64,
    /// $M per year at the top of the 2026 market
    pub apy_top: f64,
    /// age after which value starts to decay
    pub peak_end: f64,
    /// age at which expected value reaches zero
    pub retire: f64,
    /// relative price volatility of the position (scales funding cap & risk)
    pub vol_class: f64,
    pub max_leverage: u32,
}

pub fn params(p: Pos) -> PosParams {
    match p {
        // replacement ≈ the weakest quarter of starters, elite ≈ the top one
        // or two, calibrated on 2026 weeks 1-10 production
        Pos::QB => PosParams { replacement: 10.0, elite: 25.0, apy_floor: 5.0, apy_top: 60.0, peak_end: 33.0, retire: 40.0, vol_class: 1.0, max_leverage: 5 },
        Pos::RB => PosParams { replacement: 6.0, elite: 24.0, apy_floor: 1.5, apy_top: 20.0, peak_end: 27.0, retire: 33.0, vol_class: 1.4, max_leverage: 4 },
        Pos::WR => PosParams { replacement: 7.0, elite: 24.0, apy_floor: 2.0, apy_top: 40.0, peak_end: 29.0, retire: 34.0, vol_class: 1.1, max_leverage: 5 },
        Pos::TE => PosParams { replacement: 5.0, elite: 16.0, apy_floor: 1.5, apy_top: 20.0, peak_end: 29.0, retire: 35.0, vol_class: 1.1, max_leverage: 5 },
        Pos::EDGE => PosParams { replacement: 3.5, elite: 11.0, apy_floor: 3.0, apy_top: 45.0, peak_end: 29.0, retire: 35.0, vol_class: 1.2, max_leverage: 4 },
        Pos::DL => PosParams { replacement: 2.5, elite: 9.5, apy_floor: 2.0, apy_top: 36.0, peak_end: 29.0, retire: 34.0, vol_class: 1.1, max_leverage: 4 },
        Pos::LB => PosParams { replacement: 5.0, elite: 13.5, apy_floor: 2.0, apy_top: 20.0, peak_end: 28.0, retire: 33.0, vol_class: 1.0, max_leverage: 4 },
        Pos::CB => PosParams { replacement: 3.5, elite: 9.0, apy_floor: 2.0, apy_top: 30.0, peak_end: 28.0, retire: 33.0, vol_class: 1.2, max_leverage: 4 },
        Pos::S => PosParams { replacement: 4.5, elite: 11.0, apy_floor: 2.0, apy_top: 20.0, peak_end: 29.0, retire: 34.0, vol_class: 1.1, max_leverage: 4 },
        // soccer players are priced by value_soccer_player; these only fill the shared fields
        Pos::GK | Pos::DEF | Pos::MID | Pos::FWD => PosParams { replacement: 0.0, elite: 1.0, apy_floor: 1.0, apy_top: 1.0, peak_end: 28.0, retire: 36.0, vol_class: 1.0, max_leverage: 4 },
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Injury {
    #[default]
    Active,
    Questionable,
    Doubtful,
    Out,
    IR,
    Suspended,
}

impl Injury {
    pub fn parse(s: &str) -> Injury {
        let s = s.to_ascii_lowercase();
        if s.contains("reserve") || s == "ir" || s.contains("physically unable") || s.contains("pup") {
            Injury::IR
        } else if s.contains("suspen") {
            Injury::Suspended
        } else if s.contains("out") {
            Injury::Out
        } else if s.contains("doubt") {
            Injury::Doubtful
        } else if s.contains("question") || s.contains("day-to-day") {
            Injury::Questionable
        } else {
            Injury::Active
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Injury::Active => "Active",
            Injury::Questionable => "Questionable",
            Injury::Doubtful => "Doubtful",
            Injury::Out => "Out",
            Injury::IR => "Injured Reserve",
            Injury::Suspended => "Suspended",
        }
    }

    /// value haircut while the player is not fully available
    pub fn availability(self) -> f64 {
        match self {
            Injury::Active => 1.0,
            Injury::Questionable => 0.95,
            Injury::Doubtful => 0.85,
            Injury::Out => 0.75,
            Injury::IR => 0.60,
            Injury::Suspended => 0.80,
        }
    }

    /// risk multiplier: injury news makes prices jumpy, so the desk quotes wider and the
    /// funding cap and crowding charge widen
    pub fn risk(self) -> f64 {
        match self {
            Injury::Active => 1.0,
            Injury::Questionable => 1.25,
            Injury::Doubtful => 1.5,
            Injury::Out => 2.0,
            Injury::IR => 2.5,
            Injury::Suspended => 1.5,
        }
    }

    /// leverage cap while the player is sidelined
    pub fn leverage_cap(self) -> Option<u32> {
        match self {
            Injury::Out | Injury::IR | Injury::Suspended => Some(2),
            _ => None,
        }
    }
}

// ---------------------------------------------------------------------------
// player model
// ---------------------------------------------------------------------------

/// Counting stats for a span of games (a season, or the last five).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct StatLine {
    pub gp: f64,
    pub pass_yds: f64,
    pub pass_td: f64,
    pub ints: f64,
    pub rush_yds: f64,
    pub rush_td: f64,
    pub rec: f64,
    pub rec_yds: f64,
    pub rec_td: f64,
    pub tackles: f64,
    pub sacks: f64,
    pub ff: f64,
    pub fr: f64,
    pub def_int: f64,
    pub pd: f64,
    pub tfl: f64,
    // soccer: appearances are `gp`
    #[serde(default)]
    pub starts: f64,
    #[serde(default)]
    pub goals: f64,
    #[serde(default)]
    pub assists: f64,
    #[serde(default)]
    pub shots: f64,
    #[serde(default)]
    pub shots_on: f64,
    #[serde(default)]
    pub saves: f64,
    /// goals let in while he was in goal
    #[serde(default)]
    pub conceded: f64,
    #[serde(default)]
    pub yellow: f64,
    #[serde(default)]
    pub red: f64,
}

/// Fantasy points for a stat line: PPR for offense, IDP-style for defense.
pub fn fantasy_points(pos: Pos, s: &StatLine) -> f64 {
    if pos.is_defense() {
        s.sacks * 4.0 + s.tackles + s.ff * 3.0 + s.fr * 2.0 + s.def_int * 6.0 + s.pd + s.tfl * 1.5
    } else {
        s.pass_yds / 25.0 + s.pass_td * 4.0 - s.ints * 2.0
            + s.rush_yds / 10.0 + s.rush_td * 6.0
            + s.rec + s.rec_yds / 10.0 + s.rec_td * 6.0
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PlayerInputs {
    pub pos: Pos,
    pub age: f64,
    pub season: StatLine,
    pub last5: StatLine,
    pub status: Injury,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PlayerValuation {
    pub ppg_season: f64,
    pub ppg_last5: f64,
    /// 60/40 season/last-5 blend, shrunk toward the position median
    pub ppg_blend: f64,
    pub replacement: f64,
    pub elite: f64,
    /// production score: 0 = replacement level, 1 = elite
    pub z: f64,
    /// $M per year the open market would pay
    pub apy: f64,
    pub age: f64,
    /// discounted prime years left
    pub eff_years: f64,
    pub availability: f64,
    pub status: String,
    /// $M — the anchor
    pub value: f64,
}

/// 1.0 through the position's peak, linear decay to zero at retirement.
pub fn age_curve(pos: Pos, age: f64) -> f64 {
    let p = params(pos);
    if age <= p.peak_end {
        1.0
    } else {
        (1.0 - (age - p.peak_end) / (p.retire - p.peak_end)).max(0.0)
    }
}

/// Σ_{t=0..9} 0.90^t · age_curve(age + t)
pub fn effective_years(pos: Pos, age: f64) -> f64 {
    (0..10).map(|t| 0.9f64.powi(t) * age_curve(pos, age + t as f64)).sum()
}

const SHRINK_GAMES: f64 = 2.0;

pub fn value_player(inp: &PlayerInputs) -> PlayerValuation {
    let p = params(inp.pos);
    let median = p.replacement + 0.35 * (p.elite - p.replacement);

    let ppg = |s: &StatLine| if s.gp > 0.0 { fantasy_points(inp.pos, s) / s.gp } else { 0.0 };
    let ppg_season = ppg(&inp.season);
    let ppg_last5 = ppg(&inp.last5);

    let raw = if inp.season.gp <= 0.0 {
        median * 0.85
    } else if inp.last5.gp > 0.0 {
        0.6 * ppg_season + 0.4 * ppg_last5
    } else {
        ppg_season
    };
    let gp = inp.season.gp.max(0.0);
    let ppg_blend = (gp * raw + SHRINK_GAMES * median) / (gp + SHRINK_GAMES);

    let z = ((ppg_blend - p.replacement) / (p.elite - p.replacement)).clamp(0.0, 1.25);
    let apy = p.apy_floor + (p.apy_top - p.apy_floor) * z.powf(1.25);
    let eff_years = effective_years(inp.pos, inp.age).max(0.25);
    let availability = inp.status.availability();
    let value = (apy * eff_years * availability).max(0.5);

    PlayerValuation {
        ppg_season,
        ppg_last5,
        ppg_blend,
        replacement: p.replacement,
        elite: p.elite,
        z,
        apy,
        age: inp.age,
        eff_years,
        availability,
        status: inp.status.label().to_string(),
        value,
    }
}

// ---------------------------------------------------------------------------
// college player model
// ---------------------------------------------------------------------------

/// A college player's inputs. `prior` is last season's line, carried into a new season.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CollegeInputs {
    pub pos: Pos,
    pub season: StatLine,
    pub last5: StatLine,
    pub prior: Option<StatLine>,
    pub status: Injury,
}

pub struct CollegeParams {
    /// fantasy points per game of a replacement-level college starter
    pub replacement: f64,
    /// fantasy points per game of an elite college season
    pub elite: f64,
    /// $M a year of endorsement value at replacement level, and at the top
    pub floor: f64,
    pub top: f64,
}

pub fn college_params(p: Pos) -> CollegeParams {
    // like pro: replacement ≈ the weakest quarter of starters, elite ≈ the top one or two;
    // calibrated on the 68 schools' 2026 weeks 1–12 (QB p25 13.2 ppg, RB 7.0, WR 8.0, TE 7.0)
    match p {
        Pos::QB => CollegeParams { replacement: 14.0, elite: 30.0, floor: 0.2, top: 7.0 },
        Pos::RB => CollegeParams { replacement: 7.0, elite: 24.0, floor: 0.1, top: 3.0 },
        Pos::TE => CollegeParams { replacement: 7.0, elite: 16.0, floor: 0.1, top: 1.5 },
        // receivers (and anything else that reaches here)
        _ => CollegeParams { replacement: 8.0, elite: 24.0, floor: 0.1, top: 3.5 },
    }
}

/// What a college player could earn in a year from endorsement (NIL) deals, from his production,
/// marked down by the pro injury factors. No years-left multiplier: players leave early for the
/// draft. Last season carries in at full weight, fading out over his first four games.
pub fn value_college_player(inp: &CollegeInputs) -> PlayerValuation {
    let p = college_params(inp.pos);
    let median = p.replacement + 0.35 * (p.elite - p.replacement);

    let ppg = |s: &StatLine| if s.gp > 0.0 { fantasy_points(inp.pos, s) / s.gp } else { 0.0 };
    let ppg_season = ppg(&inp.season);
    let ppg_last5 = ppg(&inp.last5);
    let current = if inp.season.gp <= 0.0 {
        median * 0.85
    } else if inp.last5.gp > 0.0 {
        0.6 * ppg_season + 0.4 * ppg_last5
    } else {
        ppg_season
    };
    let season_gp = inp.season.gp.max(0.0);
    let (raw, gp) = match &inp.prior {
        Some(prior) if prior.gp > 0.0 => {
            let w = (1.0 - season_gp / 4.0).clamp(0.0, 1.0);
            (w * ppg(prior) + (1.0 - w) * current, season_gp + w * prior.gp)
        }
        _ => (current, season_gp),
    };
    let ppg_blend = (gp * raw + SHRINK_GAMES * median) / (gp + SHRINK_GAMES);

    let z = ((ppg_blend - p.replacement) / (p.elite - p.replacement)).clamp(0.0, 1.0);
    let apy = p.floor + (p.top - p.floor) * z.powf(1.25);
    let availability = inp.status.availability();
    let value = (apy * availability).max(0.05);

    PlayerValuation {
        ppg_season,
        ppg_last5,
        ppg_blend,
        replacement: p.replacement,
        elite: p.elite,
        z,
        apy,
        age: 0.0,
        eff_years: 1.0,
        availability,
        status: inp.status.label().to_string(),
        value,
    }
}

// ---------------------------------------------------------------------------
// franchise model
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct TeamInputs {
    /// editable base valuation, $B
    pub base: f64,
    pub wins: f64,
    pub losses: f64,
    pub ties: f64,
    pub point_diff: f64,
    /// +n = n-game win streak, -n = losing streak
    pub streak: i32,
    pub playoff_seed: Option<u32>,
    /// home/away-adjusted win probability of an in-progress game
    pub live_win_prob: Option<f64>,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct TeamValuation {
    pub base: f64,
    pub win_pct: f64,
    pub record_adj: f64,
    pub point_diff_adj: f64,
    pub streak_adj: f64,
    pub playoff_adj: f64,
    pub live_adj: f64,
    /// total form premium, clamped to ±8%
    pub form: f64,
    /// $B — the anchor
    pub value: f64,
}

pub const TEAM_FORM_CAP: f64 = 0.08;

pub fn value_team(t: &TeamInputs) -> TeamValuation {
    let games = t.wins + t.losses + t.ties;
    let win_pct = if games > 0.0 { (t.wins + 0.5 * t.ties) / games } else { 0.5 };
    // a full season's evidence moves the record term its full ±5%;
    // early-season records count proportionally less
    let confidence = (games / 8.0).min(1.0);
    let record_adj = 0.05 * (win_pct - 0.5) * 2.0 * confidence;
    let point_diff_adj = 0.02 * (t.point_diff / 100.0).tanh();
    let streak_adj = 0.01 * (t.streak.signum() as f64) * (t.streak.unsigned_abs().min(5) as f64) / 5.0;
    let playoff_adj = match t.playoff_seed {
        Some(s) if (1..=7).contains(&s) => 0.01 + if s == 1 { 0.005 } else { 0.0 },
        _ => 0.0,
    };
    let live_adj = t.live_win_prob.map(|p| 0.01 * (p - 0.5) * 2.0).unwrap_or(0.0);
    let form = (record_adj + point_diff_adj + streak_adj + playoff_adj + live_adj).clamp(-TEAM_FORM_CAP, TEAM_FORM_CAP);
    TeamValuation {
        base: t.base,
        win_pct,
        record_adj,
        point_diff_adj,
        streak_adj,
        playoff_adj,
        live_adj,
        form,
        value: t.base * (1.0 + form),
    }
}

// ---------------------------------------------------------------------------
// soccer: clubs and players of the Spanish first division
// ---------------------------------------------------------------------------

/// A club's inputs: the franchise model's, in soccer terms. Draws count a point of three.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ClubInputs {
    /// editable base valuation, $B
    pub base: f64,
    pub wins: f64,
    pub draws: f64,
    pub losses: f64,
    pub goal_diff: f64,
    /// +n = unbeaten in n, −n = n without a win
    pub streak: i32,
    /// place in the table, 1–20 (None before a ball is kicked)
    pub rank: Option<u32>,
    /// clubs in the table
    pub clubs: u32,
    /// share of the points a live game is heading for: P(win) + P(draw) / 3
    pub live_share: Option<f64>,
}

/// The franchise model for a club: the base nudged by points per game, goal difference, the
/// run of form, the place in the table (the top four play in Europe's top cup, the bottom
/// three go down) and a live game, clamped to ±8% like a franchise.
pub fn value_club(c: &ClubInputs) -> TeamValuation {
    let games = c.wins + c.draws + c.losses;
    // points won of points possible; a third of them is about par for a mid-table club
    let win_pct = if games > 0.0 { (3.0 * c.wins + c.draws) / (3.0 * games) } else { 0.45 };
    let confidence = (games / 10.0).min(1.0);
    let record_adj = 0.05 * ((win_pct - 0.45) / 0.45).clamp(-1.0, 1.0) * confidence;
    let point_diff_adj = 0.02 * (c.goal_diff / 20.0).tanh();
    let streak_adj = 0.01 * (c.streak.signum() as f64) * (c.streak.unsigned_abs().min(5) as f64) / 5.0;
    let clubs = if c.clubs == 0 { 20 } else { c.clubs };
    let playoff_adj = match c.rank {
        Some(1) => 0.02,
        Some(r) if r <= 4 => 0.015,
        Some(r) if r <= 6 => 0.0075,
        Some(r) if r + 3 > clubs => -0.02,
        _ => 0.0,
    } * confidence;
    let live_adj = c.live_share.map(|p| 0.01 * (p - 0.45) / 0.45).unwrap_or(0.0);
    let form = (record_adj + point_diff_adj + streak_adj + playoff_adj + live_adj).clamp(-TEAM_FORM_CAP, TEAM_FORM_CAP);
    TeamValuation { base: c.base, win_pct, record_adj, point_diff_adj, streak_adj, playoff_adj, live_adj, form, value: c.base * (1.0 + form) }
}

/// A soccer player's inputs: his season so far, his club's, and his age.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SoccerInputs {
    pub pos: Pos,
    pub age: f64,
    pub season: StatLine,
    /// the club's base valuation, $B: a big club's starters cost more
    pub club_base: f64,
    /// league games the club has played
    pub club_games: f64,
    /// goals the club has let in
    pub club_conceded: f64,
    pub status: Injury,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SoccerValuation {
    /// goals + assists per appearance (forwards and midfielders), or the club's goals let in
    /// per game (defenders and goalkeepers)
    pub per_game: f64,
    pub replacement: f64,
    pub elite: f64,
    /// production score, shrunk toward the middle while he has few games: 0 = replacement, 1 = elite
    pub z: f64,
    /// $M for a regular starter at a $1B club, from z
    pub base: f64,
    /// the club's pull on his price: club value ($B) ^ 0.7
    pub club_scale: f64,
    /// share of the club's games he started
    pub starts_share: f64,
    pub role: f64,
    pub age: f64,
    pub age_factor: f64,
    pub availability: f64,
    pub status: String,
    /// $M — the anchor: a transfer value
    pub value: f64,
}

pub struct SoccerParams {
    pub replacement: f64,
    pub elite: f64,
    /// $M at a $1B club, a replacement-level and an elite regular
    pub floor: f64,
    pub top: f64,
    /// age after which value falls 12% a year
    pub peak_end: f64,
}

pub fn soccer_params(p: Pos) -> SoccerParams {
    match p {
        // forwards: (goals + 0.6 assists) a game; a fringe striker 0.15, a top one 0.85
        Pos::FWD => SoccerParams { replacement: 0.15, elite: 0.85, floor: 8.0, top: 40.0, peak_end: 28.0 },
        // midfielders: (goals + 0.8 assists) a game
        Pos::MID => SoccerParams { replacement: 0.05, elite: 0.45, floor: 7.0, top: 36.0, peak_end: 28.0 },
        // defenders: the club's goals against a game, lower is better (1.8 poor, 0.6 elite)
        Pos::DEF => SoccerParams { replacement: 1.8, elite: 0.6, floor: 5.5, top: 28.0, peak_end: 29.0 },
        // goalkeepers: the same, and they last longer
        _ => SoccerParams { replacement: 1.8, elite: 0.6, floor: 3.5, top: 18.0, peak_end: 31.0 },
    }
}

/// Young players carry a premium (7% a year under 24, at most 50%); past the peak they lose 12%
/// a year, down to 15%.
pub fn soccer_age_factor(pos: Pos, age: f64) -> f64 {
    let peak_end = soccer_params(pos).peak_end;
    if age <= 0.0 {
        1.0
    } else if age < 24.0 {
        (1.0 + 0.07 * (24.0 - age)).min(1.5)
    } else if age <= peak_end {
        1.0
    } else {
        (1.0 - 0.12 * (age - peak_end)).max(0.15)
    }
}

/// games of evidence before a player's own numbers outweigh the middle of the range
const SOCCER_SHRINK_GAMES: f64 = 3.0;
const SOCCER_MEDIAN_Z: f64 = 0.35;

/// A soccer player's transfer value ($M): what a regular of his output is worth at a $1B club,
/// scaled by his club, his share of its starts, his age and his fitness.
pub fn value_soccer_player(inp: &SoccerInputs) -> SoccerValuation {
    let p = soccer_params(inp.pos);
    let s = &inp.season;
    let apps = s.gp.max(0.0);
    let (per_game, raw_z) = match inp.pos {
        Pos::FWD | Pos::MID => {
            let assist_w = if inp.pos == Pos::FWD { 0.6 } else { 0.8 };
            let pg = if apps > 0.0 { (s.goals + assist_w * s.assists) / apps } else { 0.0 };
            (pg, (pg - p.replacement) / (p.elite - p.replacement))
        }
        _ => {
            let pg = if inp.club_games > 0.0 { inp.club_conceded / inp.club_games } else { 1.2 };
            // a defender who scores or sets up goals gets a little on top
            let attack = if apps > 0.0 && inp.pos == Pos::DEF { 0.3 * ((s.goals + 0.8 * s.assists) / apps / 0.3).min(1.0) } else { 0.0 };
            (pg, (p.replacement - pg) / (p.replacement - p.elite) + attack)
        }
    };
    let raw_z = raw_z.clamp(0.0, 1.25);
    let z = (apps * raw_z + SOCCER_SHRINK_GAMES * SOCCER_MEDIAN_Z) / (apps + SOCCER_SHRINK_GAMES);
    let base = p.floor + (p.top - p.floor) * z.powf(1.1);
    let club_scale = inp.club_base.max(0.05).powf(0.7);
    let starts_share = if inp.club_games > 0.0 { (s.starts / inp.club_games).clamp(0.0, 1.0) } else { 0.5 };
    let role = 0.4 + 0.6 * starts_share;
    let age_factor = soccer_age_factor(inp.pos, inp.age);
    let availability = inp.status.availability();
    let value = (base * club_scale * role * age_factor * availability).max(0.25);
    SoccerValuation {
        per_game,
        replacement: p.replacement,
        elite: p.elite,
        z,
        base,
        club_scale,
        starts_share,
        role,
        age: inp.age,
        age_factor,
        availability,
        status: inp.status.label().to_string(),
        value,
    }
}

/// Pre-game win probability implied by a point spread (NFL margin σ ≈ 13.45).
/// `spread` is from this team's perspective: −3.5 means favoured by 3.5.
pub fn win_prob_from_spread(spread: f64) -> f64 {
    normal_cdf(-spread / 13.45)
}

fn normal_cdf(x: f64) -> f64 {
    // Abramowitz-Stegun 7.1.26 erf approximation, |err| < 1.5e-7
    let t = 1.0 / (1.0 + 0.3275911 * (x.abs() / std::f64::consts::SQRT_2));
    let y = 1.0
        - (((((1.061405429 * t - 1.453152027) * t) + 1.421413741) * t - 0.284496736) * t + 0.254829592)
            * t
            * (-(x / std::f64::consts::SQRT_2).powi(2)).exp();
    if x >= 0.0 { 0.5 * (1.0 + y) } else { 0.5 * (1.0 - y) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(gp: f64, pass_yds: f64, pass_td: f64, ints: f64, rush_yds: f64, rush_td: f64, rec: f64, rec_yds: f64, rec_td: f64) -> StatLine {
        StatLine { gp, pass_yds, pass_td, ints, rush_yds, rush_td, rec, rec_yds, rec_td, ..Default::default() }
    }

    /// 10 games, 3,200 passing yards, 30 TD, 5 INT, 400 rushing yards, 5 rushing TD
    fn elite_qb() -> CollegeInputs {
        let s = line(10.0, 3200.0, 30.0, 5.0, 400.0, 5.0, 0.0, 0.0, 0.0);
        let l5 = line(5.0, 1600.0, 15.0, 2.0, 200.0, 2.0, 0.0, 0.0, 0.0);
        CollegeInputs { pos: Pos::QB, season: s, last5: l5, prior: None, status: Injury::Active }
    }

    /// 10 games, 25 catches, 250 yards, 1 TD
    fn replacement_wr() -> CollegeInputs {
        let s = line(10.0, 0.0, 0.0, 0.0, 0.0, 0.0, 25.0, 250.0, 1.0);
        let l5 = line(5.0, 0.0, 0.0, 0.0, 0.0, 0.0, 12.0, 120.0, 0.0);
        CollegeInputs { pos: Pos::WR, season: s, last5: l5, prior: None, status: Injury::Active }
    }

    #[test]
    fn college_best_qb_near_top() {
        let v = value_college_player(&elite_qb());
        assert!(v.value >= 6.0 && v.value <= 7.0, "{}", v.value);
    }

    #[test]
    fn college_replacement_sits_at_floor() {
        let v = value_college_player(&replacement_wr());
        assert!((v.value - 0.1).abs() < 0.05, "{}", v.value);
    }

    #[test]
    fn college_injury_marks_down_by_the_pro_factor() {
        let mut i = elite_qb();
        i.status = Injury::Out;
        let healthy = value_college_player(&elite_qb()).value;
        assert!((value_college_player(&i).value - healthy * Injury::Out.availability()).abs() < 1e-9);
    }

    #[test]
    fn college_never_above_top() {
        let mut i = elite_qb();
        i.season.pass_yds *= 2.0;
        i.last5.pass_yds *= 2.0;
        assert!(value_college_player(&i).value <= college_params(Pos::QB).top + 1e-9);
    }

    #[test]
    fn college_new_season_leans_on_last_season() {
        let mut i = elite_qb();
        i.prior = Some(i.season.clone());
        i.season = StatLine::default();
        i.last5 = StatLine::default();
        assert!(value_college_player(&i).value > 5.0, "carry-over, not the no-games default");
    }

    #[test]
    fn college_carry_over_gone_after_four_games() {
        let mut i = elite_qb();
        i.prior = Some(i.season.clone());
        i.season = line(4.0, 500.0, 2.0, 4.0, 40.0, 0.0, 0.0, 0.0, 0.0);
        i.last5 = i.season.clone();
        assert!(value_college_player(&i).value < 0.5, "{}", value_college_player(&i).value);
    }

    #[test]
    fn college_tops_by_position() {
        assert_eq!([Pos::QB, Pos::RB, Pos::WR, Pos::TE].map(|p| (college_params(p).floor, college_params(p).top)), [(0.2, 7.0), (0.1, 3.0), (0.1, 3.5), (0.1, 1.5)]);
    }

    fn qb(age: f64, gp: f64, yds: f64, td: f64, int: f64) -> PlayerInputs {
        PlayerInputs {
            pos: Pos::QB,
            age,
            season: StatLine { gp, pass_yds: yds, pass_td: td, ints: int, ..Default::default() },
            last5: StatLine::default(),
            status: Injury::Active,
        }
    }

    #[test]
    fn fantasy_scoring() {
        let s = StatLine { gp: 1.0, pass_yds: 250.0, pass_td: 2.0, ints: 1.0, rush_yds: 20.0, ..Default::default() };
        assert!((fantasy_points(Pos::QB, &s) - (10.0 + 8.0 - 2.0 + 2.0)).abs() < 1e-9);
        let r = StatLine { gp: 1.0, rec: 6.0, rec_yds: 80.0, rec_td: 1.0, ..Default::default() };
        assert!((fantasy_points(Pos::WR, &r) - 20.0).abs() < 1e-9);
    }

    #[test]
    fn better_and_younger_is_worth_more() {
        let star = value_player(&qb(26.0, 10.0, 3000.0, 25.0, 5.0));
        let vet = value_player(&qb(36.0, 10.0, 3000.0, 25.0, 5.0));
        let backup = value_player(&qb(26.0, 10.0, 1800.0, 8.0, 9.0));
        assert!(star.value > vet.value);
        assert!(star.value > backup.value);
        assert!(star.z > backup.z);
    }

    #[test]
    fn injury_haircut() {
        let mut a = qb(28.0, 9.0, 2500.0, 20.0, 5.0);
        let healthy = value_player(&a).value;
        a.status = Injury::IR;
        let hurt = value_player(&a).value;
        assert!((hurt / healthy - 0.6).abs() < 1e-9);
    }

    #[test]
    fn age_curve_shape() {
        assert_eq!(age_curve(Pos::RB, 24.0), 1.0);
        assert!(age_curve(Pos::RB, 30.0) < 0.6);
        assert_eq!(age_curve(Pos::RB, 34.0), 0.0);
        assert!(effective_years(Pos::QB, 25.0) > effective_years(Pos::QB, 35.0));
    }

    #[test]
    fn team_form_is_bounded() {
        let great = value_team(&TeamInputs { base: 10.0, wins: 16.0, losses: 0.0, point_diff: 300.0, streak: 16, playoff_seed: Some(1), live_win_prob: Some(1.0), ..Default::default() });
        assert!((great.value - 10.8).abs() < 1e-9);
        let bad = value_team(&TeamInputs { base: 10.0, wins: 0.0, losses: 9.0, point_diff: -200.0, streak: -9, ..Default::default() });
        assert!(bad.value < 10.0 && bad.value >= 9.2);
    }

    #[test]
    fn spread_to_win_prob() {
        assert!((win_prob_from_spread(0.0) - 0.5).abs() < 1e-6);
        let fav = win_prob_from_spread(-7.0);
        assert!(fav > 0.65 && fav < 0.75, "{fav}");
    }

    fn soccer(pos: Pos, age: f64, apps: f64, starts: f64, goals: f64, assists: f64, club_base: f64) -> SoccerInputs {
        SoccerInputs {
            pos,
            age,
            season: StatLine { gp: apps, starts, goals, assists, ..Default::default() },
            club_base,
            club_games: 12.0,
            club_conceded: 10.0,
            status: Injury::Active,
        }
    }

    #[test]
    fn a_top_striker_at_a_giant_is_a_nine_figure_player() {
        // 13 goals and 2 assists in 12 starts at a $6.75B club, aged 27
        let v = value_soccer_player(&soccer(Pos::FWD, 27.0, 12.0, 12.0, 13.0, 2.0, 6.75));
        assert!(v.value > 140.0 && v.value < 230.0, "{}", v.value);
    }

    #[test]
    fn a_small_club_regular_is_a_few_million() {
        let v = value_soccer_player(&soccer(Pos::MID, 28.0, 12.0, 12.0, 1.0, 1.0, 0.25));
        assert!(v.value > 2.0 && v.value < 10.0, "{}", v.value);
    }

    #[test]
    fn the_same_output_is_worth_more_at_a_bigger_club_younger_and_starting() {
        let base = value_soccer_player(&soccer(Pos::FWD, 27.0, 12.0, 12.0, 5.0, 2.0, 1.0)).value;
        assert!(value_soccer_player(&soccer(Pos::FWD, 27.0, 12.0, 12.0, 5.0, 2.0, 3.0)).value > base);
        assert!(value_soccer_player(&soccer(Pos::FWD, 20.0, 12.0, 12.0, 5.0, 2.0, 1.0)).value > base);
        assert!(value_soccer_player(&soccer(Pos::FWD, 33.0, 12.0, 12.0, 5.0, 2.0, 1.0)).value < base);
        assert!(value_soccer_player(&soccer(Pos::FWD, 27.0, 12.0, 3.0, 5.0, 2.0, 1.0)).value < base);
    }

    #[test]
    fn defenders_and_keepers_ride_on_the_clubs_defence() {
        let mut tight = soccer(Pos::DEF, 26.0, 12.0, 12.0, 0.0, 0.0, 1.0);
        tight.club_conceded = 6.0;
        let mut leaky = tight.clone();
        leaky.club_conceded = 24.0;
        assert!(value_soccer_player(&tight).value > value_soccer_player(&leaky).value);
        let mut gk = tight.clone();
        gk.pos = Pos::GK;
        assert!(value_soccer_player(&gk).value < value_soccer_player(&tight).value, "keepers price below defenders");
    }

    #[test]
    fn few_games_pull_toward_the_middle_and_injury_marks_down() {
        let one = value_soccer_player(&soccer(Pos::FWD, 25.0, 1.0, 1.0, 3.0, 0.0, 1.0));
        assert!(one.z < 0.8, "a hat-trick in one game is not an elite season: {}", one.z);
        let mut hurt = soccer(Pos::FWD, 25.0, 12.0, 12.0, 5.0, 2.0, 1.0);
        let fit = value_soccer_player(&hurt).value;
        hurt.status = Injury::Out;
        assert!((value_soccer_player(&hurt).value / fit - 0.75).abs() < 1e-9);
    }

    #[test]
    fn soccer_ages() {
        assert!((soccer_age_factor(Pos::MID, 19.0) - 1.35).abs() < 1e-9);
        assert_eq!(soccer_age_factor(Pos::MID, 26.0), 1.0);
        assert!((soccer_age_factor(Pos::MID, 30.0) - 0.76).abs() < 1e-9);
        assert_eq!(soccer_age_factor(Pos::GK, 31.0), 1.0, "keepers peak later");
        assert_eq!(soccer_age_factor(Pos::FWD, 45.0), 0.15);
    }

    #[test]
    fn club_form_moves_within_the_cap() {
        let top = value_club(&ClubInputs { base: 6.0, wins: 11.0, draws: 0.0, losses: 1.0, goal_diff: 35.0, streak: 5, rank: Some(1), clubs: 20, live_share: None });
        assert!(top.form > 0.06 && top.form <= TEAM_FORM_CAP, "{}", top.form);
        let bottom = value_club(&ClubInputs { base: 0.2, wins: 1.0, draws: 3.0, losses: 8.0, goal_diff: -15.0, streak: -4, rank: Some(20), clubs: 20, live_share: None });
        assert!(bottom.form < -0.06 && bottom.form >= -TEAM_FORM_CAP, "{}", bottom.form);
        assert!((top.value - 6.0 * (1.0 + top.form)).abs() < 1e-9);
        let blank = value_club(&ClubInputs { base: 1.0, clubs: 20, ..Default::default() });
        assert_eq!(blank.value, 1.0, "no games, no form");
    }
}

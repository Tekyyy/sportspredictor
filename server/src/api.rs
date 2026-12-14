//! REST + WebSocket gateway.

use crate::exchange::{AcctKind, Exchange, OrderType, PlaceParams, Tif, STARTING_BALANCE};
use crate::feed::FeedData;
use crate::market::{rollup, Candle, Kind, League, Venue};
use crate::util::{now_ts, random_token};
use crate::valuation::{self, TeamInputs};
use argon2::password_hash::{rand_core::OsRng, PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::Argon2;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use engine::Side;
use parking_lot::{Mutex, RwLock};
use rust_decimal::Decimal;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

#[derive(Clone)]
pub struct AppState {
    pub ex: Arc<Mutex<Exchange>>,
    pub feed: Arc<RwLock<FeedData>>,
    /// the college feed: schools, starters, games and odds (same shapes as the pro feed)
    pub college_feed: Arc<RwLock<FeedData>>,
    /// the Spanish feed: clubs, starters, the table, fixtures and three-way odds
    pub spain_feed: Arc<RwLock<FeedData>>,
    /// latest serialized /api/markets payload, rebuilt once a second
    pub markets_cache: Arc<RwLock<Arc<String>>>,
    pub refresh_requested: Arc<AtomicBool>,
    /// outbound client for Polymarket / Kalshi reads
    pub client: crate::feed::Client,
    /// (fetched ts, payload) per "game:source", so the game page can poll
    /// without hammering the venues
    pub venue_cache: Arc<Mutex<std::collections::HashMap<String, (i64, Value)>>>,
    /// ESPN history, careers and stat pages, kept on disk across restarts
    pub espn: Arc<crate::espncache::EspnCache>,
    /// team logos and player headshots, kept on disk and served from /img/
    pub images: Arc<crate::imgcache::ImageCache>,
    /// emails left for an invitation, kept in data/waitlist.json
    pub waitlist: Arc<crate::waitlist::Waitlist>,
    /// the trading API's rate limits and client order ids
    pub gateway: Arc<crate::gateway::Gateway>,
}

pub struct ApiError(pub StatusCode, pub String);

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(json!({ "error": self.1 }))).into_response()
    }
}

impl From<String> for ApiError {
    fn from(e: String) -> Self {
        ApiError(StatusCode::BAD_REQUEST, e)
    }
}

type ApiResult = Result<Json<Value>, ApiError>;

fn bad(msg: &str) -> ApiError {
    ApiError(StatusCode::BAD_REQUEST, msg.to_string())
}

fn token_of(headers: &HeaderMap) -> Option<String> {
    let h = headers.get("authorization")?.to_str().ok()?;
    h.strip_prefix("Bearer ").map(|t| t.trim().to_string())
}

pub(crate) fn auth(st: &AppState, headers: &HeaderMap) -> Result<i64, ApiError> {
    let t = token_of(headers).ok_or(ApiError(StatusCode::UNAUTHORIZED, "sign in first".into()))?;
    st.ex.lock().sessions.get(&t).copied().ok_or(ApiError(StatusCode::UNAUTHORIZED, "your session expired — sign in again".into()))
}

fn admin(st: &AppState, headers: &HeaderMap) -> Result<i64, ApiError> {
    let id = auth(st, headers)?;
    if st.ex.lock().accounts.get(&id).map(|a| a.is_admin).unwrap_or(false) {
        Ok(id)
    } else {
        Err(ApiError(StatusCode::FORBIDDEN, "admin only".into()))
    }
}

pub fn router(st: AppState) -> Router {
    Router::new()
        .route("/api/register", post(register))
        .route("/api/login", post(login))
        .route("/api/logout", post(logout))
        .route("/api/waitlist", post(join_waitlist))
        .route("/api/me", get(me))
        .route("/api/markets", get(markets))
        .route("/api/market/{sym}", get(market_detail))
        .route("/api/candles", get(candles))
        .route("/api/sparklines", get(sparklines))
        .route("/api/orders", post(place_order))
        .route("/api/rfq", post(request_quote))
        .route("/api/rfq/accept", post(accept_quote))
        .route("/api/cancel", post(cancel))
        .route("/api/cancel_all", post(cancel_all))
        .route("/api/close", post(close_position))
        .route("/api/leverage", post(set_leverage))
        .route("/api/games", get(games))
        .route("/api/game/{id}", get(game_detail))
        .route("/api/game/{id}/markets", get(game_markets))
        .route("/api/player/{sym}/stats", get(player_stats))
        .route("/api/team/{sym}/stats", get(team_stats))
        .route("/api/teams", get(teams))
        .route("/api/leaderboard", get(leaderboard))
        .route("/api/funding", get(funding_feed))
        .route("/api/admin/state", get(admin_state))
        .route("/api/admin/toggle", post(admin_toggle))
        .route("/api/admin/force_funding", post(admin_force_funding))
        .route("/api/admin/refresh", post(admin_refresh))
        .route("/api/admin/deposit", post(admin_deposit))
        .route("/api/admin/desk", get(admin_desk).post(admin_desk_set))
        .route("/api/admin/desk/repeg", post(admin_desk_repeg))
        .route("/api/admin/venue", post(admin_venue))
        .route("/img/{*path}", get(crate::imgcache::serve))
        .route("/ws", get(ws_upgrade))
        .route("/v1/ws", get(ws_upgrade))
        .merge(crate::gateway::router(st.clone()))
        .with_state(st)
}

// ---------------------------------------------------------------------------
// auth
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct Creds {
    username: String,
    password: String,
}

pub fn hash_password(pw: &str) -> String {
    let salt = SaltString::generate(&mut OsRng);
    Argon2::default().hash_password(pw.as_bytes(), &salt).map(|h| h.to_string()).unwrap_or_default()
}

fn verify_password(pw: &str, hash: &str) -> bool {
    PasswordHash::new(hash).map(|h| Argon2::default().verify_password(pw.as_bytes(), &h).is_ok()).unwrap_or(false)
}

fn valid_username(u: &str) -> bool {
    (3..=20).contains(&u.len()) && u.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

async fn register(State(st): State<AppState>, Json(c): Json<Creds>) -> ApiResult {
    let username = c.username.trim().to_string();
    if !valid_username(&username) {
        return Err(bad("usernames are 3–20 letters, numbers or underscores"));
    }
    if c.password.len() < 6 {
        return Err(bad("passwords need at least 6 characters"));
    }
    {
        let ex = st.ex.lock();
        if !ex.registration_open {
            return Err(ApiError(StatusCode::FORBIDDEN, "registration is closed — ask an admin for an account".into()));
        }
        if ex.by_name.contains_key(&username.to_lowercase()) {
            return Err(bad("that username is taken"));
        }
    }
    let pw = c.password.clone();
    let hash = tokio::task::spawn_blocking(move || hash_password(&pw)).await.unwrap_or_default();
    let mut ex = st.ex.lock();
    let id = ex.create_account(&username, &hash, AcctKind::Human, STARTING_BALANCE, false)?;
    let token = random_token();
    ex.sessions.insert(token.clone(), id);
    Ok(Json(json!({ "token": token, "me": ex.account_view(id) })))
}

async fn login(State(st): State<AppState>, Json(c): Json<Creds>) -> ApiResult {
    let found = {
        let ex = st.ex.lock();
        ex.by_name
            .get(&c.username.trim().to_lowercase())
            .and_then(|id| ex.accounts.get(id))
            .filter(|a| a.kind == AcctKind::Human)
            .map(|a| (a.id, a.pw_hash.clone()))
    };
    let Some((id, hash)) = found else {
        return Err(ApiError(StatusCode::UNAUTHORIZED, "wrong username or password".into()));
    };
    let pw = c.password.clone();
    let ok = tokio::task::spawn_blocking(move || verify_password(&pw, &hash)).await.unwrap_or(false);
    if !ok {
        return Err(ApiError(StatusCode::UNAUTHORIZED, "wrong username or password".into()));
    }
    let mut ex = st.ex.lock();
    let token = random_token();
    ex.sessions.insert(token.clone(), id);
    Ok(Json(json!({ "token": token, "me": ex.account_view(id) })))
}

async fn logout(State(st): State<AppState>, headers: HeaderMap) -> ApiResult {
    if let Some(t) = token_of(&headers) {
        st.ex.lock().sessions.remove(&t);
    }
    Ok(Json(json!({ "ok": true })))
}

async fn me(State(st): State<AppState>, headers: HeaderMap) -> ApiResult {
    let id = auth(&st, &headers)?;
    Ok(Json(st.ex.lock().account_view(id)))
}

/// POST /api/waitlist: an email for the invitation list, from the landing page's form
/// (multipart FormData) or the app (JSON). Joining twice is fine and says so.
async fn join_waitlist(State(st): State<AppState>, headers: HeaderMap, body: axum::body::Bytes) -> ApiResult {
    use crate::waitlist::{clean_email, email_field, Joined};
    let unusable = || bad("write an email address with an @, like name@example.com");
    let ct = headers.get(axum::http::header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("");
    let (raw, from) = email_field(ct, &body).ok_or_else(unusable)?;
    let email = clean_email(&raw).ok_or_else(unusable)?;
    let from = if from.as_deref() == Some("app") { "app" } else { "landing" };
    let list = st.waitlist.clone();
    let not_saved = || ApiError(StatusCode::INTERNAL_SERVER_ERROR, "the waitlist couldn't be saved just now — try again in a minute".into());
    match tokio::task::spawn_blocking(move || list.join(email, from)).await.map_err(|_| not_saved())?.map_err(|_| not_saved())? {
        Joined::New => Ok(Json(json!({ "ok": true, "already": false }))),
        Joined::Already => Ok(Json(json!({ "ok": true, "already": true }))),
        Joined::Full => Err(ApiError(StatusCode::SERVICE_UNAVAILABLE, "the waitlist is full for now — try again later".into())),
    }
}

// ---------------------------------------------------------------------------
// market data
// ---------------------------------------------------------------------------

async fn markets(State(st): State<AppState>) -> Response {
    let body = st.markets_cache.read().clone();
    ([("content-type", "application/json")], body.as_ref().clone()).into_response()
}

/// Season fair-value path of a franchise, replayed game by game.
/// A standing's record the way its league writes it: W-L(-T) in football, W-D-L in soccer.
fn record_of(league: League, s: &crate::feed::Standing) -> String {
    if league == League::Spain { crate::spain::record(s) } else { s.record() }
}

/// A club's fair value through this season, game by game, on the club model (the place in the
/// table only counts live, so the path leaves it out).
fn club_value_path(feed: &FeedData, abbr: &str, base: f64) -> Vec<Value> {
    let (mut w, mut d, mut l, mut gd, mut streak) = (0.0, 0.0, 0.0, 0.0, 0i32);
    let clubs = feed.teams.len() as u32;
    let mut out = vec![];
    let mine: Vec<&crate::feed::Game> = feed.games.iter().filter(|g| g.home.abbr == abbr || g.away.abbr == abbr).collect();
    if let Some(ts) = mine.iter().map(|g| g.ts).min() {
        out.push(json!({ "ts": ts - 7 * 86400, "value": base, "label": "Before the season" }));
    }
    for g in mine.into_iter().filter(|g| g.state == "post") {
        let (us, them, opp, home) = if g.home.abbr == abbr {
            (g.home.score.unwrap_or(0), g.away.score.unwrap_or(0), g.away.abbr.clone(), true)
        } else {
            (g.away.score.unwrap_or(0), g.home.score.unwrap_or(0), g.home.abbr.clone(), false)
        };
        let result = match us.cmp(&them) {
            std::cmp::Ordering::Greater => {
                w += 1.0;
                streak = if streak > 0 { streak + 1 } else { 1 };
                "W"
            }
            std::cmp::Ordering::Less => {
                l += 1.0;
                streak = if streak < 0 { streak - 1 } else { -1 };
                "L"
            }
            std::cmp::Ordering::Equal => {
                d += 1.0;
                streak = if streak >= 0 { streak + 1 } else { -1 };
                "D"
            }
        };
        gd += (us - them) as f64;
        let v = valuation::value_club(&valuation::ClubInputs { base, wins: w, draws: d, losses: l, goal_diff: gd, streak, rank: None, clubs, live_share: None });
        out.push(json!({
            "ts": g.ts, "value": v.value, "week": g.week,
            "result": result, "atVs": if home { "vs" } else { "@" }, "opp": opp.clone(), "score": format!("{us}-{them}"),
            "record": format!("{w}-{d}-{l}"),
            "label": format!("Rd {} {} {} {} {}-{}", g.week, result, if home { "vs" } else { "@" }, opp, us, them),
        }));
    }
    out
}

fn team_value_path(feed: &FeedData, abbr: &str, base: f64) -> Vec<Value> {
    let mut wins = 0.0;
    let mut losses = 0.0;
    let mut ties = 0.0;
    let mut pd = 0.0;
    let mut streak: i32 = 0;
    let mut out = vec![];
    let first = feed.games.iter().filter(|g| g.home.abbr == abbr || g.away.abbr == abbr).map(|g| g.ts).min();
    if let Some(ts) = first {
        out.push(json!({ "ts": ts - 7 * 86400, "value": base, "label": "Preseason" }));
    }
    for g in feed.games.iter().filter(|g| g.state == "post" && (g.home.abbr == abbr || g.away.abbr == abbr)) {
        let (us, them, opp, home) = if g.home.abbr == abbr {
            (g.home.score.unwrap_or(0), g.away.score.unwrap_or(0), g.away.abbr.clone(), true)
        } else {
            (g.away.score.unwrap_or(0), g.home.score.unwrap_or(0), g.home.abbr.clone(), false)
        };
        let result = match us.cmp(&them) {
            std::cmp::Ordering::Greater => {
                wins += 1.0;
                streak = if streak > 0 { streak + 1 } else { 1 };
                "W"
            }
            std::cmp::Ordering::Less => {
                losses += 1.0;
                streak = if streak < 0 { streak - 1 } else { -1 };
                "L"
            }
            std::cmp::Ordering::Equal => {
                ties += 1.0;
                streak = 0;
                "T"
            }
        };
        pd += (us - them) as f64;
        let v = valuation::value_team(&TeamInputs { base, wins, losses, ties, point_diff: pd, streak, playoff_seed: None, live_win_prob: None });
        out.push(json!({
            "ts": g.ts, "value": v.value, "week": g.week,
            "result": result, "atVs": if home { "vs" } else { "@" }, "opp": opp.clone(), "score": format!("{us}-{them}"),
            "record": if ties > 0.0 { format!("{wins}-{losses}-{ties}") } else { format!("{wins}-{losses}") },
            "label": format!("Wk {} {} {} {} {}-{}", g.week, result, if home { "vs" } else { "@" }, opp, us, them),
        }));
    }
    out
}

async fn market_detail(State(st): State<AppState>, Path(sym): Path<String>) -> ApiResult {
    let sym = sym.to_uppercase();
    let (mut detail, kind, team, espn_id, league) = {
        let ex = st.ex.lock();
        let d = ex.market_detail(&sym).ok_or(ApiError(StatusCode::NOT_FOUND, format!("no market called {sym}")))?;
        let m = &ex.markets[&sym];
        (d, m.kind, m.team.clone(), m.espn_id.clone(), m.league)
    };
    // a team code means a pro team or a school depending on the league ("MIA" is both)
    let feed = feed_of(&st, league).read();
    let t = feed.team(&team).cloned();
    let standing = feed.standings.get(&team).cloned();
    let roster: Vec<Value> = {
        let ex = st.ex.lock();
        ex.team_players(&team, league)
            .into_iter()
            .map(|m| json!({ "symbol": m.symbol, "name": m.name, "pos": m.pos.map(|p| p.as_str()), "mark": m.mark, "image": m.image, "status": m.status.label() }))
            .collect()
    };
    let extra = json!({
        "team": t,
        "standing": standing.as_ref().map(|s| json!({ "record": record_of(league, s), "conference": s.conference, "pointDiff": s.point_diff, "streak": s.streak, "seed": s.seed, "pointsFor": s.points_for, "pointsAgainst": s.points_against })),
        "nextGame": feed.next_game(&team),
        "lastGame": feed.last_game(&team),
        "roster": roster,
        "player": if kind == Kind::Player { feed.players.iter().find(|p| p.espn_id == espn_id).map(|p| json!(p)) } else { None },
        "valuePath": match (kind, league) {
            (Kind::Team, League::Spain) => json!(club_value_path(&feed, &team, t.as_ref().map(|t| t.base).unwrap_or(0.0))),
            (Kind::Team, _) => json!(team_value_path(&feed, &team, t.as_ref().map(|t| t.base).unwrap_or(0.0))),
            _ => Value::Null,
        },
    });
    if let (Some(d), Some(e)) = (detail.as_object_mut(), extra.as_object()) {
        for (k, v) in e {
            d.insert(k.clone(), v.clone());
        }
    }
    Ok(Json(detail))
}

#[derive(Deserialize)]
struct CandleQuery {
    market: String,
    tf: Option<i64>,
    limit: Option<usize>,
}

fn aggregate(series: &std::collections::VecDeque<Candle>, tf: i64, limit: usize) -> Vec<Value> {
    let out = rollup(series, tf);
    let skip = out.len().saturating_sub(limit);
    out.into_iter().skip(skip).map(|c| json!([c.ts, c.o, c.h, c.l, c.c, c.i, c.v])).collect()
}

async fn candles(State(st): State<AppState>, Query(q): Query<CandleQuery>) -> ApiResult {
    let tf = q.tf.unwrap_or(60);
    let limit = q.limit.unwrap_or(500).min(2000);
    let ex = st.ex.lock();
    let m = ex.markets.get(&q.market.to_uppercase()).ok_or(bad("unknown market"))?;
    // days come from the year of daily candles, hours from the 30 days of hourly ones
    let (series, tf) = if tf >= 86_400 {
        (&m.candles_1d, tf - tf % 86_400)
    } else if tf >= 3600 {
        (&m.candles_1h, tf - tf % 3600)
    } else {
        (&m.candles_1m, (tf.max(60) / 60) * 60)
    };
    Ok(Json(json!({ "market": m.symbol, "tf": tf, "candles": aggregate(series, tf, limit) })))
}

/// Up to 48 evenly spaced mark closes over the last 24h for every market.
async fn sparklines(State(st): State<AppState>) -> ApiResult {
    let ex = st.ex.lock();
    let now = now_ts();
    let mut out = serde_json::Map::new();
    for m in ex.markets.values() {
        let pts: Vec<&Candle> = m.candles_1m.iter().filter(|c| c.ts >= now - 86400).collect();
        let n = pts.len();
        let series: Vec<f64> = if n <= 48 {
            pts.iter().map(|c| c.c).collect()
        } else {
            (0..48).map(|i| pts[(i * (n - 1)) / 47].c).collect()
        };
        out.insert(m.symbol.clone(), json!(series));
    }
    Ok(Json(Value::Object(out)))
}

// ---------------------------------------------------------------------------
// trading
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OrderReq {
    market: String,
    side: String,
    #[serde(rename = "type")]
    kind: Option<String>,
    qty: Decimal,
    price: Option<Decimal>,
    tif: Option<String>,
    post_only: Option<bool>,
    reduce_only: Option<bool>,
}

async fn place_order(State(st): State<AppState>, headers: HeaderMap, Json(r): Json<OrderReq>) -> ApiResult {
    let id = auth(&st, &headers)?;
    let side = match r.side.as_str() {
        "buy" | "long" => Side::Buy,
        "sell" | "short" => Side::Sell,
        _ => return Err(bad("side must be buy or sell")),
    };
    let kind = match r.kind.as_deref().unwrap_or("limit") {
        "limit" => OrderType::Limit,
        "market" => OrderType::Market,
        _ => return Err(bad("type must be limit or market")),
    };
    let tif = match r.tif.as_deref().unwrap_or("gtc") {
        "gtc" => Tif::Gtc,
        "ioc" => Tif::Ioc,
        "fok" => Tif::Fok,
        _ => return Err(bad("tif must be gtc, ioc or fok")),
    };
    let p = PlaceParams {
        market: r.market.to_uppercase(),
        side,
        kind,
        qty: r.qty,
        price: r.price,
        tif,
        post_only: r.post_only.unwrap_or(false),
        reduce_only: r.reduce_only.unwrap_or(false),
    };
    let mut ex = st.ex.lock();
    let ack = ex.place_order(id, p)?;
    Ok(Json(json!({ "ack": ack, "me": ex.account_view(id) })))
}

#[derive(Deserialize)]
struct QuoteReq {
    market: String,
    qty: Decimal,
}

/// Ask the desk for a firm two-way price (RFQ markets).
async fn request_quote(State(st): State<AppState>, headers: HeaderMap, Json(r): Json<QuoteReq>) -> ApiResult {
    let id = auth(&st, &headers)?;
    let q = st.ex.lock().request_quote(id, &r.market.to_uppercase(), r.qty)?;
    Ok(Json(json!({ "quote": q })))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AcceptReq {
    quote_id: u64,
    side: String,
    reduce_only: Option<bool>,
}

pub(crate) fn parse_side(s: &str) -> Result<Side, ApiError> {
    match s {
        "buy" | "long" => Ok(Side::Buy),
        "sell" | "short" => Ok(Side::Sell),
        _ => Err(bad("side must be buy or sell")),
    }
}

/// Take a quote: buy at its ask or sell at its bid.
async fn accept_quote(State(st): State<AppState>, headers: HeaderMap, Json(r): Json<AcceptReq>) -> ApiResult {
    let id = auth(&st, &headers)?;
    let side = parse_side(&r.side)?;
    let mut ex = st.ex.lock();
    let ack = ex.accept_quote(id, r.quote_id, side, r.reduce_only.unwrap_or(false))?;
    Ok(Json(json!({ "ack": ack, "me": ex.account_view(id) })))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CancelReq {
    order_id: u64,
}

async fn cancel(State(st): State<AppState>, headers: HeaderMap, Json(r): Json<CancelReq>) -> ApiResult {
    let id = auth(&st, &headers)?;
    let mut ex = st.ex.lock();
    ex.cancel_order(id, r.order_id)?;
    Ok(Json(json!({ "ok": true, "me": ex.account_view(id) })))
}

#[derive(Deserialize)]
struct MarketReq {
    market: Option<String>,
}

async fn cancel_all(State(st): State<AppState>, headers: HeaderMap, Json(r): Json<MarketReq>) -> ApiResult {
    let id = auth(&st, &headers)?;
    let mut ex = st.ex.lock();
    let sym = r.market.map(|s| s.to_uppercase());
    let n = ex.cancel_all(id, sym.as_deref());
    Ok(Json(json!({ "cancelled": n, "me": ex.account_view(id) })))
}

async fn close_position(State(st): State<AppState>, headers: HeaderMap, Json(r): Json<MarketReq>) -> ApiResult {
    let id = auth(&st, &headers)?;
    let sym = r.market.ok_or(bad("which market?"))?.to_uppercase();
    let mut ex = st.ex.lock();
    let size = ex.position(id, &sym).size;
    if size.is_zero() {
        return Err(bad("you have no position in that market"));
    }
    let side = if size > Decimal::ZERO { Side::Sell } else { Side::Buy };
    let mut p = PlaceParams::market(&sym, side, size.abs());
    p.reduce_only = true;
    let ack = ex.place_order(id, p)?;
    Ok(Json(json!({ "ack": ack, "me": ex.account_view(id) })))
}

#[derive(Deserialize)]
struct LeverageReq {
    market: String,
    leverage: u32,
}

async fn set_leverage(State(st): State<AppState>, headers: HeaderMap, Json(r): Json<LeverageReq>) -> ApiResult {
    let id = auth(&st, &headers)?;
    let mut ex = st.ex.lock();
    let lev = ex.set_leverage(id, &r.market.to_uppercase(), r.leverage)?;
    Ok(Json(json!({ "leverage": lev, "me": ex.account_view(id) })))
}

// ---------------------------------------------------------------------------
// league
// ---------------------------------------------------------------------------

#[derive(Deserialize, Default)]
pub struct LeagueQuery {
    league: Option<String>,
}

/// "college" means college, "spain" the Spanish clubs; anything else (or nothing) means pro.
pub fn league_param(q: Option<&str>) -> League {
    match q {
        Some("college") => League::College,
        Some("spain") => League::Spain,
        _ => League::Pro,
    }
}

fn feed_of(st: &AppState, league: League) -> &Arc<RwLock<FeedData>> {
    match league {
        League::Pro => &st.feed,
        League::College => &st.college_feed,
        League::Spain => &st.spain_feed,
    }
}

async fn games(State(st): State<AppState>, Query(q): Query<LeagueQuery>) -> ApiResult {
    let feed = feed_of(&st, league_param(q.league.as_deref())).read();
    let games: Vec<Value> = feed
        .games
        .iter()
        .map(|g| {
            let implied = g.spread_home.map(valuation::win_prob_from_spread);
            json!({ "game": g, "homeImpliedWinProb": implied })
        })
        .collect();
    Ok(Json(json!({
        "season": feed.season, "seasonType": feed.season_type, "week": feed.week,
        "scoresTs": feed.scores_ts, "source": feed.source, "games": games,
    })))
}

async fn game_detail(State(st): State<AppState>, Path(id): Path<String>, Query(q): Query<LeagueQuery>) -> ApiResult {
    let league = league_param(q.league.as_deref());
    let feed = feed_of(&st, league).read();
    let g = feed.games.iter().find(|g| g.id == id).ok_or(ApiError(StatusCode::NOT_FOUND, "no game with that id".into()))?;
    let side = |abbr: &str| {
        json!({
            "team": feed.team(abbr),
            "standing": feed.standings.get(abbr),
            "record": feed.standings.get(abbr).map(|s| record_of(league, s)),
        })
    };
    Ok(Json(json!({
        "game": g,
        "homeImpliedWinProb": g.spread_home.map(valuation::win_prob_from_spread),
        "home": side(&g.home.abbr),
        "away": side(&g.away.abbr),
    })))
}

#[derive(Deserialize)]
struct VenueQuery {
    source: Option<String>,
    league: Option<String>,
}

const VENUE_TTL_SECS: i64 = 20;

async fn game_markets(State(st): State<AppState>, Path(id): Path<String>, Query(q): Query<VenueQuery>) -> ApiResult {
    let source = match q.source.as_deref() {
        Some("kalshi") => "kalshi",
        _ => "polymarket",
    };
    let league = league_param(q.league.as_deref());
    let key = format!("{id}:{source}:{}", league.as_str());
    if let Some((ts, v)) = st.venue_cache.lock().get(&key).cloned() {
        if now_ts() - ts < VENUE_TTL_SECS {
            return Ok(Json(v));
        }
    }
    let (game, teams) = {
        let f = feed_of(&st, league).read();
        let g = f.games.iter().find(|g| g.id == id).cloned().ok_or(ApiError(StatusCode::NOT_FOUND, "no game with that id".into()))?;
        (g, f.teams.clone())
    };
    let result = match (source, league) {
        ("kalshi", League::College) => crate::venues::kalshi_in(&st.client, &game, &crate::venues::COLLEGE_KALSHI, Some(&teams)).await,
        ("kalshi", League::Pro) => crate::venues::kalshi(&st.client, &game).await,
        ("kalshi", League::Spain) => crate::venues::kalshi_in(&st.client, &game, &crate::venues::SPAIN_KALSHI, None).await,
        (_, League::Spain) => crate::venues::polymarket_soccer(&st.client, &game).await,
        _ => crate::venues::polymarket(&st.client, &game, &teams).await,
    };
    match result {
        Ok(v) => {
            st.venue_cache.lock().insert(key, (now_ts(), v.clone()));
            Ok(Json(v))
        }
        Err(e) => Err(ApiError(StatusCode::NOT_FOUND, e.to_string())),
    }
}

/// past seasons and award names can't change; kept for 90 days, then fetched again
const PERMANENT_SECS: i64 = 90 * 86400;
/// careers, stat pages and the season in progress: good until the next game settles,
/// and never older than a day (bye weeks, the offseason)
const GAME_DATA_SECS: i64 = 86400;

/// Advanced stats for one player market: career by season, this season game by game,
/// ESPN's splits, the model's value season by season, and the price as traded here.
async fn player_stats(State(st): State<AppState>, Path(sym): Path<String>) -> ApiResult {
    let sym = sym.to_uppercase();
    let (espn, name, pos, team, model, league) = {
        let ex = st.ex.lock();
        let m = ex.markets.get(&sym).ok_or(ApiError(StatusCode::NOT_FOUND, format!("no market called {sym}")))?;
        if m.kind != crate::market::Kind::Player {
            return Err(ApiError(StatusCode::BAD_REQUEST, "advanced stats are for players".into()));
        }
        (m.espn_id.clone(), m.name.clone(), m.pos, m.team.clone(), m.valuation.clone(), m.league)
    };
    let settled = feed_of(&st, league).read().settled_ts(now_ts());
    // college and pro pages are kept apart: a drafted player has both under one ESPN id
    let key = match league {
        League::Pro => format!("stats:{espn}"),
        League::College => format!("cstats:{espn}"),
        League::Spain => format!("sstats:{espn}"),
    };
    let page = match st.espn.get(&key, settled, GAME_DATA_SECS) {
        Some(v) => v,
        None => {
            let base = match league {
                League::College => crate::cfb::COMMON,
                League::Spain => crate::spain::COMMON,
                League::Pro => crate::stats::PRO_COMMON,
            };
            let mut v = crate::stats::player_stats_at(&st.client, base, &espn).await.map_err(|e| ApiError(StatusCode::NOT_FOUND, e.to_string()))?;
            let age = model["age"].as_f64().unwrap_or(27.0);
            // the model-value history is the pro contract model; college and soccer have none
            let history = if league == League::Pro { pos.map(|p| crate::stats::season_values(&v["career"], p, age)).unwrap_or_else(|| json!([])) } else { json!([]) };
            if league == League::Spain {
                // ESPN's season names carry the division's name
                for k in ["season"] {
                    if let Some(name) = v["gameLog"][k].as_str().map(crate::spain::clean_name) {
                        v["gameLog"][k] = json!(name);
                    }
                }
                if let Some(groups) = v["gameLog"]["groups"].as_array_mut() {
                    for g in groups {
                        if let Some(t) = g["title"].as_str().map(crate::spain::clean_name) {
                            g["title"] = json!(t);
                        }
                    }
                }
            }
            let page = json!({ "career": v["career"], "gameLog": v["gameLog"], "splits": v["splits"], "history": history });
            st.espn.put(key, page.clone());
            page
        }
    };
    Ok(Json(json!({
        "symbol": sym, "name": name, "pos": pos.map(|p| p.as_str()), "team": team, "espnId": espn,
        "career": page["career"], "gameLog": page["gameLog"], "splits": page["splits"], "history": page["history"],
        // the live parts: the model's inputs now, and the price as traded since listing
        "model": model,
        "traded": traded_history(&st, &sym),
    })))
}

/// Every finished season since 2002 for one franchise, with its playoff games. Past
/// seasons can't change, so this is fetched once a season and kept on disk. A pull that
/// lost most seasons isn't kept, so the next ask tries again.
pub(crate) async fn team_history(st: &AppState, team_id: &str, season: i32) -> Value {
    use crate::teamstats as ts;
    let key = format!("teamhist:{team_id}:{season}");
    if let Some(v) = st.espn.get(&key, 0, PERMANENT_SECS) {
        return v;
    }
    let years: Vec<i32> = (ts::FIRST_SEASON..season).collect();
    let urls = years.iter().flat_map(|y| [ts::record_url(team_id, *y), ts::postseason_url(team_id, *y)]).collect();
    let got = st.client.get_many(urls).await;
    let rows: Vec<Value> = years
        .iter()
        .enumerate()
        .filter_map(|(i, y)| {
            let rec = got[2 * i].as_ref().and_then(ts::parse_record)?;
            let games = got[2 * i + 1].as_ref().map(|v| ts::parse_postseason(v, team_id)).unwrap_or_default();
            Some(json!({ "season": y, "record": rec, "games": games }))
        })
        .collect();
    let v = json!(rows);
    if rows.len() * 2 >= years.len() {
        st.espn.put(key, v.clone());
    }
    v
}

/// Advanced stats for one franchise market: every season since 2002 with its playoff run,
/// the titles they add up to, the form model's value season by season, the players listed
/// here with their career peaks and awards, this season game by game, and the price as
/// traded here. Only the ESPN reads are cached; the rest is rebuilt on every ask, so the
/// roster's prices and the model are live.
async fn team_stats(State(st): State<AppState>, Path(sym): Path<String>) -> ApiResult {
    use crate::teamstats as ts;
    let sym = sym.to_uppercase();
    struct P {
        sym: String,
        name: String,
        espn: String,
        pos: Option<crate::valuation::Pos>,
        slot: String,
        image: String,
        value: f64,
        mark: f64,
        age: f64,
        status: String,
    }
    let (name, model, live, players) = {
        let ex = st.ex.lock();
        let m = ex.markets.get(&sym).ok_or(ApiError(StatusCode::NOT_FOUND, format!("no market called {sym}")))?;
        if m.kind != Kind::Team {
            return Err(ApiError(StatusCode::BAD_REQUEST, "this is a player market: its stats are at /api/player/{sym}/stats".into()));
        }
        if m.league == League::Spain {
            let (abbr, name, model) = (m.team.clone(), m.name.clone(), m.valuation.clone());
            drop(ex);
            return Ok(Json(club_stats(&st, &sym, &abbr, &name, model)));
        }
        // the franchise's pro players only: Miami (FL), Cincinnati and Houston share its codes
        let players: Vec<P> = ex
            .team_players(&sym, League::Pro)
            .into_iter()
            .map(|p| P {
                sym: p.symbol.clone(),
                name: p.name.clone(),
                espn: p.espn_id.clone(),
                pos: p.pos,
                slot: p.slot.clone(),
                image: p.image.clone(),
                value: p.anchor,
                mark: p.mark,
                age: p.valuation["age"].as_f64().unwrap_or(27.0),
                status: p.status.label().to_string(),
            })
            .collect();
        (m.name.clone(), m.valuation.clone(), m.anchor, players)
    };
    let (team_id, base, season, this_season, settled) = {
        let feed = st.feed.read();
        let t = feed.team(&sym).ok_or(ApiError(StatusCode::NOT_FOUND, format!("no team called {sym}")))?;
        (t.espn_id.clone(), t.base, feed.season, team_value_path(&feed, &sym, t.base), feed.settled_ts(now_ts()))
    };

    // past seasons (kept for good), then the season in progress and each listed player's
    // career and awards (kept until the next game settles), fetched together
    let past = team_history(&st, &team_id, season).await;
    let now_key = format!("teamnow:{team_id}:{season}");
    let now_cached = st.espn.get(&now_key, settled, GAME_DATA_SECS);
    let now_urls = if now_cached.is_some() { vec![] } else { vec![ts::record_url(&team_id, season), ts::postseason_url(&team_id, season)] };
    let career_key = |espn: &str| format!("career:{espn}");
    let need: Vec<&P> = players.iter().filter(|p| !p.espn.is_empty() && st.espn.get(&career_key(&p.espn), settled, GAME_DATA_SECS).is_none()).collect();
    let career_urls = need
        .iter()
        .flat_map(|p| [format!("https://site.web.api.espn.com/apis/common/v3/sports/football/nfl/athletes/{}/stats", p.espn), format!("{}/athletes/{}/awards", ts::CORE, p.espn)])
        .collect();
    let (now_got, careers) = tokio::join!(st.client.get_many(now_urls), st.client.get_many(career_urls));
    let current = now_cached.or_else(|| {
        let rec = now_got.first()?.as_ref().and_then(ts::parse_record)?;
        let games = now_got.get(1).and_then(|v| v.as_ref()).map(|v| ts::parse_postseason(v, &team_id)).unwrap_or_default();
        let v = json!({ "record": rec, "games": games });
        st.espn.put(now_key.clone(), v.clone());
        Some(v)
    });
    for (i, p) in need.iter().enumerate() {
        let (Some(stats), awards) = (careers[2 * i].as_ref(), careers[2 * i + 1].as_ref()) else { continue };
        let career = crate::stats::parse_career(stats);
        let history = p.pos.map(|pos| crate::stats::season_values(&career, pos, p.age)).unwrap_or_else(|| json!([]));
        let awards: Vec<Value> = awards.map(ts::award_refs).unwrap_or_default().into_iter().map(|(s, id)| json!({ "season": s, "id": id })).collect();
        st.espn.put(career_key(&p.espn), json!({ "history": history, "awards": awards }));
    }
    // every listed player's career as it stands (a failed pull shows as empty)
    let career_of: std::collections::HashMap<&str, Value> = players.iter().map(|p| (p.espn.as_str(), st.espn.get(&career_key(&p.espn), 0, PERMANENT_SECS).unwrap_or(Value::Null))).collect();

    // award names, each looked up once ever
    let award_key = |id: &str| format!("award:{id}");
    let mut award_ids: Vec<(String, String)> = vec![];
    for c in career_of.values() {
        for a in c["awards"].as_array().into_iter().flatten() {
            let id = crate::feed::s(&a["id"]);
            if st.espn.get(&award_key(&id), 0, PERMANENT_SECS).is_none() && !award_ids.iter().any(|x| x.1 == id) {
                award_ids.push((crate::feed::s(&a["season"]), id));
            }
        }
    }
    let names = st.client.get_many(award_ids.iter().map(|(s, id)| format!("{}/seasons/{s}/awards/{id}", ts::CORE)).collect()).await;
    for ((_, id), v) in award_ids.iter().zip(names) {
        if let Some(n) = v.as_ref().and_then(|v| v["name"].as_str()) {
            st.espn.put(award_key(id), json!(n));
        }
    }

    let mut seasons: Vec<(i32, Value, Vec<Value>)> =
        past.as_array().into_iter().flatten().map(|r| (r["season"].as_i64().unwrap_or(0) as i32, r["record"].clone(), r["games"].as_array().cloned().unwrap_or_default())).collect();
    if let Some(c) = current {
        seasons.push((season, c["record"].clone(), c["games"].as_array().cloned().unwrap_or_default()));
    }
    let (rows, achievements) = ts::summarize(&seasons, base, Some((season, live)));

    let mut roster: Vec<Value> = players
        .iter()
        .map(|p| {
            let c = &career_of[p.espn.as_str()];
            let hist = c["history"].as_array().cloned().unwrap_or_default();
            let peak = hist.iter().max_by(|a, b| a["value"].as_f64().unwrap_or(0.0).total_cmp(&b["value"].as_f64().unwrap_or(0.0))).cloned();
            let mut awards: Vec<Value> = c["awards"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|a| {
                    let id = crate::feed::s(&a["id"]);
                    let name = st.espn.get(&award_key(&id), 0, PERMANENT_SECS).and_then(|v| v.as_str().map(str::to_string)).unwrap_or_else(|| format!("Award {id}"));
                    json!({ "season": a["season"], "name": crate::util::no_league(&name) })
                })
                .collect();
            awards.sort_by(|a, b| crate::feed::s(&b["season"]).cmp(&crate::feed::s(&a["season"])));
            json!({
                "symbol": p.sym, "name": p.name, "pos": p.pos.map(|x| x.as_str()), "slot": p.slot, "image": p.image,
                "value": p.value, "mark": p.mark, "age": p.age, "status": p.status,
                "firstSeason": hist.first().map(|h| h["season"].clone()),
                "seasons": hist.len(),
                "peak": peak.map(|h| json!({ "season": h["season"], "value": h["value"], "team": h["team"] })),
                "values": hist.iter().map(|h| json!([h["season"], h["value"]])).collect::<Vec<_>>(),
                "awards": awards,
            })
        })
        .collect();
    roster.sort_by(|a, b| b["value"].as_f64().unwrap_or(0.0).total_cmp(&a["value"].as_f64().unwrap_or(0.0)));

    Ok(Json(json!({
        "symbol": sym, "name": name, "espnId": team_id, "base": base, "season": season,
        "seasons": rows, "achievements": achievements, "roster": roster,
        "model": model, "thisSeason": this_season, "traded": traded_history(&st, &sym),
    })))
}

/// Advanced stats for a club: no seasons on file before this one, so the season game by game,
/// its listed players with their prices, the model and the price as traded here.
fn club_stats(st: &AppState, sym: &str, abbr: &str, name: &str, model: Value) -> Value {
    let roster: Vec<Value> = {
        let ex = st.ex.lock();
        let mut v: Vec<Value> = ex
            .team_players(abbr, League::Spain)
            .into_iter()
            .map(|p| {
                json!({
                    "symbol": p.symbol, "name": p.name, "pos": p.pos.map(|x| x.as_str()), "slot": p.slot, "image": p.image,
                    "value": p.anchor, "mark": p.mark, "age": p.valuation["age"].as_f64().unwrap_or(0.0), "status": p.status.label(),
                    "firstSeason": Value::Null, "seasons": 0, "peak": Value::Null, "values": [], "awards": [],
                })
            })
            .collect();
        v.sort_by(|a, b| b["value"].as_f64().unwrap_or(0.0).total_cmp(&a["value"].as_f64().unwrap_or(0.0)));
        v
    };
    let feed = st.spain_feed.read();
    let t = feed.team(abbr);
    let base = t.map(|t| t.base).unwrap_or(crate::spain::club_base(abbr));
    json!({
        "symbol": sym, "name": name, "espnId": t.map(|t| t.espn_id.clone()), "base": base, "season": feed.season,
        "seasons": [], "achievements": Value::Null, "roster": roster,
        "model": model, "thisSeason": club_value_path(&feed, abbr, base), "traded": traded_history(st, sym),
        "league": "spain",
        "standing": feed.standings.get(abbr).map(|s| json!({ "record": crate::spain::record(s), "points": crate::spain::points(s), "place": s.seed, "goalsFor": s.points_for, "goalsAgainst": s.points_against, "goalDiff": s.point_diff, "streak": s.streak })),
    })
}

/// The market's mark (hourly closes, or minute closes thinned to 360 points while it has
/// less than a day of hours) and the oracle's fair value at each move.
fn traded_history(st: &AppState, sym: &str) -> Value {
    let ex = st.ex.lock();
    let Some(m) = ex.markets.get(sym) else { return Value::Null };
    let mark: Vec<(i64, f64)> = if m.candles_1h.len() >= 24 {
        m.candles_1h.iter().map(|c| (c.ts, c.c)).collect()
    } else {
        let step = (m.candles_1m.len() / 360).max(1);
        m.candles_1m.iter().step_by(step).map(|c| (c.ts, c.c)).collect()
    };
    let from = mark.first().map(|p| p.0).unwrap_or(0);
    let mut fair: Vec<(i64, f64)> = m.anchor_hist.iter().filter(|(t, _)| *t >= from).copied().collect();
    // the fair value in force when the chart starts, then every move
    if let Some(before) = m.anchor_hist.iter().filter(|(t, _)| *t < from).last() {
        fair.insert(0, (from, before.1));
    }
    fair.push((now_ts(), m.anchor));
    json!({ "mark": mark, "fair": fair, "now": m.mark })
}

async fn teams(State(st): State<AppState>, Query(q): Query<LeagueQuery>) -> ApiResult {
    let league = league_param(q.league.as_deref());
    let feed = feed_of(&st, league).read();
    let ex = st.ex.lock();
    let rows: Vec<Value> = feed
        .teams
        .iter()
        .map(|t| {
            let s = feed.standings.get(&t.abbr);
            // a club's market may sit under CODE-CF when another league holds its code
            let symbol = match league {
                League::Pro => Some(t.abbr.clone()),
                League::Spain => ex.club_symbol(&t.abbr),
                League::College => None,
            };
            json!({
                "team": t,
                "record": s.map(|s| record_of(league, s)),
                "standing": s,
                "conference": s.map(|s| s.conference.clone()),
                "symbol": symbol,
                "points": if league == League::Spain { s.map(|s| crate::spain::points(s)) } else { None },
                // schools have no market of their own (and "MIA" there is not the pro MIA)
                "valuation": symbol.as_ref().and_then(|sym| ex.markets.get(sym)).map(|m| m.valuation.clone()),
                "nextGame": feed.next_game(&t.abbr),
            })
        })
        .collect();
    Ok(Json(json!({ "teams": rows })))
}

async fn leaderboard(State(st): State<AppState>) -> ApiResult {
    Ok(Json(st.ex.lock().leaderboard()))
}

async fn funding_feed(State(st): State<AppState>) -> ApiResult {
    let ex = st.ex.lock();
    Ok(Json(json!({ "events": ex.funding_events.iter().take(100).collect::<Vec<_>>() })))
}

// ---------------------------------------------------------------------------
// admin
// ---------------------------------------------------------------------------

async fn admin_state(State(st): State<AppState>, headers: HeaderMap) -> ApiResult {
    admin(&st, &headers)?;
    let ex = st.ex.lock();
    let humans: Vec<Value> = ex
        .accounts
        .values()
        .filter(|a| a.kind == AcctKind::Human)
        .map(|a| json!({ "username": a.username, "equity": ex.equity(a.id).round_dp(2), "isAdmin": a.is_admin, "positions": ex.positions.get(&a.id).map(|p| p.len()).unwrap_or(0) }))
        .collect();
    Ok(Json(json!({
        "mm": ex.mm_enabled, "sim": ex.sim_enabled, "registration": ex.registration_open,
        "insurance": ex.accounts.get(&ex.insurance_id).map(|a| a.balance.round_dp(2)),
        "house": ex.accounts.get(&ex.house_id).map(|a| a.balance.round_dp(2)),
        "ledgerTotal": ex.ledger_total().round_dp(2), "totalDeposits": ex.total_deposits.round_dp(2),
        "accounts": humans, "markets": ex.markets.len(), "feed": ex.feed_meta, "waitlist": st.waitlist.len(),
    })))
}

#[derive(Deserialize)]
struct ToggleReq {
    mm: Option<bool>,
    sim: Option<bool>,
    registration: Option<bool>,
}

async fn admin_toggle(State(st): State<AppState>, headers: HeaderMap, Json(r): Json<ToggleReq>) -> ApiResult {
    admin(&st, &headers)?;
    let mut ex = st.ex.lock();
    if let Some(v) = r.mm {
        ex.mm_enabled = v;
    }
    if let Some(v) = r.sim {
        ex.sim_enabled = v;
    }
    if let Some(v) = r.registration {
        ex.registration_open = v;
    }
    Ok(Json(json!({ "mm": ex.mm_enabled, "sim": ex.sim_enabled, "registration": ex.registration_open })))
}

async fn admin_force_funding(State(st): State<AppState>, headers: HeaderMap) -> ApiResult {
    admin(&st, &headers)?;
    let applied = st.ex.lock().apply_funding(now_ts(), true);
    let map: BTreeMap<String, f64> = applied.into_iter().collect();
    Ok(Json(json!({ "applied": map })))
}

async fn admin_refresh(State(st): State<AppState>, headers: HeaderMap) -> ApiResult {
    admin(&st, &headers)?;
    st.refresh_requested.store(true, Ordering::SeqCst);
    Ok(Json(json!({ "ok": true, "note": "a full data refresh will run within a few seconds" })))
}

async fn admin_desk(State(st): State<AppState>, headers: HeaderMap) -> ApiResult {
    admin(&st, &headers)?;
    Ok(Json(st.ex.lock().desk_view()))
}

/// Change the desk's settings. `capital: null` sizes from the house's whole equity.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DeskReq {
    #[serde(default, deserialize_with = "some_or_null")]
    capital: Option<Option<Decimal>>,
    leverage: Option<f64>,
    market_share: Option<f64>,
    quote_ttl_ms: Option<i64>,
    teams_on_book: Option<bool>,
    promote_volume: Option<f64>,
    promote_traders: Option<usize>,
    demote_volume: Option<f64>,
    curve_move_player: Option<f64>,
    curve_move_team: Option<f64>,
    repeg_on_model: Option<bool>,
}

/// Tells a missing field (leave it) from an explicit null (clear it).
fn some_or_null<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Option<Decimal>>, D::Error> {
    Ok(Some(Option::<Decimal>::deserialize(d)?))
}

async fn admin_desk_set(State(st): State<AppState>, headers: HeaderMap, Json(r): Json<DeskReq>) -> ApiResult {
    admin(&st, &headers)?;
    let mut ex = st.ex.lock();
    let mut c = ex.desk.clone();
    if let Some(v) = r.capital {
        if v.map(|x| x < Decimal::ZERO).unwrap_or(false) {
            return Err(bad("capital can't be negative"));
        }
        c.capital = v;
    }
    let positive = |v: f64, what: &str| if v > 0.0 && v.is_finite() { Ok(v) } else { Err(bad(&format!("{what} must be a positive number"))) };
    if let Some(v) = r.leverage {
        c.leverage = positive(v, "leverage")?;
    }
    if let Some(v) = r.market_share {
        c.market_share = positive(v, "marketShare")?.min(1.0);
    }
    if let Some(v) = r.quote_ttl_ms {
        if !(1_000..=60_000).contains(&v) {
            return Err(bad("quoteTtlMs must be between 1,000 and 60,000"));
        }
        c.quote_ttl_ms = v;
    }
    if let Some(v) = r.teams_on_book {
        c.teams_on_book = v;
    }
    if let Some(v) = r.promote_volume {
        c.promote_volume = positive(v, "promoteVolume")?;
    }
    if let Some(v) = r.promote_traders {
        c.promote_traders = v.max(1);
    }
    if let Some(v) = r.demote_volume {
        c.demote_volume = positive(v, "demoteVolume")?;
    }
    let share = |v: f64, what: &str| if v > 0.0 && v <= 0.5 { Ok(v) } else { Err(bad(&format!("{what} must be a share between 0 and 0.5"))) };
    if let Some(v) = r.curve_move_player {
        c.curve_move_player = share(v, "curveMovePlayer")?;
    }
    if let Some(v) = r.curve_move_team {
        c.curve_move_team = share(v, "curveMoveTeam")?;
    }
    if let Some(v) = r.repeg_on_model {
        c.repeg_on_model = v;
    }
    let sizing = |d: &crate::desk::DeskConfig| (d.capital, d.leverage, d.market_share, d.curve_move_player, d.curve_move_team);
    let resize = sizing(&ex.desk) != sizing(&c);
    ex.desk = c;
    ex.retier(now_ts());
    if resize {
        // the curves' depth follows the capital and the curve settings at once
        ex.resize_curves(true);
    }
    Ok(Json(ex.desk_view()))
}

/// Move one market's curve to a new price (the desk's price at what it holds now).
#[derive(Deserialize)]
struct RepegReq {
    market: String,
    price: f64,
}

async fn admin_desk_repeg(State(st): State<AppState>, headers: HeaderMap, Json(r): Json<RepegReq>) -> ApiResult {
    admin(&st, &headers)?;
    let sym = r.market.to_uppercase();
    let mut ex = st.ex.lock();
    let pnl = ex.repeg(&sym, r.price)?;
    Ok(Json(json!({ "market": sym, "price": ex.desk_centre(&sym), "pnl": pnl, "curve": ex.markets[&sym].curve })))
}

#[derive(Deserialize)]
struct VenueReq {
    market: String,
    /// book | rfq | auto (back to the rule)
    venue: String,
}

async fn admin_venue(State(st): State<AppState>, headers: HeaderMap, Json(r): Json<VenueReq>) -> ApiResult {
    admin(&st, &headers)?;
    let pin = match r.venue.as_str() {
        "book" => Some(Venue::Book),
        "rfq" => Some(Venue::Rfq),
        "auto" => None,
        _ => return Err(bad("venue must be book, rfq or auto")),
    };
    let sym = r.market.to_uppercase();
    let mut ex = st.ex.lock();
    ex.pin_venue(&sym, pin, now_ts())?;
    let m = &ex.markets[&sym];
    Ok(Json(json!({ "market": sym, "venue": m.venue.as_str(), "pinned": m.venue_pin.map(|v| v.as_str()) })))
}

#[derive(Deserialize)]
struct DepositReq {
    username: String,
    amount: Decimal,
}

async fn admin_deposit(State(st): State<AppState>, headers: HeaderMap, Json(r): Json<DepositReq>) -> ApiResult {
    admin(&st, &headers)?;
    let mut ex = st.ex.lock();
    let id = *ex.by_name.get(&r.username.to_lowercase()).ok_or(bad("unknown user"))?;
    ex.deposit(id, r.amount)?;
    Ok(Json(json!({ "ok": true, "balance": ex.accounts[&id].balance })))
}

// ---------------------------------------------------------------------------
// websocket: markets every 1s, the subscribed book every 500ms, its live
// order flow (every add, cancel and fill, with the depth) every 100ms, your
// account every 1s
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct WsQuery {
    token: Option<String>,
}

async fn ws_upgrade(ws: WebSocketUpgrade, Query(q): Query<WsQuery>, State(st): State<AppState>) -> Response {
    ws.on_upgrade(move |socket| ws_loop(socket, st, q.token))
}

async fn ws_loop(mut socket: WebSocket, st: AppState, token: Option<String>) {
    let mut acct = token.and_then(|t| st.ex.lock().sessions.get(&t).copied());
    let mut sub: Option<String> = None;
    let mut flow_seq: Option<u64> = None;
    let mut tick = tokio::time::interval(Duration::from_millis(100));
    let mut n: u64 = 0;
    loop {
        tokio::select! {
            _ = tick.tick() => {
                n += 1;
                let mut out: Vec<String> = Vec::new();
                if n % 10 == 1 {
                    let markets = st.markets_cache.read().clone();
                    out.push(format!("{{\"t\":\"markets\",\"d\":{}}}", markets));
                }
                {
                    let ex = st.ex.lock();
                    if let Some(s) = &sub {
                        if n % 5 == 1 {
                            if let Some(b) = ex.book_view(s) {
                                out.push(json!({ "t": "book", "d": b }).to_string());
                            }
                        }
                        if let Some((seq, f)) = ex.book_flow(s, flow_seq) {
                            flow_seq = Some(seq);
                            out.push(json!({ "t": "flow", "d": f }).to_string());
                        }
                    }
                    if n % 10 == 1 {
                        if let Some(id) = acct {
                            if ex.accounts.contains_key(&id) {
                                out.push(json!({ "t": "me", "d": ex.account_view(id) }).to_string());
                            }
                        }
                    }
                }
                for m in out {
                    if socket.send(Message::Text(m.into())).await.is_err() {
                        return;
                    }
                }
            }
            msg = socket.recv() => {
                match msg {
                    Some(Ok(Message::Text(t))) => {
                        if let Ok(v) = serde_json::from_str::<Value>(&t) {
                            // the trading API's form (/v1/ws): {"op":"auth",key,ts,sign} and {"op":"subscribe",market}
                            match v["op"].as_str() {
                                Some("auth") => {
                                    let r = crate::gateway::socket_auth(&mut st.ex.lock(), &v);
                                    let reply = match r {
                                        Ok(id) => {
                                            acct = Some(id);
                                            json!({ "t": "auth", "d": { "ok": true } })
                                        }
                                        Err(e) => json!({ "t": "error", "d": { "code": e.code, "message": e.message } }),
                                    };
                                    if socket.send(Message::Text(reply.to_string().into())).await.is_err() {
                                        return;
                                    }
                                    n = 0;
                                    tick.reset_immediately();
                                }
                                Some("subscribe") => {
                                    if let Some(s) = v["market"].as_str() {
                                        sub = Some(s.to_uppercase());
                                        flow_seq = None;
                                        n = 0;
                                        tick.reset_immediately();
                                    }
                                }
                                Some("unsubscribe") => sub = None,
                                Some("ping") => {
                                    if socket.send(Message::Text(json!({ "t": "pong", "d": { "ts": crate::util::now_ms() } }).to_string().into())).await.is_err() {
                                        return;
                                    }
                                }
                                _ => {}
                            }
                            if let Some(s) = v["sub"].as_str() {
                                sub = Some(s.to_uppercase());
                                flow_seq = None;
                                n = 0;
                                tick.reset_immediately();
                            }
                            if let Some(t) = v["auth"].as_str() {
                                acct = st.ex.lock().sessions.get(t).copied();
                            }
                            if v["logout"].as_bool() == Some(true) {
                                acct = None;
                            }
                        }
                    }
                    Some(Ok(Message::Close(_))) | None | Some(Err(_)) => return,
                    _ => {}
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn league_param_defaults_to_pro() {
        assert_eq!(league_param(Some("college")), League::College);
        assert_eq!(league_param(Some("spain")), League::Spain);
        assert_eq!(league_param(Some("pro")), League::Pro);
        assert_eq!(league_param(Some("nonsense")), League::Pro);
        assert_eq!(league_param(None), League::Pro);
    }
}

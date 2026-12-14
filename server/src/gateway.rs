//! The trading API for programs: the same exchange the app trades on, under /v1.
//!
//! * Public market data needs no key: markets, books, trades, candles, funding.
//! * Everything about an account is signed with an API key: the key id, a millisecond
//!   timestamp and an HMAC-SHA256 of `timestamp + METHOD + path?query + body` under the key's
//!   secret, in three headers. A request more than 10 seconds off the server clock is refused,
//!   so a captured one can't be replayed later.
//! * Keys are read-only or can trade; they're made and revoked from the app (signed in), up to
//!   ten an account. The secret is shown once.
//! * Every key, and every address without one, has its own token bucket; a 429 says when to
//!   come back. Errors are always `{"error": {"code", "message"}}`.
//! * An order may carry a `clientOrderId`: sending the same one again within a day returns the
//!   first answer instead of a second order, so a retry after a timeout is safe.
//!
//! The socket at /v1/ws is the app's: `{"op":"auth"}` with a signed timestamp unlocks the
//! account channel, `{"op":"subscribe","market":…}` the book and the order flow.

use crate::api::{auth as session_auth, AppState};
use crate::exchange::{Exchange, OrderAck, OrderType, PlaceParams, Tif};
use crate::util::{now_ms, now_ts};
use axum::body::Bytes;
use axum::extract::{ConnectInfo, Path, Query, Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Uri};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use engine::Side;
use hmac::{Hmac, Mac};
use parking_lot::Mutex;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::Sha256;
use std::collections::HashMap;
use std::net::SocketAddr;

pub const KEY_HEADER: &str = "fr-api-key";
pub const TS_HEADER: &str = "fr-api-timestamp";
pub const SIGN_HEADER: &str = "fr-api-signature";
/// how far a request's timestamp may be from the server clock
pub const RECV_WINDOW_MS: i64 = 10_000;
pub const MAX_KEYS: usize = 10;
/// a signed key: 20 requests a second, bursts of 40
pub const KEY_RATE: f64 = 20.0;
pub const KEY_BURST: f64 = 40.0;
/// an address without a key (public data): 10 a second, bursts of 30
pub const PUBLIC_RATE: f64 = 10.0;
pub const PUBLIC_BURST: f64 = 30.0;
/// how long a clientOrderId is remembered
pub const CLIENT_ID_SECS: i64 = 86_400;

// ---------------------------------------------------------------------------
// keys and signatures
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ApiKey {
    /// public: "fk_" + 24 hex
    pub id: String,
    /// 64 hex; shown once, kept to check signatures
    pub secret: String,
    pub account: i64,
    pub label: String,
    /// false = read only
    pub trade: bool,
    pub created_ts: i64,
    #[serde(default)]
    pub last_used_ts: i64,
}

impl ApiKey {
    /// What the app shows: never the secret.
    pub fn view(&self) -> Value {
        json!({ "id": self.id, "label": self.label, "trade": self.trade, "createdTs": self.created_ts, "lastUsedTs": if self.last_used_ts > 0 { Some(self.last_used_ts) } else { None } })
    }
}

fn random_hex(bytes: usize) -> String {
    use rand::RngCore;
    let mut b = vec![0u8; bytes];
    rand::thread_rng().fill_bytes(&mut b);
    hex::encode(b)
}

/// A new key for `account`.
pub fn new_key(account: i64, label: &str, trade: bool, now: i64) -> ApiKey {
    ApiKey { id: format!("fk_{}", random_hex(12)), secret: random_hex(32), account, label: label.to_string(), trade, created_ts: now, last_used_ts: 0 }
}

/// What gets signed: the timestamp, the method in capitals, the path with its query string,
/// and the raw body (empty for GET and DELETE).
pub fn payload(ts: &str, method: &str, path_and_query: &str, body: &[u8]) -> Vec<u8> {
    let mut p = Vec::with_capacity(ts.len() + method.len() + path_and_query.len() + body.len());
    p.extend_from_slice(ts.as_bytes());
    p.extend_from_slice(method.to_ascii_uppercase().as_bytes());
    p.extend_from_slice(path_and_query.as_bytes());
    p.extend_from_slice(body);
    p
}

/// HMAC-SHA256 of `payload` under `secret`, lowercase hex. What clients compute; the server
/// only verifies, so outside the tests this is the reference for the docs' worked example.
#[cfg_attr(not(test), allow(dead_code))]
pub fn sign(secret: &str, payload: &[u8]) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("HMAC takes any key length");
    mac.update(payload);
    hex::encode(mac.finalize().into_bytes())
}

/// The signature checked in constant time.
pub fn verify(secret: &str, payload: &[u8], signature_hex: &str) -> bool {
    let Ok(sig) = hex::decode(signature_hex.trim()) else { return false };
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("HMAC takes any key length");
    mac.update(payload);
    mac.verify_slice(&sig).is_ok()
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Need {
    Read,
    Trade,
}

/// The account behind a signed request, or why not. A good request marks the key used.
#[allow(clippy::too_many_arguments)]
pub fn authenticate(ex: &mut Exchange, key: Option<&str>, ts: Option<&str>, signature: Option<&str>, method: &str, path_and_query: &str, body: &[u8], now_ms: i64, need: Need) -> Result<i64, GwError> {
    let (Some(key), Some(ts), Some(signature)) = (key, ts, signature) else {
        return Err(GwError::new(StatusCode::UNAUTHORIZED, "missing_signature", "send FR-API-KEY, FR-API-TIMESTAMP and FR-API-SIGNATURE (see /developers)"));
    };
    let Ok(t) = ts.trim().parse::<i64>() else {
        return Err(GwError::new(StatusCode::UNAUTHORIZED, "bad_timestamp", "FR-API-TIMESTAMP is the time in milliseconds since 1970"));
    };
    if (now_ms - t).abs() > RECV_WINDOW_MS {
        return Err(GwError::new(StatusCode::UNAUTHORIZED, "timestamp_out_of_window", &format!("the timestamp is {} ms from the server clock (at most {RECV_WINDOW_MS}); GET /v1/time gives the server's", now_ms - t)));
    }
    let Some(k) = ex.api_keys.get_mut(key.trim()) else {
        return Err(GwError::new(StatusCode::UNAUTHORIZED, "unknown_key", "no such API key (it may have been revoked)"));
    };
    if !verify(&k.secret, &payload(ts.trim(), method, path_and_query, body), signature) {
        return Err(GwError::new(StatusCode::UNAUTHORIZED, "invalid_signature", "the signature doesn't match: sign timestamp + METHOD + path?query + body with the key's secret"));
    }
    if need == Need::Trade && !k.trade {
        return Err(GwError::new(StatusCode::FORBIDDEN, "read_only_key", "this key can read but not trade; make a trading key in the app"));
    }
    k.last_used_ts = now_ms / 1000;
    let account = k.account;
    if !ex.accounts.contains_key(&account) {
        return Err(GwError::new(StatusCode::UNAUTHORIZED, "unknown_key", "the key's account is gone"));
    }
    Ok(account)
}

// ---------------------------------------------------------------------------
// errors
// ---------------------------------------------------------------------------

#[derive(Debug)]
pub struct GwError {
    pub status: StatusCode,
    pub code: &'static str,
    pub message: String,
    pub retry_after_ms: Option<i64>,
}

impl GwError {
    pub fn new(status: StatusCode, code: &'static str, message: &str) -> Self {
        Self { status, code, message: message.to_string(), retry_after_ms: None }
    }
    fn bad(message: &str) -> Self {
        Self::new(StatusCode::BAD_REQUEST, "bad_request", message)
    }
    fn not_found(message: &str) -> Self {
        Self::new(StatusCode::NOT_FOUND, "not_found", message)
    }
    /// the exchange said no (margin, size, price, a closed market…)
    fn rejected(message: String) -> Self {
        Self { status: StatusCode::UNPROCESSABLE_ENTITY, code: "rejected", message, retry_after_ms: None }
    }
}

impl IntoResponse for GwError {
    fn into_response(self) -> Response {
        let mut r = (self.status, Json(json!({ "error": { "code": self.code, "message": self.message } }))).into_response();
        if let Some(ms) = self.retry_after_ms {
            let secs = ((ms + 999) / 1000).max(1);
            r.headers_mut().insert("retry-after", HeaderValue::from(secs));
        }
        r
    }
}

type GwResult = Result<Json<Value>, GwError>;

// ---------------------------------------------------------------------------
// rate limits and client order ids
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug)]
struct Bucket {
    tokens: f64,
    last_ms: i64,
}

/// One token bucket per caller.
#[derive(Default)]
pub struct Buckets(Mutex<HashMap<String, Bucket>>);

impl Buckets {
    /// Take a token: Ok(tokens left), or Err(ms until one is back).
    pub fn take(&self, who: &str, rate: f64, burst: f64, now_ms: i64) -> Result<f64, i64> {
        let mut map = self.0.lock();
        if map.len() > 10_000 {
            // forget callers idle for a minute
            map.retain(|_, b| now_ms - b.last_ms < 60_000);
        }
        let b = map.entry(who.to_string()).or_insert(Bucket { tokens: burst, last_ms: now_ms });
        b.tokens = (b.tokens + (now_ms - b.last_ms).max(0) as f64 / 1000.0 * rate).min(burst);
        b.last_ms = now_ms;
        if b.tokens >= 1.0 {
            b.tokens -= 1.0;
            Ok(b.tokens)
        } else {
            Err((((1.0 - b.tokens) / rate) * 1000.0).ceil() as i64)
        }
    }
}

/// clientOrderId → the first answer, per account, for a day.
#[derive(Default)]
pub struct ClientIds(Mutex<HashMap<(i64, String), (i64, Value)>>);

impl ClientIds {
    pub fn get(&self, account: i64, cid: &str, now: i64) -> Option<Value> {
        let map = self.0.lock();
        map.get(&(account, cid.to_string())).filter(|(ts, _)| now - ts < CLIENT_ID_SECS).map(|(_, v)| v.clone())
    }
    pub fn put(&self, account: i64, cid: &str, now: i64, v: Value) {
        let mut map = self.0.lock();
        if map.len() > 50_000 {
            map.retain(|_, (ts, _)| now - *ts < CLIENT_ID_SECS);
        }
        map.insert((account, cid.to_string()), (now, v));
    }
    /// The exchange order id a clientOrderId placed.
    pub fn order_id(&self, account: i64, cid: &str, now: i64) -> Option<u64> {
        self.get(account, cid, now).and_then(|v| v["id"].as_u64())
    }
    /// The clientOrderId of an exchange order, if it had one.
    pub fn client_id_of(&self, account: i64, order_id: u64, now: i64) -> Option<String> {
        let map = self.0.lock();
        map.iter().find(|((a, _), (ts, v))| *a == account && now - *ts < CLIENT_ID_SECS && v["id"].as_u64() == Some(order_id)).map(|((_, c), _)| c.clone())
    }
}

/// 1–64 letters, digits, '-' or '_'.
pub fn valid_client_id(cid: &str) -> bool {
    (1..=64).contains(&cid.len()) && cid.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

#[derive(Default)]
pub struct Gateway {
    pub buckets: Buckets,
    pub client_ids: ClientIds,
}

/// Rate limit every /v1 call: by key when one is sent, else by address.
async fn rate_limit(State(st): State<AppState>, req: Request, next: Next) -> Response {
    let key = req.headers().get(KEY_HEADER).and_then(|v| v.to_str().ok()).map(|s| s.trim().to_string());
    let addr = req.extensions().get::<ConnectInfo<SocketAddr>>().map(|c| c.0.ip().to_string()).unwrap_or_else(|| "local".into());
    let (who, rate, burst) = match &key {
        Some(k) => (format!("key:{k}"), KEY_RATE, KEY_BURST),
        None => (format!("ip:{addr}"), PUBLIC_RATE, PUBLIC_BURST),
    };
    match st.gateway.buckets.take(&who, rate, burst, now_ms()) {
        Ok(left) => {
            let mut r = next.run(req).await;
            let h = r.headers_mut();
            h.insert("x-ratelimit-limit", HeaderValue::from(rate as u64));
            h.insert("x-ratelimit-remaining", HeaderValue::from(left.floor() as u64));
            r
        }
        Err(wait) => {
            let mut e = GwError::new(StatusCode::TOO_MANY_REQUESTS, "rate_limited", &format!("slow down: {} requests a second, bursts of {}; try again in {wait} ms", rate as u64, burst as u64));
            e.retry_after_ms = Some(wait);
            e.into_response()
        }
    }
}

pub fn router(st: AppState) -> Router<AppState> {
    let v1 = Router::new()
        .route("/v1/time", get(time))
        .route("/v1/markets", get(markets))
        .route("/v1/markets/{symbol}", get(market))
        .route("/v1/markets/{symbol}/book", get(book))
        .route("/v1/markets/{symbol}/trades", get(trades))
        .route("/v1/markets/{symbol}/candles", get(candles))
        .route("/v1/markets/{symbol}/funding", get(funding))
        .route("/v1/account", get(account))
        .route("/v1/positions", get(positions))
        .route("/v1/positions/{symbol}/close", post(close))
        .route("/v1/orders", get(open_orders).post(place).delete(cancel_many))
        .route("/v1/orders/{id}", delete(cancel_one))
        .route("/v1/fills", get(fills))
        .route("/v1/funding-payments", get(funding_payments))
        .route("/v1/leverage", post(leverage))
        .route("/v1/rfq", post(rfq))
        .route("/v1/rfq/{id}/accept", post(rfq_accept))
        .route("/v1/openapi.json", get(openapi))
        .layer(axum::middleware::from_fn_with_state(st, rate_limit));
    Router::new()
        .route("/api/keys", get(list_keys).post(create_key))
        .route("/api/keys/{id}", delete(revoke_key))
        .merge(v1)
}

// ---------------------------------------------------------------------------
// public market data
// ---------------------------------------------------------------------------

async fn time() -> Json<Value> {
    Json(json!({ "serverTime": now_ms() }))
}

#[derive(Deserialize)]
struct MarketsQuery {
    league: Option<String>,
    kind: Option<String>,
    #[serde(rename = "includeClosed")]
    include_closed: Option<bool>,
}

fn find_summary(snapshot: &Value, sym: &str) -> Option<Value> {
    snapshot["markets"].as_array()?.iter().find(|m| m["symbol"].as_str() == Some(sym)).cloned()
}

async fn markets(State(st): State<AppState>, Query(q): Query<MarketsQuery>) -> GwResult {
    if let Some(l) = q.league.as_deref() {
        if !matches!(l, "pro" | "college" | "spain") {
            return Err(GwError::bad("league is pro, college or spain"));
        }
    }
    if let Some(k) = q.kind.as_deref() {
        if !matches!(k, "team" | "player") {
            return Err(GwError::bad("kind is team or player"));
        }
    }
    let snap = st.ex.lock().markets_snapshot();
    let list: Vec<Value> = snap["markets"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|m| q.league.as_deref().is_none_or(|l| m["league"].as_str() == Some(l)))
        .filter(|m| q.kind.as_deref().is_none_or(|k| m["kind"].as_str() == Some(k)))
        .filter(|m| q.include_closed.unwrap_or(false) || m["delisted"].as_bool() != Some(true))
        .cloned()
        .collect();
    Ok(Json(json!({ "ts": snap["ts"], "count": list.len(), "markets": list })))
}

async fn market(State(st): State<AppState>, Path(sym): Path<String>) -> GwResult {
    let sym = sym.to_uppercase();
    let snap = st.ex.lock().markets_snapshot();
    find_summary(&snap, &sym).map(Json).ok_or_else(|| GwError::not_found(&format!("no market called {sym}")))
}

#[derive(Deserialize)]
struct DepthQuery {
    depth: Option<usize>,
}

async fn book(State(st): State<AppState>, Path(sym): Path<String>, Query(q): Query<DepthQuery>) -> GwResult {
    let sym = sym.to_uppercase();
    let depth = q.depth.unwrap_or(20).clamp(1, 100);
    let ex = st.ex.lock();
    let m = ex.markets.get(&sym).ok_or_else(|| GwError::not_found(&format!("no market called {sym}")))?;
    let (bids, asks) = m.book.depth(depth);
    // an RFQ market has no book: its levels are empty and deskQuote holds the desk's standing price
    let desk = m.desk_quote.map(|q| json!({ "bid": q.bid, "ask": q.ask, "depthUsd": q.depth_usd }));
    Ok(Json(json!({ "market": sym, "venue": m.venue.as_str(), "ts": now_ms(), "mark": m.mark, "index": m.index, "fairValue": m.anchor, "bids": bids, "asks": asks, "deskQuote": desk })))
}

#[derive(Deserialize)]
struct LimitQuery {
    limit: Option<usize>,
    market: Option<String>,
}

async fn trades(State(st): State<AppState>, Path(sym): Path<String>, Query(q): Query<LimitQuery>) -> GwResult {
    let sym = sym.to_uppercase();
    let ex = st.ex.lock();
    let m = ex.markets.get(&sym).ok_or_else(|| GwError::not_found(&format!("no market called {sym}")))?;
    let limit = q.limit.unwrap_or(50).clamp(1, 200);
    Ok(Json(json!({ "market": sym, "trades": m.trades.iter().take(limit).collect::<Vec<_>>() })))
}

#[derive(Deserialize)]
struct CandleQuery {
    tf: Option<i64>,
    limit: Option<usize>,
}

async fn candles(State(st): State<AppState>, Path(sym): Path<String>, Query(q): Query<CandleQuery>) -> GwResult {
    let sym = sym.to_uppercase();
    let tf = q.tf.unwrap_or(60);
    if tf <= 0 {
        return Err(GwError::bad("tf is the candle length in seconds: 60 or more"));
    }
    let limit = q.limit.unwrap_or(500).clamp(1, 2000);
    let ex = st.ex.lock();
    let m = ex.markets.get(&sym).ok_or_else(|| GwError::not_found(&format!("no market called {sym}")))?;
    let (series, tf) = if tf >= 86_400 {
        (&m.candles_1d, tf - tf % 86_400)
    } else if tf >= 3600 {
        (&m.candles_1h, tf - tf % 3600)
    } else {
        (&m.candles_1m, (tf.max(60) / 60) * 60)
    };
    let rows = crate::market::rollup(series, tf);
    let skip = rows.len().saturating_sub(limit);
    let candles: Vec<Value> = rows.into_iter().skip(skip).map(|c| json!({ "ts": c.ts, "open": c.o, "high": c.h, "low": c.l, "close": c.c, "index": c.i, "volume": c.v })).collect();
    Ok(Json(json!({ "market": sym, "tf": tf, "candles": candles })))
}

async fn funding(State(st): State<AppState>, Path(sym): Path<String>, Query(q): Query<LimitQuery>) -> GwResult {
    let sym = sym.to_uppercase();
    let ex = st.ex.lock();
    let m = ex.markets.get(&sym).ok_or_else(|| GwError::not_found(&format!("no market called {sym}")))?;
    let limit = q.limit.unwrap_or(48).clamp(1, 500);
    let events: Vec<&crate::exchange::FundingEvent> = ex.funding_events.iter().filter(|e| e.market == sym).take(limit).collect();
    Ok(Json(json!({
        "market": sym,
        "intervalSecs": m.interval(),
        "nextTs": m.next_funding_ts,
        "predicted": m.funding_legs(ex.trader_skew(&sym)).rate,
        "events": events,
    })))
}

async fn openapi() -> Response {
    ([(axum::http::header::CONTENT_TYPE, "application/json")], include_str!("../openapi.json")).into_response()
}

// ---------------------------------------------------------------------------
// signed: the account
// ---------------------------------------------------------------------------

fn path_of(uri: &Uri) -> String {
    uri.path_and_query().map(|p| p.as_str().to_string()).unwrap_or_else(|| uri.path().to_string())
}

fn header<'a>(h: &'a HeaderMap, name: &str) -> Option<&'a str> {
    h.get(name).and_then(|v| v.to_str().ok())
}

fn signed(st: &AppState, headers: &HeaderMap, method: &Method, uri: &Uri, body: &[u8], need: Need) -> Result<i64, GwError> {
    let mut ex = st.ex.lock();
    authenticate(&mut ex, header(headers, KEY_HEADER), header(headers, TS_HEADER), header(headers, SIGN_HEADER), method.as_str(), &path_of(uri), body, now_ms(), need)
}

async fn account(State(st): State<AppState>, method: Method, uri: Uri, headers: HeaderMap) -> GwResult {
    let id = signed(&st, &headers, &method, &uri, &[], Need::Read)?;
    let v = st.ex.lock().account_view(id);
    let mut out = serde_json::Map::new();
    for k in ["account", "equity", "upnl", "marginUsed", "freeCollateral", "maintenance", "grossNotional", "accountLeverage", "deposits", "pnl", "defaultLeverage", "leverage"] {
        out.insert(k.to_string(), v[k].clone());
    }
    Ok(Json(Value::Object(out)))
}

async fn positions(State(st): State<AppState>, method: Method, uri: Uri, headers: HeaderMap) -> GwResult {
    let id = signed(&st, &headers, &method, &uri, &[], Need::Read)?;
    let v = st.ex.lock().account_view(id);
    Ok(Json(json!({ "positions": v["positions"] })))
}

async fn open_orders(State(st): State<AppState>, method: Method, uri: Uri, headers: HeaderMap, Query(q): Query<LimitQuery>) -> GwResult {
    let id = signed(&st, &headers, &method, &uri, &[], Need::Read)?;
    let v = st.ex.lock().account_view(id);
    let now = now_ts();
    let want = q.market.map(|m| m.to_uppercase());
    let orders: Vec<Value> = v["orders"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|o| want.as_deref().is_none_or(|w| o["market"].as_str() == Some(w)))
        .map(|o| {
            let mut o = o.clone();
            let cid = o["id"].as_u64().and_then(|oid| st.gateway.client_ids.client_id_of(id, oid, now));
            o["clientOrderId"] = json!(cid);
            o
        })
        .collect();
    Ok(Json(json!({ "orders": orders })))
}

async fn fills(State(st): State<AppState>, method: Method, uri: Uri, headers: HeaderMap, Query(q): Query<LimitQuery>) -> GwResult {
    let id = signed(&st, &headers, &method, &uri, &[], Need::Read)?;
    let ex = st.ex.lock();
    let limit = q.limit.unwrap_or(100).clamp(1, 500);
    let want = q.market.map(|m| m.to_uppercase());
    let list: Vec<&crate::exchange::Fill> = ex.fills.get(&id).into_iter().flatten().filter(|f| want.as_deref().is_none_or(|w| f.market == w)).take(limit).collect();
    Ok(Json(json!({ "fills": list })))
}

async fn funding_payments(State(st): State<AppState>, method: Method, uri: Uri, headers: HeaderMap, Query(q): Query<LimitQuery>) -> GwResult {
    let id = signed(&st, &headers, &method, &uri, &[], Need::Read)?;
    let ex = st.ex.lock();
    let limit = q.limit.unwrap_or(100).clamp(1, 500);
    let want = q.market.map(|m| m.to_uppercase());
    let list: Vec<&crate::exchange::FundingPayment> = ex.payments.get(&id).into_iter().flatten().filter(|p| want.as_deref().is_none_or(|w| p.market == w)).take(limit).collect();
    Ok(Json(json!({ "payments": list })))
}

// ---------------------------------------------------------------------------
// signed: trading
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct OrderBody {
    market: String,
    side: String,
    #[serde(rename = "type")]
    kind: Option<String>,
    qty: Decimal,
    price: Option<Decimal>,
    tif: Option<String>,
    post_only: Option<bool>,
    reduce_only: Option<bool>,
    client_order_id: Option<String>,
}

fn parse_json<T: for<'de> Deserialize<'de>>(body: &[u8]) -> Result<T, GwError> {
    serde_json::from_slice(body).map_err(|e| GwError::bad(&format!("the body isn't the JSON this endpoint takes: {e}")))
}

/// The parameters an order body asks for, checked.
fn order_params(b: &OrderBody) -> Result<PlaceParams, GwError> {
    let side = match b.side.as_str() {
        "buy" | "long" => Side::Buy,
        "sell" | "short" => Side::Sell,
        _ => return Err(GwError::bad("side is buy or sell")),
    };
    let kind = match b.kind.as_deref().unwrap_or("limit") {
        "limit" => OrderType::Limit,
        "market" => OrderType::Market,
        _ => return Err(GwError::bad("type is limit or market")),
    };
    if kind == OrderType::Limit && b.price.is_none() {
        return Err(GwError::bad("a limit order needs a price"));
    }
    let tif = match b.tif.as_deref().unwrap_or(if kind == OrderType::Market { "ioc" } else { "gtc" }) {
        "gtc" => Tif::Gtc,
        "ioc" => Tif::Ioc,
        "fok" => Tif::Fok,
        _ => return Err(GwError::bad("tif is gtc, ioc or fok")),
    };
    if b.qty <= Decimal::ZERO {
        return Err(GwError::bad("qty is a whole number of contracts above zero"));
    }
    Ok(PlaceParams { market: b.market.to_uppercase(), side, kind, qty: b.qty, price: b.price, tif, post_only: b.post_only.unwrap_or(false), reduce_only: b.reduce_only.unwrap_or(false) })
}

async fn place(State(st): State<AppState>, method: Method, uri: Uri, headers: HeaderMap, body: Bytes) -> GwResult {
    let id = signed(&st, &headers, &method, &uri, &body, Need::Trade)?;
    let b: OrderBody = parse_json(&body)?;
    let now = now_ts();
    if let Some(cid) = &b.client_order_id {
        if !valid_client_id(cid) {
            return Err(GwError::bad("clientOrderId is 1–64 letters, digits, '-' or '_'"));
        }
        if let Some(first) = st.gateway.client_ids.get(id, cid, now) {
            return Ok(Json(json!({ "order": first, "duplicate": true })));
        }
    }
    let p = order_params(&b)?;
    let (market, side, kind) = (p.market.clone(), b.side.clone(), b.kind.clone().unwrap_or_else(|| "limit".into()));
    let ack = st.ex.lock().place_order(id, p).map_err(order_rejected)?;
    let order = json!({
        "id": ack.order_id, "clientOrderId": b.client_order_id, "market": market, "side": side, "type": kind,
        "status": ack.status, "filled": ack.filled, "avgPrice": ack.avg_price, "remaining": ack.remaining, "ts": now_ms(),
    });
    if let Some(cid) = &b.client_order_id {
        st.gateway.client_ids.put(id, cid, now, order.clone());
    }
    Ok(Json(json!({ "order": order, "duplicate": false })))
}

async fn cancel_one(State(st): State<AppState>, Path(oid): Path<String>, method: Method, uri: Uri, headers: HeaderMap) -> GwResult {
    let id = signed(&st, &headers, &method, &uri, &[], Need::Trade)?;
    let oid: u64 = oid.parse().map_err(|_| GwError::bad("the order id is a number; to cancel by your own id use DELETE /v1/orders?clientOrderId=…"))?;
    st.ex.lock().cancel_order(id, oid).map_err(|e| GwError::new(StatusCode::NOT_FOUND, "not_found", &e))?;
    Ok(Json(json!({ "cancelled": [oid] })))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CancelQuery {
    market: Option<String>,
    client_order_id: Option<String>,
}

async fn cancel_many(State(st): State<AppState>, method: Method, uri: Uri, headers: HeaderMap, Query(q): Query<CancelQuery>) -> GwResult {
    let id = signed(&st, &headers, &method, &uri, &[], Need::Trade)?;
    if let Some(cid) = q.client_order_id {
        let oid = st.gateway.client_ids.order_id(id, &cid, now_ts()).ok_or_else(|| GwError::not_found("no order with that clientOrderId in the last day"))?;
        st.ex.lock().cancel_order(id, oid).map_err(|e| GwError::new(StatusCode::NOT_FOUND, "not_found", &e))?;
        return Ok(Json(json!({ "cancelled": [oid] })));
    }
    let market = q.market.map(|m| m.to_uppercase());
    let n = st.ex.lock().cancel_all(id, market.as_deref());
    Ok(Json(json!({ "cancelledCount": n })))
}

async fn close(State(st): State<AppState>, Path(sym): Path<String>, method: Method, uri: Uri, headers: HeaderMap) -> GwResult {
    let id = signed(&st, &headers, &method, &uri, &[], Need::Trade)?;
    let sym = sym.to_uppercase();
    let mut ex = st.ex.lock();
    let size = ex.position(id, &sym).size;
    if size.is_zero() {
        return Err(GwError::not_found("you have no position in that market"));
    }
    let side = if size > Decimal::ZERO { Side::Sell } else { Side::Buy };
    let mut p = PlaceParams::market(&sym, side, size.abs());
    p.reduce_only = true;
    let ack = ex.place_order(id, p).map_err(GwError::rejected)?;
    Ok(Json(json!({ "order": { "id": ack.order_id, "market": sym, "status": ack.status, "filled": ack.filled, "avgPrice": ack.avg_price, "remaining": ack.remaining } })))
}

/// An order refused because its market trades by quote gets its own code, so a program can
/// switch to POST /v1/rfq.
fn order_rejected(e: String) -> GwError {
    if e.contains("trades by quote") {
        GwError { status: StatusCode::UNPROCESSABLE_ENTITY, code: "rfq_market", message: e, retry_after_ms: None }
    } else {
        GwError::rejected(e)
    }
}

/// Why a quote could not be had or taken, as a code a program can act on.
fn quote_rejected(e: String) -> GwError {
    let (status, code) = if e.starts_with("quote not found") {
        (StatusCode::NOT_FOUND, "not_found")
    } else if e.contains("expired") {
        (StatusCode::UNPROCESSABLE_ENTITY, "quote_expired")
    } else if e.contains("moved since this quote") || e.contains("room on that side has changed") || e.contains("moved to the order book") {
        (StatusCode::UNPROCESSABLE_ENTITY, "quote_void")
    } else if e.contains("has an order book") {
        (StatusCode::UNPROCESSABLE_ENTITY, "book_market")
    } else {
        (StatusCode::UNPROCESSABLE_ENTITY, "rejected")
    };
    GwError { status, code, message: e, retry_after_ms: None }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct QuoteBody {
    market: String,
    qty: Decimal,
}

/// Ask the desk for a firm two-way price for `qty` contracts in an RFQ market.
async fn rfq(State(st): State<AppState>, method: Method, uri: Uri, headers: HeaderMap, body: Bytes) -> GwResult {
    let id = signed(&st, &headers, &method, &uri, &body, Need::Trade)?;
    let b: QuoteBody = parse_json(&body)?;
    if b.qty <= Decimal::ZERO {
        return Err(GwError::bad("qty is a whole number of contracts above zero"));
    }
    let q = st.ex.lock().request_quote(id, &b.market.to_uppercase(), b.qty).map_err(quote_rejected)?;
    Ok(Json(json!({ "quote": q })))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AcceptBody {
    side: String,
    reduce_only: Option<bool>,
}

/// Take a quote whole: buy at its ask or sell at its bid.
async fn rfq_accept(State(st): State<AppState>, Path(qid): Path<String>, method: Method, uri: Uri, headers: HeaderMap, body: Bytes) -> GwResult {
    let id = signed(&st, &headers, &method, &uri, &body, Need::Trade)?;
    let qid: u64 = qid.parse().map_err(|_| GwError::bad("the quote id is a number"))?;
    let b: AcceptBody = parse_json(&body)?;
    let side = match b.side.as_str() {
        "buy" | "long" => Side::Buy,
        "sell" | "short" => Side::Sell,
        _ => return Err(GwError::bad("side is buy or sell")),
    };
    let mut ex = st.ex.lock();
    let market = ex.quotes.get(&qid).filter(|q| q.account == id).map(|q| q.market.clone());
    let ack = ex.accept_quote(id, qid, side, b.reduce_only.unwrap_or(false)).map_err(quote_rejected)?;
    Ok(Json(quote_fill_json(&ack, qid, market, &b.side)))
}

/// The answer to taking a quote: an order like any other, of type "rfq", with the quote's id.
fn quote_fill_json(ack: &OrderAck, qid: u64, market: Option<String>, side: &str) -> Value {
    json!({ "order": {
        "id": ack.order_id, "quoteId": qid, "market": market, "side": side, "type": "rfq",
        "status": ack.status, "filled": ack.filled, "avgPrice": ack.avg_price, "remaining": ack.remaining, "ts": now_ms(),
    } })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LeverageBody {
    market: String,
    leverage: u32,
}

async fn leverage(State(st): State<AppState>, method: Method, uri: Uri, headers: HeaderMap, body: Bytes) -> GwResult {
    let id = signed(&st, &headers, &method, &uri, &body, Need::Trade)?;
    let b: LeverageBody = parse_json(&body)?;
    let sym = b.market.to_uppercase();
    let lev = st.ex.lock().set_leverage(id, &sym, b.leverage).map_err(GwError::rejected)?;
    Ok(Json(json!({ "market": sym, "leverage": lev })))
}

// ---------------------------------------------------------------------------
// key management: from the app, signed in
// ---------------------------------------------------------------------------

fn session(st: &AppState, headers: &HeaderMap) -> Result<i64, GwError> {
    session_auth(st, headers).map_err(|e| GwError::new(e.0, "unauthorized", &e.1))
}

async fn list_keys(State(st): State<AppState>, headers: HeaderMap) -> GwResult {
    let id = session(&st, &headers)?;
    let ex = st.ex.lock();
    let mut keys: Vec<&ApiKey> = ex.api_keys.values().filter(|k| k.account == id).collect();
    keys.sort_by_key(|k| -k.created_ts);
    Ok(Json(json!({ "keys": keys.iter().map(|k| k.view()).collect::<Vec<_>>(), "max": MAX_KEYS })))
}

#[derive(Deserialize)]
struct NewKey {
    label: Option<String>,
    trade: Option<bool>,
}

async fn create_key(State(st): State<AppState>, headers: HeaderMap, Json(b): Json<NewKey>) -> GwResult {
    let id = session(&st, &headers)?;
    let label: String = b.label.unwrap_or_default().trim().chars().filter(|c| !c.is_control()).take(40).collect();
    let mut ex = st.ex.lock();
    if ex.api_keys.values().filter(|k| k.account == id).count() >= MAX_KEYS {
        return Err(GwError::new(StatusCode::CONFLICT, "too_many_keys", &format!("an account has at most {MAX_KEYS} keys; revoke one first")));
    }
    let key = new_key(id, if label.is_empty() { "API key" } else { &label }, b.trade.unwrap_or(false), now_ts());
    let mut out = key.view();
    // the only time the secret leaves the server
    out["secret"] = json!(key.secret);
    ex.api_keys.insert(key.id.clone(), key);
    Ok(Json(out))
}

async fn revoke_key(State(st): State<AppState>, headers: HeaderMap, Path(key_id): Path<String>) -> GwResult {
    let id = session(&st, &headers)?;
    let mut ex = st.ex.lock();
    match ex.api_keys.get(&key_id) {
        Some(k) if k.account == id => {
            ex.api_keys.remove(&key_id);
            Ok(Json(json!({ "revoked": key_id })))
        }
        _ => Err(GwError::not_found("no such key on your account")),
    }
}

// ---------------------------------------------------------------------------
// the socket: a signed auth message
// ---------------------------------------------------------------------------

/// `{"op":"auth","key","ts","sign"}` on /v1/ws: sign `ts + "GET" + "/v1/ws"`.
pub fn socket_auth(ex: &mut Exchange, v: &Value) -> Result<i64, GwError> {
    let ts = v["ts"].as_i64().map(|t| t.to_string()).or_else(|| v["ts"].as_str().map(str::to_string));
    authenticate(ex, v["key"].as_str(), ts.as_deref(), v["sign"].as_str(), "GET", "/v1/ws", &[], now_ms(), Need::Read)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exchange::AcctKind;
    use rust_decimal_macros::dec;
    use std::collections::BTreeSet;

    #[test]
    fn signatures_match_the_published_example() {
        // the worked example on the docs page: change one, change both
        let p = payload("1795200000000", "post", "/v1/orders", br#"{"market":"KC","side":"buy","type":"limit","qty":"1","price":"9.2"}"#);
        assert_eq!(String::from_utf8(p.clone()).unwrap(), r#"1795200000000POST/v1/orders{"market":"KC","side":"buy","type":"limit","qty":"1","price":"9.2"}"#);
        let s = sign("00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff", &p);
        assert_eq!(s, "4e36a839cbcaf1a7772078190510ee9f681f35719ffed02c30f7f7968d6f4ddc", "the value printed on /developers");
        assert!(verify("00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff", &p, &s));
        assert!(verify("00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff", &p, &s.to_uppercase()), "hex in either case");
        assert!(!verify("ff112233445566778899aabbccddeeff00112233445566778899aabbccddeeff", &p, &s), "another secret");
        assert!(!verify("00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff", b"tampered", &s));
        assert!(!verify("x", &p, "not hex"));
    }

    fn exchange_with_key(trade: bool) -> (Exchange, i64, ApiKey) {
        let mut ex = Exchange::new();
        let id = ex.create_account("algo_trader", "", AcctKind::Human, dec!(100000), false).unwrap();
        let k = new_key(id, "bot", trade, 0);
        ex.api_keys.insert(k.id.clone(), k.clone());
        (ex, id, k)
    }

    fn signed_req(ex: &mut Exchange, k: &ApiKey, ts: i64, now: i64, need: Need, sig: Option<String>) -> Result<i64, GwError> {
        let body = br#"{"market":"KC"}"#;
        let t = ts.to_string();
        let s = sig.unwrap_or_else(|| sign(&k.secret, &payload(&t, "POST", "/v1/orders", body)));
        authenticate(ex, Some(&k.id), Some(&t), Some(&s), "POST", "/v1/orders", body, now, need)
    }

    #[test]
    fn a_good_signature_finds_the_account_and_marks_the_key_used() {
        let (mut ex, id, k) = exchange_with_key(true);
        assert_eq!(signed_req(&mut ex, &k, 1_000_000, 1_000_500, Need::Trade, None).unwrap(), id);
        assert_eq!(ex.api_keys[&k.id].last_used_ts, 1000);
    }

    #[test]
    fn stale_wrong_or_unknown_requests_are_refused() {
        let (mut ex, _, k) = exchange_with_key(true);
        assert_eq!(signed_req(&mut ex, &k, 1_000_000, 1_000_000 + RECV_WINDOW_MS + 1, Need::Trade, None).unwrap_err().code, "timestamp_out_of_window");
        assert_eq!(signed_req(&mut ex, &k, 1_000_000, 1_000_000 - RECV_WINDOW_MS - 1, Need::Trade, None).unwrap_err().code, "timestamp_out_of_window", "from the future too");
        assert_eq!(signed_req(&mut ex, &k, 1_000_000, 1_000_000, Need::Trade, Some("ab".repeat(32))).unwrap_err().code, "invalid_signature");
        let mut gone = k.clone();
        gone.id = "fk_nope".into();
        assert_eq!(signed_req(&mut ex, &gone, 1_000_000, 1_000_000, Need::Trade, None).unwrap_err().code, "unknown_key");
        let e = authenticate(&mut ex, Some(&k.id), None, None, "GET", "/v1/account", &[], 0, Need::Read).unwrap_err();
        assert_eq!((e.status, e.code), (StatusCode::UNAUTHORIZED, "missing_signature"));
    }

    #[test]
    fn a_read_only_key_cannot_trade() {
        let (mut ex, id, k) = exchange_with_key(false);
        assert_eq!(signed_req(&mut ex, &k, 5_000, 5_000, Need::Read, None).unwrap(), id);
        let e = signed_req(&mut ex, &k, 5_000, 5_000, Need::Trade, None).unwrap_err();
        assert_eq!((e.status, e.code), (StatusCode::FORBIDDEN, "read_only_key"));
    }

    #[test]
    fn buckets_allow_a_burst_then_the_rate() {
        let b = Buckets::default();
        for _ in 0..40 {
            assert!(b.take("key:a", 20.0, 40.0, 0).is_ok());
        }
        let wait = b.take("key:a", 20.0, 40.0, 0).unwrap_err();
        assert_eq!(wait, 50, "one token every 50 ms at 20 a second");
        assert!(b.take("key:a", 20.0, 40.0, 50).is_ok(), "back after the wait");
        assert!(b.take("key:b", 20.0, 40.0, 0).is_ok(), "each caller has its own bucket");
        assert!(b.take("key:a", 20.0, 40.0, 10_000).unwrap() >= 38.0, "refills to the burst, no further");
    }

    #[test]
    fn a_client_order_id_answers_once_a_day() {
        let c = ClientIds::default();
        assert!(c.get(1, "abc", 0).is_none());
        c.put(1, "abc", 100, json!({ "id": 42 }));
        assert_eq!(c.get(1, "abc", 200).unwrap()["id"], 42);
        assert!(c.get(2, "abc", 200).is_none(), "per account");
        assert!(c.get(1, "abc", 100 + CLIENT_ID_SECS).is_none(), "forgotten after a day");
        assert_eq!((c.order_id(1, "abc", 200), c.client_id_of(1, 42, 200).as_deref()), (Some(42), Some("abc")));
        assert!(valid_client_id("my-order_01") && !valid_client_id("") && !valid_client_id("has space") && !valid_client_id(&"x".repeat(65)));
    }

    #[test]
    fn order_bodies_are_checked() {
        let b = |s: &str| -> OrderBody { serde_json::from_str(s).unwrap() };
        assert!(order_params(&b(r#"{"market":"kc","side":"buy","type":"limit","qty":"2","price":"9.1"}"#)).is_ok());
        assert_eq!(order_params(&b(r#"{"market":"KC","side":"up","qty":"1","price":"9"}"#)).err().unwrap().message, "side is buy or sell");
        assert_eq!(order_params(&b(r#"{"market":"KC","side":"buy","qty":"1"}"#)).err().unwrap().message, "a limit order needs a price");
        assert_eq!(order_params(&b(r#"{"market":"KC","side":"sell","type":"market","qty":"0"}"#)).err().unwrap().code, "bad_request");
        let m = order_params(&b(r#"{"market":"KC","side":"sell","type":"market","qty":3}"#)).unwrap();
        assert_eq!((m.market.as_str(), m.tif), ("KC", Tif::Ioc), "market orders default to IOC; numbers work as well as strings");
        assert!(serde_json::from_str::<OrderBody>(r#"{"market":"KC","side":"buy","qty":"1","price":"9","levrage":3}"#).is_err(), "a misspelt field is an error, not ignored");
    }

    /// The codes the signed /v1 endpoints can return, read from this file's source up to the key
    /// management section (keys are made in the app, so those endpoints are not in the spec).
    fn public_error_codes() -> BTreeSet<String> {
        let src = include_str!("gateway.rs");
        let public = &src[..src.find("// key management: from the app").unwrap()];
        let mut out = BTreeSet::new();
        for marker in ["StatusCode::", "code: \""] {
            for (i, _) in public.match_indices(marker) {
                let rest = &public[i + marker.len()..];
                let lit = if marker == "StatusCode::" {
                    let name_end = rest.find(|c: char| !(c.is_ascii_uppercase() || c == '_')).unwrap_or(0);
                    rest[name_end..].strip_prefix(", \"")
                } else {
                    Some(rest)
                };
                if let Some(lit) = lit {
                    out.insert(lit[..lit.find('"').unwrap()].to_string());
                }
            }
        }
        out
    }

    #[test]
    fn every_public_error_code_is_documented() {
        let codes = public_error_codes();
        assert!(codes.contains("rfq_market") && codes.contains("missing_signature"), "the scan found {codes:?}");
        let spec: Value = serde_json::from_str(include_str!("../openapi.json")).unwrap();
        let in_spec: BTreeSet<String> = spec["components"]["schemas"]["Error"]["properties"]["error"]["properties"]["code"]["enum"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().to_string())
            .collect();
        assert_eq!(in_spec, codes, "openapi.json's Error code enum");
        let page = include_str!("../../ui/public/developers/index.html");
        let errors = &page[page.find("id=\"h-errors\"").unwrap()..];
        let table = &errors[errors.find("<tbody>").unwrap()..errors.find("</tbody>").unwrap()];
        let on_page: BTreeSet<String> = table
            .split("<code>")
            .skip(1)
            .map(|s| s[..s.find("</code>").unwrap()].to_string())
            .filter(|c| c.chars().all(|ch| ch.is_ascii_lowercase() || ch == '_'))
            .collect();
        assert_eq!(on_page, codes, "the errors table on /developers");
    }

    #[test]
    fn accepting_a_quote_returns_what_the_spec_says() {
        let ack = OrderAck { order_id: 7, status: "filled", filled: dec!(5), avg_price: Some(dec!(159.71)), remaining: dec!(0) };
        let body = quote_fill_json(&ack, 42, Some("MAHOMES".into()), "buy");
        let sent: BTreeSet<String> = body["order"].as_object().unwrap().keys().cloned().collect();
        let spec: Value = serde_json::from_str(include_str!("../openapi.json")).unwrap();
        let order = &spec["paths"]["/v1/rfq/{id}/accept"]["post"]["responses"]["200"]["content"]["application/json"]["schema"]["properties"]["order"];
        let mut described: BTreeSet<String> = BTreeSet::new();
        for part in order["allOf"].as_array().expect("the order is the Order schema plus the quote's fields") {
            let schema = match part["$ref"].as_str() {
                Some(r) => &spec["components"]["schemas"][r.rsplit('/').next().unwrap()],
                None => part,
            };
            described.extend(schema["properties"].as_object().unwrap().keys().cloned());
        }
        described.remove("clientOrderId"); // a quote fill has none
        assert_eq!(sent, described);
        assert_eq!(body["order"]["type"], "rfq");
        assert_eq!(body["order"]["quoteId"], 42);
    }

    #[test]
    fn rfq_refusals_have_their_own_codes() {
        assert_eq!(order_rejected("This market trades by quote (RFQ): ask the desk for a price".into()).code, "rfq_market");
        assert_eq!(order_rejected("insufficient margin: this order needs $5.00 more collateral".into()).code, "rejected");
        assert_eq!(quote_rejected("This quote has expired. Ask for a new price.".into()).code, "quote_expired");
        assert_eq!(quote_rejected("The price moved since this quote (a game update). Ask for a new price.".into()).code, "quote_void");
        assert_eq!(quote_rejected("The desk's room on that side has changed. Ask for a new price.".into()).code, "quote_void");
        let gone = quote_rejected("quote not found — it was used, or it expired".into());
        assert_eq!((gone.code, gone.status), ("not_found", StatusCode::NOT_FOUND));
        assert_eq!(quote_rejected("This market has an order book: place an order instead of asking for a quote.".into()).code, "book_market");
    }

    #[test]
    fn quote_bodies_are_checked() {
        let q: QuoteBody = serde_json::from_str(r#"{"market":"mahomes","qty":"5"}"#).unwrap();
        assert_eq!((q.market.as_str(), q.qty), ("mahomes", Decimal::from(5)));
        assert!(serde_json::from_str::<QuoteBody>(r#"{"market":"KC","qty":"1","side":"buy"}"#).is_err(), "a quote is two-way: no side");
        let a: AcceptBody = serde_json::from_str(r#"{"side":"sell","reduceOnly":true}"#).unwrap();
        assert_eq!((a.side.as_str(), a.reduce_only), ("sell", Some(true)));
        assert!(serde_json::from_str::<AcceptBody>(r#"{"side":"buy","qty":"2"}"#).is_err(), "a quote is taken whole");
    }

    #[test]
    fn keys_are_long_random_and_never_show_their_secret() {
        let a = new_key(7, "x", true, 1);
        let b = new_key(7, "x", true, 1);
        assert!(a.id.starts_with("fk_") && a.id.len() == 27 && a.secret.len() == 64);
        assert_ne!((a.id.clone(), a.secret.clone()), (b.id, b.secret));
        assert!(a.view().get("secret").is_none());
    }

    #[test]
    fn the_socket_signs_its_own_path() {
        let (mut ex, id, k) = exchange_with_key(false);
        let ts = now_ms();
        let sig = sign(&k.secret, &payload(&ts.to_string(), "GET", "/v1/ws", &[]));
        assert_eq!(socket_auth(&mut ex, &json!({ "op": "auth", "key": k.id, "ts": ts, "sign": sig })).unwrap(), id);
        assert!(socket_auth(&mut ex, &json!({ "op": "auth", "key": k.id, "ts": ts, "sign": "00" })).is_err());
    }
}

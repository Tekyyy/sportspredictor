mod api;
mod cfb;
mod curve;
mod desk;
mod espncache;
mod exchange;
mod feed;
mod gateway;
mod imgcache;
mod market;
mod persist;
mod sim;
mod spain;
mod stats;
mod teamstats;
mod util;
mod valuation;
mod venues;
mod waitlist;

use crate::api::{hash_password, AppState};
use crate::exchange::{AcctKind, Exchange, STARTING_BALANCE};
use crate::feed::FeedData;
use crate::util::{now_ts, random_token};
use axum::extract::Request;
use axum::http::{header, HeaderMap, HeaderValue, StatusCode, Version};
use axum::middleware::Next;
use axum::response::Response;
use parking_lot::{Mutex, RwLock};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tower_http::compression::predicate::{DefaultPredicate, Predicate};
use tower_http::compression::CompressionLayer;
use tower_http::services::{ServeDir, ServeFile};

/// rosters, depth charts and standings (injuries and depth moves show up within this)
const FULL_REFRESH_SECS: i64 = 2 * 3600;
/// players' season lines, game logs and news, outside the pull after each game
const OVERVIEW_REFRESH_SECS: i64 = 6 * 3600;
/// scoreboard polling: while a game is live, around kickoffs, and the rest of the time
const POLL_LIVE_SECS: u64 = 20;
const POLL_NEAR_SECS: u64 = 60;
const POLL_QUIET_SECS: u64 = 300;

/// How long to wait before the next scoreboard read: 20s while a game is on, a minute
/// from half an hour before a kickoff (or while a game that should have started hasn't),
/// five minutes otherwise.
fn poll_secs(feed: &FeedData, now: i64) -> u64 {
    if feed.games.iter().any(|g| g.state == "in") {
        POLL_LIVE_SECS
    } else if feed.games.iter().any(|g| g.state == "pre" && g.ts - now < 30 * 60 && now - g.ts < 6 * 3600) {
        POLL_NEAR_SECS
    } else {
        POLL_QUIET_SECS
    }
}

/// Browser caching for the site's files: the app's bundle is content-hashed, so it's kept
/// for a year; pictures and fonts for a week; pages, scripts and styles are checked on
/// every load (a 304 when nothing changed), so a rebuild shows up at once.
async fn static_cache(req: Request, next: Next) -> Response {
    let path = req.uri().path().to_ascii_lowercase();
    let mut res = next.run(req).await;
    let media = [".jpg", ".jpeg", ".png", ".webp", ".avif", ".svg", ".woff", ".woff2", ".mp4", ".webm"].iter().any(|e| path.ends_with(e));
    let v = if res.status() != StatusCode::OK {
        "no-cache"
    } else if path.starts_with("/app-assets/") {
        "public, max-age=31536000, immutable"
    } else if media {
        "public, max-age=604800"
    } else {
        "no-cache"
    };
    res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static(v));
    res
}

static WARMING: AtomicBool = AtomicBool::new(false);

/// Fill the caches before anyone asks: every market's picture and every franchise's past
/// seasons. Only what isn't on disk yet is fetched, so after the first run this costs
/// nothing but new players' headshots.
async fn warm_caches(st: AppState) {
    if WARMING.swap(true, Ordering::SeqCst) {
        return;
    }
    let (mut paths, teams, season) = {
        let feed = st.feed.read();
        let teams: Vec<String> = feed.teams.iter().map(|t| t.espn_id.clone()).collect();
        let mut logos: Vec<String> = feed.teams.iter().filter_map(|t| imgcache::espn_path(&t.logo)).collect();
        logos.extend(st.college_feed.read().teams.iter().filter_map(|t| imgcache::espn_path(&t.logo)));
        logos.extend(st.spain_feed.read().teams.iter().filter_map(|t| imgcache::espn_path(&t.logo)));
        (logos, teams, feed.season)
    };
    paths.extend(st.ex.lock().markets.values().filter(|m| !m.delisted).filter_map(|m| imgcache::espn_path(&m.image)));
    paths.sort();
    paths.dedup();
    let t0 = std::time::Instant::now();
    let (ok, missing) = st.images.warm(&st.client, paths).await;
    log(format!("[cache] pictures: {ok} on hand, {missing} not on ESPN ({:.1}s)", t0.elapsed().as_secs_f64()));
    if season > 0 {
        let before = st.espn.len();
        for id in &teams {
            api::team_history(&st, id, season).await;
        }
        let added = st.espn.len() - before;
        if added > 0 {
            log(format!("[cache] past seasons fetched for {added} franchises"));
        }
    }
    WARMING.store(false, Ordering::SeqCst);
}

fn project_root() -> PathBuf {
    if let Ok(r) = std::env::var("GRIDIRON_ROOT") {
        return PathBuf::from(r);
    }
    let mut dir = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    for _ in 0..4 {
        if dir.join("data").join("franchises.json").exists() {
            return dir;
        }
        if !dir.pop() {
            break;
        }
    }
    PathBuf::from(".")
}

/// The candle file beside a state file: state.json → candles.json, launch_state.json → launch_candles.json.
fn candles_path(state: &Path) -> PathBuf {
    let name = state.file_name().and_then(|n| n.to_str()).unwrap_or("state.json").replace("state", "candles");
    state.with_file_name(name)
}

fn log(msg: impl AsRef<str>) {
    println!("[{}] {}", chrono::Utc::now().format("%H:%M:%S"), msg.as_ref());
}

fn ensure_admin(ex: &mut Exchange) {
    if ex.accounts.values().any(|a| a.is_admin) {
        return;
    }
    let pw = std::env::var("GRIDIRON_ADMIN_PASSWORD").unwrap_or_else(|_| format!("admin-{}", &random_token()[..12]));
    let id = ex.create_account("admin", &hash_password(&pw), AcctKind::Human, STARTING_BALANCE, true).expect("admin account");
    let _ = id;
    println!();
    println!("  ┌────────────────────────────────────────────────────────┐");
    println!("  │  admin account created                                 │");
    println!("  │  username: admin                                       │");
    println!("  │  password: {:<44}│", pw);
    println!("  │  (shown once — set GRIDIRON_ADMIN_PASSWORD to choose)  │");
    println!("  └────────────────────────────────────────────────────────┘");
    println!();
}

fn save_now(st: &AppState, path: &Path) {
    let (snap, candles) = {
        let mut ex = st.ex.lock();
        (persist::snapshot(&mut ex), persist::candle_snapshot(&ex))
    };
    if let Err(e) = persist::save(path, &snap) {
        log(format!("[persist] save failed: {e}"));
    }
    if let Err(e) = persist::save_candles(&candles_path(path), &candles) {
        log(format!("[persist] candle save failed: {e}"));
    }
    if let Err(e) = st.espn.save_if_dirty() {
        log(format!("[persist] ESPN cache save failed: {e}"));
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let root = project_root();
    let data = root.join("data");
    std::fs::create_dir_all(&data)?;
    // FRANCHISE_LAUNCH=1 runs the exchange as it will run at launch: no simulated crowd, the desk
    // the only market maker, quoting from FRANCHISE_DESK_CAPITAL ($2,000 unless set), on its own
    // state file so the demo's is never touched
    let launch = std::env::var("FRANCHISE_LAUNCH").map(|v| v == "1" || v.eq_ignore_ascii_case("true")).unwrap_or(false);
    let desk_capital = std::env::var("FRANCHISE_DESK_CAPITAL").ok().and_then(|v| v.trim().parse::<rust_decimal::Decimal>().ok()).filter(|v| *v > rust_decimal::Decimal::ZERO);
    let state_path = data.join(if launch { "launch_state.json" } else { "state.json" });
    let cache_path = data.join("feed_cache.json");
    let franchises_path = data.join("franchises.json");

    let teams = feed::load_franchises(&franchises_path)?;
    // team and club contracts shrank from $100 to $10 × price: a saved exchange converts as it loads
    let mut converted = Vec::new();
    let mut ex = match persist::load(&state_path) {
        Some(mut s) => {
            converted = persist::migrate_team_contracts(&mut s);
            log(format!("restored exchange from {}", state_path.display()));
            persist::restore(s)
        }
        None if launch => {
            let capital = desk_capital.unwrap_or(desk::LAUNCH_CAPITAL);
            log(format!("fresh launch exchange: the desk starts with ${capital}"));
            Exchange::with_house(capital)
        }
        None => {
            log("fresh exchange");
            Exchange::new()
        }
    };
    if let Some(c) = persist::load_candles(&candles_path(&state_path)) {
        persist::restore_candles(&mut ex, c);
    }
    if !converted.is_empty() {
        persist::scale_candle_volume(&mut ex, &converted);
        log(format!(
            "[contracts] {} team and club markets now trade $10 × price contracts; positions, orders and history converted (×10), no balance changed",
            converted.len()
        ));
    }
    if launch {
        ex.sim_enabled = false;
        ex.desk.capital = Some(desk_capital.unwrap_or(desk::LAUNCH_CAPITAL));
    } else if let Some(c) = desk_capital {
        ex.desk.capital = Some(c);
    }
    ensure_admin(&mut ex);
    if !launch {
        sim::ensure_bots(&mut ex);
    }

    let mut feed_data = FeedData::load_cache(&cache_path).unwrap_or_default();
    feed_data.teams = teams.clone();
    if feed_data.source.is_empty() {
        feed_data.source = "seed".into();
    }
    ex.apply_feed(&feed_data);
    log(format!("{} markets listed ({} franchises) · feed source: {}", ex.markets.len(), teams.len(), feed_data.source));

    // college: prices and game-day flags from the last pull on disk; nothing closes until a
    // fresh, complete pull (rosters_current = false)
    let college_cache_path = data.join("college_feed.json");
    let college_data = FeedData::load_cache(&college_cache_path).unwrap_or_default();
    if !college_data.players.is_empty() {
        ex.apply_college_feed(&cfb::CollegePull { feed: college_data.clone(), roster_ids: Default::default(), rosters_current: false });
        if !launch {
            sim::top_up_quoters(&mut ex, sim::QUOTER_COUNT);
        }
        log(format!("college: {} players from the cache", college_data.players.len()));
    }

    // Spanish clubs: the same, from their own cache
    let spain_cache_path = data.join("spain_feed.json");
    let spain_data = FeedData::load_cache(&spain_cache_path).unwrap_or_default();
    if !spain_data.teams.is_empty() {
        ex.apply_spain_feed(&spain::SpainPull { feed: spain_data.clone(), roster_ids: Default::default(), rosters_current: false });
        if !launch {
            sim::top_up_quoters(&mut ex, sim::QUOTER_COUNT);
        }
        log(format!("spain: {} clubs and {} players from the cache", spain_data.teams.len(), spain_data.players.len()));
    }

    // the desk: teams on the book, players by quote until real volume moves them
    let moved = ex.retier(now_ts());
    ex.desk_tick();
    let (books, rfqs) = ex.markets.values().filter(|m| !m.delisted).fold((0, 0), |(b, r), m| if m.venue == market::Venue::Book { (b + 1, r) } else { (b, r + 1) });
    log(format!(
        "[desk] {books} markets on the order book, {rfqs} by quote ({} moved now) · capital {}{}",
        moved.len(),
        ex.desk.capital.map(|c| format!("${c}")).unwrap_or_else(|| "the house's equity".into()),
        if launch { " · launch mode: no simulated crowd" } else { "" }
    ));

    let st = AppState {
        ex: Arc::new(Mutex::new(ex)),
        feed: Arc::new(RwLock::new(feed_data)),
        college_feed: Arc::new(RwLock::new(college_data)),
        spain_feed: Arc::new(RwLock::new(spain_data)),
        markets_cache: Arc::new(RwLock::new(Arc::new(String::from("{}")))),
        refresh_requested: Arc::new(AtomicBool::new(false)),
        client: feed::Client::new()?,
        venue_cache: Arc::new(Mutex::new(std::collections::HashMap::new())),
        espn: Arc::new(espncache::EspnCache::load(data.join("espn_cache.json"), now_ts())),
        images: Arc::new(imgcache::ImageCache::new(data.join("img"))),
        waitlist: Arc::new(waitlist::Waitlist::load(data.join("waitlist.json"))),
        gateway: Arc::new(gateway::Gateway::default()),
    };
    log(format!("ESPN cache: {} entries on disk", st.espn.len()));

    // engine clock: marks/index/funding/liquidations every second, the house
    // market maker every 2s, the bot swarm every second
    {
        let st = st.clone();
        tokio::spawn(async move {
            let mut iv = tokio::time::interval(Duration::from_millis(250));
            let mut n: u64 = 0;
            // the busiest engine second in each minute, logged so a swarm that outgrows the
            // machine shows up in the log
            let mut worst_ms: u128 = 0;
            loop {
                iv.tick().await;
                n += 1;
                let mut ex = st.ex.lock();
                if n % 4 == 0 {
                    let t0 = std::time::Instant::now();
                    ex.desk_tick();
                    ex.tick();
                    // once a minute: markets move between RFQ and the book by real volume
                    if n % 240 == 0 {
                        for (sym, v) in ex.retier(now_ts()) {
                            log(format!("[desk] {sym} now trades {}", if v == market::Venue::Book { "on the order book" } else { "by quote" }));
                        }
                    }
                    sim::sim_tick(&mut ex);
                    sim::coverage_tick(&mut ex);
                    let body = ex.markets_snapshot().to_string();
                    let orders: usize = ex.acct_orders.values().map(|s| s.len()).sum();
                    drop(ex);
                    *st.markets_cache.write() = Arc::new(body);
                    worst_ms = worst_ms.max(t0.elapsed().as_millis());
                    if n % 240 == 0 {
                        log(&format!("[engine] busiest second this minute: {worst_ms} ms · {orders} resting orders"));
                        worst_ms = 0;
                    }
                    continue;
                }
                if n % 8 == 2 {
                    sim::mm_tick(&mut ex);
                }
            }
        });
    }

    // oracle: scores as poll_secs says (20s live, a minute near kickoff, else 5 min), everything
    // every 2h and ~15 minutes after any game goes final
    {
        let st = st.clone();
        let cache_path = cache_path.clone();
        let franchises_path = franchises_path.clone();
        tokio::spawn(async move {
            let client = match feed::Client::new() {
                Ok(c) => c,
                Err(e) => {
                    log(format!("[feed] http client failed: {e}"));
                    return;
                }
            };
            let mut last_full = st.feed.read().fetched_ts;
            let mut pending_full: Option<i64> = None;
            loop {
                let now = now_ts();
                let asked = st.refresh_requested.swap(false, Ordering::SeqCst);
                let after_game = pending_full.map(|t| now >= t).unwrap_or(false);
                let want_full = asked || after_game || now - last_full > FULL_REFRESH_SECS;
                let prev = st.feed.read().clone();
                if want_full {
                    let teams = feed::load_franchises(&franchises_path).unwrap_or_else(|_| prev.teams.clone());
                    let tracked: HashSet<String> = st.ex.lock().markets.values().filter(|m| m.kind == market::Kind::Player && m.league == market::League::Pro).map(|m| m.espn_id.clone()).collect();
                    // players' stat lines change only with games: pulled after each one, and
                    // every 6 hours for the news
                    let overviews = asked || after_game || now - prev.overviews_ts > OVERVIEW_REFRESH_SECS || prev.settled_ts(now) > prev.overviews_ts;
                    log(if overviews { "[feed] full refresh: standings, schedule, depth charts, player stats…" } else { "[feed] refresh: standings, schedule, depth charts (player stats unchanged since the last game)…" });
                    match feed::refresh_full(&client, teams, &prev, &tracked, overviews).await {
                        Ok(f) => {
                            if let Err(e) = f.save_cache(&cache_path) {
                                log(format!("[feed] cache write failed: {e}"));
                            }
                            let players = f.players.len();
                            st.ex.lock().apply_feed(&f);
                            *st.feed.write() = f;
                            last_full = now;
                            pending_full = None;
                            log(format!("[feed] refreshed · {players} players tracked · {} markets", st.ex.lock().markets.len()));
                            // new players' headshots, a new season's history
                            tokio::spawn(warm_caches(st.clone()));
                        }
                        Err(e) => {
                            log(format!("[feed] full refresh failed ({e}); retrying in 10 min, serving cached data"));
                            last_full = now - FULL_REFRESH_SECS + 600;
                        }
                    }
                } else {
                    match feed::refresh_scores(&client, &prev).await {
                        Ok(f) => {
                            let newly_final = f.games.iter().any(|g| g.state == "post" && prev.games.iter().any(|p| p.id == g.id && p.state != "post"));
                            if newly_final && pending_full.is_none() {
                                pending_full = Some(now + 15 * 60);
                                log("[feed] a game went final — re-pricing players in 15 minutes");
                            }
                            st.ex.lock().apply_scores(&f);
                            *st.feed.write() = f;
                        }
                        Err(e) => log(format!("[feed] scoreboard refresh failed: {e}")),
                    }
                }
                let wait = poll_secs(&st.feed.read(), now_ts());
                for _ in 0..wait {
                    tokio::time::sleep(Duration::from_secs(1)).await;
                    if st.refresh_requested.load(Ordering::SeqCst) {
                        break;
                    }
                }
            }
        });
    }

    // college oracle: the pro rhythm — scores as poll_secs says, everything every 2h and
    // ~15 minutes after any college game goes final
    {
        let st = st.clone();
        let cache_path = college_cache_path.clone();
        tokio::spawn(async move {
            let client = match feed::Client::new() {
                Ok(c) => c,
                Err(e) => {
                    log(format!("[college] http client failed: {e}"));
                    return;
                }
            };
            let mut last_full = st.college_feed.read().fetched_ts;
            let mut pending_full: Option<i64> = None;
            loop {
                let now = now_ts();
                let after_game = pending_full.map(|t| now >= t).unwrap_or(false);
                let prev = st.college_feed.read().clone();
                if after_game || now - last_full > FULL_REFRESH_SECS {
                    let tracked: HashSet<String> = st.ex.lock().markets.values().filter(|m| m.league == market::League::College).map(|m| m.espn_id.clone()).collect();
                    let overviews = after_game || now - prev.overviews_ts > OVERVIEW_REFRESH_SECS || prev.settled_ts(now) > prev.overviews_ts;
                    log("[college] full refresh: schools, rosters, starters, games…");
                    match cfb::refresh_full(&client, &prev, &tracked, overviews).await {
                        Ok(pull) => {
                            if let Err(e) = pull.feed.save_cache(&cache_path) {
                                log(format!("[college] cache write failed: {e}"));
                            }
                            let players = pull.feed.players.len();
                            {
                                let mut ex = st.ex.lock();
                                ex.apply_college_feed(&pull);
                                sim::top_up_quoters(&mut ex, sim::QUOTER_COUNT);
                            }
                            let listed = st.ex.lock().markets.values().filter(|m| m.league == market::League::College && !m.delisted).count();
                            *st.college_feed.write() = pull.feed;
                            last_full = now;
                            pending_full = None;
                            log(format!("[college] refreshed · {players} players · {listed} college markets open · rosters complete: {}", pull.rosters_current));
                        }
                        Err(e) => {
                            log(format!("[college] full refresh failed ({e}); retrying in 10 min, serving cached data"));
                            last_full = now - FULL_REFRESH_SECS + 600;
                        }
                    }
                } else {
                    match cfb::refresh_scores(&client, &prev).await {
                        Ok(f) => {
                            let newly_final = f.games.iter().any(|g| g.state == "post" && prev.games.iter().any(|p| p.id == g.id && p.state != "post"));
                            if newly_final && pending_full.is_none() {
                                pending_full = Some(now + 15 * 60);
                                log("[college] a game went final — re-pricing players in 15 minutes");
                            }
                            st.ex.lock().apply_college_scores(&f);
                            *st.college_feed.write() = f;
                        }
                        Err(e) => log(format!("[college] scoreboard refresh failed: {e}")),
                    }
                }
                let wait = poll_secs(&st.college_feed.read(), now_ts());
                tokio::time::sleep(Duration::from_secs(wait)).await;
            }
        });
    }

    // Spanish oracle: the same rhythm — scores and odds as poll_secs says, clubs, squads,
    // table and fixtures every 2h and ~15 minutes after any game goes final
    {
        let st = st.clone();
        let cache_path = spain_cache_path.clone();
        tokio::spawn(async move {
            let client = match feed::Client::new() {
                Ok(c) => c,
                Err(e) => {
                    log(format!("[spain] http client failed: {e}"));
                    return;
                }
            };
            let mut last_full = st.spain_feed.read().fetched_ts;
            let mut pending_full: Option<i64> = None;
            loop {
                let now = now_ts();
                let after_game = pending_full.map(|t| now >= t).unwrap_or(false);
                let prev = st.spain_feed.read().clone();
                if after_game || now - last_full > FULL_REFRESH_SECS {
                    let tracked: HashSet<String> = st.ex.lock().markets.values().filter(|m| m.league == market::League::Spain && m.kind == market::Kind::Player).map(|m| m.espn_id.clone()).collect();
                    log("[spain] full refresh: clubs, squads, table, fixtures…");
                    match spain::refresh_full(&client, &prev, &tracked).await {
                        Ok(pull) => {
                            if let Err(e) = pull.feed.save_cache(&cache_path) {
                                log(format!("[spain] cache write failed: {e}"));
                            }
                            let (clubs, players) = (pull.feed.teams.len(), pull.feed.players.len());
                            {
                                let mut ex = st.ex.lock();
                                ex.apply_spain_feed(&pull);
                                sim::top_up_quoters(&mut ex, sim::QUOTER_COUNT);
                            }
                            let listed = st.ex.lock().markets.values().filter(|m| m.league == market::League::Spain && !m.delisted).count();
                            *st.spain_feed.write() = pull.feed;
                            last_full = now;
                            pending_full = None;
                            log(format!("[spain] refreshed · {clubs} clubs · {players} players · {listed} markets open · squads complete: {}", pull.rosters_current));
                        }
                        Err(e) => {
                            log(format!("[spain] full refresh failed ({e}); retrying in 10 min, serving cached data"));
                            last_full = now - FULL_REFRESH_SECS + 600;
                        }
                    }
                } else {
                    match spain::refresh_scores(&client, &prev).await {
                        Ok(f) => {
                            let newly_final = f.games.iter().any(|g| g.state == "post" && prev.games.iter().any(|p| p.id == g.id && p.state != "post"));
                            if newly_final && pending_full.is_none() {
                                pending_full = Some(now + 15 * 60);
                                log("[spain] a game went final — re-pricing in 15 minutes");
                            }
                            st.ex.lock().apply_spain_scores(&f);
                            *st.spain_feed.write() = f;
                        }
                        Err(e) => log(format!("[spain] scoreboard refresh failed: {e}")),
                    }
                }
                let wait = poll_secs(&st.spain_feed.read(), now_ts());
                tokio::time::sleep(Duration::from_secs(wait)).await;
            }
        });
    }

    // caches: fill them shortly after start, once the server is up
    {
        let st = st.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(15)).await;
            warm_caches(st).await;
        });
    }

    // persistence
    {
        let st = st.clone();
        let state_path = state_path.clone();
        tokio::spawn(async move {
            let mut iv = tokio::time::interval(Duration::from_secs(15));
            iv.tick().await;
            let mut n: u64 = 0;
            loop {
                iv.tick().await;
                n += 1;
                let snap = persist::snapshot(&mut st.ex.lock());
                let path = state_path.clone();
                let _ = tokio::task::spawn_blocking(move || persist::save(&path, &snap)).await;
                // ESPN cache every minute, when something new came in
                if n % 4 == 0 {
                    let espn = st.espn.clone();
                    if let Ok(Err(e)) = tokio::task::spawn_blocking(move || espn.save_if_dirty()).await {
                        log(format!("[persist] ESPN cache save failed: {e}"));
                    }
                }
                // candle history every 3 minutes
                if n % 12 == 0 {
                    let candles = persist::candle_snapshot(&st.ex.lock());
                    let cpath = candles_path(&state_path);
                    let _ = tokio::task::spawn_blocking(move || persist::save_candles(&cpath, &candles)).await;
                }
            }
        });
    }

    // static UI, cached by the browser as static_cache says; everything but pictures
    // gzipped (the markets payload goes from ~470 KB to a fraction of that). Websocket
    // upgrades are left alone.
    let ui_dir = root.join("ui").join("dist");
    let static_files = axum::Router::new()
        .fallback_service(ServeDir::new(&ui_dir).fallback(ServeFile::new(ui_dir.join("index.html"))))
        .layer(axum::middleware::from_fn(static_cache));
    let not_upgrade = |status: StatusCode, _: Version, _: &HeaderMap, _: &axum::http::Extensions| status != StatusCode::SWITCHING_PROTOCOLS;
    let app = api::router(st.clone())
        .fallback_service(static_files)
        .layer(CompressionLayer::new().compress_when(DefaultPredicate::new().and(not_upgrade)));
    let bind = std::env::var("GRIDIRON_BIND").unwrap_or_else(|_| "127.0.0.1:7878".into());
    let listener = tokio::net::TcpListener::bind(&bind).await?;
    log(format!("franchise listening on http://{bind}"));

    let shutdown_state = st.clone();
    let shutdown_path = state_path.clone();
    // the client's address reaches the handlers, for the trading API's per-address rate limit
    axum::serve(listener, app.into_make_service_with_connect_info::<std::net::SocketAddr>())
        .with_graceful_shutdown(async move {
            let _ = tokio::signal::ctrl_c().await;
            log("shutting down — saving state");
            save_now(&shutdown_state, &shutdown_path);
        })
        .await?;
    Ok(())
}

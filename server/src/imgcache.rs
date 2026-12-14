//! Team logos and player headshots, served from here instead of ESPN's image servers.
//!
//! Each picture is fetched once, as a small thumbnail (ESPN's full headshot is ~230 KB
//! and only cached for 5 minutes by the browser; the thumbnail is ~20 KB), kept in
//! data/img/ and in memory, and served with a week-long browser cache. The files on
//! disk are refreshed after 30 days; a picture ESPN doesn't have is asked for again
//! after a day.

use crate::api::AppState;
use crate::feed::Client;
use crate::util::now_ts;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use parking_lot::Mutex;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::SystemTime;
use tokio::sync::Semaphore;

pub const ORIGIN: &str = "https://a.espncdn.com/";
/// how long a browser keeps a picture without asking again
const BROWSER_CACHE: &str = "public, max-age=604800";
/// how long a picture on disk is used before it's fetched again
const REFRESH_SECS: i64 = 30 * 86400;
/// how long a picture ESPN doesn't have is left alone
const MISS_RETRY_SECS: i64 = 86400;
/// pictures fetched from ESPN at once
const FETCHES: usize = 6;
/// of which the background warm-up may use; the rest are kept for pages asking now
const WARM_FETCHES: usize = 2;

/// The ESPN paths served here: pro and college football headshots and team logos, nothing
/// else, so this can't be used to fetch anything else through the server.
pub fn allowed(path: &str) -> bool {
    const PREFIXES: [&str; 6] = [
        "i/headshots/nfl/players/full/",
        "i/teamlogos/nfl/",
        "i/headshots/college-football/players/full/",
        "i/teamlogos/ncaa/",
        "i/headshots/soccer/players/full/",
        "i/teamlogos/soccer/",
    ];
    PREFIXES.iter().any(|p| path.starts_with(p))
        && (path.ends_with(".png") || path.ends_with(".jpg"))
        && !path.contains("..")
        && path.bytes().all(|b| b.is_ascii_alphanumeric() || b"/._-".contains(&b))
}

/// The path under /img/ for an ESPN picture URL, when it's one served here.
pub fn espn_path(url: &str) -> Option<String> {
    let p = url.strip_prefix(ORIGIN)?;
    allowed(p).then(|| p.to_string())
}

/// ESPN's resizer: logos at 160 px square, headshots (350x254) at 200x146, enough for the
/// largest mark on the site (56 px) on a 2x screen.
fn thumb_url(path: &str) -> String {
    let (w, h) = if path.starts_with("i/teamlogos/") { (160, 160) } else { (200, 146) };
    format!("{ORIGIN}combiner/i?img=/{path}&w={w}&h={h}&scale=crop")
}

fn mime(b: &[u8]) -> Option<&'static str> {
    if b.starts_with(b"\x89PNG") {
        Some("image/png")
    } else if b.starts_with(&[0xFF, 0xD8]) {
        Some("image/jpeg")
    } else {
        None
    }
}

pub struct ImageCache {
    dir: PathBuf,
    /// path -> (bytes, fetched ts)
    mem: Mutex<HashMap<String, (Bytes, i64)>>,
    /// path -> when ESPN last said it had no such picture
    misses: Mutex<HashMap<String, i64>>,
    /// one fetch per picture at a time: a page asking for the same logo twenty times
    /// waits for the first
    inflight: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    gate: Semaphore,
}

impl ImageCache {
    pub fn new(dir: PathBuf) -> Self {
        let _ = std::fs::create_dir_all(&dir);
        Self { dir, mem: Mutex::new(HashMap::new()), misses: Mutex::new(HashMap::new()), inflight: Mutex::new(HashMap::new()), gate: Semaphore::new(FETCHES) }
    }

    fn file(&self, path: &str) -> PathBuf {
        self.dir.join(path.replace('/', "_"))
    }

    fn fresh(ts: i64) -> bool {
        now_ts() - ts < REFRESH_SECS
    }

    /// From memory, else from disk (with the file's age).
    async fn stored(&self, path: &str) -> Option<(Bytes, i64)> {
        if let Some(hit) = self.mem.lock().get(path).cloned() {
            return Some(hit);
        }
        let file = self.file(path);
        let b = tokio::fs::read(&file).await.ok()?;
        mime(&b)?;
        let ts = tokio::fs::metadata(&file)
            .await
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let hit = (Bytes::from(b), ts);
        self.mem.lock().insert(path.to_string(), hit.clone());
        Some(hit)
    }

    /// The picture, fetching it from ESPN only when it isn't here or is a month old.
    pub async fn get(&self, client: &Client, path: &str) -> Option<Bytes> {
        let old = self.stored(path).await;
        if let Some((b, ts)) = &old {
            if Self::fresh(*ts) {
                return Some(b.clone());
            }
        }
        if old.is_none() && self.misses.lock().get(path).is_some_and(|t| now_ts() - t < MISS_RETRY_SECS) {
            return None;
        }

        let lock = self.inflight.lock().entry(path.to_string()).or_default().clone();
        let _one = lock.lock().await;
        // someone else may have fetched it while this waited
        if let Some((b, ts)) = self.mem.lock().get(path).cloned() {
            if Self::fresh(ts) {
                return Some(b);
            }
        }
        let got = {
            let _permit = self.gate.acquire().await.ok();
            match client.get_bytes(&thumb_url(path)).await {
                Ok(b) if mime(&b).is_some() => Some(b),
                // the resizer failed: the original will do
                _ => client.get_bytes(&format!("{ORIGIN}{path}")).await.ok().filter(|b| mime(b).is_some()),
            }
        };
        self.inflight.lock().remove(path);
        match got {
            Some(b) => {
                let file = self.file(path);
                let tmp = file.with_extension("part");
                if tokio::fs::write(&tmp, &b).await.is_ok() {
                    let _ = tokio::fs::rename(&tmp, &file).await;
                }
                self.mem.lock().insert(path.to_string(), (b.clone(), now_ts()));
                self.misses.lock().remove(path);
                Some(b)
            }
            // keep serving the old copy if there is one
            None => match old {
                Some((b, _)) => Some(b),
                None => {
                    self.misses.lock().insert(path.to_string(), now_ts());
                    None
                }
            },
        }
    }

    /// Fetch every picture not already here, two at a time, so a page asking for a
    /// picture never queues behind the warm-up. Returns (on hand, missing).
    pub async fn warm(self: &Arc<Self>, client: &Client, paths: Vec<String>) -> (usize, usize) {
        let lane = Arc::new(Semaphore::new(WARM_FETCHES));
        let mut set = tokio::task::JoinSet::new();
        for p in paths {
            let Ok(permit) = lane.clone().acquire_owned().await else { break };
            let me = self.clone();
            let client = client.clone();
            set.spawn(async move {
                let _permit = permit;
                me.get(&client, &p).await.is_some()
            });
        }
        let (mut ok, mut missing) = (0, 0);
        while let Some(r) = set.join_next().await {
            if r.unwrap_or(false) {
                ok += 1;
            } else {
                missing += 1;
            }
        }
        (ok, missing)
    }
}

/// GET /img/{path}: an ESPN picture from the cache.
pub async fn serve(State(st): State<AppState>, Path(path): Path<String>) -> Response {
    if !allowed(&path) {
        return StatusCode::NOT_FOUND.into_response();
    }
    match st.images.get(&st.client, &path).await {
        Some(b) => {
            let ct = mime(&b).unwrap_or("application/octet-stream");
            ([(header::CONTENT_TYPE, ct), (header::CACHE_CONTROL, BROWSER_CACHE)], b).into_response()
        }
        // the page falls back to initials; ask again in an hour
        None => (StatusCode::NOT_FOUND, [(header::CACHE_CONTROL, "public, max-age=3600")]).into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn college_headshots_and_school_logos_are_served_too() {
        assert!(allowed("i/headshots/college-football/players/full/5141629.png"));
        assert!(allowed("i/teamlogos/ncaa/500/333.png"));
        assert!(!allowed("i/teamlogos/ncaa/500/../../secret.png"));
        assert!(!allowed("i/headshots/mens-college-basketball/players/full/1.png"));
        assert!(allowed("i/headshots/soccer/players/full/231388.png"));
        assert!(allowed("i/teamlogos/soccer/500/86.png"));
        assert_eq!(espn_path("https://a.espncdn.com/i/teamlogos/ncaa/500/333.png").as_deref(), Some("i/teamlogos/ncaa/500/333.png"));
    }

    #[test]
    fn only_nfl_pictures_are_served() {
        assert!(allowed("i/headshots/nfl/players/full/3139477.png"));
        assert!(allowed("i/teamlogos/nfl/500/kc.png"));
        assert!(!allowed("i/headshots/nba/players/full/1.png"));
        assert!(!allowed("i/teamlogos/nfl/500/../../secret.png"));
        assert!(!allowed("i/teamlogos/nfl/500/kc.png?x=1"));
        assert!(!allowed("i/teamlogos/nfl/500/kc.svg"));
        assert!(!allowed("combiner/i"));
    }

    #[test]
    fn espn_urls_map_to_local_paths() {
        assert_eq!(espn_path("https://a.espncdn.com/i/teamlogos/nfl/500/dal.png").as_deref(), Some("i/teamlogos/nfl/500/dal.png"));
        assert_eq!(espn_path("https://example.com/i/teamlogos/nfl/500/dal.png"), None);
        assert_eq!(espn_path(""), None);
    }

    #[test]
    fn thumbnails_keep_the_picture_shape() {
        assert!(thumb_url("i/teamlogos/nfl/500/kc.png").ends_with("&w=160&h=160&scale=crop"));
        assert!(thumb_url("i/headshots/nfl/players/full/1.png").ends_with("&w=200&h=146&scale=crop"));
    }
}

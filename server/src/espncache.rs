//! ESPN reads that outlive a restart, kept in data/espn_cache.json.
//!
//! Callers say how fresh a value must be: past seasons and award names never change
//! (`since` 0, a long `max_age`); careers and stat pages are good until the next game
//! settles (`since` = the feed's settle time). The file is written at most once a
//! minute, and only when something new came in.

use anyhow::Result;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

/// entries this old are dropped when the file is loaded
const PRUNE_SECS: i64 = 120 * 86400;

#[derive(Clone, Serialize, Deserialize)]
struct Entry {
    ts: i64,
    v: Value,
}

pub struct EspnCache {
    path: PathBuf,
    map: Mutex<HashMap<String, Entry>>,
    dirty: AtomicBool,
}

impl EspnCache {
    pub fn load(path: PathBuf, now: i64) -> Self {
        let map: HashMap<String, Entry> = std::fs::read(&path)
            .ok()
            .and_then(|b| serde_json::from_slice::<HashMap<String, Entry>>(&b).ok())
            .unwrap_or_default()
            .into_iter()
            .filter(|(_, e)| now - e.ts < PRUNE_SECS)
            .collect();
        Self { path, map: Mutex::new(map), dirty: AtomicBool::new(false) }
    }

    /// The value under `key` if it was fetched at or after `since` and is younger than
    /// `max_age` seconds at `now`.
    pub fn get_at(&self, key: &str, since: i64, max_age: i64, now: i64) -> Option<Value> {
        self.map.lock().get(key).filter(|e| e.ts >= since && now - e.ts < max_age).map(|e| e.v.clone())
    }

    pub fn get(&self, key: &str, since: i64, max_age: i64) -> Option<Value> {
        self.get_at(key, since, max_age, crate::util::now_ts())
    }

    pub fn put_at(&self, key: impl Into<String>, v: Value, now: i64) {
        self.map.lock().insert(key.into(), Entry { ts: now, v });
        self.dirty.store(true, Ordering::SeqCst);
    }

    pub fn put(&self, key: impl Into<String>, v: Value) {
        self.put_at(key, v, crate::util::now_ts())
    }

    pub fn len(&self) -> usize {
        self.map.lock().len()
    }

    /// Write the file if anything changed since the last write. Returns whether it wrote.
    pub fn save_if_dirty(&self) -> Result<bool> {
        if !self.dirty.swap(false, Ordering::SeqCst) {
            return Ok(false);
        }
        let body = {
            let map = self.map.lock();
            serde_json::to_vec(&*map)
        };
        let write = body.map_err(anyhow::Error::from).and_then(|b| {
            let tmp = self.path.with_extension("json.part");
            std::fs::write(&tmp, b)?;
            std::fs::rename(&tmp, &self.path)?;
            Ok(())
        });
        if let Err(e) = write {
            // try again next time
            self.dirty.store(true, Ordering::SeqCst);
            return Err(e);
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn temp(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("gridiron-espncache-{name}-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&p);
        p
    }

    #[test]
    fn freshness_follows_since_and_age() {
        let c = EspnCache::load(temp("fresh"), 1000);
        c.put_at("career:1", json!({"x": 1}), 1000);
        assert!(c.get_at("career:1", 0, 600, 1500).is_some());
        // a game settled after it was fetched
        assert!(c.get_at("career:1", 1200, 86400, 1500).is_none());
        // too old
        assert!(c.get_at("career:1", 0, 600, 1700).is_none());
        assert!(c.get_at("career:2", 0, 600, 1500).is_none());
    }

    #[test]
    fn survives_a_restart() {
        let p = temp("restart");
        let c = EspnCache::load(p.clone(), 1000);
        assert!(!c.save_if_dirty().unwrap());
        c.put_at("award:477", json!("NFL MVP"), 1000);
        assert!(c.save_if_dirty().unwrap());
        assert!(!c.save_if_dirty().unwrap());
        let again = EspnCache::load(p.clone(), 2000);
        assert_eq!(again.get_at("award:477", 0, i64::MAX, 2000), Some(json!("NFL MVP")));
        // long-dead entries are dropped on load
        let later = EspnCache::load(p.clone(), 1000 + PRUNE_SECS + 1);
        assert_eq!(later.len(), 0);
        let _ = std::fs::remove_file(p);
    }
}

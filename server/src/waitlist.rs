//! The waitlist: emails left on the landing page or in the app while accounts are by
//! invitation. Kept in data/waitlist.json, one entry per address.

use crate::util::now_ts;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// more than this and the list stops growing: the file stays a size anyone can open
const MAX_ENTRIES: usize = 100_000;

#[derive(Clone, Serialize, Deserialize)]
pub struct Entry {
    pub email: String,
    pub ts: i64,
    /// where it was left: "landing" or "app"
    pub from: String,
}

pub struct Waitlist {
    path: PathBuf,
    entries: Mutex<Vec<Entry>>,
}

/// An address worth keeping: trimmed and lowercased, one @ with something on each side,
/// a dot in the domain, no spaces, at most 254 characters.
pub fn clean_email(raw: &str) -> Option<String> {
    let e = raw.trim().to_lowercase();
    let (local, domain) = e.split_once('@')?;
    let ok = e.len() <= 254
        && !local.is_empty()
        && local.len() <= 64
        && !domain.contains('@')
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
        && !domain.contains("..")
        && e.chars().all(|c| c.is_ascii_graphic() && !"<>()[]\\,;:\"".contains(c));
    ok.then_some(e)
}

pub enum Joined {
    New,
    Already,
    Full,
}

impl Waitlist {
    pub fn load(path: PathBuf) -> Self {
        let entries = std::fs::read(&path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Self { path, entries: Mutex::new(entries) }
    }

    pub fn len(&self) -> usize {
        self.entries.lock().len()
    }

    /// Add an address (already cleaned) and write the file.
    pub fn join(&self, email: String, from: &str) -> std::io::Result<Joined> {
        let mut list = self.entries.lock();
        if list.iter().any(|e| e.email == email) {
            return Ok(Joined::Already);
        }
        if list.len() >= MAX_ENTRIES {
            return Ok(Joined::Full);
        }
        list.push(Entry { email, ts: now_ts(), from: from.to_string() });
        let tmp = self.path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(&*list).unwrap_or_default())?;
        std::fs::rename(&tmp, &self.path)?;
        Ok(Joined::New)
    }
}

/// The email field of a request body: JSON ({"email": ...}), a URL-encoded form, or a
/// multipart form (the landing page's form sends FormData).
pub fn email_field(content_type: &str, body: &[u8]) -> Option<(String, Option<String>)> {
    let text = std::str::from_utf8(body).ok()?;
    let ct = content_type.to_ascii_lowercase();
    if ct.starts_with("application/json") {
        let v: serde_json::Value = serde_json::from_str(text).ok()?;
        return Some((v["email"].as_str()?.to_string(), v["from"].as_str().map(str::to_string)));
    }
    if ct.starts_with("application/x-www-form-urlencoded") {
        let mut email = None;
        let mut from = None;
        for pair in text.split('&') {
            let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
            let v = url_decode(v);
            match k {
                "email" => email = Some(v),
                "from" => from = Some(v),
                _ => {}
            }
        }
        return Some((email?, from));
    }
    if ct.starts_with("multipart/form-data") {
        let boundary = content_type.split(';').find_map(|p| p.trim().strip_prefix("boundary="))?.trim_matches('"');
        let field = |name: &str| {
            text.split(&format!("--{boundary}")).find_map(|part| {
                let (head, value) = part.split_once("\r\n\r\n")?;
                head.contains(&format!("name=\"{name}\"")).then(|| value.trim_end_matches("\r\n").to_string())
            })
        };
        return Some((field("email")?, field("from")));
    }
    None
}

fn url_decode(s: &str) -> String {
    let b = s.as_bytes();
    let hex = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < b.len() && hex(b[i + 1]).is_some() && hex(b[i + 2]).is_some() => {
                out.push(hex(b[i + 1]).unwrap_or(0) * 16 + hex(b[i + 2]).unwrap_or(0));
                i += 2;
            }
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emails_are_checked_and_tidied() {
        assert_eq!(clean_email("  Ana@Mail.Example "), Some("ana@mail.example".into()));
        assert_eq!(clean_email("no-at-sign.example"), None);
        assert_eq!(clean_email("a@b"), None);
        assert_eq!(clean_email("a b@c.example"), None);
        assert_eq!(clean_email("a@@c.example"), None);
        assert_eq!(clean_email("@c.example"), None);
        assert_eq!(clean_email("a@c..example"), None);
    }

    #[test]
    fn the_email_is_read_from_any_form() {
        assert_eq!(email_field("application/json", br#"{"email":"a@b.example","from":"app"}"#), Some(("a@b.example".into(), Some("app".into()))));
        assert_eq!(email_field("application/x-www-form-urlencoded", b"email=a%40b.example&from=landing").map(|x| x.0), Some("a@b.example".into()));
        let body = "------x\r\nContent-Disposition: form-data; name=\"email\"\r\n\r\na@b.example\r\n------x\r\nContent-Disposition: form-data; name=\"from\"\r\n\r\nlanding\r\n------x--\r\n";
        assert_eq!(email_field("multipart/form-data; boundary=----x", body.as_bytes()), Some(("a@b.example".into(), Some("landing".into()))));
        assert_eq!(email_field("text/plain", b"a@b.example"), None);
    }

    #[test]
    fn an_address_joins_once() {
        let dir = std::env::temp_dir().join(format!("wl-{}", crate::util::random_token()));
        std::fs::create_dir_all(&dir).unwrap();
        let w = Waitlist::load(dir.join("waitlist.json"));
        assert!(matches!(w.join("a@b.example".into(), "app").unwrap(), Joined::New));
        assert!(matches!(w.join("a@b.example".into(), "landing").unwrap(), Joined::Already));
        assert_eq!(Waitlist::load(dir.join("waitlist.json")).len(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }
}

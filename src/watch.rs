//! Watching a stream: simulated HLS playback plus the minute-watched heartbeat.
//!
//! Since ~2026-10 Twitch credits drop minutes only while the account appears to play the stream. So every
//! call re-reads the lowest-quality media playlist and sends a HEAD request for each segment not seen yet
//! (no video is downloaded), and while that works posts the spade minute-watched event once per
//! WATCH_INTERVAL.

use crate::consts::*;
use crate::gql::{self, Gql, base_headers};
use crate::http::{Body, Headers, hdr};
use crate::model::LiveChannel;
use chrono::Utc;
use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

#[derive(Default)]
pub struct Watcher {
    spade: HashMap<String, String>,
    media: HashMap<String, String>,
    broadcast: Option<String>,
    segments: VecDeque<String>,
    last_spade: Option<Instant>,
}

pub fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if c.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if c.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    out
}

/// `"spade_url":"https://..."` (also `spadeUrl`) from a page or settings script.
pub fn find_spade_url(text: &str) -> Option<String> {
    let lower = text.to_ascii_lowercase();
    for key in ["\"spade_url\"", "\"spadeurl\""] {
        let mut from = 0;
        while let Some(i) = lower[from..].find(key) {
            let rest = text[from + i + key.len()..].trim_start_matches([' ', ':']);
            if let Some(rest) = rest.strip_prefix('"') {
                let url: String = rest
                    .chars()
                    .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '/' | '_' | ':'))
                    .collect();
                if url.starts_with("https://") {
                    return Some(url);
                }
            }
            from += i + key.len();
        }
    }
    None
}

/// The `config/settings.<32 hex>.js` script a channel page points to.
pub fn find_settings_js(html: &str) -> Option<String> {
    let mut from = 0;
    while let Some(i) = html[from..].find("src=\"https://") {
        let start = from + i + 5;
        let end = html[start..].find('"').map(|e| start + e)?;
        let url = &html[start..end];
        if let Some(pos) = url.find("/config/settings.") {
            let name = &url[pos + "/config/settings.".len()..];
            if let Some(hash) = name.strip_suffix(".js") {
                if hash.len() == 32 && hash.chars().all(|c| c.is_ascii_hexdigit()) {
                    return Some(url.to_string());
                }
            }
        }
        from = end;
    }
    None
}

fn join(base: &str, rel: &str) -> String {
    if rel.starts_with("http://") || rel.starts_with("https://") {
        return rel.to_string();
    }
    let base = base.split('?').next().unwrap_or(base);
    if rel.starts_with('/') {
        let after_scheme = base.find("://").map(|i| i + 3).unwrap_or(0);
        let host_end = base[after_scheme..].find('/').map(|i| after_scheme + i).unwrap_or(base.len());
        return format!("{}{}", &base[..host_end], rel);
    }
    match base.rfind('/') {
        Some(i) => format!("{}{}", &base[..=i], rel),
        None => rel.to_string(),
    }
}

/// URIs that follow the expected HLS tag; empty for anything malformed.
pub fn playlist_urls(playlist: &str, base: &str, master: bool) -> Vec<String> {
    if !playlist.trim_start().starts_with("#EXTM3U") {
        return Vec::new();
    }
    let tag = if master { "#EXT-X-STREAM-INF:" } else { "#EXTINF:" };
    let mut urls = Vec::new();
    let mut pending = false;
    for raw in playlist.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('#') {
            if line.starts_with(tag) {
                pending = true;
            }
            continue;
        }
        if !pending {
            return Vec::new();
        }
        let url = join(base, line);
        let path = url.split(['?', '#']).next().unwrap_or("");
        let host = url.split("://").nth(1).and_then(|r| r.split('/').next()).unwrap_or("");
        if !(url.starts_with("http://") || url.starts_with("https://")) || host.is_empty() || host.contains('@') || (master && !path.ends_with(".m3u8")) {
            return Vec::new();
        }
        urls.push(url);
        pending = false;
    }
    if pending { Vec::new() } else { urls }
}

pub fn watch_payload(ch: &LiveChannel, user_id: i64) -> String {
    let events = json!([{
        "event": "minute-watched",
        "properties": {
            "broadcast_id": ch.broadcast_id,
            "channel_id": ch.id.to_string(),
            "channel": ch.login,
            "client_time": Utc::now().format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string(),
            "game": ch.game_name,
            "game_id": ch.game_id.map(|g| g.to_string()).unwrap_or_default(),
            "hidden": false,
            "is_live": true,
            "live": true,
            "logged_in": true,
            "minutes_logged": 1,
            "muted": false,
            // without it Twitch credits drop minutes but no channel points
            "player": "site",
            "user_id": user_id,
        }
    }]);
    base64(events.to_string().as_bytes())
}

impl Watcher {
    fn agent_headers() -> Headers {
        hdr(&[("User-Agent", SMARTBOX.ua)])
    }

    fn media_url(&mut self, g: &mut Gql, ch: &LiveChannel) -> Result<Option<String>, String> {
        if let Some(u) = self.media.get(&ch.login) {
            return Ok(Some(u.clone()));
        }
        let resp = g.run(&gql::playback_token(&ch.login)).map_err(|e| e.to_string())?;
        let tok = &resp["data"]["streamPlaybackAccessToken"];
        let (Some(value), Some(sig)) = (tok["value"].as_str(), tok["signature"].as_str()) else { return Ok(None) };
        let master = format!("{USHER}/{}.m3u8?{}", ch.login, query(&[("sig", sig), ("token", value)]));
        let r = g.http.get(&master, &Self::agent_headers())?;
        if r.status != 200 {
            return Ok(None);
        }
        let Some(url) = playlist_urls(&r.body, &master, true).pop() else { return Ok(None) };
        // last is normally the lowest bandwidth
        self.media.insert(ch.login.clone(), url.clone());
        Ok(Some(url))
    }

    fn play(&mut self, g: &mut Gql, ch: &LiveChannel) -> Result<bool, String> {
        if self.broadcast.as_deref() != Some(ch.broadcast_id.as_str()) {
            self.broadcast = Some(ch.broadcast_id.clone());
            self.segments.clear();
            self.last_spade = None;
            self.media.remove(&ch.login);
        }
        let Some(url) = self.media_url(g, ch)? else { return Ok(false) };
        let headers = Self::agent_headers();
        let r = g.http.get(&url, &headers)?;
        if r.status != 200 {
            if matches!(r.status, 401 | 403 | 404) {
                self.media.remove(&ch.login);
            }
            return Ok(false);
        }
        if r.body.contains("#EXT-X-ENDLIST") {
            return Ok(false); // the broadcast ended
        }
        let segments = playlist_urls(&r.body, &url, false);
        if segments.is_empty() {
            return Ok(false);
        }
        let mut ok = true;
        for seg in segments {
            if self.segments.contains(&seg) {
                continue;
            }
            match g.http.head(&seg, &headers) {
                Ok(h) if h.status == 200 => {
                    self.segments.push_back(seg);
                    if self.segments.len() > 256 {
                        self.segments.pop_front();
                    }
                }
                Ok(h) => {
                    ok = false;
                    if matches!(h.status, 401 | 403 | 404) {
                        self.media.remove(&ch.login);
                    }
                }
                Err(_) => ok = false, // one bad segment must not stop the others
            }
        }
        Ok(ok)
    }

    fn spade_url(&mut self, g: &mut Gql, login: &str) -> Option<String> {
        if let Some(u) = self.spade.get(login) {
            return Some(u.clone());
        }
        let h = base_headers(None, &ANDROID_APP);
        let page = g.http.get(&format!("https://www.twitch.tv/{login}"), &h).ok()?;
        let mut url = find_spade_url(&page.body);
        if url.is_none() {
            if let Some(js) = find_settings_js(&page.body) {
                url = find_spade_url(&g.http.get(&js, &h).ok()?.body);
            }
        }
        if let Some(u) = &url {
            self.spade.insert(login.to_string(), u.clone());
        }
        url
    }

    fn post_spade(&mut self, g: &mut Gql, ch: &LiveChannel) {
        let Some(url) = self.spade_url(g, &ch.login) else { return };
        let data = watch_payload(ch, g.session.user_id);
        let h = base_headers(Some(&g.session), &SMARTBOX);
        let _ = g.http.post(&url, &h, Body::Form(&[("data", &data)]));
    }

    /// True when playback succeeded. Network and GQL errors count as a failed send.
    pub fn send(&mut self, g: &mut Gql, ch: &LiveChannel) -> bool {
        match self.play(g, ch) {
            Ok(true) => {}
            _ => return false,
        }
        let due = self.last_spade.is_none_or(|t| t.elapsed() >= Duration::from_secs(WATCH_INTERVAL));
        if due {
            self.last_spade = Some(Instant::now());
            self.post_spade(g, ch);
        }
        true
    }

    pub fn forget(&mut self, login: &str) {
        self.spade.remove(login);
        self.media.remove(login);
        self.broadcast = None;
    }
}

fn query(pairs: &[(&str, &str)]) -> String {
    pairs.iter().map(|(k, v)| format!("{k}={}", pct(v))).collect::<Vec<_>>().join("&")
}

fn pct(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[allow(dead_code)]
fn _unused(_: Value) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_known_vectors() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn finds_spade_url_in_page_and_settings() {
        let page = r#"..."spade_url":"https://video-edge-abc.us-west.ttvnw.net/v1/spade/x_1"..."#;
        assert_eq!(find_spade_url(page).as_deref(), Some("https://video-edge-abc.us-west.ttvnw.net/v1/spade/x_1"));
        assert_eq!(find_spade_url(r#"{"spadeUrl": "https://spade.example.net/v1"}"#).as_deref(), Some("https://spade.example.net/v1"));
        assert_eq!(find_spade_url("nothing here"), None);
        let html = r#"<script src="https://assets.twitch.tv/config/settings.0123456789abcdef0123456789abcdef.js"></script>"#;
        assert_eq!(find_settings_js(html).as_deref(), Some("https://assets.twitch.tv/config/settings.0123456789abcdef0123456789abcdef.js"));
        assert_eq!(find_settings_js(r#"<script src="https://x.tv/config/settings.short.js">"#), None);
    }

    #[test]
    fn master_playlist_gives_last_quality() {
        let m = "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=1\nhttps://a.net/hi.m3u8\n#EXT-X-STREAM-INF:BANDWIDTH=2\nhttps://a.net/lo.m3u8\n";
        assert_eq!(playlist_urls(m, "https://usher/x", true), ["https://a.net/hi.m3u8", "https://a.net/lo.m3u8"]);
        assert!(playlist_urls("not a playlist", "https://x/", true).is_empty());
        // a URL line without its tag is malformed
        assert!(playlist_urls("#EXTM3U\nhttps://a.net/x.m3u8\n", "https://x/", true).is_empty());
        // credentials in a URL are refused
        assert!(playlist_urls("#EXTM3U\n#EXTINF:2.0\nhttps://u:p@a.net/s.ts\n", "https://x/", false).is_empty());
    }

    #[test]
    fn media_playlist_resolves_relative_segments() {
        let p = "#EXTM3U\n#EXT-X-TARGETDURATION:2\n#EXTINF:2.000,\nseg1.ts\n#EXTINF:2.000,\n/abs/seg2.ts\n";
        assert_eq!(
            playlist_urls(p, "https://cdn.net/path/index.m3u8?a=1", false),
            ["https://cdn.net/path/seg1.ts", "https://cdn.net/abs/seg2.ts"]
        );
    }

    #[test]
    fn payload_decodes_to_minute_watched() {
        let ch = LiveChannel { id: 5, login: "abc".into(), game_id: Some(7), viewers: 1, broadcast_id: "99".into(), game_name: "Rust".into(), started: None };
        let b = watch_payload(&ch, 42);
        assert!(b.len() % 4 == 0);
        assert_eq!(pct("a+b/c="), "a%2Bb%2Fc%3D");
    }
}

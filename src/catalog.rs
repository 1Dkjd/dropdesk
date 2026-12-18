//! The public drops catalogue: the campaign list Twitch hides from the TV login.
//!
//! It republishes Twitch's own campaign records, refreshed every minute by an anonymous third party. It is
//! only ever sent a plain GET with no Twitch headers, cookies or account data. The account's own Inventory
//! is merged over it, so account state always wins. The last good copy is kept in catalog.json so mining
//! continues when the catalogue is down.

use crate::consts::CATALOG_URL;
use crate::http::{Http, hdr};
use crate::model::{Time, ts};
use crate::store;
use chrono::Utc;
use serde_json::Value;
use std::collections::HashMap;
use std::time::{Duration, Instant};

const MAX_BODY: usize = 25 * 1024 * 1024;
const FETCH_EVERY: Duration = Duration::from_secs(3600);
const RETRY_AFTER: Duration = Duration::from_secs(300);
/// A fetch that suddenly lists far fewer campaigns is more likely broken than real: keep the last good one.
const COLLAPSE_MIN: usize = 20;
const COLLAPSE_RATIO: f64 = 0.2;

#[derive(Default)]
pub struct Catalog {
    data: HashMap<String, Value>,
    next_fetch: Option<Instant>,
    loaded_cache: bool,
    pub unreachable: bool,
}

fn sanitize(mut raw: Value) -> Value {
    // account state only ever comes from Twitch; links only over https; drop third-party image hosts
    if let Some(o) = raw.as_object_mut() {
        o.remove("self");
        let link_ok = o.get("accountLinkURL").and_then(|l| l.as_str()).is_some_and(|l| l.starts_with("https://"));
        if !link_ok {
            o.insert("accountLinkURL".into(), Value::String(String::new()));
        }
    }
    raw
}

/// Campaign id -> Twitch-shaped record. Malformed records are skipped one by one.
pub fn flatten(body: &Value) -> HashMap<String, Value> {
    let mut out = HashMap::new();
    for game in body["data"].as_array().into_iter().flatten() {
        for r in game["rewards"].as_array().into_iter().flatten() {
            let Some(id) = r["id"].as_str().filter(|i| !i.is_empty()) else { continue };
            if ts(&r["endAt"]).is_none() || !r["game"].is_object() {
                continue;
            }
            let mut rec = r.clone();
            if let (Some(art), Some(g)) = (game["gameBoxArtURL"].as_str(), rec["game"].as_object_mut()) {
                g.entry("boxArtURL").or_insert_with(|| Value::String(art.to_string()));
            }
            out.insert(id.to_string(), sanitize(rec));
        }
    }
    out
}

impl Catalog {
    /// Active or upcoming campaigns that haven't ended.
    pub fn campaigns(&mut self, http: &Http, now: Time) -> HashMap<String, Value> {
        if self.next_fetch.is_none_or(|t| Instant::now() >= t) {
            self.fetch(http);
        }
        self.data
            .iter()
            .filter(|(_, r)| matches!(r["status"].as_str(), Some("ACTIVE" | "UPCOMING")))
            .filter(|(_, r)| ts(&r["endAt"]).is_some_and(|e| e > now))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    }

    /// Every record we hold, ended campaigns included (to learn which game a reward belongs to).
    pub fn all(&self) -> impl Iterator<Item = &Value> {
        self.data.values()
    }

    fn fetch(&mut self, http: &Http) {
        let headers = hdr(&[("User-Agent", "Mozilla/5.0 (compatible; dropdesk)"), ("Accept", "application/json")]);
        let result: Result<(Value, HashMap<String, Value>), String> = (|| {
            let r = http.get(CATALOG_URL, &headers)?;
            if r.status != 200 {
                return Err(format!("HTTP {}", r.status));
            }
            if r.body.len() > MAX_BODY {
                return Err("response too large".into());
            }
            let body: Value = serde_json::from_str(&r.body).map_err(|e| e.to_string())?;
            let data = flatten(&body);
            let before = self.data.len();
            if before >= COLLAPSE_MIN && (data.len() as f64) < before as f64 * COLLAPSE_RATIO {
                return Err(format!("listed {} campaigns after {before}", data.len()));
            }
            Ok((body, data))
        })();
        match result {
            Ok((body, data)) => {
                self.data = data;
                self.unreachable = false;
                self.next_fetch = Some(Instant::now() + FETCH_EVERY);
                store::save("catalog.json", &body);
            }
            Err(_) => {
                self.unreachable = true;
                self.next_fetch = Some(Instant::now() + RETRY_AFTER);
                if self.data.is_empty() && !self.loaded_cache {
                    self.loaded_cache = true;
                    if let Some(body) = store::load::<Value>("catalog.json") {
                        self.data = flatten(&body);
                    }
                }
            }
        }
        let _ = Utc::now();
    }
}

//! GQL persisted-query client.
//! Retry: transient GQL messages and 429/5xx/network errors are retried a few times, then raised.
//! Requests are spaced at least 200 ms apart (Twitch allows about 5 per second).

use crate::consts::*;
use crate::http::{Body, Headers, Http, hdr};
use crate::store::Session;
use serde_json::{Value, json};
use std::fmt;
use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
pub enum Error {
    /// 401: the token is dead, log in again.
    Auth,
    /// Twitch asked for an integrity token (not expected with the TV client).
    Integrity,
    Net(String),
    Gql(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Auth => write!(f, "Twitch rejected the login (401)"),
            Error::Integrity => write!(f, "Twitch demanded an integrity check"),
            Error::Net(m) => write!(f, "network: {m}"),
            Error::Gql(m) => write!(f, "{m}"),
        }
    }
}

const RETRYABLE: [&str; 7] = [
    "service error",
    "PersistedQueryNotFound",
    "service timeout",
    "request cancelled",
    "service unavailable",
    "context deadline exceeded",
    "server error",
];
const TRIES: u32 = 3;
const MIN_GAP: Duration = Duration::from_millis(200);
pub const BATCH: usize = 20;

pub struct Gql {
    pub http: Http,
    pub session: Session,
    last: Option<Instant>,
}

fn messages(v: &Value) -> Vec<String> {
    v.get("errors")
        .and_then(|e| e.as_array())
        .map(|a| a.iter().filter_map(|e| e.get("message").and_then(|m| m.as_str()).map(String::from)).collect())
        .unwrap_or_default()
}

fn items(v: &Value) -> Vec<&Value> {
    match v {
        Value::Array(a) => a.iter().collect(),
        other => vec![other],
    }
}

/// Headers Twitch expects from the signed-in TV client.
pub fn gql_headers(s: &Session) -> Headers {
    let mut h = base_headers(Some(s), &SMARTBOX);
    h.push(("Origin".into(), SMARTBOX.url.into()));
    h.push(("Referer".into(), SMARTBOX.url.into()));
    h.push(("Authorization".into(), format!("OAuth {}", s.access_token)));
    h
}

pub fn base_headers(s: Option<&Session>, c: &ClientInfo) -> Headers {
    let mut h = hdr(&[
        ("Accept", "*/*"),
        ("Accept-Language", "en-US"),
        ("Cache-Control", "no-cache"),
        ("Pragma", "no-cache"),
        ("Client-Id", c.id),
        ("User-Agent", c.ua),
    ]);
    if let Some(s) = s {
        h.push(("Client-Session-Id".into(), s.session_id.clone()));
        h.push(("X-Device-Id".into(), s.device_id.clone()));
    }
    h
}

impl Gql {
    pub fn new(http: Http, session: Session) -> Self {
        Gql { http, session, last: None }
    }

    fn throttle(&mut self) {
        if let Some(t) = self.last {
            let gap = t.elapsed();
            if gap < MIN_GAP {
                std::thread::sleep(MIN_GAP - gap);
            }
        }
        self.last = Some(Instant::now());
    }

    /// One operation; a GQL-level error is an `Err`.
    pub fn run(&mut self, payload: &Value) -> Result<Value, Error> {
        self.post(payload, true)
    }

    /// Up to BATCH operations per request; ops that failed come back with `errors` and no `data`
    /// (callers skip them). Errors only when the request itself fails.
    pub fn run_many(&mut self, payloads: Vec<Value>) -> Result<Vec<Value>, Error> {
        let mut out = Vec::new();
        for chunk in payloads.chunks(BATCH) {
            let data = self.post(&Value::Array(chunk.to_vec()), false)?;
            let mut got: Vec<Value> = match data {
                Value::Array(a) => a,
                other => vec![other],
            };
            got.resize(chunk.len(), json!({"errors": [{"message": "service error"}]}));
            out.extend(got);
        }
        Ok(out)
    }

    fn post(&mut self, body: &Value, check: bool) -> Result<Value, Error> {
        let mut delay = Duration::from_secs(1);
        let mut failures = 0;
        let mut gql_retries = 0;
        loop {
            self.throttle();
            let r = self.http.post(GQL_URL, &gql_headers(&self.session), Body::Json(body));
            let resp = match r {
                Ok(r) => r,
                Err(e) => {
                    failures += 1;
                    crate::dlog!("gql: network error {failures}/{TRIES}: {e}; waiting {}s", delay.as_secs());
                    if failures >= TRIES {
                        return Err(Error::Net(e));
                    }
                    std::thread::sleep(delay);
                    delay = (delay * 2).min(Duration::from_secs(60));
                    continue;
                }
            };
            if resp.status == 401 {
                crate::dlog!("gql: 401, token rejected");
                return Err(Error::Auth);
            }
            if resp.status == 429 || resp.status >= 500 {
                failures += 1;
                crate::dlog!("gql: HTTP {} {failures}/{TRIES}; waiting {}s", resp.status, delay.as_secs());
                if failures >= TRIES {
                    return Err(Error::Net(format!("HTTP {}", resp.status)));
                }
                std::thread::sleep(delay);
                delay = (delay * 2).min(Duration::from_secs(60));
                continue;
            }
            let Some(data) = resp.json() else {
                return Err(Error::Gql(format!("HTTP {}: response was not JSON", resp.status)));
            };
            if let Some(e) = data.get("error") {
                let msg = format!("HTTP {}: {} {}", resp.status, e, data.get("message").unwrap_or(&Value::Null));
                return Err(Error::Gql(msg));
            }
            if resp.status >= 400 {
                return Err(Error::Gql(format!("HTTP {}", resp.status)));
            }
            let msgs: Vec<String> = items(&data).into_iter().flat_map(messages).collect();
            if !msgs.is_empty() {
                crate::dlog!("gql: errors in response: {}", msgs.join("; "));
            }
            if msgs.iter().any(|m| m.contains("integrity")) {
                return Err(Error::Integrity);
            }
            if !msgs.is_empty() && check {
                crate::dlog!("gql: retry {}/{} in {}s", gql_retries + 1, TRIES - 1, 5 * (gql_retries + 1));
                if gql_retries < TRIES - 1 && msgs.iter().any(|m| RETRYABLE.contains(&m.as_str())) {
                    gql_retries += 1;
                    std::thread::sleep(Duration::from_secs(5 * gql_retries as u64));
                    continue;
                }
                return Err(Error::Gql(msgs.join("; ")));
            }
            return Ok(data);
        }
    }
}

// ---- operations (persisted-query hashes) ----

fn op(name: &str, hash: &str, variables: Value) -> Value {
    json!({
        "operationName": name,
        "variables": variables,
        "extensions": {"persistedQuery": {"version": 1, "sha256Hash": hash}},
    })
}

pub fn inventory() -> Value {
    op("Inventory", "8337eb8541b314040b0edde0c09c5c7a2783ba1960aa9edfbf3bac16d0fec404", json!({"fetchRewardCampaigns": false}))
}

pub fn current_drop(channel_id: i64) -> Value {
    op(
        "DropCurrentSessionContext",
        "4d06b702d25d652afb9ef835d2a550031f1cf762b193523a92166f40ea3d142b",
        json!({"channelID": channel_id.to_string(), "channelLogin": ""}),
    )
}

/// Used to ask Twitch whether this account is linked to the campaign's game (`self.isAccountConnected`).
pub fn campaign_details(user_id: i64, campaign_id: &str) -> Value {
    op(
        "DropCampaignDetails",
        "039277bf98f3130929262cc7c6efd9c141ca3749cb6dca442fc8ead9a53f77c1",
        json!({"channelLogin": user_id.to_string(), "dropID": campaign_id}),
    )
}

pub fn claim_drop(instance_id: &str) -> Value {
    op(
        "DropsPage_ClaimDropRewards",
        "a455deea71bdc9015b78eb49f4acfbce8baa7ccbedd28e549bb025bd0f751930",
        json!({"input": {"dropInstanceID": instance_id}}),
    )
}

pub fn stream_info(login: &str) -> Value {
    op(
        "VideoPlayerStreamInfoOverlayChannel",
        "198492e0857f6aedead9665c81c5a06d67b25b58034649687124083ff288597d",
        json!({"channel": login}),
    )
}

pub fn playback_token(login: &str) -> Value {
    op(
        "PlaybackAccessToken",
        "ed230aa1e33e07eebb8928504583da78a5173989fadfb1ac94be06a04f3cdbe9",
        json!({"isLive": true, "isVod": false, "login": login, "platform": "web", "playerType": "site", "vodID": ""}),
    )
}

/// Live channels of a game with drops enabled.
pub fn game_directory(slug: &str) -> Value {
    op(
        "DirectoryPage_Game",
        "86bcceb4e8b1a51256ff8eed8bd8aae4acacf80d737efe904f84f3aeadf8cafd",
        json!({
            "limit": 100, "slug": slug, "imageWidth": 50, "includeCostreaming": false,
            "options": {
                "broadcasterLanguages": [], "freeformTags": null,
                "includeRestricted": ["SUB_ONLY_LIVE"],
                "recommendationsContext": {"platform": "web"},
                "sort": "VIEWER_COUNT", "systemFilters": ["DROPS_ENABLED"], "tags": [],
                "requestID": "JIRA-VXP-2397"
            },
            "sortTypeIsRecency": false
        }),
    )
}

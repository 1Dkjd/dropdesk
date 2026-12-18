//! Device-code login (Twitch TV client).
//! The user gets a short code, enters it at twitch.tv/activate on any device and presses Authorize.

use crate::consts::*;
use crate::gql::base_headers;
use crate::http::{Body, Headers, Http, hdr};
use crate::store::Session;
use chrono::{DateTime, Duration as Cd, Utc};
use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};

pub struct DeviceCode {
    pub user_code: String,
    pub verification_uri: String,
    pub expires_at: DateTime<Utc>,
    pub interval: u64,
    pub device_code: String,
    pub device_id: String,
}

/// 16 random bytes as hex; not security sensitive (device and session ids).
pub fn random_hex(bytes: usize) -> String {
    let mut out = String::new();
    while out.len() < bytes * 2 {
        let h = RandomState::new().build_hasher().finish();
        out.push_str(&format!("{h:016x}"));
    }
    out.truncate(bytes * 2);
    out
}

fn headers(device_id: Option<&str>) -> Headers {
    let mut h = hdr(&[
        ("Client-Id", SMARTBOX.id),
        ("User-Agent", SMARTBOX.ua),
        ("Accept", "application/json"),
        ("Origin", SMARTBOX.url),
        ("Referer", SMARTBOX.url),
    ]);
    if let Some(d) = device_id {
        h.push(("X-Device-Id".into(), d.into()));
    }
    h
}

/// twitch.tv hands out a `unique_id` cookie; Twitch likes the same id on every call.
fn device_id(http: &Http) -> String {
    if let Ok(r) = http.get(ANDROID_APP.url, &base_headers(None, &ANDROID_APP)) {
        for c in &r.cookies {
            if let Some(rest) = c.strip_prefix("unique_id=") {
                let v = rest.split(';').next().unwrap_or("");
                if !v.is_empty() {
                    return v.to_string();
                }
            }
        }
    }
    random_hex(16)
}

pub fn start(http: &Http) -> Result<DeviceCode, String> {
    let did = device_id(http);
    let r = http.post(DEVICE_URL, &headers(Some(&did)), Body::Form(&[("client_id", SMARTBOX.id), ("scopes", "")]))?;
    let body = r.json().unwrap_or_default();
    let Some(device_code) = body.get("device_code").and_then(|v| v.as_str()).filter(|_| r.status == 200) else {
        let why = body.get("message").and_then(|m| m.as_str()).map(String::from).unwrap_or(format!("HTTP {}", r.status));
        return Err(format!("Twitch wouldn't start a sign-in ({why})."));
    };
    let expires_in = body.get("expires_in").and_then(|v| v.as_i64()).unwrap_or(1800);
    Ok(DeviceCode {
        user_code: body["user_code"].as_str().unwrap_or("").to_string(),
        verification_uri: body["verification_uri"].as_str().unwrap_or("https://www.twitch.tv/activate").to_string(),
        expires_at: Utc::now() + Cd::seconds(expires_in),
        interval: body.get("interval").and_then(|v| v.as_u64()).unwrap_or(5).max(1),
        device_code: device_code.to_string(),
        device_id: did,
    })
}

pub enum Poll {
    Pending,
    SlowDown,
    Done(String),
    Failed(String),
}

pub fn poll(http: &Http, code: &DeviceCode) -> Result<Poll, String> {
    let r = http.post(
        TOKEN_URL,
        &headers(Some(&code.device_id)),
        Body::Form(&[("client_id", SMARTBOX.id), ("device_code", &code.device_code), ("grant_type", DEVICE_GRANT)]),
    )?;
    let body = r.json().unwrap_or_default();
    if let Some(t) = body.get("access_token").and_then(|v| v.as_str()) {
        return Ok(Poll::Done(t.to_string()));
    }
    let msg = body.get("message").and_then(|m| m.as_str()).unwrap_or("");
    Ok(match msg {
        "authorization_pending" => Poll::Pending,
        "slow_down" => Poll::SlowDown,
        m if m.contains("invalid device code") || m.contains("expired") => {
            Poll::Failed("That code expired. Get a new one.".into())
        }
        m => Poll::Failed(format!("Twitch refused the sign-in ({}).", if m.is_empty() { format!("HTTP {}", r.status) } else { m.into() })),
    })
}

/// Checks the token belongs to the TV client and returns the session.
pub fn validate(http: &Http, token: &str, device_id: &str) -> Result<Session, String> {
    let r = http.get(VALIDATE_URL, &hdr(&[("Authorization", &format!("OAuth {token}"))]))?;
    if r.status != 200 {
        return Err(format!("Twitch rejected token validation (HTTP {}).", r.status));
    }
    let d = r.json().unwrap_or_default();
    if d["client_id"].as_str() != Some(SMARTBOX.id) {
        return Err("Twitch issued a token for a different app. It was not saved.".into());
    }
    let user_id = d["user_id"].as_str().and_then(|s| s.parse::<i64>().ok()).ok_or("Twitch returned a token without a user id.")?;
    Ok(Session {
        access_token: token.to_string(),
        user_id,
        login: d["login"].as_str().unwrap_or("").to_string(),
        device_id: device_id.to_string(),
        client_id: SMARTBOX.id.to_string(),
        session_id: random_hex(8),
    })
}

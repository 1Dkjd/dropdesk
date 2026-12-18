//! Pure decision rules for the "smarter mining" features: anti-stall, snooze, quiet hours, tray status,
//! webhook alerts, backfilling game names and the update check. No network, no UI and no clock reads
//! (callers pass the time in), so every rule here has a unit test.

use crate::model::{Campaign, LiveChannel, Time};
use crate::state::{Phase, Shared};
use crate::store::ChannelPref;
use chrono::{DateTime, Duration, TimeZone, Utc};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

// ------------------------------------------------------------ anti-stall

/// What a streamer's current state means for the campaign being mined.
#[derive(Debug, PartialEq)]
pub enum Verdict {
    Fine,
    Offline,
    /// Live, but not on the drop game any more (or not on the allow-list); carries the category shown.
    WrongGame(String),
}

pub fn stream_verdict(c: &Campaign, live: Option<&LiveChannel>) -> Verdict {
    match live {
        None => Verdict::Offline,
        Some(ch) if c.qualifies(ch) => Verdict::Fine,
        Some(ch) => Verdict::WrongGame(if ch.game_name.is_empty() { "another category".into() } else { ch.game_name.clone() }),
    }
}

/// The channel to move to among those that can earn the drop.
pub fn pick_channel(found: Vec<LiveChannel>, pref: ChannelPref) -> Option<LiveChannel> {
    match pref {
        ChannelPref::Highest => found.into_iter().max_by_key(|c| c.viewers),
        ChannelPref::Lowest => found.into_iter().min_by_key(|c| c.viewers),
    }
}

/// True when an alert of this kind may go out: nothing sent yet, or the last one is at least `minutes` old.
pub fn cooldown_over(since_last: Option<std::time::Duration>, minutes: u32) -> bool {
    since_last.is_none_or(|d| d >= std::time::Duration::from_secs(minutes as u64 * 60))
}

/// Wait before looking again for a drop that is complete but that Twitch hasn't offered a claim for.
pub fn claim_backoff(tries: u32) -> std::time::Duration {
    std::time::Duration::from_secs(match tries {
        0 | 1 => 30,
        2 => 60,
        3 => 120,
        _ => 300,
    })
}

// ------------------------------------------------------------ snooze and quiet hours

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Snooze {
    Hours(u32),
    /// 6 AM the next morning, local time.
    Tomorrow,
    /// The next time the local clock reads this hour (0-23): today if it is still ahead, otherwise tomorrow.
    At(u8),
}

pub fn snooze_until<Tz: TimeZone>(now: DateTime<Tz>, s: Snooze) -> DateTime<Utc> {
    match s {
        Snooze::Hours(h) => (now + Duration::hours(h as i64)).with_timezone(&Utc),
        Snooze::At(h) => {
            let at_hour = |day: chrono::NaiveDate| {
                let at = day.and_hms_opt(h.min(23) as u32, 0, 0).expect("valid hour");
                now.timezone().from_local_datetime(&at).earliest().map(|t| t.with_timezone(&Utc))
            };
            let today = now.date_naive();
            let ahead = at_hour(today).filter(|t| *t > now.with_timezone(&Utc));
            ahead.or_else(|| at_hour(today + chrono::Days::new(1))).unwrap_or_else(|| (now + Duration::hours(24)).with_timezone(&Utc))
        }
        Snooze::Tomorrow => {
            let day = now.date_naive() + chrono::Days::new(1);
            let at = day.and_hms_opt(6, 0, 0).expect("06:00 exists");
            now.timezone().from_local_datetime(&at).earliest().map_or_else(|| (now + Duration::hours(24)).with_timezone(&Utc), |t| t.with_timezone(&Utc))
        }
    }
}

/// True when `hour` (0-23) lies in the window that starts at `from` and ends before `to`; a window that
/// runs past midnight (22 to 6) wraps; equal ends mean all day.
pub fn in_window(hour: u32, from: u8, to: u8) -> bool {
    let (h, f, t) = (hour as u8, from % 24, to % 24);
    if f == t {
        true
    } else if f < t {
        h >= f && h < t
    } else {
        h >= f || h < t
    }
}

// ------------------------------------------------------------ tray

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayKind {
    Mining,
    Idle,
    Paused,
    /// Mining a campaign that ends within a day.
    Expiring,
    AuthExpired,
}

/// Icon colour and hover text for the tray, from the shared state. Windows caps tooltips at 127 characters.
pub fn tray_status(s: &Shared, now: Time) -> (TrayKind, String) {
    let (kind, text) = if s.auth_expired && s.user.is_none() {
        (TrayKind::AuthExpired, "Twitch session expired. Open the app to log in again".to_string())
    } else if s.user.is_none() {
        (TrayKind::Idle, "Signed out".to_string())
    } else if s.phase == Phase::Paused {
        let until = s.paused_until.map(|u| format!(" until {}", u.with_timezone(&chrono::Local).format("%-I:%M %p"))).unwrap_or_default();
        (TrayKind::Paused, format!("Paused{until}"))
    } else if let Some(n) = &s.now {
        let pct = if n.required > 0 { (n.minutes * 100 / n.required).clamp(0, 100) } else { 0 };
        let left = (n.required - n.minutes).max(0);
        let soon = n.campaign_ends.is_some_and(|e| e > now && e - now < Duration::hours(24));
        let eta = if left >= 60 { format!("{}h {:02}m left", left / 60, left % 60) } else { format!("{left}m left") };
        (if soon { TrayKind::Expiring } else { TrayKind::Mining }, format!("{} · {pct}% · {eta}", n.game))
    } else {
        (TrayKind::Idle, "Waiting for a live channel".to_string())
    };
    let full = format!("DropDesk: {text}");
    (kind, if full.chars().count() > 120 { full.chars().take(119).collect::<String>() + "…" } else { full })
}

// ------------------------------------------------------------ webhook

/// Accepts https links only (plus plain http to this PC, for testing).
pub fn valid_webhook(url: &str) -> bool {
    let u = url.trim();
    u.len() < 600
        && !u.contains(char::is_whitespace)
        && (u.starts_with("https://") && u.len() > 12 || u.starts_with("http://127.0.0.1") || u.starts_with("http://localhost"))
}

/// Body that Discord (`content`) and Slack-style hooks (`text`) both accept.
pub fn webhook_payload(text: &str) -> Value {
    let t: String = text.chars().take(1900).collect();
    json!({"username": "DropDesk", "content": t, "text": t})
}

/// Campaigns worth a heads-up: ending within `hours` and not announced before.
pub fn expiring_alerts<'a>(list: &[&'a Campaign], now: Time, hours: u32, done: &HashSet<String>) -> Vec<&'a Campaign> {
    if hours == 0 {
        return Vec::new();
    }
    list.iter().copied().filter(|c| c.ends > now && c.ends - now <= Duration::hours(hours as i64) && !done.contains(&c.id)).collect()
}

// ------------------------------------------------------------ inventory names

/// Matches rewards that have no game to the game of a catalogue reward: same picture first, then same name
/// when that name belongs to exactly one game. `owned` is (name, image); `known` is (image, name, game).
/// Returns (owned image, game) pairs.
pub fn backfill_games(owned: &[(String, String)], known: &[(String, String, String)]) -> Vec<(String, String)> {
    let mut by_image: HashMap<&str, &str> = HashMap::new();
    let mut by_name: HashMap<String, HashSet<&str>> = HashMap::new();
    for (img, name, game) in known {
        if !img.is_empty() {
            by_image.entry(img).or_insert(game);
        }
        by_name.entry(name.to_lowercase()).or_default().insert(game);
    }
    let mut out = Vec::new();
    for (name, img) in owned {
        let hit = by_image.get(img.as_str()).filter(|_| !img.is_empty()).map(|g| g.to_string()).or_else(|| {
            let games = by_name.get(&name.to_lowercase())?;
            (games.len() == 1).then(|| games.iter().next().map(|g| g.to_string())).flatten()
        });
        if let (Some(g), false) = (hit, img.is_empty()) {
            out.push((img.clone(), g));
        }
    }
    out.sort();
    out.dedup();
    out
}

// ------------------------------------------------------------ updates

/// True when `latest` (like "v0.2.1") is a higher version than `current`.
pub fn newer_version(current: &str, latest: &str) -> bool {
    let parse = |v: &str| -> Vec<u32> { v.trim().trim_start_matches(['v', 'V']).split('.').map(|p| p.chars().take_while(char::is_ascii_digit).collect::<String>().parse().unwrap_or(0)).collect() };
    let (a, b) = (parse(current), parse(latest));
    for i in 0..a.len().max(b.len()) {
        let (x, y) = (a.get(i).copied().unwrap_or(0), b.get(i).copied().unwrap_or(0));
        if x != y {
            return y > x;
        }
    }
    false
}

/// (version, page, notes) from a GitHub-style "latest release" reply.
pub fn parse_release(v: &Value) -> Option<(String, String, String)> {
    let tag = v["tag_name"].as_str()?.trim().to_string();
    if tag.is_empty() {
        return None;
    }
    let url = v["html_url"].as_str().filter(|u| u.starts_with("http")).unwrap_or("").to_string();
    let notes: String = v["body"].as_str().unwrap_or("").trim().chars().take(600).collect();
    Some((tag, url, notes))
}

/// The downloadable exe of a release and how to check it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asset {
    pub url: String,
    pub sha256: String,
}

/// Only GitHub release downloads are ever fetched and run.
pub fn trusted_asset_url(u: &str) -> bool {
    u.starts_with("https://github.com/") && u.contains("/releases/download/") && !u.contains(['@', ' ', '\\'])
}

fn valid_sha256(h: &str) -> bool {
    h.len() == 64 && h.chars().all(|c| c.is_ascii_hexdigit())
}

/// A 64-digit hex checksum written in the release notes on a line that mentions SHA256.
fn hash_in_notes(body: &str) -> Option<String> {
    body.lines()
        .filter(|l| l.to_ascii_lowercase().contains("sha256"))
        .flat_map(|l| l.split(|c: char| !c.is_ascii_alphanumeric()))
        .find(|t| valid_sha256(t))
        .map(|t| t.to_ascii_lowercase())
}

/// The release asset called `name`, with its expected SHA-256 (GitHub's own `digest` field, else the
/// checksum in the release notes). None when the asset, a trusted address or a checksum is missing.
pub fn release_asset(v: &Value, name: &str) -> Option<Asset> {
    let a = v["assets"].as_array()?.iter().find(|a| a["name"].as_str() == Some(name))?;
    let url = a["browser_download_url"].as_str().filter(|u| trusted_asset_url(u))?.to_string();
    let sha256 = a["digest"]
        .as_str()
        .and_then(|d| d.strip_prefix("sha256:"))
        .filter(|h| valid_sha256(h))
        .map(|h| h.to_ascii_lowercase())
        .or_else(|| hash_in_notes(v["body"].as_str().unwrap_or("")))?;
    Some(Asset { url, sha256 })
}

/// Put `game` first in a priority list (adding it if missing, matching names case-insensitively).
pub fn promote(list: &mut Vec<String>, game: &str) {
    list.retain(|g| !g.eq_ignore_ascii_case(game));
    list.insert(0, game.to_string());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Game;
    use crate::state::NowMining;

    fn camp(game_id: i64, allowed: &[&str], ends_in_h: i64, id: &str) -> Campaign {
        let now = Utc::now();
        Campaign {
            id: id.into(),
            name: "c".into(),
            game: Game { id: game_id, name: "G".into(), slug: "g".into(), art: String::new() },
            starts: now - Duration::hours(1),
            ends: now + Duration::hours(ends_in_h),
            linked: None,
            link_url: String::new(),
            allowed: allowed.iter().map(|s| s.to_string()).collect(),
            drops: vec![],
        }
    }
    fn live(login: &str, game: Option<i64>, viewers: i64, name: &str) -> LiveChannel {
        LiveChannel { id: 1, login: login.into(), game_id: game, viewers, broadcast_id: "b".into(), game_name: name.into(), started: None }
    }

    #[test]
    fn verdict_covers_offline_wrong_game_and_fine() {
        let c = camp(100, &[], 5, "a");
        assert_eq!(stream_verdict(&c, None), Verdict::Offline);
        assert_eq!(stream_verdict(&c, Some(&live("x", Some(100), 5, "G"))), Verdict::Fine);
        assert_eq!(stream_verdict(&c, Some(&live("x", Some(509658), 5, "Just Chatting"))), Verdict::WrongGame("Just Chatting".into()));
        assert_eq!(stream_verdict(&c, Some(&live("x", None, 5, ""))), Verdict::WrongGame("another category".into()));
        // off the allow-list counts as wrong too
        let c = camp(100, &["only"], 5, "a");
        assert!(matches!(stream_verdict(&c, Some(&live("x", Some(100), 5, "G"))), Verdict::WrongGame(_)));
    }

    #[test]
    fn channel_preference_picks_extremes() {
        let v = || vec![live("a", Some(1), 50, ""), live("b", Some(1), 5, ""), live("c", Some(1), 900, "")];
        assert_eq!(pick_channel(v(), ChannelPref::Highest).unwrap().login, "c");
        assert_eq!(pick_channel(v(), ChannelPref::Lowest).unwrap().login, "b");
        assert!(pick_channel(vec![], ChannelPref::Lowest).is_none());
    }

    #[test]
    fn claim_backoff_grows_then_caps() {
        let secs: Vec<u64> = (0..7).map(|i| claim_backoff(i).as_secs()).collect();
        assert_eq!(secs, vec![30, 30, 60, 120, 300, 300, 300]);
    }

    #[test]
    fn snooze_hours_and_tomorrow() {
        let now = Utc.with_ymd_and_hms(2026, 12, 18, 21, 30, 0).unwrap();
        assert_eq!(snooze_until(now, Snooze::Hours(3)), Utc.with_ymd_and_hms(2026, 12, 19, 0, 30, 0).unwrap());
        assert_eq!(snooze_until(now, Snooze::Tomorrow), Utc.with_ymd_and_hms(2026, 12, 19, 6, 0, 0).unwrap());
        let early = Utc.with_ymd_and_hms(2026, 12, 18, 1, 0, 0).unwrap();
        assert_eq!(snooze_until(early, Snooze::Tomorrow), Utc.with_ymd_and_hms(2026, 12, 19, 6, 0, 0).unwrap());
        // At(hour): later today when it is still ahead, otherwise the same hour tomorrow
        assert_eq!(snooze_until(early, Snooze::At(18)), Utc.with_ymd_and_hms(2026, 12, 18, 18, 0, 0).unwrap());
        assert_eq!(snooze_until(now, Snooze::At(18)), Utc.with_ymd_and_hms(2026, 12, 19, 18, 0, 0).unwrap());
        assert_eq!(snooze_until(now, Snooze::At(21)), Utc.with_ymd_and_hms(2026, 12, 19, 21, 0, 0).unwrap()); // 21:30 now, 21:00 already passed
    }

    #[test]
    fn window_wraps_past_midnight() {
        assert!(in_window(3, 22, 6));
        assert!(in_window(23, 22, 6));
        assert!(!in_window(12, 22, 6));
        assert!(in_window(9, 9, 17));
        assert!(!in_window(17, 9, 17));
        assert!(in_window(5, 8, 8));
    }

    #[test]
    fn tray_text_and_kind() {
        let now = Utc::now();
        let mut s = Shared::default();
        assert_eq!(tray_status(&s, now).0, TrayKind::Idle);
        s.auth_expired = true;
        assert_eq!(tray_status(&s, now).0, TrayKind::AuthExpired);
        s.auth_expired = false;
        s.user = Some("me".into());
        s.phase = Phase::Mining;
        s.now = Some(NowMining {
            game: "Tarkov".into(),
            art: String::new(),
            reward_img: String::new(),
            campaign: String::new(),
            drop_name: String::new(),
            reward: String::new(),
            channel: String::new(),
            minutes: 99,
            required: 100,
            drop_no: 1,
            drop_total: 1,
            campaign_ends: Some(now + Duration::hours(90)),
            viewers: 0,
            since: None,
            switch_note: String::new(),
        });
        let (k, t) = tray_status(&s, now);
        assert_eq!((k, t.as_str()), (TrayKind::Mining, "DropDesk: Tarkov · 99% · 1m left"));
        s.now.as_mut().unwrap().campaign_ends = Some(now + Duration::hours(5));
        assert_eq!(tray_status(&s, now).0, TrayKind::Expiring);
        s.phase = Phase::Paused;
        assert_eq!(tray_status(&s, now).0, TrayKind::Paused);
        s.now.as_mut().unwrap().game = "x".repeat(300);
        s.phase = Phase::Mining;
        assert!(tray_status(&s, now).1.chars().count() <= 120);
    }

    #[test]
    fn webhook_rules() {
        assert!(valid_webhook("https://discord.com/api/webhooks/1/abc"));
        assert!(valid_webhook("http://127.0.0.1:9000/x"));
        assert!(!valid_webhook("http://example.com/x"));
        assert!(!valid_webhook("https://a b"));
        assert!(!valid_webhook(""));
        let p = webhook_payload("hi");
        assert_eq!(p["content"], "hi");
        assert_eq!(p["text"], "hi");
        assert_eq!(webhook_payload(&"y".repeat(5000))["content"].as_str().unwrap().len(), 1900);
    }

    #[test]
    fn cooldown_gates_repeat_alerts() {
        use std::time::Duration as D;
        assert!(cooldown_over(None, 60));
        assert!(!cooldown_over(Some(D::from_secs(59 * 60)), 60));
        assert!(cooldown_over(Some(D::from_secs(60 * 60)), 60));
        assert!(cooldown_over(Some(D::from_secs(1)), 0));
    }

    #[test]
    fn expiring_alerts_only_new_and_in_range() {
        let now = Utc::now();
        let (a, b, c) = (camp(1, &[], 3, "a"), camp(1, &[], 30, "b"), camp(1, &[], 2, "c"));
        let done: HashSet<String> = ["c".to_string()].into();
        let got = expiring_alerts(&[&a, &b, &c], now, 6, &done);
        assert_eq!(got.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), vec!["a"]);
        assert!(expiring_alerts(&[&a], now, 0, &done).is_empty());
    }

    #[test]
    fn backfill_by_image_then_unique_name() {
        let owned = vec![
            ("Cap".to_string(), "img1".to_string()),
            ("Skin".to_string(), "img-new".to_string()),
            ("Shared".to_string(), "img-x".to_string()),
            ("Nothing".to_string(), "img-none".to_string()),
            ("NoPic".to_string(), String::new()),
        ];
        let known = vec![
            ("img1".to_string(), "Cap".to_string(), "Tarkov".to_string()),
            ("img-old".to_string(), "skin".to_string(), "Rust".to_string()),
            ("i1".to_string(), "Shared".to_string(), "A".to_string()),
            ("i2".to_string(), "shared".to_string(), "B".to_string()),
        ];
        let got = backfill_games(&owned, &known);
        assert_eq!(got, vec![("img-new".to_string(), "Rust".to_string()), ("img1".to_string(), "Tarkov".to_string())]);
    }

    #[test]
    fn release_parsing() {
        let v = json!({"tag_name": "v0.2.0", "html_url": "http://x/r", "body": " notes "});
        assert_eq!(parse_release(&v), Some(("v0.2.0".into(), "http://x/r".into(), "notes".into())));
        assert_eq!(parse_release(&json!({"tag_name": ""})), None);
        assert_eq!(parse_release(&json!({"message": "Not Found"})), None);
        assert_eq!(parse_release(&json!({"tag_name": "1", "html_url": "javascript:x"})).unwrap().1, "");
    }

    #[test]
    fn version_compare() {
        assert!(newer_version("0.1.0", "v0.2.0"));
        assert!(newer_version("0.1.9", "0.1.10"));
        assert!(!newer_version("0.2.0", "0.2"));
        assert!(!newer_version("1.0.0", "0.9.9"));
        assert!(newer_version("0.1", "0.1.1"));
    }

    #[test]
    fn promote_puts_game_first_once() {
        let mut l = vec!["A".to_string(), "B".to_string(), "C".to_string()];
        promote(&mut l, "c");
        assert_eq!(l, ["c", "A", "B"]);
        promote(&mut l, "NEW");
        assert_eq!(l, ["NEW", "c", "A", "B"]);
        promote(&mut l, "new");
        assert_eq!(l, ["new", "c", "A", "B"]);
    }

    #[test]
    fn release_asset_needs_trusted_url_and_checksum() {
        let h = "a".repeat(64);
        let url = "https://github.com/o/r/releases/download/v1/dropdesk.exe";
        let with_digest = serde_json::json!({"assets":[{"name":"dropdesk.exe","browser_download_url":url,"digest":format!("sha256:{}", h.to_uppercase())}]});
        assert_eq!(release_asset(&with_digest, "dropdesk.exe"), Some(Asset { url: url.into(), sha256: h.clone() }));
        assert_eq!(release_asset(&with_digest, "other.exe"), None);
        let notes = serde_json::json!({"body":format!("Hi\nSHA256 of dropdesk.exe: `{h}`"),"assets":[{"name":"dropdesk.exe","browser_download_url":url}]});
        assert_eq!(release_asset(&notes, "dropdesk.exe").map(|a| a.sha256), Some(h.clone()));
        let none = serde_json::json!({"body":"no hash","assets":[{"name":"dropdesk.exe","browser_download_url":url}]});
        assert_eq!(release_asset(&none, "dropdesk.exe"), None);
        let evil = serde_json::json!({"assets":[{"name":"dropdesk.exe","browser_download_url":"https://evil.example/releases/download/x/dropdesk.exe","digest":format!("sha256:{h}")}]});
        assert_eq!(release_asset(&evil, "dropdesk.exe"), None);
        assert!(!trusted_asset_url("https://github.com.evil.com/releases/download/x"));
        assert!(!trusted_asset_url("http://github.com/o/r/releases/download/x"));
        assert!(!trusted_asset_url("https://github.com@evil.com/releases/download/x"));
    }
}

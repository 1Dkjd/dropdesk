//! Pure helpers behind the Games, Inventory and History views (kept free of egui so they can be unit-tested).

use crate::state::{CampaignInfo, DropInfo, LogEntry, OwnedReward};
use crate::store::HistoryEntry;
use chrono::{DateTime, Duration, Utc};
use std::collections::HashMap;

/// Claims made by this app in the last `hours`.
pub fn claims_within(history: &[HistoryEntry], now: DateTime<Utc>, hours: i64) -> usize {
    history.iter().filter(|h| h.by_app() && now - h.at <= Duration::hours(hours)).count()
}

/// Rewards the account earned in the last `days`, from the Twitch inventory (includes other devices).
pub fn earned_within(owned: &[OwnedReward], now: DateTime<Utc>, days: i64) -> usize {
    owned.iter().filter(|r| r.last.is_some_and(|t| now - t <= Duration::days(days))).count()
}

/// Mean watch minutes of the claims that recorded one. None when no entry has it.
pub fn avg_watch_minutes(history: &[HistoryEntry]) -> Option<i64> {
    let v: Vec<i64> = history.iter().filter(|h| h.by_app()).map(|h| h.minutes).filter(|m| *m > 0).collect();
    (!v.is_empty()).then(|| v.iter().sum::<i64>() / v.len() as i64)
}

/// What the Games tab shows per game.
#[derive(Default, Clone, Debug, PartialEq)]
pub struct GameSummary {
    pub campaigns: usize,
    pub nearest_end: Option<DateTime<Utc>>,
    pub drops_total: usize,
    pub drops_claimed: usize,
    /// The campaign with the least slack between watch time needed and time left (None when nothing is left to watch).
    pub squeeze: Option<Squeeze>,
}

impl GameSummary {
    /// Some drops claimed and some not.
    pub fn partial(&self) -> bool {
        self.drops_claimed > 0 && self.drops_claimed < self.drops_total
    }
}

/// Watch time still needed for a campaign against the time it has left.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Squeeze {
    pub needed: i64,
    pub left: i64,
    pub level: Feasibility,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Feasibility {
    /// Nothing left to watch.
    Done,
    Comfortable,
    /// Needs more than 70% of the time that is left, so any gap in mining could cost the last drop.
    Tight,
    /// Needs more minutes than there are left (the claim window after the end is not counted).
    Impossible,
}

/// Minutes of watching the unclaimed drops still need. The miner works one drop at a time, so they add up.
pub fn minutes_needed(drops: &[DropInfo]) -> i64 {
    drops.iter().filter(|d| !d.claimed).map(|d| (d.required - d.current).max(0)).sum()
}

pub fn feasibility(needed: i64, left: i64) -> Feasibility {
    if needed <= 0 {
        Feasibility::Done
    } else if needed > left {
        Feasibility::Impossible
    } else if needed * 10 > left * 7 {
        Feasibility::Tight
    } else {
        Feasibility::Comfortable
    }
}

pub fn squeeze_of(c: &CampaignInfo, now: DateTime<Utc>) -> Option<Squeeze> {
    let needed = minutes_needed(&c.drops);
    (needed > 0).then(|| {
        let left = (c.ends - now).num_minutes().max(0);
        Squeeze { needed, left, level: feasibility(needed, left) }
    })
}

pub fn summarize(campaigns: &[CampaignInfo], game: &str, now: DateTime<Utc>) -> GameSummary {
    let mut out = GameSummary::default();
    for c in campaigns.iter().filter(|c| c.game.eq_ignore_ascii_case(game)) {
        out.campaigns += 1;
        out.nearest_end = Some(out.nearest_end.map_or(c.ends, |e| e.min(c.ends)));
        out.drops_total += c.drops.len();
        out.drops_claimed += c.drops.iter().filter(|d| d.claimed).count();
        if let Some(sq) = squeeze_of(c, now) {
            // worst first: higher needed/left ratio (cross-multiplied; left may be 0)
            let worse = out.squeeze.is_none_or(|o| sq.needed as i128 * o.left.max(1) as i128 > o.needed as i128 * sq.left.max(1) as i128);
            if worse {
                out.squeeze = Some(sq);
            }
        }
    }
    out
}

/// Page to open to connect the account for `game`, when a campaign of it is known to be unlinked.
/// Falls back to Twitch's drops page when Twitch gave no link of its own.
pub fn link_target(campaigns: &[CampaignInfo], game: &str) -> Option<String> {
    let c = campaigns.iter().find(|c| c.game.eq_ignore_ascii_case(game) && c.linked == Some(false))?;
    Some(if c.link_url.is_empty() { FALLBACK_LINK.to_string() } else { c.link_url.clone() })
}

pub const FALLBACK_LINK: &str = "https://www.twitch.tv/drops/campaigns";

/// Identical consecutive log lines (same level and text) folded into one: first/last time and a count.
pub struct LogGroup<'a> {
    pub first: &'a LogEntry,
    pub last: &'a LogEntry,
    pub count: usize,
}

pub fn group_log<'a>(rows: &[&'a LogEntry]) -> Vec<LogGroup<'a>> {
    let mut out: Vec<LogGroup<'a>> = Vec::new();
    for &e in rows {
        match out.last_mut() {
            Some(g) if g.last.level == e.level && g.last.text == e.text => {
                g.last = e;
                g.count += 1;
            }
            _ => out.push(LogGroup { first: e, last: e, count: 1 }),
        }
    }
    out
}

/// Text that is safe to paste in a public place: the account name and any extra `names` (case-insensitive) become
/// "<user>", webhook addresses become "<webhook>", and long token-looking words (24+ letters, digits, - or _, with a
/// digit in them) become "<token>".
pub fn redact(text: &str, names: &[&str]) -> String {
    let mut out = text.to_string();
    for n in names.iter().filter(|n| n.trim().len() >= 2) {
        let (low, needle) = (out.to_lowercase(), n.trim().to_lowercase());
        // lower-casing can change byte lengths for exotic letters; then leave the text alone rather than slice wrongly
        if low.len() != out.len() {
            continue;
        }
        let mut res = String::with_capacity(out.len());
        let mut at = 0;
        while let Some(i) = low[at..].find(&needle) {
            res.push_str(&out[at..at + i]);
            res.push_str("<user>");
            at += i + needle.len();
        }
        res.push_str(&out[at..]);
        out = res;
    }
    let is_tok = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    let mut res = String::with_capacity(out.len());
    for word in out.split_inclusive(char::is_whitespace) {
        let core = word.trim_end();
        let tail = &word[core.len()..];
        if core.contains("/api/webhooks/") || (core.starts_with("https://") && core.contains("webhook")) {
            res.push_str("<webhook>");
        } else if core.len() >= 24 && core.chars().all(is_tok) && core.chars().any(|c| c.is_ascii_digit()) {
            res.push_str("<token>");
        } else {
            res.push_str(core);
        }
        res.push_str(tail);
    }
    res
}

/// A CSV cell: quoted when it holds a comma, quote or line break.
pub fn csv_field(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) { format!("\"{}\"", s.replace('"', "\"\"")) } else { s.to_string() }
}

/// Who claimed a reward: DropDesk when a history entry of ours names it, Twitch when only an outside claim does,
/// "unknown" when we have no record (older than this app's history).
pub fn claim_source(reward: &str, history: &[HistoryEntry]) -> &'static str {
    let name = reward.to_lowercase();
    let hits: Vec<&HistoryEntry> = history.iter().filter(|h| h.rewards.to_lowercase().contains(&name)).collect();
    if hits.iter().any(|h| h.by_app()) {
        crate::store::SRC_APP
    } else if !hits.is_empty() {
        crate::store::SRC_TWITCH
    } else {
        "unknown"
    }
}

pub fn inventory_csv(rows: &[&OwnedReward], history: &[HistoryEntry]) -> String {
    let mut out = String::from("name,game,campaign,drop_id,count,last_awarded,claim_source\n");
    for r in rows {
        let when = r.last.map(|t| t.format("%Y-%m-%d").to_string()).unwrap_or_default();
        out.push_str(&format!(
            "{},{},{},{},{},{},{}\n",
            csv_field(&r.name),
            csv_field(&r.game),
            csv_field(&r.campaign),
            csv_field(&r.drop_id),
            r.count,
            when,
            claim_source(&r.name, history)
        ));
    }
    out
}

pub fn inventory_json(rows: &[&OwnedReward], history: &[HistoryEntry]) -> String {
    let v: Vec<serde_json::Value> = rows
        .iter()
        .map(|r| {
            serde_json::json!({
                "name": r.name,
                "game": r.game,
                "campaign": r.campaign,
                "drop_id": r.drop_id,
                "count": r.count,
                "last_awarded": r.last.map(|t| t.to_rfc3339()),
                "claim_source": claim_source(&r.name, history),
            })
        })
        .collect();
    serde_json::to_string_pretty(&v).unwrap_or_default()
}

pub fn history_csv(rows: &[&HistoryEntry]) -> String {
    let mut out = String::from("claimed_at,game,campaign,drop_id,drop,rewards,minutes_watched,claim_source\n");
    for h in rows {
        out.push_str(&format!(
            "{},{},{},{},{},{},{},{}\n",
            h.at.to_rfc3339(),
            csv_field(&h.game),
            csv_field(&h.campaign),
            csv_field(&h.drop_id),
            csv_field(&h.drop_name),
            csv_field(&h.rewards),
            h.minutes,
            h.source
        ));
    }
    out
}

pub fn history_json(rows: &[&HistoryEntry]) -> String {
    let v: Vec<serde_json::Value> = rows
        .iter()
        .map(|h| {
            serde_json::json!({
                "claimed_at": h.at.to_rfc3339(),
                "game": h.game,
                "campaign": h.campaign,
                "drop_id": h.drop_id,
                "drop": h.drop_name,
                "rewards": h.rewards,
                "minutes_watched": h.minutes,
                "claim_source": h.source,
            })
        })
        .collect();
    serde_json::to_string_pretty(&v).unwrap_or_default()
}

/// Identity of a reward across syncs: lower-cased name plus its picture.
pub fn reward_key(r: &OwnedReward) -> String {
    format!("{}|{}", r.name.to_lowercase(), r.image)
}

/// Rewards whose count went up since `before` (index into `owned`, how many more). Empty when `before` is empty,
/// because then nothing is known to compare with.
pub fn new_since(before: &HashMap<String, u32>, owned: &[OwnedReward]) -> Vec<(usize, u32)> {
    if before.is_empty() {
        return Vec::new();
    }
    owned
        .iter()
        .enumerate()
        .filter_map(|(i, r)| {
            let was = before.get(&reward_key(r)).copied().unwrap_or(0);
            (r.count > was).then(|| (i, r.count - was))
        })
        .collect()
}

/// How many claims DropDesk itself made of `reward` after `since`.
pub fn app_claims_since(history: &[HistoryEntry], reward: &str, since: DateTime<Utc>) -> u32 {
    let name = reward.to_lowercase();
    history.iter().filter(|h| h.by_app() && h.at > since && h.rewards.to_lowercase().contains(&name)).count() as u32
}

/// One line for pause / next start: "3 drops claimed · 2h 15m watched · 1 campaign set aside".
pub fn session_summary(claimed: u32, watch_secs: u64, set_aside: u32, skipped_by_you: usize) -> String {
    let m = watch_secs / 60;
    let watched = if m >= 60 { format!("{}h {:02}m", m / 60, m % 60) } else { format!("{m}m") };
    let mut s = format!("{claimed} drop{} claimed · {watched} watched", if claimed == 1 { "" } else { "s" });
    if set_aside > 0 {
        s.push_str(&format!(" · {set_aside} campaign{} set aside", if set_aside == 1 { "" } else { "s" }));
    }
    if skipped_by_you > 0 {
        s.push_str(&format!(" · {skipped_by_you} skipped by you"));
    }
    s
}

/// What a log line lets the user do about it.
#[derive(Debug, PartialEq, Clone)]
pub enum LogAction {
    Reauth,
    OpenChannel(String),
    ClearCache,
}

/// The helpful button for a warning or error line, judged from its text.
pub fn log_action(text: &str) -> Option<LogAction> {
    let low = text.to_lowercase();
    if low.contains("log in again") || low.contains("login expired") || low.contains("rejected the login") {
        return Some(LogAction::Reauth);
    }
    let first = text.split_whitespace().next().unwrap_or("");
    let is_login = |w: &str| (3..=25).contains(&w.len()) && w.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') && w.chars().any(|c| c.is_ascii_lowercase() || c.is_ascii_digit());
    if (low.contains("stopped playing") || low.contains("went offline") || low.contains(" is now in ")) && is_login(first) {
        return Some(LogAction::OpenChannel(first.to_lowercase()));
    }
    if low.contains("directory lookup failed") || low.contains("refused the live-channel lookup") || low.contains("isn't answering") || low.contains("integrity check") {
        return Some(LogAction::ClearCache);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::DropInfo;

    fn entry(hours_ago: i64, minutes: i64, now: DateTime<Utc>) -> HistoryEntry {
        HistoryEntry { at: now - Duration::hours(hours_ago), game: "G".into(), campaign: "C".into(), drop_name: "D".into(), rewards: "R".into(), image: String::new(), minutes, drop_id: String::new(), source: crate::store::SRC_APP.into() }
    }

    #[test]
    fn claim_windows() {
        let now = Utc::now();
        let h = vec![entry(1, 60, now), entry(30, 120, now), entry(24 * 10, 0, now)];
        assert_eq!(claims_within(&h, now, 24), 1);
        assert_eq!(claims_within(&h, now, 24 * 7), 2);
        assert_eq!(avg_watch_minutes(&h), Some(90)); // the 0 is an old entry without minutes
        assert_eq!(avg_watch_minutes(&[entry(1, 0, now)]), None);
    }

    #[test]
    fn game_summary_counts_and_nearest() {
        let now = Utc::now();
        let camp = |game: &str, days: i64, claimed: &[bool]| CampaignInfo {
            id: format!("{game}{days}"),
            game: game.into(),
            name: "c".into(),
            starts: now,
            ends: now + Duration::days(days),
            linked: None,
            link_url: String::new(),
            channels: 0,
            badge: false,
            drops: claimed.iter().map(|c| DropInfo { name: "d".into(), reward: "r".into(), required: 60, current: 0, claimed: *c }).collect(),
        };
        let list = vec![camp("Tarkov", 5, &[true, false]), camp("tarkov", 2, &[false]), camp("Other", 1, &[true])];
        let s = summarize(&list, "Tarkov", now);
        assert_eq!(s.campaigns, 2);
        assert_eq!(s.drops_total, 3);
        assert_eq!(s.drops_claimed, 1);
        assert_eq!(s.nearest_end, Some(now + Duration::days(2)));
        assert_eq!(summarize(&list, "Nope", now), GameSummary::default());
        assert!(s.partial());
        // the 2-day campaign has one 60-minute drop to go: plenty of time
        assert_eq!(s.squeeze.map(|q| q.level), Some(Feasibility::Comfortable));
    }

    #[test]
    fn link_target_only_for_unlinked() {
        let now = Utc::now();
        let camp = |game: &str, linked: Option<bool>, url: &str| CampaignInfo { id: "x".into(), game: game.into(), name: "c".into(), starts: now, ends: now, linked, link_url: url.into(), channels: 0, badge: false, drops: vec![] };
        let list = vec![camp("A", Some(true), "https://a"), camp("B", Some(false), "https://b"), camp("C", Some(false), ""), camp("D", None, "https://d")];
        assert_eq!(link_target(&list, "A"), None);
        assert_eq!(link_target(&list, "b"), Some("https://b".into()));
        assert_eq!(link_target(&list, "C"), Some(FALLBACK_LINK.into()));
        assert_eq!(link_target(&list, "D"), None);
    }

    #[test]
    fn new_rewards_and_outside_claims_are_told_apart() {
        let r = |n: &str, c: u32| OwnedReward { name: n.into(), image: "i".into(), count: c, last: None, game: String::new(), key: String::new(), campaign: String::new(), drop_id: String::new() };
        let owned = [r("Cap", 3), r("Hat", 1), r("Old", 2)];
        let before: HashMap<String, u32> = [("cap|i".to_string(), 2), ("old|i".to_string(), 2)].into();
        assert_eq!(new_since(&before, &owned), vec![(0, 1), (1, 1)]);
        assert!(new_since(&HashMap::new(), &owned).is_empty()); // first run: nothing to compare with
        let t0 = Utc::now() - Duration::hours(1);
        let mine = HistoryEntry { at: Utc::now(), game: "G".into(), campaign: "C".into(), drop_name: "D".into(), rewards: "Cap".into(), image: String::new(), minutes: 1, drop_id: String::new(), source: crate::store::SRC_APP.into() };
        assert_eq!(app_claims_since(&[mine.clone()], "cap", t0), 1);
        assert_eq!(app_claims_since(&[mine], "Hat", t0), 0);
        assert_eq!(session_summary(1, 4500, 0, 0), "1 drop claimed · 1h 15m watched");
        assert_eq!(session_summary(3, 600, 2, 1), "3 drops claimed · 10m watched · 2 campaigns set aside · 1 skipped by you");
    }

    #[test]
    fn log_lines_get_the_right_action() {
        assert_eq!(log_action("Signed out: Twitch rejected the login. Log in again."), Some(LogAction::Reauth));
        assert_eq!(log_action("bigstreamer went offline. Looking for another channel for Rust."), Some(LogAction::OpenChannel("bigstreamer".into())));
        assert_eq!(log_action("Rust: directory lookup failed (boom)"), Some(LogAction::ClearCache));
        assert_eq!(log_action("Switched from a to b (3 viewers)"), None);
    }

    #[test]
    fn repeated_log_lines_fold_and_others_do_not() {
        use crate::state::Level;
        let e = |t: &str, l: Level| LogEntry { at: Utc::now(), level: l, text: t.into() };
        let rows = [e("poll failed", Level::Warn), e("poll failed", Level::Warn), e("poll failed", Level::Error), e("ok", Level::Info), e("poll failed", Level::Warn)];
        let refs: Vec<&LogEntry> = rows.iter().collect();
        let g = group_log(&refs);
        assert_eq!(g.iter().map(|g| g.count).collect::<Vec<_>>(), [2, 1, 1, 1]);
    }

    #[test]
    fn redaction_hides_names_tokens_and_webhooks() {
        let t = "Signed in as ExampleUser (exampleuser) token abcdef0123456789abcdef0123 posted https://discord.com/api/webhooks/1/abc ok";
        let r = redact(t, &["exampleuser"]);
        assert_eq!(r, "Signed in as <user> (<user>) token <token> posted <webhook> ok");
        assert_eq!(redact("Watching somechannel for Tarkov", &["x"]), "Watching somechannel for Tarkov");
        assert_eq!(redact("keep this readable_name_without_digits_at_all", &[]), "keep this readable_name_without_digits_at_all");
    }

    #[test]
    fn feasibility_levels() {
        assert_eq!(feasibility(0, 100), Feasibility::Done);
        assert_eq!(feasibility(50, 100), Feasibility::Comfortable);
        assert_eq!(feasibility(70, 100), Feasibility::Comfortable);
        assert_eq!(feasibility(71, 100), Feasibility::Tight);
        assert_eq!(feasibility(100, 100), Feasibility::Tight);
        assert_eq!(feasibility(101, 100), Feasibility::Impossible);
        assert_eq!(feasibility(5, 0), Feasibility::Impossible);
    }

    #[test]
    fn needed_minutes_skip_claimed_and_never_go_negative() {
        let d = |req, cur, claimed| DropInfo { name: "d".into(), reward: "r".into(), required: req, current: cur, claimed };
        assert_eq!(minutes_needed(&[d(60, 20, false), d(120, 0, false), d(30, 30, true), d(10, 15, false)]), 160);
    }

    #[test]
    fn squeeze_picks_the_tightest_campaign() {
        let now = Utc::now();
        let camp = |hours_left: i64, required: i64| CampaignInfo {
            id: "c".into(), game: "G".into(), name: "c".into(), starts: now, ends: now + Duration::hours(hours_left), linked: None, link_url: String::new(),
            channels: 0, badge: false, drops: vec![DropInfo { name: "d".into(), reward: "r".into(), required, current: 0, claimed: false }],
        };
        // 10 h left needing 1 h, versus 2 h left needing 3 h
        let s = summarize(&[camp(10, 60), camp(2, 180)], "G", now);
        assert_eq!(s.squeeze.map(|q| (q.needed, q.level)), Some((180, Feasibility::Impossible)));
    }

    #[test]
    fn csv_quotes_when_needed() {
        assert_eq!(csv_field("plain"), "plain");
        assert_eq!(csv_field("a,b"), "\"a,b\"");
        assert_eq!(csv_field("say \"hi\""), "\"say \"\"hi\"\"\"");
    }

    #[test]
    fn exports_have_header_and_rows() {
        let r = OwnedReward { name: "Cap, red".into(), image: String::new(), count: 2, last: None, game: "Tarkov".into(), key: String::new(), campaign: "Spring".into(), drop_id: "d9".into() };
        let csv = inventory_csv(&[&r], &[]);
        assert_eq!(csv, "name,game,campaign,drop_id,count,last_awarded,claim_source\n\"Cap, red\",Tarkov,Spring,d9,2,,unknown\n");
        assert!(inventory_json(&[&r], &[]).contains("\"drop_id\": \"d9\""));
        let h = HistoryEntry { at: Utc::now(), game: "Tarkov".into(), campaign: "Spring".into(), drop_name: "D".into(), rewards: "Cap, red".into(), image: String::new(), minutes: 30, drop_id: "d9".into(), source: crate::store::SRC_APP.into() };
        assert_eq!(claim_source("cap, red", &[h.clone()]), "DropDesk");
        let ext = HistoryEntry { source: crate::store::SRC_TWITCH.into(), ..h.clone() };
        assert_eq!(claim_source("Cap, red", &[ext.clone()]), "Twitch");
        assert!(history_csv(&[&ext]).ends_with(",30,Twitch\n"));
        assert!(history_json(&[&h]).contains("\"claim_source\": \"DropDesk\""));
    }
}

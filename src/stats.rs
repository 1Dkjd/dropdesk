//! Pure helpers behind the Games, Inventory and History views (kept free of egui so they can be unit-tested).

use crate::state::{CampaignInfo, OwnedReward};
use crate::store::HistoryEntry;
use chrono::{DateTime, Duration, Utc};

/// Claims made by this app in the last `hours`.
pub fn claims_within(history: &[HistoryEntry], now: DateTime<Utc>, hours: i64) -> usize {
    history.iter().filter(|h| now - h.at <= Duration::hours(hours)).count()
}

/// Rewards the account earned in the last `days`, from the Twitch inventory (includes other devices).
pub fn earned_within(owned: &[OwnedReward], now: DateTime<Utc>, days: i64) -> usize {
    owned.iter().filter(|r| r.last.is_some_and(|t| now - t <= Duration::days(days))).count()
}

/// Mean watch minutes of the claims that recorded one. None when no entry has it.
pub fn avg_watch_minutes(history: &[HistoryEntry]) -> Option<i64> {
    let v: Vec<i64> = history.iter().map(|h| h.minutes).filter(|m| *m > 0).collect();
    (!v.is_empty()).then(|| v.iter().sum::<i64>() / v.len() as i64)
}

/// What the Games tab shows per game.
#[derive(Default, Clone, Debug, PartialEq)]
pub struct GameSummary {
    pub campaigns: usize,
    pub nearest_end: Option<DateTime<Utc>>,
    pub drops_total: usize,
    pub drops_claimed: usize,
}

pub fn summarize(campaigns: &[CampaignInfo], game: &str) -> GameSummary {
    let mut out = GameSummary::default();
    for c in campaigns.iter().filter(|c| c.game.eq_ignore_ascii_case(game)) {
        out.campaigns += 1;
        out.nearest_end = Some(out.nearest_end.map_or(c.ends, |e| e.min(c.ends)));
        out.drops_total += c.drops.len();
        out.drops_claimed += c.drops.iter().filter(|d| d.claimed).count();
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

/// A CSV cell: quoted when it holds a comma, quote or line break.
pub fn csv_field(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) { format!("\"{}\"", s.replace('"', "\"\"")) } else { s.to_string() }
}

pub fn inventory_csv(rows: &[&OwnedReward]) -> String {
    let mut out = String::from("name,game,count,last_awarded\n");
    for r in rows {
        let when = r.last.map(|t| t.format("%Y-%m-%d").to_string()).unwrap_or_default();
        out.push_str(&format!("{},{},{},{}\n", csv_field(&r.name), csv_field(&r.game), r.count, when));
    }
    out
}

pub fn inventory_json(rows: &[&OwnedReward]) -> String {
    let v: Vec<serde_json::Value> = rows
        .iter()
        .map(|r| {
            serde_json::json!({
                "name": r.name,
                "game": r.game,
                "count": r.count,
                "last_awarded": r.last.map(|t| t.to_rfc3339()),
            })
        })
        .collect();
    serde_json::to_string_pretty(&v).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::DropInfo;

    fn entry(hours_ago: i64, minutes: i64, now: DateTime<Utc>) -> HistoryEntry {
        HistoryEntry { at: now - Duration::hours(hours_ago), game: "G".into(), campaign: "C".into(), drop_name: "D".into(), rewards: "R".into(), image: String::new(), minutes }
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
        let s = summarize(&list, "Tarkov");
        assert_eq!(s.campaigns, 2);
        assert_eq!(s.drops_total, 3);
        assert_eq!(s.drops_claimed, 1);
        assert_eq!(s.nearest_end, Some(now + Duration::days(2)));
        assert_eq!(summarize(&list, "Nope"), GameSummary::default());
    }

    #[test]
    fn link_target_only_for_unlinked() {
        let now = Utc::now();
        let camp = |game: &str, linked: Option<bool>, url: &str| CampaignInfo { game: game.into(), name: "c".into(), starts: now, ends: now, linked, link_url: url.into(), channels: 0, badge: false, drops: vec![] };
        let list = vec![camp("A", Some(true), "https://a"), camp("B", Some(false), "https://b"), camp("C", Some(false), ""), camp("D", None, "https://d")];
        assert_eq!(link_target(&list, "A"), None);
        assert_eq!(link_target(&list, "b"), Some("https://b".into()));
        assert_eq!(link_target(&list, "C"), Some(FALLBACK_LINK.into()));
        assert_eq!(link_target(&list, "D"), None);
    }

    #[test]
    fn csv_quotes_when_needed() {
        assert_eq!(csv_field("plain"), "plain");
        assert_eq!(csv_field("a,b"), "\"a,b\"");
        assert_eq!(csv_field("say \"hi\""), "\"say \"\"hi\"\"\"");
    }

    #[test]
    fn exports_have_header_and_rows() {
        let r = OwnedReward { name: "Cap, red".into(), image: String::new(), count: 2, last: None, game: "Tarkov".into(), key: String::new() };
        let csv = inventory_csv(&[&r]);
        assert_eq!(csv, "name,game,count,last_awarded\n\"Cap, red\",Tarkov,2,\n");
        assert!(inventory_json(&[&r]).contains("\"count\": 2"));
    }
}

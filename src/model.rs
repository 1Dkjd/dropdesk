//! Campaign data, parsed from Twitch/catalogue JSON, and the pure rules about what can be earned.
//! Campaign and drop semantics. Nothing here reads the clock.

use crate::consts::SPECIAL_GAME_IDS;
use chrono::{DateTime, Duration, Utc};
use serde_json::Value;
use std::collections::HashMap;

pub type Time = DateTime<Utc>;
/// Twitch allows claiming until 24 h after a campaign ends.
pub const CLAIM_GRACE_HOURS: i64 = 24;

#[derive(Clone, Debug, PartialEq)]
pub struct Game {
    pub id: i64,
    pub name: String,
    pub slug: String,
    /// Box art URL (Twitch CDN only), empty if unknown.
    pub art: String,
}

impl Game {
    pub fn special(&self) -> bool {
        SPECIAL_GAME_IDS.contains(&self.id)
    }
}

#[derive(Clone, Debug)]
pub struct Reward {
    pub name: String,
    pub kind: String,
    pub image: String,
}

#[derive(Clone, Debug)]
pub struct TimedDrop {
    pub id: String,
    pub name: String,
    pub rewards: Vec<Reward>,
    pub starts: Time,
    pub ends: Time,
    pub required: i64,
    pub current: i64,
    pub claimed: bool,
    pub claim_id: Option<String>,
    pub pre: Vec<String>,
    pub required_subs: i64,
}

impl TimedDrop {
    pub fn reward_names(&self) -> String {
        let names: Vec<&str> = self.rewards.iter().map(|r| r.name.as_str()).collect();
        if names.is_empty() { self.name.clone() } else { names.join(", ") }
    }
}

#[derive(Clone, Debug)]
pub struct Campaign {
    pub id: String,
    pub name: String,
    pub game: Game,
    pub starts: Time,
    pub ends: Time,
    /// None: Twitch hasn't said whether the account is linked to the game.
    pub linked: Option<bool>,
    pub link_url: String,
    pub allowed: Vec<String>,
    pub drops: Vec<TimedDrop>,
}

#[derive(Clone, Debug)]
pub struct LiveChannel {
    pub id: i64,
    pub login: String,
    pub game_id: Option<i64>,
    pub viewers: i64,
    pub broadcast_id: String,
    pub game_name: String,
    /// When the stream went live, if the answer said.
    pub started: Option<DateTime<Utc>>,
}

pub fn game_slug(name: &str) -> String {
    let lower: String = name.to_lowercase().chars().filter(|c| *c != '\'').collect();
    let mut out = String::new();
    let mut dash = false;
    for ch in lower.chars() {
        if ch.is_alphanumeric() || ch == '_' {
            out.push(ch);
            dash = false;
        } else if !dash {
            out.push('-');
            dash = true;
        }
    }
    out.trim_matches('-').to_string()
}

// ---------------------------------------------------------------- parsing

pub fn ts(v: &Value) -> Option<Time> {
    DateTime::parse_from_rfc3339(v.as_str()?).ok().map(|d| d.with_timezone(&Utc))
}

fn int(v: &Value) -> Option<i64> {
    v.as_i64().or_else(|| v.as_str().and_then(|s| s.parse().ok()))
}

fn text(v: &Value) -> String {
    v.as_str().unwrap_or("").trim().to_string()
}

/// Benefit id -> when it was last awarded (the account's claimed list).
pub fn claimed_benefits(inventory: &Value) -> HashMap<String, Time> {
    let mut out = HashMap::new();
    let drops = &inventory["data"]["currentUser"]["inventory"]["gameEventDrops"];
    for b in drops.as_array().into_iter().flatten() {
        if let (Some(id), Some(t)) = (b["id"].as_str(), ts(&b["lastAwardedAt"])) {
            out.insert(id.to_string(), t);
        }
    }
    out
}

/// Campaign id -> raw record, for campaigns the account has progress in.
/// Every reward the account has earned, newest first.
pub fn owned_rewards(inventory: &Value) -> Vec<crate::state::OwnedReward> {
    let list = &inventory["data"]["currentUser"]["inventory"]["gameEventDrops"];
    let mut out: Vec<crate::state::OwnedReward> = list
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|b| {
            let name = b["name"].as_str()?.trim().to_string();
            Some(crate::state::OwnedReward {
                key: name.to_lowercase(),
                name,
                image: b["imageURL"].as_str().unwrap_or("").to_string(),
                count: b["totalCount"].as_u64().unwrap_or(1).max(1) as u32,
                last: ts(&b["lastAwardedAt"]),
                game: String::new(),
                campaign: String::new(),
                drop_id: String::new(),
            })
        })
        .collect();
    out.sort_by(|a, b| b.last.cmp(&a.last));
    out
}

pub fn inventory_campaigns(inventory: &Value) -> HashMap<String, Value> {
    let list = &inventory["data"]["currentUser"]["inventory"]["dropCampaignsInProgress"];
    list.as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| Some((c["id"].as_str()?.to_string(), c.clone())))
        .collect()
}

/// Recursive merge; `primary` wins wherever both have a non-object value (lists included).
pub fn merge(primary: &Value, secondary: &Value) -> Value {
    match (primary, secondary) {
        (Value::Object(a), Value::Object(b)) => {
            let mut out = a.clone();
            for (k, v) in b {
                let merged = match a.get(k) {
                    Some(av) => merge(av, v),
                    None => v.clone(),
                };
                out.insert(k.clone(), merged);
            }
            Value::Object(out)
        }
        _ => primary.clone(),
    }
}

/// Only Twitch's own CDN, so the app never fetches from a third-party host.
fn image_url(v: &Value) -> String {
    v.as_str().filter(|u| u.starts_with("https://static-cdn.jtvnw.net/")).unwrap_or("").to_string()
}

fn parse_game(g: &Value) -> Option<Game> {
    let id = int(&g["id"])?;
    let name = g["displayName"].as_str().or_else(|| g["name"].as_str())?.to_string();
    let slug = g["slug"].as_str().map(String::from).unwrap_or_else(|| game_slug(&name));
    let art = image_url(&g["boxArtURL"]);
    Some(Game { id, name, slug, art })
}

fn parse_drop(d: &Value, claimed: &HashMap<String, Time>) -> Option<TimedDrop> {
    let rewards: Vec<Reward> = d["benefitEdges"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| {
            let b = &e["benefit"];
            Some(Reward { name: text(&b["name"]), kind: b["distributionType"].as_str().unwrap_or("UNKNOWN").to_string(), image: image_url(&b["imageAssetURL"]) })
                .filter(|_| b.is_object())
        })
        .collect();
    let benefit_ids: Vec<&str> = d["benefitEdges"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| e["benefit"]["id"].as_str())
        .collect();
    let (starts, ends) = (ts(&d["startAt"])?, ts(&d["endAt"])?);
    let required = int(&d["requiredMinutesWatched"])?;
    let me = &d["self"];
    let (is_claimed, claim_id, mut current) = if me.is_object() {
        (
            me["isClaimed"].as_bool().unwrap_or(false),
            me["dropInstanceID"].as_str().map(String::from),
            me["currentMinutesWatched"].as_i64().unwrap_or(0),
        )
    } else {
        let stamps: Vec<Time> = benefit_ids.iter().filter_map(|i| claimed.get(*i).copied()).collect();
        (!stamps.is_empty() && stamps.iter().all(|s| starts <= *s && *s < ends), None, 0)
    };
    if is_claimed {
        current = required;
    }
    Some(TimedDrop {
        id: d["id"].as_str()?.to_string(),
        name: text(&d["name"]),
        rewards,
        starts,
        ends,
        required,
        current,
        claimed: is_claimed,
        claim_id,
        pre: d["preconditionDrops"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|p| p["id"].as_str().map(String::from))
            .collect(),
        required_subs: int(&d["requiredSubs"]).unwrap_or(0),
    })
}

pub fn to_campaign(raw: &Value, claimed: &HashMap<String, Time>) -> Option<Campaign> {
    if raw["game"].is_null() || raw.get("timeBasedDrops").is_none() {
        return None;
    }
    let allow = &raw["allow"];
    let allowed = if allow["isEnabled"].as_bool().unwrap_or(true) {
        allow["channels"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|c| c["name"].as_str().map(|s| s.to_lowercase()))
            .collect()
    } else {
        Vec::new()
    };
    let drops = raw["timeBasedDrops"].as_array()?.iter().filter_map(|d| parse_drop(d, claimed)).collect();
    Some(Campaign {
        id: raw["id"].as_str()?.to_string(),
        name: text(&raw["name"]),
        game: parse_game(&raw["game"])?,
        starts: ts(&raw["startAt"])?,
        ends: ts(&raw["endAt"])?,
        linked: raw["self"]["isAccountConnected"].as_bool(),
        link_url: raw["accountLinkURL"].as_str().filter(|u| u.starts_with("https://")).unwrap_or("").to_string(),
        allowed,
        drops,
    })
}

/// Live channels from a GameDirectory response.
pub fn directory_channels(resp: &Value, game: &Game) -> Vec<LiveChannel> {
    let mut out = Vec::new();
    for edge in resp["data"]["game"]["streams"]["edges"].as_array().into_iter().flatten() {
        let node = &edge["node"];
        let b = &node["broadcaster"];
        let (Some(id), Some(login)) = (int(&b["id"]), b["login"].as_str()) else { continue };
        out.push(LiveChannel {
            id,
            login: login.to_lowercase(),
            game_id: Some(game.id),
            viewers: node["viewersCount"].as_i64().unwrap_or(0),
            broadcast_id: node["id"].as_str().map(String::from).or_else(|| int(&node["id"]).map(|i| i.to_string())).unwrap_or_default(),
            game_name: game.name.clone(),
            started: None,
        });
    }
    out
}

/// A channel from a stream-info response; None when it's offline.
pub fn stream_channel(resp: &Value) -> Option<LiveChannel> {
    let user = &resp["data"]["user"];
    let stream = &user["stream"];
    if !user.is_object() || !stream.is_object() {
        return None;
    }
    let game = &user["broadcastSettings"]["game"];
    Some(LiveChannel {
        id: int(&user["id"])?,
        login: user["login"].as_str()?.to_lowercase(),
        game_id: int(&game["id"]),
        viewers: stream["viewersCount"].as_i64().unwrap_or(0),
        broadcast_id: stream["id"].as_str().map(String::from).or_else(|| int(&stream["id"]).map(|i| i.to_string()))?,
        game_name: game["displayName"].as_str().or_else(|| game["name"].as_str()).unwrap_or("").to_string(),
        started: ts(&stream["createdAt"]),
    })
}

/// (drop id, minutes watched) from a CurrentDrop response.
pub fn current_drop(resp: &Value) -> Option<(String, i64)> {
    let cur = &resp["data"]["currentUser"]["dropCurrentSession"];
    Some((cur["dropID"].as_str()?.to_string(), cur["currentMinutesWatched"].as_i64()?))
}

// ---------------------------------------------------------------- rules

impl Campaign {
    pub fn drop(&self, id: &str) -> Option<&TimedDrop> {
        self.drops.iter().find(|d| d.id == id)
    }

    pub fn active(&self, now: Time) -> bool {
        self.starts <= now && now < self.ends
    }

    pub fn has_badge_or_emote(&self) -> bool {
        self.drops.iter().flat_map(|d| &d.rewards).any(|r| r.kind == "BADGE" || r.kind == "EMOTE")
    }

    fn in_chain(&self, drop_id: &str) -> bool {
        self.drops.iter().any(|d| !d.claimed && d.pre.iter().any(|p| p == drop_id))
    }

    fn preconditions_met(&self, d: &TimedDrop) -> bool {
        d.pre.iter().all(|p| self.drop(p).is_some_and(|p| p.claimed))
    }

    pub fn drop_earnable_now(&self, d: &TimedDrop, now: Time) -> bool {
        !d.claimed
            && d.required > 0
            && d.required_subs == 0
            && (!d.rewards.is_empty() || self.in_chain(&d.id))
            && d.current < d.required
            && self.preconditions_met(d)
            && d.starts <= now
            && now < d.ends
    }

    /// The drop to work on: the earnable one with the fewest minutes left.
    pub fn next_drop(&self, now: Time) -> Option<&TimedDrop> {
        self.drops.iter().filter(|d| self.drop_earnable_now(d, now)).min_by_key(|d| (d.required - d.current, d.ends))
    }

    pub fn claimable(&self, d: &TimedDrop, now: Time) -> bool {
        d.claim_id.is_some() && !d.claimed && now < self.ends + Duration::hours(CLAIM_GRACE_HOURS)
    }

    pub fn qualifies(&self, ch: &LiveChannel) -> bool {
        if !self.allowed.is_empty() && !self.allowed.iter().any(|l| *l == ch.login) {
            return false;
        }
        self.game.special() || ch.game_id == Some(self.game.id)
    }
}

// ---------------------------------------------------------------- planning

use crate::store::Settings;

pub fn priority_rank(s: &Settings, game: &str) -> Option<usize> {
    let g = game.to_lowercase();
    s.priority.iter().position(|n| n.to_lowercase() == g)
}

/// Mining rank of a campaign, lower first: 0 for an Auto game the expiring-soon guardrail boosts, then the
/// priority list in order, then everything else (`usize::MAX`).
pub fn rank_of(s: &Settings, c: &Campaign, now: Time) -> usize {
    match priority_rank(s, &c.game.name) {
        Some(r) => r + 1,
        None if s.boost_hours > 0 && c.ends - now <= Duration::hours(s.boost_hours as i64) => 0,
        None => usize::MAX,
    }
}

/// Eligible campaigns in mining order: games on the priority list first (in list order), then everything
/// else, campaigns the account is known to be linked to before unknown ones, soonest-ending first.
pub fn order<'a>(
    campaigns: &'a [Campaign],
    s: &Settings,
    now: Time,
    blocked: &dyn Fn(&str) -> bool,
) -> Vec<&'a Campaign> {
    let linked_games: Vec<i64> = campaigns.iter().filter(|c| c.linked == Some(true)).map(|c| c.game.id).collect();
    let mut v: Vec<&Campaign> = campaigns
        .iter()
        .filter(|c| c.active(now))
        .filter(|c| c.drops.iter().any(|d| c.drop_earnable_now(d, now)))
        .filter(|c| if c.has_badge_or_emote() { s.mine_badges } else { c.linked != Some(false) })
        .filter(|c| !blocked(&c.id))
        .filter(|c| !s.never.iter().any(|g| g.eq_ignore_ascii_case(&c.game.name)))
        .filter(|c| !s.campaign_skipped(&c.id))
        .collect();
    v.sort_by_key(|c| {
        let rank = rank_of(s, c, now);
        let link = if c.linked == Some(true) || c.has_badge_or_emote() || linked_games.contains(&c.game.id) { 0 } else { 1 };
        (rank, link, c.ends, c.id.clone())
    });
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn raw_campaign(id: &str, game: &str, game_id: &str, ends: &str, minutes: i64) -> Value {
        json!({
            "id": id, "name": format!("{game} camp"), "startAt": "2020-01-01T00:00:00Z", "endAt": ends,
            "status": "ACTIVE",
            "game": {"id": game_id, "displayName": game, "slug": game_slug(game)},
            "allow": {"isEnabled": true, "channels": null},
            "timeBasedDrops": [{
                "id": format!("{id}-d1"), "name": "Drop one", "startAt": "2020-01-01T00:00:00Z", "endAt": ends,
                "requiredMinutesWatched": minutes, "preconditionDrops": [], "requiredSubs": 0,
                "benefitEdges": [{"benefit": {"id": format!("{id}-b1"), "name": "Cool Hat", "distributionType": "DIRECT_ENTITLEMENT"}}]
            }]
        })
    }

    fn parse(v: &Value) -> Campaign {
        to_campaign(v, &HashMap::new()).expect("campaign parses")
    }

    #[test]
    fn slug_matches_rule() {
        assert_eq!(game_slug("Marvel's Spider-Man"), "marvels-spider-man");
        assert_eq!(game_slug("  Rust "), "rust");
        assert_eq!(game_slug("Tom Clancy's Rainbow Six® Siege"), "tom-clancys-rainbow-six-siege");
    }

    #[test]
    fn parses_campaign_and_earnable_drop() {
        let c = parse(&raw_campaign("c1", "Rust", "263490", "2099-01-01T00:00:00Z", 60));
        assert_eq!(c.game.name, "Rust");
        assert_eq!(c.linked, None);
        let now = Utc::now();
        let d = c.next_drop(now).expect("earnable");
        assert_eq!(d.reward_names(), "Cool Hat");
        assert_eq!(d.required, 60);
    }

    #[test]
    fn inventory_self_wins_over_catalogue() {
        let cat = raw_campaign("c1", "Rust", "263490", "2099-01-01T00:00:00Z", 60);
        let mut inv = cat.clone();
        inv["timeBasedDrops"][0]["self"] = json!({"isClaimed": false, "currentMinutesWatched": 25, "dropInstanceID": null});
        inv["self"] = json!({"isAccountConnected": true});
        let merged = merge(&inv, &cat);
        let c = parse(&merged);
        assert_eq!(c.linked, Some(true));
        assert_eq!(c.drops[0].current, 25);
        assert_eq!(c.next_drop(Utc::now()).unwrap().required - 25, 35);
    }

    #[test]
    fn claimed_drop_is_not_earnable_and_full_drop_is_claimable() {
        let mut raw = raw_campaign("c1", "Rust", "263490", "2099-01-01T00:00:00Z", 60);
        raw["timeBasedDrops"][0]["self"] = json!({"isClaimed": false, "currentMinutesWatched": 60, "dropInstanceID": "inst-1"});
        let c = parse(&raw);
        let now = Utc::now();
        assert!(c.next_drop(now).is_none(), "full minutes: nothing more to watch");
        assert!(c.claimable(&c.drops[0], now));
        raw["timeBasedDrops"][0]["self"] = json!({"isClaimed": true, "currentMinutesWatched": 60, "dropInstanceID": "inst-1"});
        let c = parse(&raw);
        assert!(!c.claimable(&c.drops[0], now));
        assert_eq!(c.drops[0].current, 60);
    }

    #[test]
    fn precondition_chain_blocks_second_drop() {
        let mut raw = raw_campaign("c1", "Rust", "263490", "2099-01-01T00:00:00Z", 30);
        let mut second = raw["timeBasedDrops"][0].clone();
        second["id"] = json!("c1-d2");
        second["preconditionDrops"] = json!([{"id": "c1-d1"}]);
        raw["timeBasedDrops"].as_array_mut().unwrap().push(second);
        let c = parse(&raw);
        let now = Utc::now();
        assert_eq!(c.next_drop(now).unwrap().id, "c1-d1");
        raw["timeBasedDrops"][0]["self"] = json!({"isClaimed": true, "currentMinutesWatched": 30});
        let c = parse(&raw);
        assert_eq!(c.next_drop(now).unwrap().id, "c1-d2");
    }

    #[test]
    fn priority_games_come_first_then_soonest_ending() {
        let cs = vec![
            parse(&raw_campaign("a", "Alpha", "1", "2099-03-01T00:00:00Z", 60)),
            parse(&raw_campaign("b", "Beta", "2", "2099-01-01T00:00:00Z", 60)),
            parse(&raw_campaign("c", "Gamma", "3", "2099-06-01T00:00:00Z", 60)),
            parse(&raw_campaign("d", "Delta", "4", "2099-02-01T00:00:00Z", 60)),
        ];
        let s = Settings { priority: vec!["gamma".into(), "Alpha".into()], ..Default::default() };
        let got: Vec<&str> = order(&cs, &s, Utc::now(), &|_| false).iter().map(|c| c.id.as_str()).collect();
        // priority list order (Gamma, Alpha), then the rest by end date (Beta, Delta)
        assert_eq!(got, ["c", "a", "b", "d"]);
        let got: Vec<&str> = order(&cs, &s, Utc::now(), &|id| id == "c").iter().map(|c| c.id.as_str()).collect();
        assert_eq!(got, ["a", "b", "d"]);
        let s = Settings { never: vec!["BETA".into()], ..s };
        let got: Vec<&str> = order(&cs, &s, Utc::now(), &|_| false).iter().map(|c| c.id.as_str()).collect();
        assert_eq!(got, ["c", "a", "d"]);
    }

    #[test]
    fn a_skipped_campaign_leaves_its_game_alone() {
        let cs = vec![
            parse(&raw_campaign("a1", "Alpha", "1", "2099-03-01T00:00:00Z", 60)),
            parse(&raw_campaign("a2", "Alpha", "1", "2099-04-01T00:00:00Z", 60)),
        ];
        let mut s = Settings::default();
        s.skip_campaigns.push(crate::store::SkippedCampaign { id: "a1".into(), ..Default::default() });
        let got: Vec<&str> = order(&cs, &s, Utc::now(), &|_| false).iter().map(|c| c.id.as_str()).collect();
        assert_eq!(got, ["a2"]);
        // an old settings.json without the new fields still loads
        let old: Settings = serde_json::from_str(r#"{"priority":["X"],"refresh_minutes":7}"#).unwrap();
        assert!(old.skip_campaigns.is_empty() && old.game_notes.is_empty() && old.refresh_minutes == 7);
    }

    #[test]
    fn notes_are_trimmed_capped_and_removable() {
        let mut s = Settings::default();
        s.set_note("Tarkov", "  region locked  ");
        assert_eq!(s.note_for("tarkov"), "region locked");
        s.set_note("Tarkov", &"x".repeat(500));
        assert_eq!(s.note_for("TARKOV").chars().count(), 120);
        s.set_note("Tarkov", "   ");
        assert_eq!(s.note_for("Tarkov"), "");
    }

    #[test]
    fn expiring_auto_game_is_boosted_but_never_is_not() {
        let cs = vec![
            parse(&raw_campaign("a", "Alpha", "1", "2099-03-01T00:00:00Z", 60)),
            parse(&raw_campaign("d", "Delta", "4", "2099-02-01T00:00:00Z", 60)),
            parse(&raw_campaign("e", "Eps", "6", "2099-02-01T10:00:00Z", 60)),
        ];
        let now = chrono::DateTime::parse_from_rfc3339("2099-01-31T12:00:00Z").unwrap().with_timezone(&Utc);
        let ids = |s: &Settings| order(&cs, s, now, &|_| false).iter().map(|c| c.id.clone()).collect::<Vec<_>>();
        let mut s = Settings { priority: vec!["Alpha".into()], ..Default::default() };
        assert_eq!(ids(&s), ["a", "d", "e"]); // boost off
        s.boost_hours = 24;
        assert_eq!(ids(&s), ["d", "e", "a"]); // both expiring Auto games jump the priority game, soonest first
        s.never = vec!["delta".into()];
        assert_eq!(ids(&s), ["e", "a"]); // Never still wins
    }

    #[test]
    fn badges_are_opt_in_and_unlinked_are_skipped() {
        let mut badge = raw_campaign("b", "Beta", "2", "2099-01-01T00:00:00Z", 60);
        badge["timeBasedDrops"][0]["benefitEdges"][0]["benefit"]["distributionType"] = json!("BADGE");
        let mut unlinked = raw_campaign("u", "Unl", "5", "2099-01-01T00:00:00Z", 60);
        unlinked["self"] = json!({"isAccountConnected": false});
        let cs = vec![parse(&badge), parse(&unlinked), parse(&raw_campaign("a", "Alpha", "1", "2099-03-01T00:00:00Z", 60))];
        let mut s = Settings::default();
        let ids = |s: &Settings| order(&cs, s, Utc::now(), &|_| false).iter().map(|c| c.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(&s), ["a"]);
        s.mine_badges = true;
        assert_eq!(ids(&s), ["b", "a"]);
    }

    #[test]
    fn allowed_channels_restrict_qualification() {
        let mut raw = raw_campaign("c1", "Rust", "263490", "2099-01-01T00:00:00Z", 60);
        raw["allow"] = json!({"isEnabled": true, "channels": [{"name": "Streamer1"}]});
        let c = parse(&raw);
        let ch = |login: &str, game: i64| LiveChannel { id: 1, login: login.into(), game_id: Some(game), viewers: 1, broadcast_id: "b".into(), game_name: "".into(), started: None };
        assert!(c.qualifies(&ch("streamer1", 263490)));
        assert!(!c.qualifies(&ch("other", 263490)));
        assert!(!c.qualifies(&ch("streamer1", 1)));
    }

    #[test]
    fn parses_directory_and_stream_info() {
        let g = Game { id: 7, name: "Rust".into(), slug: "rust".into(), art: String::new() };
        let resp = json!({"data": {"game": {"streams": {"edges": [
            {"node": {"id": "99", "viewersCount": 120, "broadcaster": {"id": "5", "login": "BigStreamer"}}},
            {"node": {"id": "98", "viewersCount": 3, "broadcaster": null}}
        ]}}}});
        let ch = directory_channels(&resp, &g);
        assert_eq!(ch.len(), 1);
        assert_eq!((ch[0].login.as_str(), ch[0].id, ch[0].viewers), ("bigstreamer", 5, 120));
        let info = json!({"data": {"user": {"id": "5", "login": "x", "stream": {"id": "123", "viewersCount": 9}, "broadcastSettings": {"game": {"id": "7", "displayName": "Rust"}}}}});
        let c = stream_channel(&info).unwrap();
        assert_eq!((c.game_id, c.broadcast_id.as_str()), (Some(7), "123"));
        assert!(stream_channel(&json!({"data": {"user": {"id": "5", "login": "x", "stream": null}}})).is_none());
    }

    #[test]
    fn current_drop_parses() {
        let r = json!({"data": {"currentUser": {"dropCurrentSession": {"dropID": "d1", "currentMinutesWatched": 12}}}});
        assert_eq!(current_drop(&r), Some(("d1".to_string(), 12)));
        assert_eq!(current_drop(&json!({"data": {"currentUser": {"dropCurrentSession": null}}})), None);
    }
}

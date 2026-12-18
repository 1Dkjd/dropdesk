//! State shared between the miner thread (writes) and the UI (reads).

use crate::store::HistoryEntry;
use chrono::{DateTime, Utc};

#[derive(Clone, Default, PartialEq)]
pub enum Phase {
    #[default]
    SignedOut,
    /// Signed in, nothing being watched right now (looking, waiting, or nothing to earn).
    Idle,
    Mining,
    Paused,
}

#[derive(Clone, Default)]
pub enum LoginUi {
    #[default]
    None,
    Starting,
    Code { code: String, url: String, expires: DateTime<Utc> },
    Failed(String),
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Level {
    Info,
    Claim,
    Warn,
    Error,
}

#[derive(Clone)]
pub struct LogEntry {
    pub at: DateTime<Utc>,
    pub level: Level,
    pub text: String,
}

pub const LOG_MAX: usize = 300;

#[derive(Clone)]
pub struct NowMining {
    pub game: String,
    pub art: String,
    pub reward_img: String,
    pub campaign: String,
    pub drop_name: String,
    pub reward: String,
    pub channel: String,
    pub minutes: i64,
    pub required: i64,
    /// Which drop of the campaign this is (1-based) and how many it has.
    pub drop_no: usize,
    pub drop_total: usize,
    pub campaign_ends: Option<DateTime<Utc>>,
    /// Viewers of the channel at the last check, and when its stream started (when Twitch said).
    pub viewers: i64,
    pub since: Option<DateTime<Utc>>,
    /// Why the channel last changed ("x went offline (3:05 PM)"); empty until it does.
    pub switch_note: String,
}

#[derive(Clone)]
pub struct QueueItem {
    /// Campaign id (what "Mine now" refers to).
    pub id: String,
    pub game: String,
    pub art: String,
    pub campaign: String,
    pub ends: DateTime<Utc>,
    /// Nobody qualifying is live right now.
    pub waiting: bool,
}

#[derive(Clone)]
pub struct SkippedItem {
    pub game: String,
    pub campaign: String,
    pub reason: String,
    pub link_url: String,
}

/// One timed drop of a campaign, for the timeline drawer and per-game progress.
#[derive(Clone)]
pub struct DropInfo {
    pub name: String,
    pub reward: String,
    pub required: i64,
    pub current: i64,
    pub claimed: bool,
}

/// An active campaign, as shown in the Games tab and the timeline drawer.
#[derive(Clone)]
pub struct CampaignInfo {
    /// Twitch's campaign id (what a per-campaign rule or "Mine now" refers to).
    pub id: String,
    pub game: String,
    pub name: String,
    pub starts: DateTime<Utc>,
    pub ends: DateTime<Utc>,
    pub linked: Option<bool>,
    /// Where to connect the game account (empty when Twitch gave none).
    pub link_url: String,
    /// 0 = any channel streaming the game counts.
    pub channels: usize,
    pub badge: bool,
    pub drops: Vec<DropInfo>,
}

#[derive(Clone)]
pub struct GameInfo {
    pub name: String,
    pub art: String,
}

/// One reward the account owns (Twitch's inventory, not only what this app claimed).
pub struct OwnedReward {
    pub name: String,
    pub image: String,
    pub count: u32,
    pub last: Option<DateTime<Utc>>,
    /// Empty when no campaign we know of has this reward.
    pub game: String,
    /// Lower-cased name, (plus game) so searching doesn't allocate per row per frame.
    pub key: String,
    /// Filled when a campaign we know of carries this reward's picture; empty otherwise.
    pub campaign: String,
    pub drop_id: String,
}

/// What this run has done, for the summary shown on pause.
#[derive(Clone, Default, PartialEq, Debug)]
pub struct SessionInfo {
    pub claimed: u32,
    pub watch_secs: u64,
    /// Campaigns set aside by the miner (no progress, not linked) during this run.
    pub set_aside: u32,
}

#[derive(Clone, Default)]
pub struct Shared {
    /// Newest first. Shared by `Arc` so the per-frame clone of `Shared` stays cheap.
    pub owned: std::sync::Arc<Vec<OwnedReward>>,
    /// `stats::reward_key` of the rewards the latest sync that found any added.
    pub new_rewards: std::sync::Arc<std::collections::HashSet<String>>,
    pub session: SessionInfo,
    pub phase: Phase,
    pub user: Option<String>,
    pub login: LoginUi,
    pub message: String,
    pub now: Option<NowMining>,
    pub queue: Vec<QueueItem>,
    pub skipped: Vec<SkippedItem>,
    /// Games that have a live campaign, for the priority picker.
    pub games: Vec<GameInfo>,
    /// Active campaigns (shared by `Arc` like `owned`).
    pub campaigns: std::sync::Arc<Vec<CampaignInfo>>,
    /// When the campaign list was last re-read.
    pub synced: Option<DateTime<Utc>>,
    pub history: Vec<HistoryEntry>,
    /// Newest first.
    pub log: Vec<LogEntry>,
    /// A problem worth a banner (Twitch not answering, integrity check). Cleared when mining resumes.
    pub problem: Option<String>,
    pub started: Option<DateTime<Utc>>,
    /// Set while a timed pause (1 h, until tomorrow) is running.
    pub paused_until: Option<DateTime<Utc>>,
    /// Twitch rejected the login (as opposed to the user logging out).
    pub auth_expired: bool,
    /// Finished drops Twitch hasn't offered a claim for yet: "reward (game)". The miner keeps retrying.
    pub awaiting: Vec<String>,
    /// Result of the last "Backfill game names".
    pub backfill_note: String,
    /// A newer build than this one, when the update check found one.
    pub update: Option<UpdateInfo>,
    /// Result of the last update check ("Up to date", "Couldn't reach ...").
    pub update_note: String,
    /// Progress of an install ("Downloading...", "Installed, restart to use it", "Update failed: ...").
    pub update_stage: String,
    /// A new exe has been put in place; it runs after a restart.
    pub update_ready: bool,
}

#[derive(Clone, Default)]
pub struct UpdateInfo {
    pub version: String,
    pub url: String,
    pub notes: String,
    /// The release's exe and its checksum, when it has both.
    pub asset: Option<crate::rules::Asset>,
}

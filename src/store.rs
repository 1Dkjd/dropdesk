//! Files under %APPDATA%\DropDesk: session.json, settings.json, history.json, catalog.json.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::collections::HashMap;
use std::path::PathBuf;

pub fn dir() -> PathBuf {
    let base = std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
    let d = base.join("DropDesk");
    let _ = std::fs::create_dir_all(&d);
    d
}

/// Which live channel to move to when there is a choice.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ChannelPref {
    #[default]
    Highest,
    Lowest,
}

/// What a left click on the tray icon does.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum TrayClick {
    #[default]
    Open,
    Compact,
    Pause,
}

/// Per-game rules, keyed by lower-case game name in `Settings::game_rules`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct GameRule {
    /// After a drop of this game completes, move to another game instead of starting its next drop.
    pub stop_after_drop: bool,
    /// Only mine this game between `from` and `to` (local hours, 0-23).
    pub window: bool,
    pub from: u8,
    pub to: u8,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Settings {
    /// Game names, highest priority first.
    pub priority: Vec<String>,
    /// Badge and emote campaigns are opt-in.
    pub mine_badges: bool,
    /// Games never to mine.
    pub never: Vec<String>,
    /// Closing the window quits instead of hiding to the tray.
    pub quit_on_close: bool,
    /// Minutes between campaign re-reads.
    pub refresh_minutes: u32,
    /// An Auto game whose campaign ends within this many hours is mined before the priority list. 0 = off.
    /// Never still wins.
    pub boost_hours: u32,
    /// Windows toast when a drop is claimed.
    pub notify_claim: bool,
    /// Windows toast when Twitch rejects the login or asks for an integrity check.
    pub notify_error: bool,
    /// Stop mining while the PC runs on battery.
    pub pause_on_battery: bool,
    /// Which channel to move to when the streamer stops playing the game: most or fewest viewers.
    pub channel_pref: ChannelPref,
    /// Discord or Slack-style webhook for phone alerts. Treated as a secret: never logged or exported.
    pub webhook_url: String,
    pub hook_claim: bool,
    pub hook_expiring: bool,
    /// Alert when a campaign you could mine ends within this many hours.
    pub hook_expiring_hours: u32,
    pub hook_auth: bool,
    /// Ctrl+Alt+P pauses or resumes, Ctrl+Alt+C toggles the compact window, from anywhere.
    pub hotkeys: bool,
    pub tray_click: TrayClick,
    pub game_rules: HashMap<String, GameRule>,
    /// Look for a newer build once a day (needs the update address to be reachable).
    pub check_updates: bool,
    /// Where "latest release" is read from (GitHub API address).
    pub update_url: String,
    /// Download and install a newer build by itself (it starts running after the next restart).
    pub auto_update: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            priority: Vec::new(),
            mine_badges: false,
            never: Vec::new(),
            quit_on_close: false,
            refresh_minutes: 5,
            boost_hours: 0,
            notify_claim: true,
            notify_error: true,
            pause_on_battery: false,
            channel_pref: ChannelPref::Highest,
            webhook_url: String::new(),
            hook_claim: true,
            hook_expiring: true,
            hook_expiring_hours: 6,
            hook_auth: true,
            hotkeys: false,
            tray_click: TrayClick::Open,
            game_rules: HashMap::new(),
            check_updates: true,
            update_url: String::new(),
            auto_update: true,
        }
    }
}

impl Settings {
    pub fn rule_for(&self, game: &str) -> GameRule {
        self.game_rules.get(&game.to_lowercase()).cloned().unwrap_or_default()
    }

    /// False during a game's off hours (`hour` is the local hour, 0-23).
    pub fn game_allowed_at(&self, game: &str, hour: u32) -> bool {
        let r = self.rule_for(game);
        !r.window || crate::rules::in_window(hour, r.from, r.to)
    }

    pub fn webhook_ready(&self) -> bool {
        crate::rules::valid_webhook(&self.webhook_url)
    }

    pub fn refresh_every(&self) -> std::time::Duration {
        std::time::Duration::from_secs(self.refresh_minutes.clamp(2, 60) as u64 * 60)
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Session {
    pub access_token: String,
    pub user_id: i64,
    pub login: String,
    pub device_id: String,
    pub client_id: String,
    pub session_id: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct HistoryEntry {
    pub at: DateTime<Utc>,
    pub game: String,
    pub campaign: String,
    pub drop_name: String,
    pub rewards: String,
    #[serde(default)]
    pub image: String,
    /// Minutes of watching the drop needed (for the average time to claim); 0 on old entries.
    #[serde(default)]
    pub minutes: i64,
}

pub const HISTORY_MAX: usize = 500;

pub fn load<T: DeserializeOwned>(name: &str) -> Option<T> {
    let text = std::fs::read_to_string(dir().join(name)).ok()?;
    serde_json::from_str(&text).ok()
}

pub fn save<T: Serialize>(name: &str, value: &T) {
    let d = dir();
    let tmp = d.join(format!("{name}.tmp"));
    if let Ok(text) = serde_json::to_string_pretty(value) {
        if std::fs::write(&tmp, text).is_ok() {
            let _ = std::fs::rename(&tmp, d.join(name));
        }
    }
}

pub fn remove(name: &str) {
    let _ = std::fs::remove_file(dir().join(name));
}

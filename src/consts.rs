//! Twitch protocol constants (client ids, GQL hashes). Update the hashes here only.

pub struct ClientInfo {
    pub url: &'static str,
    pub id: &'static str,
    pub ua: &'static str,
}

/// Used only to read the channel page (spade URL).
pub const ANDROID_APP: ClientInfo = ClientInfo {
    url: "https://www.twitch.tv",
    id: "kd1unb4b3q4t58fwlpcbzcbnm76a8fp",
    ua: "Dalvik/2.1.0 (Linux; U; Android 16; SM-S911B Build/TP1A.220624.014) tv.twitch.android.app/25.3.0/2503006",
};

/// Twitch's own TV app. Its device-code login works and its token earns watch minutes. Because it is a
/// first-party client Twitch sends no integrity challenge to it, so no
/// `Client-Integrity` token is needed. Twitch hides the campaign list from it, so campaigns come from the
/// public catalogue (see catalog.rs).
pub const SMARTBOX: ClientInfo = ClientInfo {
    url: "https://android.tv.twitch.tv",
    id: "ue6666qo983tsx6so1t0vnawi233wa",
    ua: "Mozilla/5.0 (Linux; Android 7.1; Smart Box C1) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/153.0.0.0 Safari/537.36",
};

/// Where the update check reads the latest release from.
pub const UPDATE_URL: &str = "https://api.github.com/repos/1Dkjd/dropdesk/releases/latest";
/// The release file that replaces the exe.
pub const UPDATE_ASSET: &str = "dropdesk.exe";

pub const GQL_URL: &str = "https://gql.twitch.tv/gql";
pub const DEVICE_URL: &str = "https://id.twitch.tv/oauth2/device";
pub const TOKEN_URL: &str = "https://id.twitch.tv/oauth2/token";
pub const VALIDATE_URL: &str = "https://id.twitch.tv/oauth2/validate";
pub const USHER: &str = "https://usher.ttvnw.net/api/channel/hls";
pub const CATALOG_URL: &str = "https://twitch-drops-api.sunkwi.com/v2/drops";

pub const DEVICE_GRANT: &str = "urn:ietf:params:oauth:grant-type:device_code";
/// Seconds between spade minute-watched events.
pub const WATCH_INTERVAL: u64 = 59;
/// Seconds between simulated playback polls.
pub const PLAY_INTERVAL: u64 = 10;
/// Games whose campaigns can be earned on any channel.
pub const SPECIAL_GAME_IDS: [i64; 2] = [509663, 509672];

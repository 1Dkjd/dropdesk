//! The miner thread: signs in, keeps the campaign list fresh, picks what to watch, simulates playback,
//! tracks progress and claims finished drops. One blocking thread; nothing runs while paused or signed out.

use crate::auth::{self, Poll};
use crate::catalog::Catalog;
use crate::consts::PLAY_INTERVAL;
use crate::gql::{self, Error, Gql};
use crate::http::Http;
use crate::model::{self, Campaign, LiveChannel, Time, TimedDrop};
use crate::state::*;
use crate::stats;
use crate::store::{self, HISTORY_MAX, HistoryEntry, OwnedSnapshot, Session, Settings};
use crate::watch::Watcher;
use crate::rules::{self, Snooze, Verdict};
use chrono::{Timelike, Utc};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub enum Cmd {
    Login,
    CancelLogin,
    Logout,
    /// Re-read the campaign list and re-pick what to watch now.
    SyncNow,
    SetPaused(bool),
    /// Pause when running, resume when paused (tray menu).
    TogglePause,
    /// Pause for a while (1 h, 3 h, until tomorrow morning); mining resumes by itself.
    Snooze(Snooze),
    /// Send a test message to the webhook.
    TestWebhook,
    /// Start mining this campaign right now, ahead of the normal order, and keep at it until it is done.
    MineNow(String),
    /// Match rewards with an unknown game to games from every campaign we know of.
    Backfill,
    /// Ask the update address for the latest release now.
    CheckUpdate,
    /// Download the newer build and put it in place of the exe (takes effect after a restart).
    InstallUpdate,
    /// Forget the saved campaign catalogue and link answers, then sync.
    ResetCache,
    Settings(Settings),
    #[allow(dead_code)]
    Quit,
}

/// Give up waiting for Twitch to offer a claim after this many looks (about three hours at the slowest pace).
const CLAIM_TRIES: u32 = 40;
/// Campaigns whose link status is looked up per sync, so a badge can appear without mining them first.
const HEALTH_BATCH: usize = 10;
/// How long a game stays set aside after "stop after the current drop" (turning the rule off frees it at once).
const STOP_FOR: Duration = Duration::from_secs(12 * 3600);
const STOP_REASON: &str = "Stopped after the finished drop, as set for this game.";
const UPDATE_EVERY: Duration = Duration::from_secs(24 * 3600);
/// Channels per request when scanning an allow-list, and the most channels checked per campaign.
const ALLOW_BATCH: usize = 40;
const ALLOW_MAX: usize = 800;
const NO_LIVE_FOR: Duration = Duration::from_secs(180);
const BAD_CHANNEL_FOR: Duration = Duration::from_secs(600);
const LINK_TTL: Duration = Duration::from_secs(1800);
const STALL_SKIP: Duration = Duration::from_secs(3600);

struct Target {
    campaign_id: String,
    game: String,
    art: String,
    reward_img: String,
    campaign: String,
    channel: LiveChannel,
    drop_id: String,
    drop_name: String,
    reward: String,
    required: i64,
    minutes: i64,
    last_change: Instant,
    last_check: Instant,
    failures: u32,
}

impl Target {
    fn set_drop(&mut self, d: &TimedDrop) {
        self.drop_id = d.id.clone();
        self.drop_name = d.name.clone();
        self.reward = d.reward_names();
        self.reward_img = d.rewards.first().map(|r| r.image.clone()).unwrap_or_default();
        self.required = d.required;
        self.minutes = d.current;
    }
}

struct Blocked {
    until: Instant,
    reason: String,
    game: String,
    campaign: String,
    link_url: String,
}

pub struct Miner {
    shared: Arc<Mutex<Shared>>,
    ctx: eframe::egui::Context,
    rx: Receiver<Cmd>,
    http: Http,
    gql: Option<Gql>,
    settings: Settings,
    paused: bool,
    paused_until: Option<Time>,
    /// Campaign chosen with "Mine now": tried first and kept until it is done, blocked or has nobody live.
    forced: Option<String>,
    /// Campaigns already announced on the webhook as ending soon.
    hooked: HashSet<String>,
    /// When each kind of webhook alert last went out ("claim", "expiring", "auth").
    alert_at: HashMap<&'static str, Instant>,
    /// Why the channel last changed, for the Mining card.
    last_switch: String,
    watch_secs: u64,
    session_claimed: u32,
    session_set_aside: u32,
    last_session_text: String,
    last_update_check: Option<Instant>,
    found_update: Option<UpdateInfo>,
    installed_version: Option<String>,
    quit: bool,
    catalog: Catalog,
    watcher: Watcher,
    campaigns: Vec<Campaign>,
    last_refresh: Option<Instant>,
    next_refresh_in: Duration,
    awaiting_claim_tries: u32,
    replan: bool,
    blocked: HashMap<String, Blocked>,
    no_live: HashMap<String, Instant>,
    bad_channels: HashMap<String, Instant>,
    link_cache: HashMap<String, (Option<bool>, Instant)>,
    claimed_ids: HashSet<String>,
    target: Option<Target>,
    history: Vec<HistoryEntry>,
    last_logged: std::cell::RefCell<Option<String>>,
    battery_held: bool,
}

pub fn spawn(shared: Arc<Mutex<Shared>>, ctx: eframe::egui::Context, settings: Settings) -> Sender<Cmd> {
    let (tx, rx) = channel();
    let history: Vec<HistoryEntry> = store::load("history.json").unwrap_or_default();
    shared.lock().unwrap().history = history.clone();
    std::thread::Builder::new()
        .name("miner".into())
        .spawn(move || {
            let every = settings.refresh_every();
            let mut m = Miner {
                shared,
                ctx,
                rx,
                http: Http::new(),
                gql: None,
                settings,
                paused: false,
                paused_until: None,
                forced: None,
                hooked: HashSet::new(),
                alert_at: HashMap::new(),
                last_switch: String::new(),
                watch_secs: 0,
                session_claimed: 0,
                session_set_aside: 0,
                last_session_text: String::new(),
                last_update_check: None,
                found_update: None,
                installed_version: None,
                quit: false,
                catalog: Catalog::default(),
                watcher: Watcher::default(),
                campaigns: Vec::new(),
                last_refresh: None,
                next_refresh_in: every,
                awaiting_claim_tries: 0,
                replan: true,
                blocked: HashMap::new(),
                no_live: HashMap::new(),
                bad_channels: HashMap::new(),
                link_cache: HashMap::new(),
                claimed_ids: HashSet::new(),
                target: None,
                history,
                last_logged: Default::default(),
                battery_held: false,
            };
            m.run();
        })
        .expect("start miner thread");
    tx
}

impl Miner {
    fn log(&self, level: Level, text: impl Into<String>) {
        let e = LogEntry { at: Utc::now(), level, text: text.into() };
        crate::dlog!("EVENT {:?}: {}", e.level, e.text);
        self.ui(|s| {
            s.log.insert(0, e);
            s.log.truncate(LOG_MAX);
        });
    }

    fn ui(&self, f: impl FnOnce(&mut Shared)) {
        let (kind, text) = {
            let mut s = self.shared.lock().unwrap();
            f(&mut s);
            rules::tray_status(&s, Utc::now())
        };
        // every state change also refreshes the tray icon and hover text (deduplicated, never blocks)
        crate::shell::set_tray(kind, &text);
        self.ctx.request_repaint();
    }

    /// Like `alert`, but at most one of this `kind` per `cool_min` minutes. Returns whether it went out.
    fn alert_kind(&mut self, kind: &'static str, on: bool, cool_min: u32, text: String) -> bool {
        if !on || !self.settings.webhook_ready() || !rules::cooldown_over(self.alert_at.get(kind).map(|t| t.elapsed()), cool_min) {
            return false;
        }
        self.alert_at.insert(kind, Instant::now());
        self.alert(true, text);
        true
    }

    /// Writes the session line for the next start, and the session numbers for the UI, when they changed.
    fn publish_session(&mut self) {
        let text = stats::session_summary(self.session_claimed, self.watch_secs, self.session_set_aside, self.settings.skip_campaigns.len());
        let info = SessionInfo { claimed: self.session_claimed, watch_secs: self.watch_secs, set_aside: self.session_set_aside };
        if text != self.last_session_text {
            let _ = std::fs::write(store::dir().join("last_session.txt"), &text);
            self.last_session_text = text;
        }
        self.ui(|s| s.session = info);
    }

    /// Webhook alert and Windows-toast-free: phone alert through the webhook, when one is set. The address is never logged.
    fn alert(&self, on: bool, text: String) {
        if !on || !self.settings.webhook_ready() {
            return;
        }
        let (http, url) = (self.http.clone(), self.settings.webhook_url.trim().to_string());
        std::thread::spawn(move || {
            let _ = http.post_quiet(&url, &rules::webhook_payload(&text));
        });
    }

    fn run(&mut self) {
        crate::dlog!("=== miner thread started, v{} ===", env!("CARGO_PKG_VERSION"));
        if let Some(s) = store::load::<Session>("session.json") {
            self.sign_in(s);
        }
        while !self.quit {
            if self.paused && self.paused_until.is_some_and(|u| Utc::now() >= u) {
                self.log(Level::Info, "Pause is over");
                self.handle(Cmd::SetPaused(false));
            }
            // not signed in yet: still look for an update (a new install, or a login that expired)
            if self.gql.is_none() && self.settings.check_updates && self.last_update_check.is_none_or(|t| t.elapsed() >= UPDATE_EVERY) {
                self.check_update();
            }
            let wait = if self.gql.is_none() {
                Duration::from_secs(3600)
            } else if self.paused {
                match self.paused_until {
                    Some(u) => (u - Utc::now()).to_std().unwrap_or_default().clamp(Duration::from_secs(1), Duration::from_secs(3600)),
                    None => Duration::from_secs(3600),
                }
            } else if self.settings.pause_on_battery && crate::shell::on_battery() {
                self.hold_for_battery()
            } else {
                if std::mem::take(&mut self.battery_held) {
                    self.log(Level::Info, "Back on mains power, mining again");
                    self.replan = true;
                }
                self.step()
            };
            match self.rx.recv_timeout(wait) {
                Ok(cmd) => self.handle(cmd),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
    }

    fn handle(&mut self, cmd: Cmd) {
        crate::dlog!("command: {}", match &cmd {
            Cmd::Settings(s) => format!("Settings(priority={:?}, never={:?})", s.priority, s.never),
            Cmd::SetPaused(p) => format!("SetPaused({p})"),
            Cmd::TogglePause => "TogglePause".into(),
            Cmd::ResetCache => "ResetCache".into(),
            Cmd::Snooze(s) => format!("Snooze({s:?})"),
            Cmd::TestWebhook => "TestWebhook".into(),
            Cmd::MineNow(_) => "MineNow".into(),
            Cmd::Backfill => "Backfill".into(),
            Cmd::CheckUpdate => "CheckUpdate".into(),
            Cmd::InstallUpdate => "InstallUpdate".into(),
            Cmd::Login => "Login".into(),
            Cmd::CancelLogin => "CancelLogin".into(),
            Cmd::Logout => "Logout".into(),
            Cmd::SyncNow => "SyncNow".into(),
            Cmd::Quit => "Quit".into(),
        });
        match cmd {
            Cmd::Login => self.login_flow(),
            Cmd::CancelLogin => self.ui(|s| s.login = LoginUi::None),
            Cmd::Logout => self.sign_out("Logged out."),
            Cmd::SyncNow => {
                self.last_refresh = None;
                self.replan = true;
                self.log(Level::Info, "Sync requested");
            }
            Cmd::TogglePause => self.handle(Cmd::SetPaused(!self.paused)),
            Cmd::Snooze(sn) => {
                let until = rules::snooze_until(chrono::Local::now(), sn);
                self.handle(Cmd::SetPaused(true));
                self.paused_until = Some(until);
                self.log(Level::Info, format!("Paused until {}", until.with_timezone(&chrono::Local).format("%-I:%M %p on %b %-d")));
                self.ui(|s| s.paused_until = Some(until));
            }
            Cmd::TestWebhook => {
                if !self.settings.webhook_ready() {
                    self.log(Level::Warn, "Webhook test: the address is empty or isn't an https link");
                } else {
                    let r = self.http.post_quiet(self.settings.webhook_url.trim(), &rules::webhook_payload("DropDesk: test message. Alerts are working."));
                    match r {
                        Ok(c) => self.log(Level::Info, format!("Webhook test sent (HTTP {c})")),
                        Err(e) => self.log(Level::Warn, format!("Webhook test failed ({e})")),
                    }
                }
            }
            Cmd::MineNow(id) => self.mine_now(id),
            Cmd::Backfill => self.backfill(),
            Cmd::CheckUpdate => self.check_update(),
            Cmd::InstallUpdate => self.install_update(),
            Cmd::ResetCache => {
                store::remove("catalog.json");
                self.catalog = Catalog::default();
                self.link_cache.clear();
                self.blocked.clear();
                self.no_live.clear();
                self.bad_channels.clear();
                self.sync_blocked_channels();
                self.last_refresh = None;
                self.replan = true;
                self.log(Level::Info, "Cache cleared, syncing");
            }
            Cmd::SetPaused(p) => {
                self.paused = p;
                self.paused_until = None;
                self.log(Level::Info, if p { "Paused" } else { "Resumed" });
                if p && (self.session_claimed > 0 || self.watch_secs > 0) {
                    let t = stats::session_summary(self.session_claimed, self.watch_secs, self.session_set_aside, self.settings.skip_campaigns.len());
                    self.log(Level::Info, format!("Session so far: {t}"));
                }
                self.publish_session();
                if p {
                    self.target = None;
                    self.ui(|s| {
                        s.phase = Phase::Paused;
                        s.paused_until = None;
                        s.now = None;
                        s.message = "Paused".into();
                    });
                } else {
                    self.replan = true;
                    self.ui(|s| {
                        s.phase = Phase::Idle;
                        s.paused_until = None;
                        s.message = "Resuming…".into();
                    });
                }
            }
            Cmd::Settings(s) => {
                self.settings = s;
                // a game whose "stop after the drop" rule was turned off is free again
                let settings = &self.settings;
                self.blocked.retain(|_, b| b.reason != STOP_REASON || settings.rule_for(&b.game).stop_after_drop);
                self.publish_skipped();
                self.sync_blocked_channels();
                let blocked_now = self.target.as_ref().filter(|t| self.settings.blocked_channels.iter().any(|b| b.eq_ignore_ascii_case(&t.channel.login))).map(|t| t.channel.login.clone());
                if let Some(login) = blocked_now {
                    self.watcher.forget(&login);
                    self.last_switch = format!("{login} blocked by you ({})", chrono::Local::now().format("%-I:%M %p"));
                    self.log(Level::Info, format!("{login} is blocked, looking for another channel"));
                    self.target = None;
                }
                self.publish_session();
                if self.awaiting_claim_tries == 0 {
                    self.next_refresh_in = self.settings.refresh_every();
                }
                self.replan = true;
                self.no_live.clear();
            }
            Cmd::Quit => self.quit = true,
        }
    }

    // ------------------------------------------------------------ sign in/out

    fn mine_now(&mut self, id: String) {
        let Some(c) = self.campaigns.iter().find(|c| c.id == id) else {
            self.log(Level::Warn, "Mine now: that campaign is no longer in the list");
            return;
        };
        let game = c.game.name.clone();
        self.log(Level::Info, format!("Mine now: {game}"));
        self.blocked.remove(&id);
        self.no_live.remove(&id);
        self.forced = Some(id);
        self.target = None;
        self.publish_skipped();
        if self.paused {
            self.handle(Cmd::SetPaused(false));
        }
        self.ui(|s| s.message = format!("Switching to {game}…"));
        self.replan = true;
    }

    fn sign_in(&mut self, s: Session) {
        let login = s.login.clone();
        self.gql = Some(Gql::new(self.http.clone(), s));
        self.last_refresh = None;
        self.replan = true;
        self.log(Level::Info, format!("Signed in as {login}"));
        self.ui(|st| {
            st.started.get_or_insert_with(Utc::now);
            st.auth_expired = false;
            st.user = Some(login);
            st.login = LoginUi::None;
            st.phase = if self.paused { Phase::Paused } else { Phase::Idle };
            st.message = "Loading your campaigns…".into();
        });
    }

    fn sign_out(&mut self, why: &str) {
        self.gql = None;
        self.target = None;
        self.campaigns.clear();
        self.blocked.clear();
        store::remove("session.json");
        let why = why.to_string();
        self.log(Level::Warn, format!("Signed out: {why}"));
        if self.settings.notify_error {
            crate::shell::toast("DropDesk: signed out", &why);
        }
        self.ui(|s| {
            s.user = None;
            s.phase = Phase::SignedOut;
            s.now = None;
            s.queue.clear();
            s.skipped.clear();
            s.message = why;
        });
    }

    fn login_flow(&mut self) {
        self.ui(|s| s.login = LoginUi::Starting);
        let code = match auth::start(&self.http) {
            Ok(c) => c,
            Err(e) => return self.ui(|s| s.login = LoginUi::Failed(e)),
        };
        let (c, u, x) = (code.user_code.clone(), code.verification_uri.clone(), code.expires_at);
        self.ui(|s| s.login = LoginUi::Code { code: c, url: u, expires: x });
        let mut interval = code.interval;
        loop {
            if Utc::now() >= code.expires_at {
                return self.ui(|s| s.login = LoginUi::Failed("That code expired. Get a new one.".into()));
            }
            match self.rx.recv_timeout(Duration::from_secs(interval)) {
                Ok(Cmd::CancelLogin) => return self.ui(|s| s.login = LoginUi::None),
                Ok(Cmd::Quit) => {
                    self.quit = true;
                    return;
                }
                Ok(Cmd::Settings(s)) => self.settings = s,
                Ok(_) => {}
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            match auth::poll(&self.http, &code) {
                Ok(Poll::Pending) | Err(_) => {}
                Ok(Poll::SlowDown) => interval += 5,
                Ok(Poll::Failed(m)) => return self.ui(|s| s.login = LoginUi::Failed(m)),
                Ok(Poll::Done(token)) => {
                    return match auth::validate(&self.http, &token, &code.device_id) {
                        Ok(session) => {
                            store::save("session.json", &session);
                            self.sign_in(session);
                        }
                        Err(e) => self.ui(|s| s.login = LoginUi::Failed(e)),
                    };
                }
            }
        }
    }

    // ------------------------------------------------------------ one mining tick

    fn fail(&mut self, e: Error) -> Duration {
        match e {
            Error::Auth => {
                self.alert_kind("auth", self.settings.hook_auth, self.settings.hook_auth_cooldown, "DropDesk: your Twitch login expired, so mining has stopped. Open the app and log in again.".into());
                self.sign_out("Twitch rejected the login. Log in again.");
                self.ui(|s| s.auth_expired = true);
                Duration::from_secs(3600)
            }
            Error::Integrity => {
                self.target = None;
                let m = "Twitch is asking for an integrity check, which this app can't answer. Retrying in 10 min.";
                self.log(Level::Error, m);
                if self.settings.notify_error {
                    crate::shell::toast("DropDesk: mining blocked", m);
                }
                self.ui(|s| {
                    s.phase = Phase::Idle;
                    s.now = None;
                    s.message = m.into();
                    s.problem = Some(m.into());
                });
                Duration::from_secs(600)
            }
            e => {
                self.target = None;
                let m = format!("Twitch isn't answering ({e}). Retrying…");
                self.log(Level::Error, m.clone());
                self.ui(|s| {
                    s.phase = Phase::Idle;
                    s.now = None;
                    s.message = m.clone();
                    s.problem = Some(m);
                });
                Duration::from_secs(30)
            }
        }
    }

    fn step(&mut self) -> Duration {
        let now = Utc::now();
        crate::dlog!("step: target={:?} replan={} paused={}", self.target.as_ref().map(|t| (&t.game, &t.channel.login)), self.replan, self.paused);
        if self.last_refresh.is_none_or(|t| t.elapsed() >= self.next_refresh_in) {
            if let Err(e) = self.refresh(now) {
                return self.fail(e);
            }
        }
        if self.target.is_none() || self.replan {
            self.replan = false;
            if let Err(e) = self.plan(now) {
                return self.fail(e);
            }
        }
        let Some(mut t) = self.target.take() else {
            self.replan = true;
            return Duration::from_secs(60);
        };
        let ch = t.channel.clone();
        let ok = self.watcher.send(self.gql.as_mut().expect("signed in"), &ch);
        if ok {
            t.failures = 0;
            self.watch_secs += PLAY_INTERVAL;
        } else {
            t.failures += 1;
            if t.failures >= 3 {
                self.bad_channels.insert(ch.login.clone(), Instant::now() + BAD_CHANNEL_FOR);
                self.watcher.forget(&ch.login);
                self.last_switch = format!("{} stopped playing ({})", ch.login, chrono::Local::now().format("%-I:%M %p"));
                self.log(Level::Warn, format!("{} stopped playing. Looking for another channel.", ch.login));
                self.ui(|s| {
                    s.phase = Phase::Idle;
                    s.now = None;
                    s.message = format!("{} stopped playing. Looking for another channel…", ch.login);
                });
                return Duration::from_secs(1);
            }
        }
        if t.last_check.elapsed() >= Duration::from_secs(60) {
            match self.guard_stream(&mut t) {
                Ok(true) => {}
                Ok(false) => return Duration::from_secs(1), // target dropped; plan again
                Err(e) => {
                    self.target = Some(t);
                    return self.fail(e);
                }
            }
            match self.check_progress(&mut t, now) {
                Ok(Progress::Going) => {}
                Ok(Progress::Done) => {
                    // all minutes in: refresh now (claims it) and look for what's next
                    self.next_refresh_in = Duration::ZERO;
                    self.replan = true;
                    if self.settings.rule_for(&t.game).stop_after_drop {
                        self.forced = None;
                        self.log(Level::Info, format!("{}: drop finished, moving on as set for this game", t.game));
                        self.block(&t.campaign_id, &t.game, &t.campaign, STOP_REASON, STOP_FOR);
                    }
                    return Duration::from_secs(1);
                }
                Ok(Progress::Stalled) => {
                    self.forced = None;
                    let why = format!("No progress after {} minutes of watching. Is your account linked to this game?", self.settings.stall_minutes.clamp(3, 60));
                    self.block(&t.campaign_id, &t.game, &t.campaign, &why, STALL_SKIP);
                    self.replan = true;
                    return Duration::from_secs(1);
                }
                Err(e) => {
                    self.target = Some(t);
                    return self.fail(e);
                }
            }
        }
        self.publish_now(&t);
        self.target = Some(t);
        Duration::from_secs(PLAY_INTERVAL)
    }

    /// Anti-stall, once a minute: the streamer must still be live, still in the drop's game and (when the
    /// campaign has an allow-list) still allowed. Otherwise move to the next eligible channel.
    /// Ok(true): keep mining `t` (it may have a new channel); Ok(false): `t` was dropped and a replan is queued.
    fn guard_stream(&mut self, t: &mut Target) -> Result<bool, Error> {
        let hour = chrono::Local::now().hour();
        if !self.settings.game_allowed_at(&t.game, hour) {
            self.log(Level::Info, format!("{}: outside the hours you set for this game, moving on", t.game));
            self.replan = true;
            return Ok(false);
        }
        let resp = match self.gql.as_mut().expect("signed in").run(&gql::stream_info(&t.channel.login)) {
            Ok(r) => r,
            Err(e @ (Error::Auth | Error::Integrity)) => return Err(e),
            Err(_) => return Ok(true), // can't tell: leave it to the playback check
        };
        let Some(c) = self.campaigns.iter().find(|c| c.id == t.campaign_id).cloned() else { return Ok(true) };
        let live = model::stream_channel(&resp);
        let why = match rules::stream_verdict(&c, live.as_ref()) {
            Verdict::Fine => {
                if let Some(l) = live {
                    if l.broadcast_id != t.channel.broadcast_id {
                        self.watcher.forget(&l.login);
                    }
                    t.channel = l;
                }
                return Ok(true);
            }
            Verdict::Offline => "went offline".to_string(),
            Verdict::WrongGame(g) => format!("is now in {g}"),
        };
        let old = t.channel.login.clone();
        self.last_switch = format!(
            "{old} {} ({})",
            if why == "went offline" { "went offline".to_string() } else { format!("left the drop category, {why}") },
            chrono::Local::now().format("%-I:%M %p")
        );
        self.bad_channels.insert(old.clone(), Instant::now() + BAD_CHANNEL_FOR);
        self.watcher.forget(&old);
        self.log(Level::Warn, format!("{old} {why}. Looking for another channel for {}.", t.game));
        match self.find_channel(&c)? {
            Some(ch) => {
                self.log(Level::Info, format!("Switched from {old} to {} ({} viewers)", ch.login, ch.viewers));
                t.channel = ch;
                t.last_change = Instant::now();
                t.failures = 0;
                Ok(true)
            }
            None => {
                self.log(Level::Info, format!("{}: no other live channel right now, trying the next game", t.game));
                self.replan = true;
                Ok(false)
            }
        }
    }

    fn check_progress(&mut self, t: &mut Target, now: Time) -> Result<Progress, Error> {
        t.last_check = Instant::now();
        let resp = self.gql.as_mut().expect("signed in").run(&gql::current_drop(t.channel.id))?;
        if let Some((drop_id, minutes)) = model::current_drop(&resp) {
            if drop_id != t.drop_id {
                if let Some(d) = self.campaigns.iter().find(|c| c.id == t.campaign_id).and_then(|c| c.drop(&drop_id)) {
                    t.set_drop(d);
                } else {
                    t.drop_id = drop_id;
                }
            }
            if minutes > t.minutes {
                t.last_change = Instant::now();
            }
            t.minutes = minutes;
        }
        let _ = now;
        if t.required > 0 && t.minutes >= t.required {
            return Ok(Progress::Done);
        }
        if t.last_change.elapsed() >= Duration::from_secs(self.settings.stall_minutes.clamp(3, 60) as u64 * 60) {
            return Ok(Progress::Stalled);
        }
        Ok(Progress::Going)
    }

    // ------------------------------------------------------------ campaigns

    /// Compares the inventory with the one at the last sync: what is new gets a badge, and a reward we never
    /// claimed ourselves is recorded in the history as claimed outside DropDesk.
    fn note_new_rewards(&mut self, owned: &[OwnedReward], now: Time) {
        let snap: OwnedSnapshot = store::load("owned_snapshot.json").unwrap_or_default();
        let fresh = stats::new_since(&snap.counts, owned);
        if !fresh.is_empty() {
            let mut keys = HashSet::new();
            let mut added = false;
            for (i, n) in fresh {
                let r = &owned[i];
                keys.insert(stats::reward_key(r));
                let ours = stats::app_claims_since(&self.history, &r.name, snap.at);
                for _ in 0..n.saturating_sub(ours) {
                    self.history.insert(0, HistoryEntry {
                        at: r.last.unwrap_or(now),
                        game: r.game.clone(),
                        campaign: r.campaign.clone(),
                        drop_name: r.name.clone(),
                        rewards: r.name.clone(),
                        image: r.image.clone(),
                        minutes: 0,
                        drop_id: r.drop_id.clone(),
                        source: store::SRC_TWITCH.into(),
                    });
                    added = true;
                }
            }
            if added {
                self.history.sort_by(|a, b| b.at.cmp(&a.at));
                self.history.truncate(HISTORY_MAX);
                store::save("history.json", &self.history);
                let h = self.history.clone();
                self.ui(|s| s.history = h);
            }
            let keys = std::sync::Arc::new(keys);
            self.ui(|s| s.new_rewards = keys);
        }
        let counts: HashMap<String, u32> = owned.iter().map(|r| (stats::reward_key(r), r.count)).collect();
        store::save("owned_snapshot.json", &OwnedSnapshot { at: now, counts });
    }

    fn refresh(&mut self, now: Time) -> Result<(), Error> {
        crate::dlog!("refresh: start");
        let g = self.gql.as_mut().expect("signed in");
        let inv = g.run(&gql::inventory())?;
        let claimed = model::claimed_benefits(&inv);
        let mut owned = model::owned_rewards(&inv);
        let mut merged: HashMap<String, Value> = self.catalog.campaigns(&self.http, now);
        for (id, raw) in model::inventory_campaigns(&inv) {
            let m = match merged.get(&id) {
                Some(cat) => model::merge(&raw, cat),
                None => raw,
            };
            merged.insert(id, m);
        }
        self.campaigns = merged.values().filter_map(|r| model::to_campaign(r, &claimed)).collect();
        drop(merged);
        // Twitch leaves the game blank on most owned rewards; borrow it from any campaign with the same picture
        let by_image: HashMap<&str, &str> = self.campaigns.iter()
            .flat_map(|c| c.drops.iter().flat_map(move |d| d.rewards.iter().map(move |r| (r.image.as_str(), c.game.name.as_str()))))
            .filter(|(i, _)| !i.is_empty())
            .collect();
        // remembered between runs: campaigns expire out of the catalogue, but a reward picture keeps its game
        let mut seen: HashMap<String, String> = store::load("owned_games.json").unwrap_or_default();
        let before = seen.len();
        for (i, g) in &by_image {
            seen.insert(i.to_string(), g.to_string());
        }
        if seen.len() != before {
            store::save("owned_games.json", &seen);
        }
        for r in &mut owned {
            if let Some(g) = seen.get(&r.image).filter(|_| !r.image.is_empty()) {
                r.game = g.clone();
                r.key = format!("{} {}", r.name.to_lowercase(), g.to_lowercase());
            }
        }
        // which campaign and drop a reward came from, by its picture
        let by_reward: HashMap<&str, (&str, &str)> = self.campaigns.iter()
            .flat_map(|c| c.drops.iter().flat_map(move |d| d.rewards.iter().map(move |r| (r.image.as_str(), (c.name.as_str(), d.id.as_str())))))
            .filter(|(i, _)| !i.is_empty())
            .collect();
        for r in &mut owned {
            if let Some((c, d)) = by_reward.get(r.image.as_str()) {
                r.campaign = c.to_string();
                r.drop_id = d.to_string();
            }
        }
        drop(by_reward);
        self.note_new_rewards(&owned, now);
        crate::dlog!("refresh: {} owned rewards, {} with a known game", owned.len(), owned.iter().filter(|r| !r.game.is_empty()).count());
        let owned = std::sync::Arc::new(owned);
        self.ui(|s| s.owned = owned);
        self.health_check(now)?;
        for c in &mut self.campaigns {
            if c.linked.is_none() {
                if let Some((Some(l), at)) = self.link_cache.get(&c.id) {
                    if at.elapsed() < LINK_TTL {
                        c.linked = Some(*l);
                    }
                }
            }
        }
        crate::dlog!("refresh: {} campaigns ({} active now): {}", self.campaigns.len(), self.campaigns.iter().filter(|c| c.active(now)).count(),
            self.campaigns.iter().filter(|c| c.active(now)).map(|c| format!("{}/{} allowed={} linked={:?} drops={}", c.game.name, c.name, c.allowed.len(), c.linked, c.drops.len())).collect::<Vec<_>>().join(" | "));
        self.claim_all(now)?;
        self.last_refresh = Some(Instant::now());
        // a finished drop has no claim id until Twitch notices; look again soon
        // Complete-and-skip watchdog: mining has already moved on to the next game; keep asking Twitch for the claim.
        let waiting: Vec<String> = self
            .campaigns
            .iter()
            .filter(|c| c.active(now))
            .flat_map(|c| c.drops.iter().map(move |d| (c, d)))
            .filter(|(_, d)| !d.claimed && d.claim_id.is_none() && d.required > 0 && d.current >= d.required && !d.rewards.is_empty())
            .map(|(c, d)| format!("{} ({})", d.reward_names(), c.game.name))
            .collect();
        let awaiting = !waiting.is_empty();
        if awaiting && self.awaiting_claim_tries < CLAIM_TRIES {
            self.awaiting_claim_tries += 1;
            self.next_refresh_in = rules::claim_backoff(self.awaiting_claim_tries);
            if self.awaiting_claim_tries == 1 {
                self.log(Level::Info, format!("Waiting for Twitch to offer the claim for {}. Mining carries on and the claim is retried in the background.", waiting.join(", ")));
            }
        } else {
            self.awaiting_claim_tries = 0;
            self.next_refresh_in = self.settings.refresh_every();
        }
        self.ui(|s| s.awaiting = waiting);
        self.expiry_alerts(now);
        if self.settings.check_updates && self.last_update_check.is_none_or(|t| t.elapsed() >= UPDATE_EVERY) {
            self.check_update();
        }
        let mut games: Vec<GameInfo> =
            self.campaigns.iter().filter(|c| c.active(now)).map(|c| GameInfo { name: c.game.name.clone(), art: c.game.art.clone() }).collect();
        games.sort_by_key(|g| g.name.to_lowercase());
        games.dedup_by(|a, b| a.name == b.name);
        let info: Vec<CampaignInfo> = self
            .campaigns
            .iter()
            .filter(|c| c.active(now))
            .map(|c| CampaignInfo {
                id: c.id.clone(),
                game: c.game.name.clone(),
                name: c.name.clone(),
                starts: c.starts,
                ends: c.ends,
                linked: c.linked,
                link_url: c.link_url.clone(),
                channels: c.allowed.len(),
                badge: c.has_badge_or_emote(),
                drops: c
                    .drops
                    .iter()
                    .map(|d| DropInfo { name: d.name.clone(), reward: d.reward_names(), required: d.required, current: d.current, claimed: d.claimed })
                    .collect(),
            })
            .collect();
        let info = Arc::new(info);
        self.ui(|s| {
            s.games = games;
            s.campaigns = info;
            s.synced = Some(Utc::now());
        });
        self.sync_target(now);
        self.replan = true;
        Ok(())
    }

    /// After a refresh, the account's own numbers win over what we counted.
    fn sync_target(&mut self, now: Time) {
        let Some(t) = &mut self.target else { return };
        let Some(c) = self.campaigns.iter().find(|c| c.id == t.campaign_id) else { return };
        match c.drop(&t.drop_id) {
            Some(d) if c.drop_earnable_now(d, now) => t.minutes = t.minutes.max(d.current),
            _ => {
                if let Some(d) = c.next_drop(now) {
                    t.set_drop(d);
                    t.last_change = Instant::now();
                }
            }
        }
    }

    fn claim_all(&mut self, now: Time) -> Result<(), Error> {
        let mut todo: Vec<(String, String, TimedDrop)> = Vec::new();
        for c in &self.campaigns {
            for d in &c.drops {
                if c.claimable(d, now) && !self.claimed_ids.contains(d.claim_id.as_deref().unwrap_or("")) {
                    todo.push((c.game.name.clone(), c.name.clone(), d.clone()));
                }
            }
        }
        for (game, campaign, d) in todo {
            let id = d.claim_id.clone().unwrap_or_default();
            let resp = match self.gql.as_mut().expect("signed in").run(&gql::claim_drop(&id)) {
                Ok(r) => r,
                Err(e @ (Error::Auth | Error::Integrity)) => return Err(e),
                Err(_) => continue,
            };
            let status = resp["data"]["claimDropRewards"]["status"].as_str().unwrap_or("");
            match status {
                "ELIGIBLE_FOR_ALL" => {
                    self.claimed_ids.insert(id);
                    self.log(Level::Claim, format!("Claimed {} ({})", d.reward_names(), game));
                    self.session_claimed += 1;
                    self.alert_kind("claim", self.settings.hook_claim, self.settings.hook_claim_cooldown, format!("DropDesk: claimed {} ({})", d.reward_names(), game));
                    if self.settings.notify_claim {
                        let pic = d.rewards.first().map(|r| r.image.as_str()).unwrap_or("");
                        crate::shell::toast_rich("Drop claimed", &d.reward_names(), &format!("{game} · {campaign}"), pic);
                    }
                    self.add_history(HistoryEntry {
                        at: Utc::now(),
                        game: game.clone(),
                        campaign,
                        drop_name: d.name.clone(),
                        rewards: d.reward_names(),
                        image: d.rewards.first().map(|r| r.image.clone()).unwrap_or_default(),
                        minutes: d.required,
                        drop_id: d.id.clone(),
                        source: store::SRC_APP.into(),
                    });
                    self.publish_session();
                }
                "DROP_INSTANCE_ALREADY_CLAIMED" => {
                    self.claimed_ids.insert(id);
                }
                _ => continue,
            }
            for c in &mut self.campaigns {
                if let Some(x) = c.drops.iter_mut().find(|x| x.id == d.id) {
                    x.claimed = true;
                    x.current = x.required;
                }
            }
        }
        Ok(())
    }

    fn add_history(&mut self, e: HistoryEntry) {
        self.history.insert(0, e);
        self.history.truncate(HISTORY_MAX);
        store::save("history.json", &self.history);
        let h = self.history.clone();
        self.ui(|s| s.history = h);
    }

    // ------------------------------------------------------------ planning

    fn blocked_now(&mut self) -> HashSet<String> {
        self.blocked.retain(|_, b| b.until > Instant::now());
        self.blocked.keys().cloned().collect()
    }

    /// Channels the user blocked stay in `bad_channels` for good (a very late expiry); unblocked ones leave.
    fn sync_blocked_channels(&mut self) {
        let keep: HashSet<String> = self.settings.blocked_channels.iter().map(|c| c.to_lowercase()).collect();
        let permanent = Instant::now() + Duration::from_secs(100 * 86400);
        self.bad_channels.retain(|k, t| *t < permanent || keep.contains(k));
        let far = Instant::now() + Duration::from_secs(365 * 86400);
        for k in keep {
            self.bad_channels.insert(k, far);
        }
    }

    fn block(&mut self, id: &str, game: &str, campaign: &str, reason: &str, secs: Duration) {
        if reason != STOP_REASON {
            self.session_set_aside += 1;
        }
        let link_url = if reason == STOP_REASON { String::new() } else { self.campaigns.iter().find(|c| c.id == id).map(|c| c.link_url.clone()).unwrap_or_default() };
        self.blocked.insert(
            id.to_string(),
            Blocked { until: Instant::now() + secs, reason: reason.into(), game: game.into(), campaign: campaign.into(), link_url },
        );
        self.target = None;
        self.publish_skipped();
    }

    fn publish_skipped(&self) {
        let list: Vec<SkippedItem> = self
            .blocked
            .values()
            .map(|b| SkippedItem { game: b.game.clone(), campaign: b.campaign.clone(), reason: b.reason.clone(), link_url: b.link_url.clone() })
            .collect();
        self.ui(|s| s.skipped = list);
    }

    fn publish_queue(&self, ordered: &[Campaign]) {
        let queue: Vec<QueueItem> = ordered
            .iter()
            .take(12)
            .map(|c| QueueItem {
                id: c.id.clone(),
                game: c.game.name.clone(),
                art: c.game.art.clone(),
                campaign: c.name.clone(),
                ends: c.ends,
                waiting: self.no_live.contains_key(&c.id),
            })
            .collect();
        self.ui(|s| s.queue = queue);
    }

    fn plan(&mut self, now: Time) -> Result<(), Error> {
        self.sync_blocked_channels();
        let blocked = self.blocked_now();
        self.publish_skipped();
        let hour = chrono::Local::now().hour();
        let off_hours: HashSet<String> =
            self.campaigns.iter().filter(|c| !self.settings.game_allowed_at(&c.game.name, hour)).map(|c| c.id.clone()).collect();
        let forced = self.forced.clone();
        let ordered: Vec<Campaign> = model::order(&self.campaigns, &self.settings, now, &|id| (blocked.contains(id) || off_hours.contains(id)) && forced.as_deref() != Some(id))
            .into_iter()
            .cloned()
            .collect();
        self.no_live.retain(|_, t| *t > Instant::now());
        self.bad_channels.retain(|_, t| *t > Instant::now());
        let settings = self.settings.clone();
        let rank = |c: &Campaign| model::rank_of(&settings, c, now);
        self.publish_queue(&ordered);
        crate::dlog!("plan: order = {}", ordered.iter().map(|c| format!("{} (rank {:?}, no_live={})", c.game.name, model::rank_of(&settings, c, now), self.no_live.contains_key(&c.id))).collect::<Vec<_>>().join(", "));
        crate::dlog!("plan: blocked={:?} bad_channels={:?}", blocked, self.bad_channels.keys().collect::<Vec<_>>());

        // "Mine now": keep it while it is the one being watched, otherwise try it before everything else
        let forced_live = forced.filter(|f| ordered.iter().any(|c| c.id == *f));
        if forced_live.is_none() && self.forced.take().is_some() {
            self.log(Level::Info, "Mine now: that campaign has nothing left to mine, back to the normal order");
        }
        if let Some(f) = &forced_live {
            if self.target.as_ref().is_some_and(|t| t.campaign_id == *f) {
                return Ok(());
            }
        }
        // keep what we're watching unless a game higher on the priority list can be watched instead
        let cur = self.target.as_ref().and_then(|t| ordered.iter().position(|c| c.id == t.campaign_id));
        let cur_rank = if forced_live.is_some() { None } else { cur.map(|i| rank(&ordered[i])) };
        if cur.is_none() {
            self.target = None;
        }
        let mut candidates: Vec<&Campaign> = match cur_rank {
            Some(r) => ordered.iter().filter(|c| rank(c) < r).collect(),
            None => ordered.iter().collect(),
        };
        if let Some(f) = &forced_live {
            candidates.sort_by_key(|c| c.id != *f); // stable: the rest keep their order
        }
        for c in candidates {
            if self.no_live.contains_key(&c.id) {
                crate::dlog!("plan: skip {} (no live channel found recently)", c.game.name);
                continue;
            }
            let g = c.game.name.clone();
            let prio = rank(c) != usize::MAX;
            self.ui(|s| s.message = format!("Checking who is live for {g}…"));
            let t1 = Instant::now();
            let lk = if c.linked.is_none() { Some(self.linked(c)?) } else { None };
            crate::dlog!("{g}: link check took {:.1}s", t1.elapsed().as_secs_f32());
            if lk == Some(Some(false)) {
                self.block(&c.id, &c.game.name, &c.name, "Your account isn't linked to this game.", LINK_TTL);
                continue;
            }
            let t0 = Instant::now();
            let found = self.find_channel(c)?;
            crate::dlog!("{g}: lookup took {:.1}s, {}", t0.elapsed().as_secs_f32(), if found.is_some() { "found a channel" } else { "nobody" });
            match found {
                Some(ch) => {
                    self.start_target(c, ch, now);
                    return Ok(());
                }
                None => {
                    self.no_live.insert(c.id.clone(), Instant::now() + NO_LIVE_FOR);
                    self.log(
                        if prio { Level::Warn } else { Level::Info },
                        format!("{}{g}: no live channel with drops right now. Trying the next game.", if prio { "Priority game " } else { "" }),
                    );
                    self.publish_queue(&ordered);
                }
            }
        }
        if let Some(f) = forced_live {
            if self.target.as_ref().is_none_or(|t| t.campaign_id != f) {
                self.forced = None;
                self.log(Level::Warn, "Mine now: nobody is live for that campaign right now, using the normal order");
            }
        }
        if self.target.is_none() {
            let msg = if ordered.is_empty() {
                "Nothing to mine right now: no campaign with a reward left to earn."
            } else {
                "Waiting for a live channel with drops enabled."
            };
            self.ui(|s| {
                s.phase = Phase::Idle;
                s.now = None;
                s.message = msg.into();
            });
        }
        Ok(())
    }

    /// Asks Twitch whether the account is linked to the campaign's game (None: no answer).
    fn linked(&mut self, c: &Campaign) -> Result<Option<bool>, Error> {
        if let Some((l, at)) = self.link_cache.get(&c.id) {
            if at.elapsed() < if l.is_some() { LINK_TTL } else { Duration::from_secs(300) } {
                return Ok(*l);
            }
        }
        let user_id = self.gql.as_ref().expect("signed in").session.user_id;
        let answer = match self.gql.as_mut().expect("signed in").run(&gql::campaign_details(user_id, &c.id)) {
            Ok(r) => r["data"]["user"]["dropCampaign"]["self"]["isAccountConnected"].as_bool(),
            Err(e @ (Error::Auth | Error::Integrity)) => return Err(e),
            Err(_) => None,
        };
        self.link_cache.insert(c.id.clone(), (answer, Instant::now()));
        Ok(answer)
    }

    fn find_channel(&mut self, c: &Campaign) -> Result<Option<LiveChannel>, Error> {
        crate::dlog!("find: {} (id {}, slug {}) allowed={} ", c.game.name, c.game.id, c.game.slug, c.allowed.len());
        let mut found: Vec<LiveChannel> = Vec::new();
        if c.allowed.is_empty() {
            let g = self.gql.as_mut().expect("signed in");
            match g.run(&gql::game_directory(&c.game.slug)) {
                Ok(r) => {
                    let d = model::directory_channels(&r, &c.game);
                    crate::dlog!("find: directory gave {} streams", d.len());
                    found.extend(d);
                }
                Err(e @ (Error::Auth | Error::Integrity | Error::Net(_))) => return Err(e),
                Err(Error::Gql(m)) => {
                    self.log(Level::Warn, format!("{}: Twitch refused the live-channel lookup ({m})", c.game.name));
                    return Ok(None);
                }
            }
        } else {
            // Most-watched live streams of the game first: usually an allowed channel is among them.
            let g = self.gql.as_mut().expect("signed in");
            match g.run(&gql::game_directory(&c.game.slug)) {
                Ok(r) => {
                    let top = model::directory_channels(&r, &c.game);
                    crate::dlog!("find: directory top-{} streams, {} are on the allow-list", top.len(), top.iter().filter(|ch| c.allowed.iter().any(|a| a.eq_ignore_ascii_case(&ch.login))).count());
                    found.extend(top.into_iter().filter(|ch| c.allowed.iter().any(|a| a.eq_ignore_ascii_case(&ch.login))));
                }
                Err(e @ (Error::Auth | Error::Integrity | Error::Net(_))) => return Err(e),
                Err(Error::Gql(m)) => self.log(Level::Warn, format!("{}: directory lookup failed ({m})", c.game.name)),
            }
            let bad = &self.bad_channels;
            if found.iter().any(|ch| c.qualifies(ch) && !bad.contains_key(&ch.login)) {
                let ok: Vec<LiveChannel> = found.into_iter().filter(|ch| c.qualifies(ch) && !bad.contains_key(&ch.login)).collect();
                return Ok(rules::pick_channel(ok, self.settings.channel_pref));
            }
            // Otherwise (small streamers only) scan the allow-list a batch at a time until someone is live.
            for chunk in c.allowed.chunks(ALLOW_BATCH).take(ALLOW_MAX / ALLOW_BATCH) {
                let ops = chunk.iter().map(|l| gql::stream_info(l)).collect();
                let g = self.gql.as_mut().expect("signed in");
                match g.run_many(ops) {
                    Ok(rs) => {
                        let live: Vec<LiveChannel> = rs.iter().filter_map(model::stream_channel).collect();
                        crate::dlog!("find: batch of {} channels -> {} live ({} on this game)", chunk.len(), live.len(), live.iter().filter(|ch| c.qualifies(ch)).count());
                        found.extend(live);
                    }
                    Err(e @ (Error::Auth | Error::Integrity | Error::Net(_))) => return Err(e),
                    Err(Error::Gql(m)) => {
                    self.log(Level::Warn, format!("{}: Twitch refused the live-channel lookup ({m})", c.game.name));
                    return Ok(None);
                }
                }
                let bad = &self.bad_channels;
                if found.iter().any(|ch| c.qualifies(ch) && !bad.contains_key(&ch.login)) {
                    break;
                }
            }
        }
        let bad = &self.bad_channels;
        crate::dlog!("find: {} live seen, {} qualify, {} marked bad", found.len(), found.iter().filter(|ch| c.qualifies(ch)).count(), found.iter().filter(|ch| bad.contains_key(&ch.login)).count());
        let ok: Vec<LiveChannel> = found.into_iter().filter(|ch| c.qualifies(ch) && !bad.contains_key(&ch.login)).collect();
        Ok(rules::pick_channel(ok, self.settings.channel_pref))
    }

    /// Looks up the link status of a few campaigns per sync, so "not linked" badges show before mining them.
    fn health_check(&mut self, now: Time) -> Result<(), Error> {
        let todo: Vec<Campaign> = self
            .campaigns
            .iter()
            .filter(|c| c.active(now) && c.linked.is_none() && c.drops.iter().any(|d| !d.claimed))
            .filter(|c| !self.settings.never.iter().any(|g| g.eq_ignore_ascii_case(&c.game.name)))
            .filter(|c| self.link_cache.get(&c.id).is_none_or(|(l, at)| at.elapsed() >= if l.is_some() { LINK_TTL } else { Duration::from_secs(300) }))
            .take(HEALTH_BATCH)
            .cloned()
            .collect();
        for c in todo {
            self.linked(&c)?;
        }
        Ok(())
    }

    /// Webhook heads-up for campaigns about to end (once each).
    fn expiry_alerts(&mut self, now: Time) {
        if !self.settings.hook_expiring || !self.settings.webhook_ready() {
            return;
        }
        let list: Vec<&Campaign> = self
            .campaigns
            .iter()
            .filter(|c| c.active(now) && c.linked != Some(false) && c.drops.iter().any(|d| !d.claimed))
            .filter(|c| !self.settings.never.iter().any(|g| g.eq_ignore_ascii_case(&c.game.name)))
            .collect();
        let due: Vec<(String, String)> = rules::expiring_alerts(&list, now, self.settings.hook_expiring_hours, &self.hooked)
            .into_iter()
            .map(|c| (c.id.clone(), format!("DropDesk: {} ({}) ends in {}", c.name, c.game.name, crate::ui::ends_in(c.ends).trim_end_matches(" left"))))
            .collect();
        if due.is_empty() || !rules::cooldown_over(self.alert_at.get("expiring").map(|t| t.elapsed()), self.settings.hook_expiring_cooldown) {
            return; // not yet: they stay due and go out once the wait is over, in one message
        }
        let text = if due.len() == 1 {
            due[0].1.clone()
        } else {
            let lines: Vec<String> = due.iter().map(|(_, t)| t.trim_start_matches("DropDesk: ").to_string()).collect();
            format!("DropDesk: {} campaigns end soon: {}", due.len(), lines.join("; "))
        };
        self.hooked.extend(due.into_iter().map(|(id, _)| id));
        self.alert_kind("expiring", true, 0, text);
    }

    /// One click: give rewards with an unknown game the game of any campaign (past ones included) that
    /// carries the same picture, or the same name when only one game has that name.
    fn backfill(&mut self) {
        let owned = self.shared.lock().unwrap().owned.clone();
        let unknown: Vec<(String, String)> = owned.iter().filter(|r| r.game.is_empty()).map(|r| (r.name.clone(), r.image.clone())).collect();
        let mut known: Vec<(String, String, String)> = Vec::new();
        let none = HashMap::new();
        let live = self.campaigns.iter().cloned();
        let old: Vec<Campaign> = self.catalog.all().filter_map(|raw| model::to_campaign(raw, &none)).collect();
        for c in live.chain(old) {
            for d in &c.drops {
                for r in &d.rewards {
                    known.push((r.image.clone(), r.name.clone(), c.game.name.clone()));
                }
            }
        }
        let found = rules::backfill_games(&unknown, &known);
        let mut seen: HashMap<String, String> = store::load("owned_games.json").unwrap_or_default();
        for (img, game) in &found {
            seen.insert(img.clone(), game.clone());
        }
        store::save("owned_games.json", &seen);
        let fixed = unknown.iter().filter(|(_, img)| found.iter().any(|(i, _)| i == img)).count();
        let note = if unknown.is_empty() {
            "Every reward already has a game.".to_string()
        } else {
            format!("Matched {fixed} of {} rewards that had no game ({} left).", unknown.len(), unknown.len() - fixed)
        };
        self.log(Level::Info, format!("Backfill game names: {note}"));
        self.ui(|s| s.backfill_note = note);
        self.last_refresh = None; // the next sync re-applies the saved names
        self.replan = true;
    }

    fn check_update(&mut self) {
        self.last_update_check = Some(Instant::now());
        let url = match self.settings.update_url.trim() {
            "" => crate::consts::UPDATE_URL.to_string(),
            u => u.to_string(),
        };
        let note: String;
        let mut found = None;
        if !url.starts_with("http") {
            note = "No update address set".into();
        } else {
            let headers = crate::http::hdr(&[("User-Agent", "dropdesk"), ("Accept", "application/json")]);
            match self.http.get(&url, &headers) {
                Ok(r) if r.status == 200 => match serde_json::from_str::<Value>(&r.body).ok().as_ref().and_then(|v| rules::parse_release(v).map(|p| (p, rules::release_asset(v, crate::consts::UPDATE_ASSET)))) {
                    Some(((tag, page, notes), asset)) if rules::newer_version(env!("CARGO_PKG_VERSION"), &tag) => {
                        note = format!("Version {tag} is available");
                        found = Some(UpdateInfo { version: tag, url: page, notes, asset });
                    }
                    Some(_) => note = "You're on the latest version".into(),
                    None => note = "No release published yet".into(),
                },
                Ok(r) if r.status == 404 => note = "No release published yet".into(),
                Ok(r) => note = format!("Couldn't check (HTTP {})", r.status),
                Err(_) => note = "Couldn't reach the update address".into(),
            }
        }
        self.log(Level::Info, format!("Update check: {note}"));
        let again = found.as_ref().is_some_and(|f| self.installed_version.as_deref() == Some(f.version.as_str()));
        self.found_update = found.clone();
        self.ui(|s| {
            s.update = found;
            s.update_note = note;
        });
        if !again && self.settings.auto_update && self.found_update.as_ref().is_some_and(|f| f.asset.is_some()) {
            self.install_update();
        }
    }

    fn update_stage(&self, text: impl Into<String>) {
        let text = text.into();
        self.ui(|s| s.update_stage = text);
    }

    /// Downloads the newer exe, checks its SHA-256, then swaps it in for the running one (Windows allows
    /// renaming a running exe). The new version runs after the next start; nothing is restarted here.
    fn install_update(&mut self) {
        let Some(info) = self.found_update.clone() else { return };
        if self.installed_version.as_deref() == Some(info.version.as_str()) {
            return;
        }
        let Some(asset) = info.asset else {
            self.update_stage("This release has no downloadable exe, use Release notes");
            return;
        };
        self.update_stage(format!("Downloading {}...", info.version));
        self.log(Level::Info, format!("Downloading update {}", info.version));
        match self.swap_in(&asset) {
            Ok(()) => {
                self.installed_version = Some(info.version.clone());
                self.log(Level::Info, format!("Update {} installed, takes effect on restart", info.version));
                self.update_stage(format!("{} installed. Restart to use it.", info.version));
                self.ui(|s| s.update_ready = true);
            }
            Err(e) => {
                self.log(Level::Warn, format!("Update failed: {e}"));
                self.update_stage(format!("Update failed: {e}"));
            }
        }
    }

    fn swap_in(&self, asset: &rules::Asset) -> Result<(), String> {
        let bytes = self.http.download(&asset.url, 64 * 1024 * 1024)?;
        if crate::sha256::hex(&bytes) != asset.sha256 {
            return Err("the download doesn't match its checksum".into());
        }
        if bytes.len() < 1_000_000 || !bytes.starts_with(b"MZ") {
            return Err("the download isn't a Windows program".into());
        }
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let dir = exe.parent().ok_or("no exe folder")?;
        let (new, old) = (dir.join("dropdesk.update"), dir.join("dropdesk.old"));
        std::fs::write(&new, &bytes).map_err(|e| format!("can't write next to the exe ({e}); move DropDesk to a folder you can write to"))?;
        let _ = std::fs::remove_file(&old);
        if let Err(e) = std::fs::rename(&exe, &old) {
            let _ = std::fs::remove_file(&new);
            return Err(format!("can't replace the exe ({e})"));
        }
        if let Err(e) = std::fs::rename(&new, &exe) {
            let _ = std::fs::rename(&old, &exe);
            return Err(format!("can't put the new exe in place ({e})"));
        }
        Ok(())
    }

    fn start_target(&mut self, c: &Campaign, ch: LiveChannel, now: Time) {
        let Some(d) = c.next_drop(now) else { return };
        let mut t = Target {
            campaign_id: c.id.clone(),
            game: c.game.name.clone(),
            art: c.game.art.clone(),
            reward_img: String::new(),
            campaign: c.name.clone(),
            channel: ch,
            drop_id: String::new(),
            drop_name: String::new(),
            reward: String::new(),
            required: 0,
            minutes: 0,
            last_change: Instant::now(),
            last_check: Instant::now(),
            failures: 0,
        };
        t.set_drop(d);
        self.publish_now(&t);
        self.target = Some(t);
    }

    fn hold_for_battery(&mut self) -> Duration {
        if !self.battery_held {
            self.battery_held = true;
            self.log(Level::Info, "On battery: mining paused until the PC is plugged in");
        }
        self.target = None;
        self.ui(|s| {
            s.phase = Phase::Idle;
            s.now = None;
            s.message = "On battery: mining resumes when the PC is plugged in.".into();
        });
        Duration::from_secs(60)
    }

    fn publish_now(&self, t: &Target) {
        let camp = self.campaigns.iter().find(|c| c.id == t.campaign_id);
        let n = NowMining {
            drop_no: camp.and_then(|c| c.drops.iter().position(|d| d.id == t.drop_id)).map_or(0, |i| i + 1),
            drop_total: camp.map_or(0, |c| c.drops.len()),
            campaign_ends: camp.map(|c| c.ends),
            game: t.game.clone(),
            art: t.art.clone(),
            reward_img: t.reward_img.clone(),
            campaign: t.campaign.clone(),
            drop_name: t.drop_name.clone(),
            reward: t.reward.clone(),
            channel: t.channel.login.clone(),
            minutes: t.minutes,
            required: t.required,
            viewers: t.channel.viewers,
            since: t.channel.started,
            switch_note: self.last_switch.clone(),
        };
        let msg = format!("Watching {}", t.channel.login);
        let session = SessionInfo { claimed: self.session_claimed, watch_secs: self.watch_secs, set_aside: self.session_set_aside };
        if self.last_logged.borrow().as_deref() != Some(t.channel.login.as_str()) {
            *self.last_logged.borrow_mut() = Some(t.channel.login.clone());
            self.log(Level::Info, format!("Watching {} for {}", t.channel.login, n.game));
        }
        self.ui(|s| {
            s.problem = None;
            s.phase = Phase::Mining;
            s.now = Some(n);
            s.message = msg;
            s.session = session;
        });
    }
}

enum Progress {
    Going,
    Done,
    Stalled,
}

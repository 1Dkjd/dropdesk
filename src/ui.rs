//! The window: layout, top bar, navigation, Mining tab, compact mode. Other tabs live in `ui_games`,
//! `ui_inv` and `ui_misc`. Repaints only when the miner publishes something or the user interacts (plus
//! every 60 s so "synced 2m ago" stays true), so it sits idle at ~0% CPU.

use crate::imgs::Images;
use crate::miner::{self, Cmd};
use crate::rules::Snooze;
use crate::state::*;
use crate::stats;
use crate::store::{self, Settings};
use chrono::{DateTime, Utc};
use eframe::egui::{self, Align, Color32, CornerRadius, FontId, Layout, Margin, RichText, Stroke, TextStyle, UiBuilder};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};

#[derive(PartialEq, Clone, Copy)]
pub enum Tab {
    Now,
    Games,
    Inventory,
    History,
    Log,
    Settings,
}

#[derive(PartialEq, Clone, Copy)]
pub enum UpFilter {
    All,
    Priority,
    Auto,
    Expiring,
    /// Campaigns that need a linked account, plus anything set aside (not in the queue at all).
    Blocked,
}

#[derive(PartialEq, Clone, Copy)]
pub enum LogFilter {
    All,
    Info,
    Claims,
    Warnings,
    Errors,
}

impl LogFilter {
    pub fn keeps(self, l: Level) -> bool {
        match self {
            LogFilter::All => true,
            LogFilter::Info => l == Level::Info,
            LogFilter::Claims => l == Level::Claim,
            LogFilter::Warnings => l == Level::Warn,
            LogFilter::Errors => l == Level::Error,
        }
    }
}

pub fn level_name(l: Level) -> &'static str {
    match l {
        Level::Info => "INFO",
        Level::Claim => "CLAIM",
        Level::Warn => "WARN",
        Level::Error => "ERROR",
    }
}

#[derive(PartialEq, Clone, Copy)]
pub enum StatusFilter {
    All,
    Priority,
    Auto,
    Never,
}

#[derive(PartialEq, Clone, Copy)]
pub enum GameSort {
    Queue,
    AZ,
    Expiring,
    Active,
}

/// History tab: whose claims to list.
#[derive(PartialEq, Clone, Copy)]
pub enum HistSrc {
    All,
    App,
    Twitch,
}

#[derive(PartialEq, Clone, Copy)]
pub enum DateRange {
    All,
    Days30,
    Days90,
    Year,
}

#[derive(Default, Clone, Copy)]
pub struct GameFlags {
    pub campaign: bool,
    pub unlinked: bool,
    pub blocked: bool,
    pub partial: bool,
}

pub struct App {
    pub(crate) shared: Arc<Mutex<Shared>>,
    pub(crate) tx: Sender<Cmd>,
    pub(crate) settings: Settings,
    pub(crate) tab: Tab,
    pub(crate) filter: LogFilter,
    pub(crate) log_search: String,
    pub(crate) log_frozen: Option<Vec<LogEntry>>,
    pub(crate) dismissed: Option<String>,
    pub(crate) images: Images,
    logo: egui::TextureHandle,
    wordmark: (egui::FontFamily, egui::FontFamily),
    pub(crate) autostart: bool,
    /// Frames still to keep the window hidden after a `--minimized` start (eframe shows it after the first one).
    hide_frames: u8,
    /// True when the content column is wide enough for two columns of cards.
    pub(crate) two: bool,
    pub(crate) up_filter: UpFilter,
    pub(crate) games_q: String,
    pub(crate) games_status: StatusFilter,
    pub(crate) games_sort: GameSort,
    /// Extra Games filters, combined with AND: has an active campaign, account not linked, set aside, partly claimed.
    pub(crate) games_flags: GameFlags,
    /// Settings > Reset cache is waiting for a second click.
    pub(crate) confirm_reset: bool,
    pub(crate) games_hide_done: bool,
    /// Hour (local) for the custom "Pause until" entry.
    pub(crate) pause_hour: u8,
    /// Copy log / Copy diagnostics hide the account name, tokens and webhook addresses.
    pub(crate) redact_copy: bool,
    /// Games ticked for bulk actions.
    pub(crate) games_picked: Vec<String>,
    /// Game whose campaign timeline drawer is open.
    pub(crate) detail: Option<String>,
    pub(crate) inv_q: String,
    pub(crate) inv_game: String,
    pub(crate) inv_range: DateRange,
    pub(crate) inv_group: bool,
    /// Inventory: only rewards that are new since the last sync.
    pub(crate) inv_new_only: bool,
    pub(crate) hist_src: HistSrc,
    /// Text box for the channel to block in Settings.
    pub(crate) block_input: String,
    /// What the previous run did, read from the data folder at start.
    pub(crate) last_session: String,
    pub(crate) note: String,
    pub(crate) compact: bool,
    restore_size: Option<egui::Vec2>,
    /// `--compact` on the command line: start in the small window (for screenshots and tests).
    want_compact: bool,
}

/// Value of `--name value` on the command line (used by `--tab`).
fn arg_value(name: &str) -> Option<String> {
    let mut it = std::env::args();
    while let Some(a) = it.next() {
        if a == name {
            return it.next();
        }
    }
    None
}

/// Widest the content gets; a maximized window keeps a readable column, wide enough for two card columns.
const COLUMN: f32 = 1280.0;
/// Content width from which cards go two per row.
const TWO_AT: f32 = 860.0;
const SIDEBAR: f32 = 176.0;
/// Below this width the sidebar folds into a tab row.
const WIDE_AT: f32 = 640.0;
const COMPACT_SIZE: egui::Vec2 = egui::vec2(340.0, 176.0);
const NORMAL_MIN: egui::Vec2 = egui::vec2(360.0, 420.0);

/// Paints egui's own widgets in the current palette. Call after `theme::set_theme`.
pub fn apply_theme(ctx: &egui::Context) {
    let p = pal();
    ctx.set_theme(if p.light { egui::Theme::Light } else { egui::Theme::Dark });
    ctx.all_styles_mut(|style| {
        style.visuals.selection.bg_fill = p.accent;
        style.visuals.panel_fill = p.bg;
        style.visuals.window_fill = p.bg;
        style.visuals.override_text_color = Some(p.text);
        style.spacing.item_spacing = egui::vec2(10.0, 8.0);
        style.spacing.button_padding = egui::vec2(12.0, 6.0);
        style.visuals.widgets.inactive.corner_radius = CornerRadius::same(6);
        style.visuals.widgets.hovered.corner_radius = CornerRadius::same(6);
        style.visuals.widgets.active.corner_radius = CornerRadius::same(6);
        style.text_styles.insert(TextStyle::Heading, FontId::proportional(24.0));
        style.text_styles.insert(TextStyle::Body, FontId::proportional(15.5));
        style.text_styles.insert(TextStyle::Button, FontId::proportional(15.0));
        style.text_styles.insert(TextStyle::Small, FontId::proportional(13.0));
        style.text_styles.insert(TextStyle::Monospace, FontId::monospace(15.0));
    });
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let settings: Settings = store::load("settings.json").unwrap_or_default();
        crate::theme::set_theme(settings.theme);
        crate::theme::set_scale(settings.image_scale);
        apply_theme(&cc.egui_ctx);
        let wordmark = crate::brand::wordmark_fonts(&cc.egui_ctx);
        let shared = Arc::new(Mutex::new(Shared::default()));
        let tx = miner::spawn(shared.clone(), cc.egui_ctx.clone(), settings.clone());
        crate::shell::start_tray(&cc.egui_ctx, tx.clone());
        crate::shell::set_tray_click(settings.tray_click);
        crate::shell::start_hotkeys(&cc.egui_ctx, tx.clone(), settings.hotkeys);
        std::thread::spawn(crate::shell::refresh_autostart);
        App {
            shared,
            tx,
            settings,
            tab: match arg_value("--tab").as_deref() {
                Some("games") => Tab::Games,
                Some("inventory") => Tab::Inventory,
                Some("history") => Tab::History,
                Some("log") => Tab::Log,
                Some("settings") => Tab::Settings,
                _ => Tab::Now,
            },
            filter: LogFilter::All,
            log_search: String::new(),
            log_frozen: None,
            dismissed: None,
            images: Images::new(&cc.egui_ctx),
            logo: crate::brand::logo_texture(&cc.egui_ctx),
            wordmark,
            autostart: crate::shell::autostart_enabled(),
            hide_frames: if std::env::args().any(|a| a == "--minimized") { 6 } else { 0 },
            two: false,
            up_filter: UpFilter::All,
            games_q: String::new(),
            games_status: StatusFilter::All,
            games_sort: GameSort::Queue,
            games_flags: GameFlags::default(),
            confirm_reset: false,
            games_hide_done: false,
            pause_hour: 22,
            redact_copy: true,
            games_picked: Vec::new(),
            detail: None,
            inv_q: String::new(),
            inv_game: String::new(),
            inv_range: DateRange::All,
            inv_group: true,
            inv_new_only: false,
            hist_src: HistSrc::All,
            block_input: String::new(),
            last_session: std::fs::read_to_string(crate::store::dir().join("last_session.txt")).unwrap_or_default().trim().to_string(),
            note: String::new(),
            compact: false,
            restore_size: None,
            want_compact: std::env::args().any(|a| a == "--compact"),
        }
    }

    pub(crate) fn mode_of(&self, game: &str) -> Mode {
        mode_in(&self.settings, game)
    }

    /// Make this game the highest priority (rank #1); it leaves Never if it was there.
    pub(crate) fn make_top(&mut self, game: &str) {
        self.settings.never.retain(|g| !g.eq_ignore_ascii_case(game));
        crate::rules::promote(&mut self.settings.priority, game);
        self.save_settings();
    }

    pub(crate) fn set_mode(&mut self, game: &str, m: Mode) {
        self.settings.priority.retain(|g| !g.eq_ignore_ascii_case(game));
        self.settings.never.retain(|g| !g.eq_ignore_ascii_case(game));
        match m {
            Mode::Priority => self.settings.priority.push(game.to_string()),
            Mode::Never => self.settings.never.push(game.to_string()),
            Mode::Auto => {}
        }
        self.save_settings();
    }

    /// Skips a single campaign, or brings it back. The miner re-plans on the settings update.
    pub(crate) fn toggle_skip_campaign(&mut self, id: &str, game: &str, name: &str) {
        if self.settings.campaign_skipped(id) {
            self.settings.skip_campaigns.retain(|k| k.id != id);
        } else {
            self.settings.skip_campaigns.push(store::SkippedCampaign { id: id.into(), game: game.into(), name: name.into() });
        }
        self.save_settings();
    }

    pub(crate) fn save_settings(&self) {
        store::save("settings.json", &self.settings);
        crate::shell::set_tray_click(self.settings.tray_click);
        crate::shell::set_hotkeys(self.settings.hotkeys);
        let _ = self.tx.send(Cmd::Settings(self.settings.clone()));
    }

    /// Switches between the full window and the small always-on-top miner window.
    fn set_compact(&mut self, ctx: &egui::Context, on: bool) {
        if on == self.compact {
            return;
        }
        self.compact = on;
        crate::theme::set_scale(if on { 1.0 } else { self.settings.image_scale });
        if on {
            self.restore_size = ctx.input(|i| i.viewport().inner_rect).map(|r| r.size());
            ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(egui::vec2(280.0, 120.0)));
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(COMPACT_SIZE));
            ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(egui::WindowLevel::AlwaysOnTop));
        } else {
            ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(egui::WindowLevel::Normal));
            ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(NORMAL_MIN));
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(self.restore_size.take().unwrap_or(egui::vec2(460.0, 640.0))));
        }
    }
}

// ------------------------------------------------------------------ small helpers

pub fn mode_in(settings: &Settings, game: &str) -> Mode {
    if settings.priority.iter().any(|g| g.eq_ignore_ascii_case(game)) {
        Mode::Priority
    } else if settings.never.iter().any(|g| g.eq_ignore_ascii_case(game)) {
        Mode::Never
    } else {
        Mode::Auto
    }
}

pub fn minutes(m: i64) -> String {
    if m >= 60 { format!("{}h {:02}m", m / 60, m % 60) } else { format!("{m}m") }
}

pub fn ends_in(t: DateTime<Utc>) -> String {
    let d = t - Utc::now();
    if d.num_days() >= 1 {
        format!("{}d left", d.num_days())
    } else if d.num_hours() >= 1 {
        format!("{}h {}m left", d.num_hours(), d.num_minutes() % 60)
    } else {
        format!("{}m left", d.num_minutes().max(0))
    }
}

/// Amber under 24 h, red under 3 h; None when there is time.
pub fn expiry_tint(t: DateTime<Utc>) -> Option<Color32> {
    let h = (t - Utc::now()).num_minutes();
    if h < 180 {
        Some(pal().red)
    } else if h < 24 * 60 {
        Some(pal().amber)
    } else {
        None
    }
}

pub fn ago(t: DateTime<Utc>) -> String {
    let m = (Utc::now() - t).num_minutes().max(0);
    if m < 1 {
        "just now".into()
    } else if m < 60 {
        format!("{m}m ago")
    } else {
        format!("{}h {:02}m ago", m / 60, m % 60)
    }
}

fn uptime(since: Option<DateTime<Utc>>) -> String {
    let m = since.map(|t| (Utc::now() - t).num_minutes().max(0)).unwrap_or(0);
    format!("{}:{:02}", m / 60, m % 60)
}

#[derive(PartialEq, Clone, Copy)]
pub enum Mode {
    Never,
    Auto,
    Priority,
}

/// Never / Auto / Priority for one game. Returns the new choice when the user clicks a different one.
/// The active one is filled in its own colour (red / purple / amber) so the state reads at a glance.
pub fn mode_picker(ui: &mut egui::Ui, cur: Mode) -> Option<Mode> {
    let mut pick = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 3.0;
        ui.spacing_mut().button_padding = egui::vec2(7.0, 2.0);
        for (m, label, fill) in [
            (Mode::Never, "Never", Color32::from_rgb(160, 55, 55)),
            (Mode::Auto, "Auto", Color32::from_rgb(100, 65, 190)),
            (Mode::Priority, "Priority", Color32::from_rgb(200, 135, 15)),
        ] {
            let on = cur == m;
            // inactive: dark fill, light text, visible border; active: solid colour, white bold text
            let text = if on { RichText::new(label).small().strong().color(Color32::WHITE) } else { RichText::new(label).small().color(pal().text) };
            let b = egui::Button::new(text)
                .fill(if on { fill } else { pal().card })
                .stroke(Stroke::new(1.0, if on { fill } else { pal().dim }));
            let tip = match m {
                Mode::Never => "Never mine this game",
                Mode::Auto => "Mine it when nothing on your priority list is available",
                Mode::Priority => "Mine this game before the others",
            };
            if ui.add(b).on_hover_text(tip).clicked() && !on {
                pick = Some(m);
            }
        }
    });
    pick
}

/// A filter chip. True when clicked.
pub fn pill(ui: &mut egui::Ui, label: impl Into<String>, on: bool) -> bool {
    let label = label.into();
    let text = if on { RichText::new(label).small().strong().color(Color32::WHITE) } else { RichText::new(label).small().color(pal().dim) };
    let b = egui::Button::new(text)
        .fill(if on { pal().accent } else { Color32::TRANSPARENT })
        .stroke(Stroke::new(1.0, if on { pal().accent } else { pal().line }))
        .corner_radius(CornerRadius::same(12));
    ui.add(b).clicked()
}

/// A picture of the given size, or an empty rounded placeholder while it loads.
pub fn picture(ui: &mut egui::Ui, images: &mut Images, url: &str, size: egui::Vec2) {
    let size = size * crate::theme::scale();
    match images.get(url) {
        Some(t) => {
            ui.add(egui::Image::new(egui::load::SizedTexture::new(t.id(), size)).corner_radius(CornerRadius::same(6)));
        }
        None => {
            let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
            ui.painter().rect_filled(rect, CornerRadius::same(6), pal().line);
        }
    }
}

pub use crate::theme::pal;

pub fn caption(ui: &mut egui::Ui, text: &str) {
    ui.add_space(6.0);
    ui.label(RichText::new(text).small().strong().color(pal().accent_soft));
}

pub fn card<R>(ui: &mut egui::Ui, accent: Option<Color32>, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let stroke = Stroke::new(1.0, accent.unwrap_or(pal().line));
    egui::Frame::NONE
        .fill(pal().card)
        .stroke(stroke)
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::same(14))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

pub fn dot(ui: &mut egui::Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
    ui.painter().circle_filled(rect.center(), 5.0, color);
}

pub fn right<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    ui.with_layout(Layout::right_to_left(Align::Center), add).inner
}

/// A label that ends in "..." when it doesn't fit, with the whole text on hover.
pub fn clipped(ui: &mut egui::Ui, text: RichText, full: &str) {
    ui.add(egui::Label::new(text).truncate()).on_hover_text(full);
}

/// One row: a left side that gives way (clip its labels with `clipped`) and a short right side of about
/// `right_w` px, so a long name can never push a timer or button out of the card.
pub fn split_row(ui: &mut egui::Ui, right_w: f32, left: impl FnOnce(&mut egui::Ui), rhs: impl FnOnce(&mut egui::Ui)) {
    ui.horizontal(|ui| {
        let w = (ui.available_width() - right_w - ui.spacing().item_spacing.x).max(40.0);
        ui.allocate_ui(egui::vec2(w, ui.spacing().interact_size.y), |ui| ui.vertical(left));
        right(ui, rhs);
    });
}

/// A span of minutes for time-left text: "5h 20m" up to two days, then "9d 4h".
pub fn span(m: i64) -> String {
    if m >= 48 * 60 { format!("{}d {}h", m / 1440, m % 1440 / 60) } else { minutes(m) }
}

/// "Needs 2h 10m of 3d 4h left", dim when there is room, amber when tight, red when it can't be finished.
pub fn squeeze_line(ui: &mut egui::Ui, sq: stats::Squeeze) {
    let (color, text) = match sq.level {
        stats::Feasibility::Done => return,
        stats::Feasibility::Comfortable => (pal().dim, format!("Needs {} of {} left", span(sq.needed), span(sq.left))),
        stats::Feasibility::Tight => (pal().amber, format!("Tight: needs {} of {} left", span(sq.needed), span(sq.left))),
        stats::Feasibility::Impossible => (pal().red, format!("Can't finish: needs {}, only {} left", span(sq.needed), span(sq.left))),
    };
    ui.add(egui::Label::new(RichText::new(text).small().color(color)).wrap_mode(egui::TextWrapMode::Extend))
        .on_hover_text("Watch time the unclaimed drops still need, against the time before the campaign ends. Assumes mining runs without gaps.");
}

/// `n` cards, two per row when there is room (reading order is left to right, then down).
pub fn grid(ui: &mut egui::Ui, two: bool, n: usize, mut f: impl FnMut(&mut egui::Ui, usize)) {
    if two && n > 1 {
        ui.columns(2, |cols| {
            for i in 0..n {
                f(&mut cols[i % 2], i);
            }
        });
    } else {
        for i in 0..n {
            f(ui, i);
        }
    }
}

// ------------------------------------------------------------------ frame

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        if ui.ctx().input(|i| i.viewport().close_requested()) && !self.settings.quit_on_close {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::CancelClose);
            crate::shell::hide_window();
        }
        if self.hide_frames > 0 {
            self.hide_frames -= 1;
            crate::shell::hide_window();
            ui.ctx().request_repaint();
        }
        if self.want_compact && self.shared.lock().unwrap().user.is_some() {
            self.want_compact = false;
            let ctx = ui.ctx().clone();
            self.set_compact(&ctx, true);
        }
        if crate::shell::take_compact_request() {
            let ctx = ui.ctx().clone();
            self.set_compact(&ctx, !self.compact);
        }
        let s = self.shared.lock().unwrap().clone();
        let full = ui.available_rect_before_wrap();
        ui.painter().rect_filled(full, 0.0, pal().bg);
        let signed_in = s.user.is_some();
        if self.compact && signed_in {
            let area = full.shrink(10.0);
            ui.scope_builder(UiBuilder::new().max_rect(area), |ui| self.compact_view(ui, &s));
            ui.ctx().request_repaint_after(std::time::Duration::from_secs(60));
            return;
        }
        let wide = full.width() >= WIDE_AT;
        let side_w = if wide && signed_in { SIDEBAR } else { 0.0 };
        if side_w > 0.0 {
            let rect = egui::Rect::from_min_max(full.min, egui::pos2(full.left() + side_w, full.bottom()));
            ui.painter().rect_filled(rect, 0.0, pal().side);
            ui.painter().vline(rect.right(), rect.y_range(), Stroke::new(1.0, pal().line));
            ui.scope_builder(UiBuilder::new().max_rect(rect.shrink2(egui::vec2(12.0, 16.0))), |ui| self.sidebar(ui, &s));
        }
        let area = egui::Rect::from_min_max(egui::pos2(full.left() + side_w, full.top()), full.max);
        let w = (area.width() - 32.0).clamp(0.0, COLUMN);
        self.two = w >= TWO_AT;
        let x = area.center().x - w / 2.0;
        let column = egui::Rect::from_min_max(egui::pos2(x, area.top() + 16.0), egui::pos2(x + w, area.bottom() - 12.0));
        ui.scope_builder(UiBuilder::new().max_rect(column), |ui| {
            ui.set_width(w);
            if !signed_in {
                self.brand(ui);
                self.login_view(ui, &s);
                return;
            }
            if side_w == 0.0 {
                self.brand(ui);
                self.tabs(ui, &s);
            }
            self.summary(ui, &s);
            self.banner(ui, &s);
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                ui.set_width(ui.available_width());
                match self.tab {
                    Tab::Now => self.now_view(ui, &s),
                    Tab::Games => self.games_view(ui, &s),
                    Tab::Inventory => self.inventory_view(ui, &s),
                    Tab::History => self.history_view(ui, &s),
                    Tab::Log => self.log_view(ui, &s),
                    Tab::Settings => self.settings_view(ui, &s),
                }
            });
        });
        if signed_in {
            let ctx = ui.ctx().clone();
            self.detail_drawer(&ctx, &s);
            ui.ctx().request_repaint_after(std::time::Duration::from_secs(60));
        }
    }
}

impl App {
    fn brand(&self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            ui.add(egui::Image::new(&self.logo).fit_to_exact_size(egui::vec2(24.0, 24.0)));
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.label(RichText::new("Drop").font(FontId::new(19.0, self.wordmark.0.clone())).color(crate::brand::DROP));
            ui.label(RichText::new("Desk").font(FontId::new(19.0, self.wordmark.1.clone())).color(crate::brand::DESK));
        });
    }

    fn nav_items(s: &Shared) -> [(Tab, String); 6] {
        [
            (Tab::Now, "Mining".to_string()),
            (Tab::Games, "Games".to_string()),
            (Tab::Inventory, format!("Inventory ({})", s.owned.len())),
            (Tab::History, format!("History ({})", s.history.len())),
            (Tab::Log, "Event log".to_string()),
            (Tab::Settings, "Settings".to_string()),
        ]
    }

    fn sidebar(&mut self, ui: &mut egui::Ui, s: &Shared) {
        self.brand(ui);
        ui.add_space(14.0);
        let w = ui.available_width();
        for (tab, label) in Self::nav_items(s) {
            let on = self.tab == tab;
            let text = if on { RichText::new(label).strong().color(Color32::WHITE) } else { RichText::new(label).color(pal().dim) };
            let b = egui::Button::new(text).fill(if on { pal().accent } else { Color32::TRANSPARENT }).stroke(Stroke::NONE).min_size(egui::vec2(w, 34.0));
            if ui.add(b).clicked() {
                self.tab = tab;
            }
        }
        ui.with_layout(Layout::bottom_up(Align::LEFT), |ui| {
            if ui.add(egui::Button::new("Log out").min_size(egui::vec2(w, 32.0))).clicked() {
                let _ = self.tx.send(Cmd::Logout);
            }
            if let Some(u) = &s.user {
                let status = match (&s.phase, &s.now) {
                    (Phase::Paused, _) => (pal().dim, "Paused"),
                    (_, Some(_)) => (pal().green, "Mining"),
                    _ => (pal().amber, "Idle"),
                };
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    // avatar: initial in a purple disc, status dot on its corner
                    let (rect, _) = ui.allocate_exact_size(egui::vec2(38.0, 38.0), egui::Sense::hover());
                    let p = ui.painter();
                    p.circle_filled(rect.center(), 19.0, pal().accent.gamma_multiply(0.5));
                    p.text(rect.center(), egui::Align2::CENTER_CENTER, u.chars().next().unwrap_or('?').to_uppercase().to_string(), FontId::proportional(18.0), Color32::WHITE);
                    p.circle_filled(rect.right_bottom() - egui::vec2(5.0, 5.0), 6.5, pal().side);
                    p.circle_filled(rect.right_bottom() - egui::vec2(5.0, 5.0), 5.0, status.0);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        ui.label(RichText::new(u).strong());
                        ui.label(RichText::new(status.1).small().color(pal().dim));
                    });
                });
            }
        });
    }

    fn tabs(&mut self, ui: &mut egui::Ui, s: &Shared) {
        ui.horizontal_wrapped(|ui| {
            for (tab, label) in Self::nav_items(s) {
                let on = self.tab == tab;
                let text = if on { RichText::new(label).strong().color(Color32::WHITE) } else { RichText::new(label).color(pal().dim) };
                let b = egui::Button::new(text).fill(if on { pal().accent } else { Color32::TRANSPARENT }).stroke(Stroke::NONE);
                if ui.add(b).clicked() {
                    self.tab = tab;
                }
            }
        });
        let r = ui.available_rect_before_wrap();
        ui.painter().hline(r.x_range(), r.top(), Stroke::new(1.0, pal().line));
        ui.add_space(4.0);
    }

    /// Status, session telemetry and the global controls, on every tab.
    fn summary(&mut self, ui: &mut egui::Ui, s: &Shared) {
        let (color, status) = match (&s.phase, &s.now) {
            (Phase::Paused, _) => (pal().dim, "Paused"),
            (_, Some(_)) => (pal().green, "Mining"),
            _ if s.problem.is_some() => (pal().red, "Error"),
            _ => (pal().amber, "Waiting"),
        };
        let paused = s.phase == Phase::Paused;
        let since = s.started;
        let claimed = since.map(|t| s.history.iter().filter(|h| h.at >= t).count()).unwrap_or(0);
        card(ui, None, |ui| {
            ui.horizontal(|ui| {
                dot(ui, color);
                ui.label(RichText::new(status).strong());
                if let (true, Some(u)) = (paused, s.paused_until) {
                    ui.label(RichText::new(format!("until {}", u.with_timezone(&chrono::Local).format("%-I:%M %p"))).small().color(pal().dim));
                }
                right(ui, |ui| {
                    let label = if paused { "Resume" } else { "Pause" };
                    let b = egui::Button::new(RichText::new(label).strong().color(Color32::WHITE)).fill(pal().accent);
                    if ui.add(b).clicked() {
                        let _ = self.tx.send(Cmd::TogglePause);
                    }
                    if !paused {
                        ui.menu_button("Pause for", |ui| {
                            for (label, sn) in [
                                ("1 hour", Snooze::Hours(1)),
                                ("3 hours", Snooze::Hours(3)),
                                ("Until evening, 6 PM", Snooze::At(18)),
                                ("Until tomorrow, 6 AM", Snooze::Tomorrow),
                            ] {
                                if ui.button(label).clicked() {
                                    let _ = self.tx.send(Cmd::Snooze(sn));
                                    ui.close();
                                }
                            }
                            ui.separator();
                            ui.horizontal(|ui| {
                                ui.label("Until");
                                ui.add(egui::DragValue::new(&mut self.pause_hour).range(0..=23).custom_formatter(|v, _| format!("{:02}:00", v as u8)));
                                if ui.button("Pause").on_hover_text("Pauses until the next time the clock reads this hour").clicked() {
                                    let _ = self.tx.send(Cmd::Snooze(Snooze::At(self.pause_hour)));
                                    ui.close();
                                }
                            });
                        });
                    }
                    if ui.button("Sync now").on_hover_text("Re-read campaigns and pick again").clicked() {
                        let _ = self.tx.send(Cmd::SyncNow);
                    }
                    if ui.button("Compact").on_hover_text("Small always-on-top window (also in the tray menu)").clicked() {
                        let ctx = ui.ctx().clone();
                        self.set_compact(&ctx, true);
                    }
                });
            });
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(18.0, 2.0);
                // each fact is one unbreakable label, so a narrow window moves it to the next line instead of splitting it
                let mut fact = |t: String| {
                    ui.add(egui::Label::new(RichText::new(t).small().color(pal().dim)).wrap_mode(egui::TextWrapMode::Extend));
                };
                fact(format!("Up {}", uptime(since)));
                fact(format!("Claimed {claimed} this session"));
                if let Some(n) = &s.now {
                    fact(format!("Drop ETA {}", minutes((n.required - n.minutes).max(0))));
                }
                fact(match s.synced {
                    Some(t) => format!("Synced {}", ago(t)),
                    None => "Not synced yet".into(),
                });
            });
            if !s.awaiting.is_empty() {
                ui.label(RichText::new(format!("Waiting on Twitch to offer the claim for {}. Mining continues; the claim is retried in the background.", s.awaiting.join(", "))).small().color(pal().amber));
            }
        });
    }

    /// A dismissible warning for a real problem, with the one thing to do about it.
    fn banner(&mut self, ui: &mut egui::Ui, s: &Shared) {
        let Some(p) = &s.problem else { return };
        if self.dismissed.as_deref() == Some(p.as_str()) {
            return;
        }
        card(ui, Some(pal().amber), |ui| {
            ui.label(RichText::new(p).color(pal().text));
            ui.horizontal(|ui| {
                if ui.button("Retry now").clicked() {
                    let _ = self.tx.send(Cmd::SyncNow);
                }
                if ui.button("Dismiss").clicked() {
                    self.dismissed = Some(p.clone());
                }
            });
        });
    }

    /// The small docked window: what is mining, how far along, Pause and Expand.
    fn compact_view(&mut self, ui: &mut egui::Ui, s: &Shared) {
        let paused = s.phase == Phase::Paused;
        ui.horizontal(|ui| {
            let (color, game) = match (&s.now, paused) {
                (_, true) => (pal().dim, "Paused".to_string()),
                (Some(n), _) => (pal().green, n.game.clone()),
                _ => (pal().amber, "Waiting for a channel".to_string()),
            };
            dot(ui, color);
            // the name gets whatever width Expand leaves, and truncates instead of pushing it out
            let name_w = (ui.available_width() - 96.0).max(40.0);
            ui.allocate_ui(egui::vec2(name_w, 22.0), |ui| {
                ui.add(egui::Label::new(RichText::new(game).strong()).truncate());
            });
            right(ui, |ui| {
                if ui.button("Expand").on_hover_text("Back to the full window").clicked() {
                    let ctx = ui.ctx().clone();
                    self.set_compact(&ctx, false);
                }
            });
        });
        match &s.now {
            Some(n) if !paused => {
                let frac = if n.required > 0 { (n.minutes as f32 / n.required as f32).clamp(0.0, 1.0) } else { 0.0 };
                ui.add(egui::ProgressBar::new(frac).desired_height(18.0).corner_radius(CornerRadius::same(5)).fill(pal().accent).text(RichText::new(format!("{}%", (frac * 100.0) as i32)).small().strong().color(Color32::WHITE)));
                ui.label(RichText::new(&n.reward).small().color(pal().accent_soft));
                ui.label(RichText::new(format!("{} to go · {}", minutes((n.required - n.minutes).max(0)), n.channel)).small().color(pal().dim));
            }
            _ => {
                ui.label(RichText::new(&s.message).small().color(pal().dim));
            }
        }
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(10.0, 6.0);
            let b = egui::Button::new(RichText::new(if paused { "Resume" } else { "Pause" }).strong().color(Color32::WHITE)).fill(pal().accent);
            if ui.add(b).clicked() {
                let _ = self.tx.send(Cmd::TogglePause);
            }
            if ui.button("Sync now").clicked() {
                let _ = self.tx.send(Cmd::SyncNow);
            }
            if let Some(t) = s.synced {
                ui.add(egui::Label::new(RichText::new(format!("Synced {}", ago(t))).small().color(pal().dim)).wrap_mode(egui::TextWrapMode::Extend));
            }
        });
    }

    // ------------------------------------------------------------------ Mining tab

    fn now_view(&mut self, ui: &mut egui::Ui, s: &Shared) {
        let two = self.two;
        let mut set: Option<(String, Mode)> = None;
        let mut details: Option<String> = None;
        let mut mine_now: Option<String> = None;
        let mut top: Option<String> = None;
        let mut skip: Option<(String, String, String)> = None;
        let mut restore: Option<String> = None;
        let mut block_channel: Option<String> = None;
        let this_run = if s.session.claimed > 0 || s.session.watch_secs > 0 {
            Some(format!("This run: {}", stats::session_summary(s.session.claimed, s.session.watch_secs, s.session.set_aside, self.settings.skip_campaigns.len())))
        } else {
            None
        };
        match &s.now {
            Some(n) => {
                card(ui, Some(pal().accent), |ui| {
                    let url = format!("https://twitch.tv/{}", n.channel);
                    // buttons sit top-right when the card is wide, on their own row below the title when it is not
                    let stacked = ui.available_width() < 470.0;
                    // `rev`: a right-to-left row adds the buttons last-to-first so they still read Copy, Open, Details
                    let mut actions = |ui: &mut egui::Ui, rev: bool| {
                        ui.spacing_mut().button_padding = egui::vec2(10.0, 4.0);
                        ui.spacing_mut().item_spacing.x = 8.0;
                        for i in if rev { [2, 1, 0] } else { [0, 1, 2] } {
                            match i {
                                0 => {
                                    if ui.button("Copy link").on_hover_text(url.as_str()).clicked() {
                                        ui.ctx().copy_text(url.clone());
                                    }
                                }
                                1 => {
                                    if ui.button("Open channel").clicked() {
                                        ui.ctx().open_url(egui::OpenUrl::new_tab(&url));
                                    }
                                }
                                _ => {
                                    if ui.button("Details").clicked() {
                                        details = Some(n.game.clone());
                                    }
                                }
                            }
                        }
                    };
                    ui.horizontal(|ui| {
                        dot(ui, pal().green);
                        ui.label(RichText::new("MINING NOW").small().strong().color(pal().green));
                        if !stacked {
                            right(ui, |ui| actions(ui, true));
                        }
                    });
                    if stacked {
                        ui.horizontal(|ui| actions(ui, false));
                    }
                    ui.horizontal(|ui| {
                        picture(ui, &mut self.images, &n.art, egui::vec2(66.0, 88.0));
                        ui.vertical(|ui| {
                            clipped(ui, RichText::new(&n.game).size(22.0).strong(), &n.game);
                            clipped(ui, RichText::new(&n.campaign).color(pal().dim), &n.campaign);
                            let mut line = format!("on twitch.tv/{}", n.channel);
                            if n.drop_total > 0 {
                                line = format!("Drop {} of {} · {line}", n.drop_no.max(1), n.drop_total);
                            }
                            if let Some(e) = n.campaign_ends {
                                line = format!("{line} · campaign {}", ends_in(e));
                            }
                            clipped(ui, RichText::new(&line).small().color(pal().dim), &line);
                            ui.add_space(4.0);
                            ui.horizontal(|ui| {
                                if !n.reward_img.is_empty() {
                                    picture(ui, &mut self.images, &n.reward_img, egui::vec2(40.0, 40.0));
                                }
                                ui.vertical(|ui| {
                                    clipped(ui, RichText::new(&n.reward).size(16.0).color(pal().accent_soft), &n.reward);
                                    if n.drop_name != n.reward && !n.drop_name.is_empty() {
                                        clipped(ui, RichText::new(&n.drop_name).small().color(pal().dim), &n.drop_name);
                                    }
                                });
                            });
                        });
                    });
                    let frac = if n.required > 0 { (n.minutes as f32 / n.required as f32).clamp(0.0, 1.0) } else { 0.0 };
                    ui.add_space(4.0);
                    ui.add(
                        egui::ProgressBar::new(frac)
                            .desired_height(22.0)
                            .corner_radius(CornerRadius::same(6))
                            .fill(pal().accent)
                            .text(RichText::new(format!("{}%", (frac * 100.0) as i32)).strong().color(Color32::WHITE)),
                    );
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(format!("{} of {}", minutes(n.minutes), minutes(n.required))).color(pal().dim));
                        right(ui, |ui| ui.label(RichText::new(format!("{} to go", minutes((n.required - n.minutes).max(0)))).color(pal().text)));
                    });
                    // channel health: how busy the stream is, how long it has been up, and why we last moved
                    let mut health: Vec<String> = Vec::new();
                    if n.viewers > 0 {
                        health.push(format!("{} viewers", n.viewers));
                    }
                    if let Some(t) = n.since {
                        let m = (Utc::now() - t).num_minutes().max(0);
                        health.push(format!("live for {}", minutes(m)));
                    }
                    ui.horizontal_wrapped(|ui| {
                        if !health.is_empty() {
                            ui.label(RichText::new(health.join(" · ")).small().color(pal().dim));
                        }
                        if ui.small_button("Block channel").on_hover_text("Never watch this channel again (undo in Settings). The miner moves to another one.").clicked() {
                            block_channel = Some(n.channel.clone());
                        }
                    });
                    if !n.switch_note.is_empty() {
                        clipped(ui, RichText::new(format!("Last switch: {}", n.switch_note)).small().color(pal().dim), &n.switch_note);
                    }
                    if let Some(t) = &this_run {
                        ui.label(RichText::new(t).small().color(pal().dim));
                    }
                });
            }
            None => {
                let (color, title) = match s.phase {
                    Phase::Paused => (pal().dim, "Paused"),
                    _ => (pal().amber, "Not mining yet"),
                };
                card(ui, None, |ui| {
                    ui.horizontal(|ui| {
                        dot(ui, color);
                        ui.label(RichText::new(title).size(17.0).strong());
                    });
                    if !s.message.is_empty() {
                        ui.label(RichText::new(&s.message).color(pal().dim));
                    }
                    if let Some(t) = &this_run {
                        ui.label(RichText::new(t).small().color(pal().dim));
                    } else if !self.last_session.is_empty() {
                        ui.label(RichText::new(format!("Last run: {}", self.last_session)).small().color(pal().dim));
                    }
                });
            }
        }
        // what the account can't earn yet: unlinked campaigns the planner never queues, plus anything set aside
        let now = Utc::now();
        let needs_link: Vec<&CampaignInfo> = s
            .campaigns
            .iter()
            .filter(|c| c.linked == Some(false) && c.ends > now)
            .filter(|c| !s.skipped.iter().any(|k| k.game.eq_ignore_ascii_case(&c.game) && k.campaign == c.name))
            .collect();
        let blocked_n = needs_link.len() + s.skipped.len() + self.settings.skip_campaigns.len();
        if blocked_n == 0 && self.up_filter == UpFilter::Blocked {
            self.up_filter = UpFilter::All;
        }
        if !s.queue.is_empty() || blocked_n > 0 {
            caption(ui, "UP NEXT");
            let count = |f: UpFilter| {
                s.queue
                    .iter()
                    .filter(|q| !s.now.as_ref().is_some_and(|n| n.game == q.game && n.campaign == q.campaign))
                    .filter(|q| match f {
                        UpFilter::All => true,
                        UpFilter::Expiring => expiry_tint(q.ends).is_some(),
                        UpFilter::Priority => mode_in(&self.settings, &q.game) == Mode::Priority,
                        UpFilter::Auto => mode_in(&self.settings, &q.game) == Mode::Auto,
                        UpFilter::Blocked => false,
                    })
                    .count()
            };
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(10.0, 8.0);
                if !s.queue.is_empty() {
                    for (f, label) in [(UpFilter::All, "All"), (UpFilter::Expiring, "Expiring soon"), (UpFilter::Priority, "Priority first"), (UpFilter::Auto, "Auto")] {
                        if pill(ui, format!("{label}  {}", count(f)), self.up_filter == f) {
                            self.up_filter = f;
                        }
                    }
                }
                if blocked_n > 0 && pill(ui, format!("Unlinked / Blocked  {blocked_n}"), self.up_filter == UpFilter::Blocked) {
                    self.up_filter = UpFilter::Blocked;
                }
            });
            ui.add_space(2.0);
            if self.up_filter == UpFilter::Blocked {
                ui.label(RichText::new("These can't be mined until the account is linked or the block runs out. Set-aside items come back by themselves; skipped campaigns stay off until you restore them.").small().color(pal().dim));
                for k in &self.settings.skip_campaigns {
                    card(ui, None, |ui| {
                        split_row(ui, 70.0, |ui| {
                            clipped(ui, RichText::new(&k.game).strong(), &k.game);
                            clipped(ui, RichText::new(&k.name).small().color(pal().dim), &k.name);
                            ui.label(RichText::new("Skipped by you").small().color(pal().dim));
                        }, |ui| {
                            if ui.add(egui::Button::new(RichText::new("Restore").small())).clicked() {
                                restore = Some(k.id.clone());
                            }
                        });
                    });
                }
                grid(ui, two, needs_link.len(), |ui, i| {
                    let c = needs_link[i];
                    let tint = expiry_tint(c.ends);
                    card(ui, tint, |ui| {
                        split_row(ui, 92.0, |ui| clipped(ui, RichText::new(&c.game).strong(), &c.game), |ui| {
                            ui.label(RichText::new(ends_in(c.ends)).small().strong().color(tint.unwrap_or(pal().dim)));
                        });
                        clipped(ui, RichText::new(&c.name).small().color(pal().dim), &c.name);
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new("Account not linked").small().color(pal().amber));
                            let url = if c.link_url.is_empty() { stats::FALLBACK_LINK } else { c.link_url.as_str() };
                            let b = egui::Button::new(RichText::new("Link account").small().strong().color(Color32::BLACK)).fill(pal().amber);
                            if ui.add(b).on_hover_text("Opens Twitch so you can connect this game's account").clicked() {
                                ui.ctx().open_url(egui::OpenUrl::new_tab(url));
                            }
                        });
                    });
                });
            } else if !s.queue.is_empty() {
                let mut items: Vec<(&QueueItem, Mode)> = s
                    .queue
                    .iter()
                    .filter(|q| !s.now.as_ref().is_some_and(|n| n.game == q.game && n.campaign == q.campaign))
                    .map(|q| (q, mode_in(&self.settings, &q.game)))
                    .filter(|(_, m)| match self.up_filter {
                        UpFilter::Priority => *m == Mode::Priority,
                        UpFilter::Auto => *m == Mode::Auto,
                        _ => true,
                    })
                    .collect();
                match self.up_filter {
                    UpFilter::Expiring => items.sort_by_key(|(q, _)| q.ends),
                    UpFilter::Priority => items.sort_by_key(|(_, m)| *m != Mode::Priority), // stable: planner order inside
                    _ => {}
                }
                let images = &mut self.images;
                grid(ui, two, items.len(), |ui, i| {
                    let (q, cur) = items[i];
                    let tint = expiry_tint(q.ends);
                    card(ui, tint, |ui| {
                        ui.horizontal(|ui| {
                            picture(ui, images, &q.art, egui::vec2(42.0, 56.0));
                            ui.vertical(|ui| {
                                split_row(ui, 92.0, |ui| clipped(ui, RichText::new(&q.game).strong(), &q.game), |ui| {
                                    if q.waiting {
                                        ui.label(RichText::new("no one live").small().color(pal().amber));
                                    } else {
                                        ui.label(RichText::new(ends_in(q.ends)).small().strong().color(tint.unwrap_or(pal().dim)));
                                    }
                                });
                                clipped(ui, RichText::new(&q.campaign).small().color(pal().dim), &q.campaign);
                                if let Some(sq) = s.campaigns.iter().find(|c| c.id == q.id).and_then(|c| stats::squeeze_of(c, now)) {
                                    squeeze_line(ui, sq);
                                }
                                ui.horizontal_wrapped(|ui| {
                                    if let Some(m) = mode_picker(ui, cur) {
                                        set = Some((q.game.clone(), m));
                                    }
                                    ui.spacing_mut().button_padding = egui::vec2(8.0, 2.0);
                                    let rank = self.settings.priority.iter().position(|g| g.eq_ignore_ascii_case(&q.game));
                                    if let Some(r) = rank {
                                        ui.label(RichText::new(format!("#{}", r + 1)).small().strong().color(pal().amber));
                                    }
                                    if rank != Some(0) && ui.add(egui::Button::new(RichText::new("Make #1").small())).on_hover_text("Put this game at the top of your priority list").clicked() {
                                        top = Some(q.game.clone());
                                    }
                                    if ui.add(egui::Button::new(RichText::new("Details").small())).clicked() {
                                        details = Some(q.game.clone());
                                    }
                                    if ui.add(egui::Button::new(RichText::new("Skip").small())).on_hover_text("Ignore just this campaign; the rest of the game keeps mining. Undo from Unlinked / Blocked.").clicked() {
                                        skip = Some((q.id.clone(), q.game.clone(), q.campaign.clone()));
                                    }
                                    let b = egui::Button::new(RichText::new("Mine now").small().strong().color(Color32::WHITE)).fill(pal().accent);
                                    if ui.add(b).on_hover_text("Switch to this game right away and stay on it until its drops are done").clicked() {
                                        mine_now = Some(q.id.clone());
                                    }
                                });
                            });
                        });
                    });
                });
                if items.is_empty() {
                    ui.label(RichText::new("Nothing in the queue matches this filter.").small().color(pal().dim));
                }
            }
        }
        if !s.skipped.is_empty() {
            caption(ui, "SET ASIDE");
            grid(ui, two, s.skipped.len(), |ui, i| {
                let k = &s.skipped[i];
                card(ui, None, |ui| {
                    clipped(ui, RichText::new(&k.game).strong(), &k.game);
                    if !k.campaign.is_empty() {
                        clipped(ui, RichText::new(&k.campaign).small().color(pal().dim), &k.campaign);
                    }
                    ui.label(RichText::new(&k.reason).small().color(pal().dim));
                    if !k.link_url.is_empty() {
                        let b = egui::Button::new(RichText::new("Link account").small().strong().color(Color32::BLACK)).fill(pal().amber);
                        if ui.add(b).clicked() {
                            ui.ctx().open_url(egui::OpenUrl::new_tab(&k.link_url));
                        }
                    }
                });
            });
        }
        if let Some(g) = top {
            self.make_top(&g);
        }
        if let Some((id, game, name)) = skip {
            self.toggle_skip_campaign(&id, &game, &name);
        }
        if let Some(id) = restore {
            self.settings.skip_campaigns.retain(|k| k.id != id);
            self.save_settings();
        }
        if let Some(login) = block_channel {
            if !self.settings.blocked_channels.iter().any(|b| b.eq_ignore_ascii_case(&login)) {
                self.settings.blocked_channels.push(login.to_lowercase());
                self.save_settings();
            }
        }
        if let Some(id) = mine_now {
            let _ = self.tx.send(Cmd::MineNow(id));
        }
        if let Some(g) = details {
            self.detail = Some(g);
        }
        if let Some((g, m)) = set {
            self.set_mode(&g, m);
        }
    }

    pub(crate) fn login_view(&mut self, ui: &mut egui::Ui, s: &Shared) {
        ui.add_space(30.0);
        card(ui, None, |ui| match &s.login {
            LoginUi::None | LoginUi::Failed(_) => {
                ui.label(RichText::new("Welcome").heading());
                ui.label(RichText::new("Log in with Twitch to start mining drops. You get a short code to enter on twitch.tv, so no password goes into this app.").color(pal().dim));
                if let LoginUi::Failed(m) = &s.login {
                    ui.colored_label(pal().red, m);
                } else if !s.message.is_empty() {
                    ui.label(RichText::new(&s.message).color(pal().dim));
                }
                ui.add_space(4.0);
                let b = egui::Button::new(RichText::new("Log in with Twitch").size(17.0).strong().color(Color32::WHITE)).fill(pal().accent).min_size(egui::vec2(220.0, 40.0));
                if ui.add(b).clicked() {
                    let _ = self.tx.send(Cmd::Login);
                }
            }
            LoginUi::Starting => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Asking Twitch for a code…");
                });
            }
            LoginUi::Code { code, url, expires } => {
                ui.label(RichText::new("STEP 1").small().strong().color(pal().accent_soft));
                ui.horizontal(|ui| {
                    if ui.link(url).clicked() {
                        ui.ctx().open_url(egui::OpenUrl::new_tab(url));
                    }
                    if ui.button("Open page").clicked() {
                        ui.ctx().open_url(egui::OpenUrl::new_tab(url));
                    }
                });
                ui.add_space(6.0);
                ui.label(RichText::new("STEP 2").small().strong().color(pal().accent_soft));
                ui.label("Enter this code, then press Authorize:");
                ui.label(RichText::new(code).size(44.0).strong().monospace().color(pal().accent_soft));
                ui.horizontal(|ui| {
                    if ui.button("Copy code").clicked() {
                        ui.ctx().copy_text(code.clone());
                    }
                    if ui.button("Cancel").clicked() {
                        let _ = self.tx.send(Cmd::CancelLogin);
                    }
                });
                let left = (*expires - Utc::now()).num_minutes().max(0);
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(RichText::new(format!("Waiting for you. The code works for {left} more min.")).color(pal().dim));
                });
                ui.ctx().request_repaint_after(std::time::Duration::from_secs(30));
            }
        });
    }
}

//! Games tab (search, status chips, sort, per-game summary, reorderable priority) and the campaign timeline drawer.

use crate::state::*;
use crate::stats;
use crate::ui::*;
use eframe::egui::{self, Color32, CornerRadius, RichText};

#[derive(Clone, Copy)]
enum Bulk {
    Auto,
    ClearPriority,
    PinUnlinked,
}

struct Row {
    name: String,
    art: String,
    mode: Mode,
    sum: stats::GameSummary,
    link: Option<String>,
}

impl App {
    pub(crate) fn games_view(&mut self, ui: &mut egui::Ui, s: &Shared) {
        let art_of = |name: &str| s.games.iter().find(|g| g.name.eq_ignore_ascii_case(name)).map(|g| g.art.clone()).unwrap_or_default();
        let now = chrono::Utc::now();
        let row = |name: &str, art: String, mode: Mode| Row { sum: stats::summarize(&s.campaigns, name, now), link: stats::link_target(&s.campaigns, name), name: name.to_string(), art, mode };
        // Queue order: priority list (mining order), then Auto, then Never
        let mut rows: Vec<Row> = self.settings.priority.iter().map(|n| row(n, art_of(n), Mode::Priority)).collect();
        for g in s.games.iter().filter(|g| self.mode_of(&g.name) == Mode::Auto) {
            rows.push(row(&g.name, g.art.clone(), Mode::Auto));
        }
        for n in &self.settings.never {
            rows.push(row(n, art_of(n), Mode::Never));
        }
        let total = rows.len();
        let q = self.games_q.trim().to_lowercase();
        let fl = self.games_flags;
        let hide_done = self.games_hide_done;
        let set_aside = |g: &str| s.skipped.iter().any(|k| k.game.eq_ignore_ascii_case(g));
        rows.retain(|r| {
            (q.is_empty() || r.name.to_lowercase().contains(&q))
                && (!fl.campaign || r.sum.campaigns > 0)
                && (!fl.unlinked || r.link.is_some())
                && (!fl.blocked || r.link.is_some() || set_aside(&r.name))
                && (!fl.partial || r.sum.partial())
                && (!hide_done || !(r.sum.drops_total > 0 && r.sum.drops_claimed == r.sum.drops_total))
                && match self.games_status {
                    StatusFilter::All => true,
                    StatusFilter::Priority => r.mode == Mode::Priority,
                    StatusFilter::Auto => r.mode == Mode::Auto,
                    StatusFilter::Never => r.mode == Mode::Never,
                }
        });
        match self.games_sort {
            GameSort::Queue => {}
            GameSort::AZ => rows.sort_by_key(|r| r.name.to_lowercase()),
            GameSort::Expiring => rows.sort_by_key(|r| (r.sum.nearest_end.is_none(), r.sum.nearest_end)),
            GameSort::Active => rows.sort_by_key(|r| std::cmp::Reverse(r.sum.campaigns)),
        }

        ui.label(RichText::new("Priority games mine first, top to bottom; Auto follows.").small().color(pal().dim));
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(10.0, 8.0);
            ui.add(egui::TextEdit::singleline(&mut self.games_q).hint_text("Search games").desired_width(200.0));
            for (f, label) in [(StatusFilter::All, "All"), (StatusFilter::Priority, "Priority"), (StatusFilter::Auto, "Auto"), (StatusFilter::Never, "Never")] {
                if pill(ui, label, self.games_status == f) {
                    self.games_status = f;
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(10.0, 8.0);
            ui.add_sized([34.0, 24.0], egui::Label::new(RichText::new("Sort").small().color(pal().dim)));
            for (f, label) in [(GameSort::Queue, "Queue"), (GameSort::AZ, "A-Z"), (GameSort::Expiring, "Expiring soon"), (GameSort::Active, "Most campaigns")] {
                if pill(ui, label, self.games_sort == f) {
                    self.games_sort = f;
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(10.0, 8.0);
            ui.add_sized([34.0, 24.0], egui::Label::new(RichText::new("Show").small().color(pal().dim)));
            let f = &mut self.games_flags;
            for (on, label) in [
                (&mut f.campaign, "Has campaign"),
                (&mut f.unlinked, "Needs link"),
                (&mut f.blocked, "Unlinked / blocked"),
                (&mut f.partial, "Partly claimed"),
            ] {
                if pill(ui, label, *on) {
                    *on = !*on;
                }
            }
            if pill(ui, "Hide completed", self.games_hide_done) {
                self.games_hide_done = !self.games_hide_done;
            }
        });
        ui.label(RichText::new(format!("{} of {} games", rows.len(), total)).small().color(pal().dim));
        // bulk actions apply to the ticked games; with nothing ticked they act on what the filters show
        self.games_picked.retain(|g| rows.iter().any(|r| &r.name == g));
        let mut bulk: Option<Bulk> = None;
        if !rows.is_empty() {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(8.0, 6.0);
                let n = if self.games_picked.is_empty() { rows.len() } else { self.games_picked.len() };
                let scope = if self.games_picked.is_empty() { format!("shown ({n})") } else { format!("selected ({n})") };
                ui.label(RichText::new(format!("Bulk, {scope}")).small().color(pal().dim));
                for (b, label, tip) in [
                    (Bulk::Auto, "Set Auto", "Move them to Auto (off the priority list, off Never)"),
                    (Bulk::ClearPriority, "Clear priority", "Take them off the priority list; they stay Auto"),
                    (Bulk::PinUnlinked, "Pin unlinked", "Put the games that need an account link at the top of the priority list so the reminder stays in view"),
                ] {
                    if ui.add(egui::Button::new(RichText::new(label).small())).on_hover_text(tip).clicked() {
                        bulk = Some(b);
                    }
                }
                if !self.games_picked.is_empty() && ui.add(egui::Button::new(RichText::new("Clear selection").small())).clicked() {
                    self.games_picked.clear();
                }
            });
        }

        let can_move = self.games_sort == GameSort::Queue && self.games_q.is_empty();
        let mut set: Option<(String, Mode)> = None;
        let mut swap: Option<(usize, usize)> = None;
        let mut top: Option<String> = None;
        let mut open: Option<String> = None;
        let mut pick: Option<(String, bool)> = None;
        let mut note_edit: Option<(String, String)> = None;
        let picked = &self.games_picked;
        let n_priority = self.settings.priority.len();
        let two = self.two;
        let images = &mut self.images;
        let settings = &self.settings;
        grid(ui, two, rows.len(), |ui, i| {
            let r = &rows[i];
            let tint = r.sum.nearest_end.and_then(expiry_tint).filter(|_| r.mode != Mode::Never);
            card(ui, tint, |ui| {
                ui.horizontal(|ui| {
                    picture(ui, images, &r.art, egui::vec2(42.0, 56.0));
                    ui.vertical(|ui| {
                        let name = RichText::new(&r.name).strong();
                        let mut on = picked.contains(&r.name);
                        split_row(ui, 28.0, |ui| clipped(ui, if r.mode == Mode::Never { name.color(pal().dim) } else { name }, &r.name), |ui| {
                            if ui.checkbox(&mut on, "").on_hover_text("Select for the bulk actions above").changed() {
                                pick = Some((r.name.clone(), on));
                            }
                        });
                        if r.sum.campaigns > 0 {
                            let mut line = format!("{} campaign{}", r.sum.campaigns, if r.sum.campaigns == 1 { "" } else { "s" });
                            if r.sum.drops_total > 0 {
                                line = format!("{line} · {}/{} drops claimed", r.sum.drops_claimed, r.sum.drops_total);
                            }
                            ui.label(RichText::new(line).small().color(pal().dim));
                            if let Some(e) = r.sum.nearest_end {
                                ui.label(RichText::new(format!("Nearest end: {}", ends_in(e))).small().color(tint.unwrap_or(pal().dim)));
                            }
                            if let Some(sq) = r.sum.squeeze {
                                squeeze_line(ui, sq);
                            }
                        } else {
                            ui.label(RichText::new("No active campaign").small().color(pal().dim));
                        }
                        ui.horizontal(|ui| {
                            if let Some(m) = mode_picker(ui, r.mode) {
                                set = Some((r.name.clone(), m));
                            }
                        });
                        let mut note = settings.note_for(&r.name).to_string();
                        let edit = egui::TextEdit::singleline(&mut note).hint_text("Add a note").desired_width(f32::INFINITY).font(egui::TextStyle::Small);
                        if ui.add(edit).on_hover_text("A short private note for this game (saved when you click away)").lost_focus() {
                            note_edit = Some((r.name.clone(), note));
                        }
                        // second row: reorder and details together, left-aligned under the picker
                        ui.horizontal(|ui| {
                            ui.spacing_mut().button_padding = egui::vec2(8.0, 2.0);
                            let rank = settings.priority.iter().position(|g| g == &r.name);
                            if let Some(p) = rank {
                                ui.label(RichText::new(format!("#{}", p + 1)).small().strong().color(pal().amber));
                            }
                            if rank != Some(0) && ui.add(egui::Button::new(RichText::new("Make #1").small())).on_hover_text("Put this game at the top of your priority list").clicked() {
                                top = Some(r.name.clone());
                            }
                            if r.mode == Mode::Priority && can_move {
                                if let Some(p) = rank {
                                    if ui.add_enabled(p > 0, egui::Button::new(RichText::new("Up").small())).clicked() {
                                        swap = Some((p, p - 1));
                                    }
                                    if ui.add_enabled(p + 1 < n_priority, egui::Button::new(RichText::new("Down").small())).clicked() {
                                        swap = Some((p, p + 1));
                                    }
                                }
                            }
                            if r.sum.campaigns > 0 && ui.add(egui::Button::new(RichText::new("Details").small())).clicked() {
                                open = Some(r.name.clone());
                            }
                            if let Some(url) = &r.link {
                                ui.label(RichText::new("not linked").small().color(pal().amber)).on_hover_text("This game's account isn't connected, so its drops can't be claimed");
                                let b = egui::Button::new(RichText::new("Link account").small().strong().color(Color32::BLACK)).fill(pal().amber);
                                if ui.add(b).on_hover_text("Opens Twitch so you can connect this game's account").clicked() {
                                    ui.ctx().open_url(egui::OpenUrl::new_tab(url));
                                }
                            }
                        });
                    });
                });
            });
        });
        if rows.is_empty() {
            card(ui, None, |ui| {
                let msg = if total == 0 { "No games with drops yet. Try Sync now." } else { "No game matches this filter." };
                ui.label(RichText::new(msg).color(pal().dim));
            });
        }
        if let Some((g, on)) = pick {
            self.games_picked.retain(|x| x != &g);
            if on {
                self.games_picked.push(g);
            }
        }
        if let Some((g, note)) = note_edit {
            if self.settings.note_for(&g) != note.trim() {
                self.settings.set_note(&g, &note);
                self.save_settings();
            }
        }
        if let Some(b) = bulk {
            let names: Vec<String> = if self.games_picked.is_empty() { rows.iter().map(|r| r.name.clone()).collect() } else { self.games_picked.clone() };
            let unlinked: Vec<String> = rows.iter().filter(|r| r.link.is_some()).map(|r| r.name.clone()).collect();
            self.bulk_apply(b, &names, &unlinked);
        }
        if let Some(g) = top {
            self.make_top(&g);
        }
        let mut changed = false;
        if let Some((a, b)) = swap {
            self.settings.priority.swap(a, b);
            changed = true;
        }
        caption(ui, "OPTIONS");
        if ui.checkbox(&mut self.settings.mine_badges, "Also mine badge and emote campaigns").changed() {
            changed = true;
        }
        if let Some(g) = open {
            self.detail = Some(g);
        }
        if let Some((g, m)) = set {
            self.set_mode(&g, m);
        } else if changed {
            self.save_settings();
        }
    }

    /// Applies a bulk action to `names` (`unlinked` = which of the shown games need a link). One save at the end.
    fn bulk_apply(&mut self, b: Bulk, names: &[String], unlinked: &[String]) {
        let st = &mut self.settings;
        let has = |list: &[String], g: &str| list.iter().any(|n| n.eq_ignore_ascii_case(g));
        match b {
            Bulk::Auto => {
                st.priority.retain(|g| !has(names, g));
                st.never.retain(|g| !has(names, g));
            }
            Bulk::ClearPriority => st.priority.retain(|g| !has(names, g)),
            Bulk::PinUnlinked => {
                let pins: Vec<String> = names.iter().filter(|n| has(unlinked, n)).cloned().collect();
                st.never.retain(|g| !has(&pins, g));
                st.priority.retain(|g| !has(&pins, g));
                for (i, p) in pins.into_iter().enumerate() {
                    st.priority.insert(i, p);
                }
            }
        }
        self.games_picked.clear();
        self.save_settings();
    }

    /// Side window with every active campaign of one game: dates, eligibility and each drop's threshold.
    pub(crate) fn detail_drawer(&mut self, ctx: &egui::Context, s: &Shared) {
        let Some(game) = self.detail.clone() else { return };
        let mut open = true;
        let camps: Vec<&CampaignInfo> = s.campaigns.iter().filter(|c| c.game.eq_ignore_ascii_case(&game)).collect();
        let mut mode_change = None;
        let mut rule_changed = false;
        let mut skip_toggle: Option<String> = None;
        let mut rule = self.settings.rule_for(&game);
        let cur = self.mode_of(&game);
        egui::Window::new(RichText::new(&game).strong())
            .open(&mut open)
            .anchor(egui::Align2::RIGHT_TOP, egui::vec2(-12.0, 12.0))
            .default_width(380.0)
            .max_height(ctx.content_rect().height() - 40.0)
            .collapsible(false)
            .show(ctx, |ui| {
                mode_change = mode_picker(ui, cur);
                ui.add_space(2.0);
                rule_changed |= ui.checkbox(&mut rule.stop_after_drop, "Stop after the current drop, then move to the next game").changed();
                ui.horizontal(|ui| {
                    rule_changed |= ui.checkbox(&mut rule.window, "Only mine between").changed();
                    ui.add_enabled_ui(rule.window, |ui| {
                        rule_changed |= ui.add(egui::DragValue::new(&mut rule.from).range(0..=23).custom_formatter(|v, _| format!("{:02}:00", v as u8))).changed();
                        ui.label("and");
                        rule_changed |= ui.add(egui::DragValue::new(&mut rule.to).range(0..=23).custom_formatter(|v, _| format!("{:02}:00", v as u8))).changed();
                    });
                });
                egui::ScrollArea::vertical().auto_shrink([true, true]).show(ui, |ui| {
                    if camps.is_empty() {
                        ui.label(RichText::new("No active campaign for this game right now.").color(pal().dim));
                    }
                    for c in &camps {
                        let tint = expiry_tint(c.ends);
                        card(ui, tint, |ui| {
                            clipped(ui, RichText::new(&c.name).strong(), &c.name);
                            let local = |t: chrono::DateTime<chrono::Utc>| t.with_timezone(&chrono::Local).format("%b %-d, %-I:%M %p").to_string();
                            ui.label(RichText::new(format!("{} to {}", local(c.starts), local(c.ends))).small().color(pal().dim));
                            ui.label(RichText::new(ends_in(c.ends)).small().strong().color(tint.unwrap_or(pal().dim)));
                            let channels = if c.channels == 0 { "Any channel streaming the game".to_string() } else { format!("{} eligible channels", c.channels) };
                            let link = match c.linked {
                                Some(true) => ("Account linked", pal().green),
                                Some(false) => ("Account NOT linked", pal().amber),
                                None => ("Link status unknown", pal().dim),
                            };
                            if c.linked == Some(false) {
                                let url = if c.link_url.is_empty() { stats::FALLBACK_LINK } else { c.link_url.as_str() };
                                let b = egui::Button::new(RichText::new("Link account").strong().color(Color32::BLACK)).fill(pal().amber);
                                if ui.add(b).on_hover_text("Opens Twitch so you can connect this game's account").clicked() {
                                    ctx.open_url(egui::OpenUrl::new_tab(url));
                                }
                            }
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(channels).small().color(pal().dim));
                                ui.label(RichText::new(link.0).small().color(link.1));
                                if c.badge {
                                    ui.label(RichText::new("badge/emote").small().color(pal().accent_soft));
                                }
                            });
                            if let Some(sq) = stats::squeeze_of(c, chrono::Utc::now()) {
                                squeeze_line(ui, sq);
                            }
                            let skipped = self.settings.campaign_skipped(&c.id);
                            let label = if skipped { "Mine this campaign again" } else { "Skip this campaign" };
                            let tip = "Ignore just this campaign (region-locked, unwanted). The rest of the game keeps mining.";
                            if ui.add(egui::Button::new(RichText::new(label).small())).on_hover_text(tip).clicked() {
                                skip_toggle = Some(c.id.clone());
                            }
                            ui.add_space(4.0);
                            for (i, d) in c.drops.iter().enumerate() {
                                let frac = if d.claimed { 1.0 } else if d.required > 0 { (d.current as f32 / d.required as f32).clamp(0.0, 1.0) } else { 0.0 };
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new(format!("{}.", i + 1)).small().color(pal().dim));
                                    clipped(ui, RichText::new(&d.reward).small().color(if d.claimed { pal().green } else { pal().accent_soft }), &format!("{} ({})", d.reward, d.name));
                                    right(ui, |ui| {
                                        let t = if d.claimed { "claimed".to_string() } else { format!("{} / {}", minutes(d.current), minutes(d.required)) };
                                        ui.label(RichText::new(t).small().monospace().color(pal().dim));
                                    });
                                });
                                ui.add(egui::ProgressBar::new(frac).desired_height(6.0).corner_radius(CornerRadius::same(3)).fill(if d.claimed { pal().green } else { pal().accent }));
                            }
                        });
                    }
                });
            });
        if !open {
            self.detail = None;
        }
        if let Some(id) = skip_toggle {
            let name = camps.iter().find(|c| c.id == id).map(|c| c.name.clone()).unwrap_or_default();
            self.toggle_skip_campaign(&id, &game, &name);
        }
        if let Some(m) = mode_change {
            self.set_mode(&game, m);
        }
        if rule_changed {
            let key = game.to_lowercase();
            if rule == Default::default() {
                self.settings.game_rules.remove(&key);
            } else {
                self.settings.game_rules.insert(key, rule);
            }
            self.save_settings();
        }
    }
}

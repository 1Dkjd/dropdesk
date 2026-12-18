//! History, Event log and Settings tabs.

use crate::miner::Cmd;
use crate::state::*;
use crate::stats;
use crate::store::{self, ChannelPref, TrayClick};
use crate::ui::*;
use chrono::{Local, Utc};
use eframe::egui::{self, Color32, RichText, Stroke};

const RESET_HELP: &str = "Clears: the saved campaign catalogue, link checks, and the set-aside / no-live-channel timers. Keeps: your priority and Never lists, per-campaign skips, game rules and notes, settings, login, claim history and inventory. Then syncs.";

fn clock(e: &LogEntry) -> String {
    e.at.with_timezone(&Local).format("%H:%M:%S").to_string()
}

fn log_line(e: &LogEntry) -> String {
    format!("{} {} {}\n", clock(e), level_name(e.level), e.text)
}

/// The log as text for pasting: repeats folded into "(x N)", redacted when asked.
fn log_text(entries: &[LogEntry], user: Option<&str>, redact: bool) -> String {
    let refs: Vec<&LogEntry> = entries.iter().collect();
    let mut t = String::new();
    for g in stats::group_log(&refs) {
        let mut line = log_line(g.first);
        if g.count > 1 {
            line.pop();
            line.push_str(&format!(" (x{}, last {})\n", g.count, clock(g.last)));
        }
        t.push_str(&line);
    }
    if redact { stats::redact(&t, user.as_slice()) } else { t }
}

impl App {
    /// Nothing personal: version, state, counts, settings and the in-app event log. No account name, no tokens.
    fn diagnostics(&self, s: &Shared) -> String {
        let phase = match s.phase {
            Phase::SignedOut => "signed out",
            Phase::Idle => "idle",
            Phase::Mining => "mining",
            Phase::Paused => "paused",
        };
        let mut t = format!(
            "DropDesk {}\nphase: {phase}\nsynced: {}\ncampaigns: {}  games: {}  owned rewards: {}  claimed here: {}\nsettings: priority={} never={} badges={} refresh={}min boost={}h battery_pause={} channel={:?} webhook={} hotkeys={} tray_click={:?} rules={} updates={}\nproblem: {}\n\n",
            env!("CARGO_PKG_VERSION"),
            s.synced.map(ago).unwrap_or("never".into()),
            s.campaigns.len(),
            s.games.len(),
            s.owned.len(),
            s.history.len(),
            self.settings.priority.len(),
            self.settings.never.len(),
            self.settings.mine_badges,
            self.settings.refresh_minutes,
            self.settings.boost_hours,
            self.settings.pause_on_battery,
            self.settings.channel_pref,
            if self.settings.webhook_url.is_empty() { "off" } else { "set" },
            self.settings.hotkeys,
            self.settings.tray_click,
            self.settings.game_rules.len(),
            self.settings.check_updates,
            s.problem.as_deref().unwrap_or("none"),
        );
        let log: Vec<LogEntry> = s.log.iter().cloned().collect();
        t.push_str(&log_text(&log, s.user.as_deref(), false));
        if self.redact_copy { stats::redact(&t, s.user.as_deref().as_slice()) } else { t }
    }

    // ------------------------------------------------------------------ History

    pub(crate) fn history_view(&mut self, ui: &mut egui::Ui, s: &Shared) {
        let now = Utc::now();
        card(ui, None, |ui| {
            ui.label(RichText::new("CLAIMS").small().strong().color(pal().accent_soft));
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 22.0;
                let stat = |ui: &mut egui::Ui, v: String, l: &str| {
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        ui.label(RichText::new(v).size(20.0).strong().monospace());
                        ui.label(RichText::new(l).small().color(pal().dim));
                    });
                };
                stat(ui, stats::claims_within(&s.history, now, 24).to_string(), "claimed by this app, 24 h");
                stat(ui, stats::claims_within(&s.history, now, 24 * 7).to_string(), "7 days");
                stat(ui, stats::avg_watch_minutes(&s.history).map_or("-".into(), minutes), "avg watch per claim");
                stat(ui, stats::earned_within(&s.owned, now, 1).to_string(), "earned on account, 24 h");
                stat(ui, stats::earned_within(&s.owned, now, 7).to_string(), "7 days");
            });
            ui.label(RichText::new("\"Claimed by this app\" only counts drops DropDesk claimed itself; \"earned on account\" comes from your Twitch inventory and includes claims made anywhere.").small().color(pal().dim));
        });

        caption(ui, "CLAIMS");
        let n_app = s.history.iter().filter(|h| h.by_app()).count();
        let n_out = s.history.len() - n_app;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(10.0, 8.0);
            for (f, label) in [
                (HistSrc::All, format!("All ({})", s.history.len())),
                (HistSrc::App, format!("Claimed by DropDesk ({n_app})")),
                (HistSrc::Twitch, format!("External / Twitch ({n_out})")),
            ] {
                if pill(ui, &label, self.hist_src == f) {
                    self.hist_src = f;
                }
            }
        });
        let shown: Vec<&crate::store::HistoryEntry> = s
            .history
            .iter()
            .filter(|h| match self.hist_src {
                HistSrc::All => true,
                HistSrc::App => h.by_app(),
                HistSrc::Twitch => !h.by_app(),
            })
            .collect();
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(10.0, 8.0);
            if ui.button("Export CSV").on_hover_text("Saves the claims listed below, with campaign, drop ID and who claimed them").clicked() {
                self.export("history", "csv", stats::history_csv(&shown));
            }
            if ui.button("Export JSON").clicked() {
                self.export("history", "json", stats::history_json(&shown));
            }
        });
        if !self.note.is_empty() {
            ui.label(RichText::new(&self.note).small().color(pal().green));
        }
        if shown.is_empty() {
            card(ui, None, |ui| {
                ui.label(RichText::new("Nothing claimed here yet").strong());
                ui.label(RichText::new("Drops this app claims show up here, and rewards that appeared in your inventory without it. Older rewards are in Inventory.").color(pal().dim));
            });
        }
        for h in shown {
            card(ui, None, |ui| {
                ui.horizontal(|ui| {
                    if !h.image.is_empty() {
                        picture(ui, &mut self.images, &h.image, egui::vec2(44.0, 44.0));
                    }
                    ui.vertical(|ui| {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(&h.rewards).strong().color(pal().accent_soft));
                            if !h.by_app() {
                                ui.label(RichText::new("EXTERNAL").small().strong().color(pal().amber)).on_hover_text("Appeared in your Twitch inventory without DropDesk claiming it");
                            }
                        });
                        let line = format!("{} · {}", h.game, h.campaign);
                        let tip = if h.drop_id.is_empty() { line.clone() } else { format!("{line}\nDrop ID {}", h.drop_id) };
                        clipped(ui, RichText::new(&line).small().color(pal().dim), &tip);
                    });
                    right(ui, |ui| {
                        ui.label(RichText::new(h.at.with_timezone(&Local).format("%b %-d, %-I:%M %p").to_string()).small().monospace().color(pal().dim));
                    });
                });
            });
        }

        caption(ui, "SESSION EVENTS");
        let events: Vec<&LogEntry> = s.log.iter().filter(|e| e.level != Level::Info).rev().take(12).collect();
        if events.is_empty() {
            ui.label(RichText::new("No warnings or claims this session.").small().color(pal().dim));
        } else {
            card(ui, None, |ui| {
                for e in events {
                    log_row(ui, e, 1, e.at);
                }
            });
            if ui.small_button("Open event log").clicked() {
                self.tab = Tab::Log;
            }
        }
    }

    // ------------------------------------------------------------------ Event log

    pub(crate) fn log_view(&mut self, ui: &mut egui::Ui, s: &Shared) {
        // three short rows (level pills / search + pause / copy buttons) instead of one crowded line
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(10.0, 8.0);
            for (f, label) in [(LogFilter::All, "All"), (LogFilter::Info, "Info"), (LogFilter::Claims, "Claim"), (LogFilter::Warnings, "Warn"), (LogFilter::Errors, "Error")] {
                if pill(ui, label, self.filter == f) {
                    self.filter = f;
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(10.0, 8.0);
            ui.add(egui::TextEdit::singleline(&mut self.log_search).hint_text("Search").desired_width(180.0));
            let mut frozen = self.log_frozen.is_some();
            if ui.checkbox(&mut frozen, "Pause").on_hover_text("Freeze the list so it stops moving while you read").changed() {
                self.log_frozen = frozen.then(|| s.log.clone());
            }
            if ui.button("Copy log").clicked() {
                let log: Vec<LogEntry> = s.log.iter().cloned().collect();
                ui.ctx().copy_text(log_text(&log, s.user.as_deref(), self.redact_copy));
            }
            if ui.button("Copy diagnostics").on_hover_text("Version, state, settings and this log. Repeated lines are folded.").clicked() {
                ui.ctx().copy_text(self.diagnostics(s));
            }
            ui.checkbox(&mut self.redact_copy, "Redact usernames/tokens").on_hover_text("Replaces the account name with <user>, long token-like strings with <token> and webhook addresses with <webhook> in both copy buttons");
        });
        let source = self.log_frozen.as_ref().unwrap_or(&s.log);
        let q = self.log_search.trim().to_lowercase();
        let rows: Vec<&LogEntry> = source.iter().filter(|e| self.filter.keeps(e.level) && (q.is_empty() || e.text.to_lowercase().contains(&q))).collect();
        if rows.is_empty() {
            card(ui, None, |ui| {
                ui.label(RichText::new("Nothing here").strong());
                ui.label(RichText::new("Events show up as the miner works, or nothing matches the filter.").color(pal().dim));
            });
            return;
        }
        let groups = stats::group_log(&rows);
        let mut do_act: Option<stats::LogAction> = None;
        card(ui, None, |ui| {
            for g in groups {
                log_row(ui, g.last, g.count, g.first.at);
                if matches!(g.last.level, Level::Warn | Level::Error) {
                    if let Some(a) = stats::log_action(&g.last.text) {
                        ui.horizontal(|ui| {
                            ui.add_space(70.0);
                            let (label, tip) = match &a {
                                stats::LogAction::Reauth => ("Re-auth Twitch".to_string(), "Start a new Twitch login"),
                                stats::LogAction::OpenChannel(c) => (format!("Open {c}"), "Open the channel in your browser"),
                                stats::LogAction::ClearCache => ("Clear campaign cache".to_string(), "Forget the saved campaign list and link checks, then sync"),
                            };
                            if ui.small_button(label).on_hover_text(tip).clicked() {
                                do_act = Some(a.clone());
                            }
                        });
                    }
                }
            }
        });
        match do_act {
            Some(stats::LogAction::Reauth) => {
                let _ = self.tx.send(Cmd::Login);
            }
            Some(stats::LogAction::OpenChannel(c)) => ui.ctx().open_url(egui::OpenUrl::new_tab(format!("https://twitch.tv/{c}"))),
            Some(stats::LogAction::ClearCache) => {
                let _ = self.tx.send(Cmd::ResetCache);
            }
            None => {}
        }
    }

    // ------------------------------------------------------------------ Settings

    pub(crate) fn settings_view(&mut self, ui: &mut egui::Ui, s: &Shared) {
        let mut changed = false;
        let two = self.two;
        let mut do_export = false;
        let mut do_reset = false;
        let mut do_test = false;
        let mut do_check = false;
        let mut do_install = false;
        let mut do_restart = false;
        grid(ui, two, 10, |ui, i| match [0, 1, 9, 2, 3, 4, 5, 6, 7, 8][i] {
            0 => card(ui, None, |ui| {
                ui.label(RichText::new("Running").strong());
                if ui.checkbox(&mut self.autostart, "Start with Windows (hidden in the tray)").changed() && !crate::shell::set_autostart(self.autostart) {
                    self.autostart = crate::shell::autostart_enabled();
                }
                let mut keep = !self.settings.quit_on_close;
                if ui.checkbox(&mut keep, "Closing the window keeps mining in the tray").changed() {
                    self.settings.quit_on_close = !keep;
                    changed = true;
                }
                ui.label(RichText::new("Right-click the tray icon for Pause, Sync, Compact mode and Quit. Quit stops mining.").small().color(pal().dim));
            }),
            1 => card(ui, None, |ui| {
                ui.label(RichText::new("Mining behavior").strong());
                ui.horizontal(|ui| {
                    ui.label("Re-read campaigns every");
                    if ui.add(egui::DragValue::new(&mut self.settings.refresh_minutes).range(2..=60).suffix(" min")).changed() {
                        changed = true;
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("Mine Auto games first when they end within");
                    if ui.add(egui::DragValue::new(&mut self.settings.boost_hours).range(0..=72).suffix(" h")).changed() {
                        changed = true;
                    }
                });
                ui.label(RichText::new("0 turns the expiring-soon boost off. Never games are never boosted.").small().color(pal().dim));
                ui.horizontal(|ui| {
                    ui.label("Set a campaign aside after");
                    if ui.add(egui::DragValue::new(&mut self.settings.stall_minutes).range(3..=60).suffix(" min")).changed() {
                        changed = true;
                    }
                    ui.label("without progress");
                });
                ui.label(RichText::new("Usually an account that isn't linked to the game. It comes back after a few hours, or when you restore it on Mining.").small().color(pal().dim));
                ui.label(RichText::new("Blocked channels").small().color(pal().dim));
                let mut unblock: Option<usize> = None;
                for (i, c) in self.settings.blocked_channels.iter().enumerate() {
                    ui.horizontal(|ui| {
                        ui.label(c);
                        if ui.small_button("Unblock").clicked() {
                            unblock = Some(i);
                        }
                    });
                }
                if let Some(i) = unblock {
                    self.settings.blocked_channels.remove(i);
                    changed = true;
                }
                ui.horizontal(|ui| {
                    let r = ui.add(egui::TextEdit::singleline(&mut self.block_input).hint_text("channel name").desired_width(140.0));
                    let go = ui.button("Block").clicked() || (r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)));
                    let login = self.block_input.trim().trim_start_matches('@').to_lowercase();
                    if go && !login.is_empty() && !self.settings.blocked_channels.contains(&login) {
                        self.settings.blocked_channels.push(login);
                        self.block_input.clear();
                        changed = true;
                    }
                });
            }),
            4 => card(ui, None, |ui| {
                ui.label(RichText::new("Channel choice").strong());
                ui.label(RichText::new("When a streamer goes offline or leaves the drop game, switch to a live channel with the:").small().color(pal().dim));
                ui.horizontal(|ui| {
                    for (p, l) in [(ChannelPref::Highest, "Most viewers"), (ChannelPref::Lowest, "Fewest viewers")] {
                        if pill(ui, l, self.settings.channel_pref == p) {
                            self.settings.channel_pref = p;
                            changed = true;
                        }
                    }
                });
                ui.label(RichText::new("Fewest viewers spreads you out; most viewers is steadier.").small().color(pal().dim));
            }),
            5 => card(ui, None, |ui| {
                ui.label(RichText::new("Phone alerts (webhook)").strong());
                let hook = ui.add(egui::TextEdit::singleline(&mut self.settings.webhook_url).password(true).hint_text("Discord or Slack webhook address").desired_width(f32::INFINITY));
                if hook.lost_focus() {
                    self.settings.webhook_url = self.settings.webhook_url.trim().to_string();
                    changed = true;
                }
                let ok = self.settings.webhook_ready();
                if !self.settings.webhook_url.is_empty() && !ok {
                    ui.label(RichText::new("That doesn't look like an https address.").small().color(pal().amber));
                }
                let cool = |ui: &mut egui::Ui, v: &mut u32| ui.add(egui::DragValue::new(v).range(0..=1440).suffix(" min")).changed();
                ui.horizontal(|ui| {
                    changed |= ui.checkbox(&mut self.settings.hook_claim, "A drop is claimed").changed();
                    ui.label(RichText::new("wait").small().color(pal().dim));
                    changed |= cool(ui, &mut self.settings.hook_claim_cooldown);
                });
                ui.horizontal(|ui| {
                    changed |= ui.checkbox(&mut self.settings.hook_expiring, "A campaign ends within").changed();
                    changed |= ui.add(egui::DragValue::new(&mut self.settings.hook_expiring_hours).range(1..=72).suffix(" h")).changed();
                    ui.label(RichText::new("wait").small().color(pal().dim));
                    changed |= cool(ui, &mut self.settings.hook_expiring_cooldown);
                });
                ui.horizontal(|ui| {
                    changed |= ui.checkbox(&mut self.settings.hook_auth, "Your Twitch login expires").changed();
                    ui.label(RichText::new("wait").small().color(pal().dim));
                    changed |= cool(ui, &mut self.settings.hook_auth_cooldown);
                });
                ui.label(RichText::new("\"wait\" is the least time between two alerts of a kind. Campaigns ending in the meantime are sent together in one message.").small().color(pal().dim));
                if ui.add_enabled(ok, egui::Button::new("Send test")).clicked() {
                    do_test = true;
                }
                ui.label(RichText::new("The address is stored on this PC only and never written to the log or an export.").small().color(pal().dim));
            }),
            6 => card(ui, None, |ui| {
                ui.label(RichText::new("Shortcuts").strong());
                changed |= ui.checkbox(&mut self.settings.hotkeys, "Global hotkeys: Ctrl+Alt+P pause or resume, Ctrl+Alt+C compact").changed();
                if self.settings.hotkeys && crate::shell::hotkeys_failed() {
                    ui.label(RichText::new("Another program already uses one of these keys.").small().color(pal().amber));
                }
                ui.label(RichText::new("Clicking the tray icon:").small().color(pal().dim));
                ui.horizontal(|ui| {
                    for (c, l) in [(TrayClick::Open, "Opens the app"), (TrayClick::Compact, "Compact mode"), (TrayClick::Pause, "Pause / resume")] {
                        if pill(ui, l, self.settings.tray_click == c) {
                            self.settings.tray_click = c;
                            changed = true;
                        }
                    }
                });
            }),
            7 => card(ui, None, |ui| {
                ui.label(RichText::new("Account health").strong());
                let mut bad: Vec<&str> = s.campaigns.iter().filter(|c| c.linked == Some(false)).map(|c| c.game.as_str()).collect();
                bad.sort_by_key(|g| g.to_lowercase());
                bad.dedup();
                if bad.is_empty() {
                    ui.label(RichText::new("No game account is waiting to be linked.").small().color(pal().green));
                } else {
                    ui.label(RichText::new("These games need a linked account before drops can be claimed:").small().color(pal().amber));
                    for g in bad {
                        ui.horizontal(|ui| {
                            ui.label(g);
                            if let Some(url) = stats::link_target(&s.campaigns, g) {
                                if ui.small_button("Link account").clicked() {
                                    ui.ctx().open_url(egui::OpenUrl::new_tab(url));
                                }
                            }
                        });
                    }
                }
            }),
            9 => card(ui, None, |ui| {
                ui.label(RichText::new("Appearance").strong());
                ui.label(RichText::new("Theme").small().color(pal().dim));
                ui.horizontal_wrapped(|ui| {
                    for t in crate::theme::ThemeId::ALL {
                        dot(ui, t.palette().accent);
                        if pill(ui, t.label(), self.settings.theme == t) {
                            self.settings.theme = t;
                            crate::theme::set_theme(t);
                            apply_theme(ui.ctx());
                            changed = true;
                        }
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("Picture size");
                    let mut pct = (self.settings.image_scale * 100.0).round();
                    let r = ui.add(egui::Slider::new(&mut pct, (crate::theme::SCALE_MIN * 100.0)..=(crate::theme::SCALE_MAX * 100.0)).step_by(5.0).suffix("%"));
                    if r.changed() {
                        self.settings.image_scale = pct / 100.0;
                        crate::theme::set_scale(self.settings.image_scale);
                    }
                    if r.drag_stopped() || (r.changed() && !r.dragged()) {
                        changed = true;
                    }
                    if ui.small_button("Reset").clicked() {
                        self.settings.image_scale = 1.0;
                        crate::theme::set_scale(1.0);
                        changed = true;
                    }
                });
                ui.label(RichText::new("Scales game art and reward pictures everywhere except the compact window.").small().color(pal().dim));
            }),
            2 => card(ui, None, |ui| {
                ui.label(RichText::new("Notifications").strong());
                changed |= ui.checkbox(&mut self.settings.notify_claim, "Windows toast when a drop is claimed").changed();
                changed |= ui.checkbox(&mut self.settings.notify_error, "Toast on sign-out or a blocked session").changed();
                if ui.button("Show a test notification").clicked() {
                    crate::shell::toast_rich("Drop claimed", "Armament Voucher", "Delta Force · Spring Event", "");
                }
            }),
            3 => card(ui, None, |ui| {
                ui.label(RichText::new("Power").strong());
                changed |= ui.checkbox(&mut self.settings.pause_on_battery, "Pause mining while on battery").changed();
                ui.label(RichText::new("Mining resumes by itself once the PC is plugged in.").small().color(pal().dim));
            }),
            _ => card(ui, None, |ui| {
                ui.label(RichText::new("Diagnostics").strong());
                ui.horizontal_wrapped(|ui| {
                    if ui.button("Export log").on_hover_text("Writes a sanitised diagnostics file to the data folder").clicked() {
                        do_export = true;
                    }
                    if self.confirm_reset {
                        if ui.add(egui::Button::new(RichText::new("Really reset cache?").strong().color(Color32::WHITE)).fill(Color32::from_rgb(160, 55, 55))).clicked() {
                            do_reset = true;
                            self.confirm_reset = false;
                        }
                        if ui.button("Cancel").clicked() {
                            self.confirm_reset = false;
                        }
                    } else if ui.button("Reset cache").on_hover_text(RESET_HELP).clicked() {
                        self.confirm_reset = true;
                    }
                    if ui.button("Open data folder").clicked() {
                        let _ = std::process::Command::new("explorer").arg(store::dir()).spawn();
                    }
                });
                if self.confirm_reset {
                    ui.label(RichText::new(RESET_HELP).small().color(pal().amber));
                }
                if !self.note.is_empty() {
                    ui.label(RichText::new(&self.note).small().color(pal().green));
                }
                ui.add_space(4.0);
                ui.label(RichText::new(format!("About: DropDesk {}", env!("CARGO_PKG_VERSION"))).small().color(pal().dim));
                ui.horizontal_wrapped(|ui| {
                    changed |= ui.checkbox(&mut self.settings.check_updates, "Check for a newer build daily").changed();
                    if ui.button("Check now").clicked() {
                        do_check = true;
                    }
                });
                changed |= ui.checkbox(&mut self.settings.auto_update, "Install updates automatically (they start running at the next restart)").changed();
                if s.update_ready {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(&s.update_stage).small().color(pal().green));
                        if ui.button("Restart now").clicked() {
                            do_restart = true;
                        }
                    });
                } else if let Some(u) = &s.update {
                    ui.label(RichText::new(format!("Version {} is available.", u.version.trim_start_matches('v'))).small().color(pal().green));
                    if !s.update_stage.is_empty() {
                        ui.label(RichText::new(&s.update_stage).small().color(pal().dim));
                    }
                    if u.asset.is_some() && ui.button("Install now").clicked() {
                        do_install = true;
                    }
                    if !u.notes.is_empty() {
                        ui.label(RichText::new(&u.notes).small().color(pal().dim));
                    }
                    if !u.url.is_empty() && ui.small_button("Release notes").clicked() {
                        ui.ctx().open_url(egui::OpenUrl::new_tab(u.url.clone()));
                    }
                } else if !s.update_note.is_empty() {
                    ui.label(RichText::new(&s.update_note).small().color(pal().dim));
                }
            }),
        });
        if do_export {
            let name = format!("diagnostics-{}.txt", Local::now().format("%Y%m%d-%H%M"));
            let path = store::dir().join(&name);
            self.note = match std::fs::write(&path, self.diagnostics(s)) {
                Ok(()) => {
                    let _ = std::process::Command::new("explorer").arg(format!("/select,{}", path.display())).spawn();
                    format!("Saved {name}")
                }
                Err(e) => format!("Export failed: {e}"),
            };
        }
        if do_test {
            let _ = self.tx.send(Cmd::TestWebhook);
            self.note = "Test sent, see the Event log.".into();
        }
        if do_check {
            let _ = self.tx.send(Cmd::CheckUpdate);
        }
        if do_install {
            let _ = self.tx.send(Cmd::InstallUpdate);
        }
        if do_restart {
            crate::shell::restart();
        }
        if do_reset {
            let _ = self.tx.send(Cmd::ResetCache);
            self.note = "Cache cleared, syncing.".into();
        }
        if changed {
            self.save_settings();
        }
    }
}

/// One log line; `count` > 1 means that many identical lines were folded, the first at `first_at`.
fn log_row(ui: &mut egui::Ui, e: &LogEntry, count: usize, first_at: chrono::DateTime<Utc>) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 10.0;
        ui.add(egui::Label::new(RichText::new(clock(e)).monospace().small().color(pal().dim)).wrap_mode(egui::TextWrapMode::Extend));
        let c = match e.level {
            Level::Info => pal().dim,
            Level::Claim => pal().green,
            Level::Warn => pal().amber,
            Level::Error => pal().red,
        };
        // fixed-width level tag so the messages line up
        ui.add_sized([46.0, 16.0], egui::Label::new(RichText::new(level_name(e.level)).small().strong().color(c)).wrap_mode(egui::TextWrapMode::Extend));
        ui.label(&e.text);
        if count > 1 {
            let first = first_at.with_timezone(&Local).format("%H:%M:%S");
            ui.label(RichText::new(format!("x{count}")).small().strong().color(c)).on_hover_text(format!("Repeated {count} times, from {first} to {}", clock(e)));
        }
    });
}

#[allow(dead_code)]
fn _keep(_: Color32, _: Stroke) {}

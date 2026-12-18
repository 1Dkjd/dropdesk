//! History, Event log and Settings tabs.

use crate::miner::Cmd;
use crate::state::*;
use crate::stats;
use crate::store::{self, ChannelPref, TrayClick};
use crate::ui::*;
use chrono::{Local, Utc};
use eframe::egui::{self, Color32, RichText, Stroke};

fn clock(e: &LogEntry) -> String {
    e.at.with_timezone(&Local).format("%H:%M:%S").to_string()
}

fn log_line(e: &LogEntry) -> String {
    format!("{} {} {}\n", clock(e), level_name(e.level), e.text)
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
        for e in s.log.iter() {
            t.push_str(&log_line(e));
        }
        t
    }

    // ------------------------------------------------------------------ History

    pub(crate) fn history_view(&mut self, ui: &mut egui::Ui, s: &Shared) {
        let now = Utc::now();
        card(ui, None, |ui| {
            ui.label(RichText::new("CLAIMS").small().strong().color(PURPLE_SOFT));
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 22.0;
                let stat = |ui: &mut egui::Ui, v: String, l: &str| {
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        ui.label(RichText::new(v).size(20.0).strong().monospace());
                        ui.label(RichText::new(l).small().color(DIM));
                    });
                };
                stat(ui, stats::claims_within(&s.history, now, 24).to_string(), "claimed by this app, 24 h");
                stat(ui, stats::claims_within(&s.history, now, 24 * 7).to_string(), "7 days");
                stat(ui, stats::avg_watch_minutes(&s.history).map_or("-".into(), minutes), "avg watch per claim");
                stat(ui, stats::earned_within(&s.owned, now, 1).to_string(), "earned on account, 24 h");
                stat(ui, stats::earned_within(&s.owned, now, 7).to_string(), "7 days");
            });
            ui.label(RichText::new("\"Claimed by this app\" only counts drops DropDesk claimed itself; \"earned on account\" comes from your Twitch inventory and includes claims made anywhere.").small().color(DIM));
        });

        caption(ui, "CLAIMED BY DROPDESK");
        if s.history.is_empty() {
            card(ui, None, |ui| {
                ui.label(RichText::new("Nothing claimed here yet").strong());
                ui.label(RichText::new("Drops this app claims show up here. Older rewards are in Inventory.").color(DIM));
            });
        }
        for h in &s.history {
            card(ui, None, |ui| {
                ui.horizontal(|ui| {
                    if !h.image.is_empty() {
                        picture(ui, &mut self.images, &h.image, egui::vec2(44.0, 44.0));
                    }
                    ui.vertical(|ui| {
                        ui.label(RichText::new(&h.rewards).strong().color(PURPLE_SOFT));
                        ui.label(RichText::new(format!("{} · {}", h.game, h.campaign)).small().color(DIM));
                    });
                    right(ui, |ui| {
                        ui.label(RichText::new(h.at.with_timezone(&Local).format("%b %-d, %-I:%M %p").to_string()).small().monospace().color(DIM));
                    });
                });
            });
        }

        caption(ui, "SESSION EVENTS");
        let events: Vec<&LogEntry> = s.log.iter().filter(|e| e.level != Level::Info).rev().take(12).collect();
        if events.is_empty() {
            ui.label(RichText::new("No warnings or claims this session.").small().color(DIM));
        } else {
            card(ui, None, |ui| {
                for e in events {
                    log_row(ui, e);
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
                let text: String = s.log.iter().map(log_line).collect();
                ui.ctx().copy_text(text);
            }
            if ui.button("Copy diagnostics").on_hover_text("Version, state, settings and this log. No account name or tokens.").clicked() {
                ui.ctx().copy_text(self.diagnostics(s));
            }
        });
        let source = self.log_frozen.as_ref().unwrap_or(&s.log);
        let q = self.log_search.trim().to_lowercase();
        let rows: Vec<&LogEntry> = source.iter().filter(|e| self.filter.keeps(e.level) && (q.is_empty() || e.text.to_lowercase().contains(&q))).collect();
        if rows.is_empty() {
            card(ui, None, |ui| {
                ui.label(RichText::new("Nothing here").strong());
                ui.label(RichText::new("Events show up as the miner works, or nothing matches the filter.").color(DIM));
            });
            return;
        }
        card(ui, None, |ui| {
            for e in rows {
                log_row(ui, e);
            }
        });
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
        grid(ui, two, 9, |ui, i| match i {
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
                ui.label(RichText::new("Right-click the tray icon for Pause, Sync, Compact mode and Quit. Quit stops mining.").small().color(DIM));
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
                ui.label(RichText::new("0 turns the expiring-soon boost off. Never games are never boosted.").small().color(DIM));
            }),
            4 => card(ui, None, |ui| {
                ui.label(RichText::new("Channel choice").strong());
                ui.label(RichText::new("When a streamer goes offline or leaves the drop game, switch to a live channel with the:").small().color(DIM));
                ui.horizontal(|ui| {
                    for (p, l) in [(ChannelPref::Highest, "Most viewers"), (ChannelPref::Lowest, "Fewest viewers")] {
                        if pill(ui, l, self.settings.channel_pref == p) {
                            self.settings.channel_pref = p;
                            changed = true;
                        }
                    }
                });
                ui.label(RichText::new("Fewest viewers spreads you out; most viewers is steadier.").small().color(DIM));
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
                    ui.label(RichText::new("That doesn't look like an https address.").small().color(AMBER));
                }
                changed |= ui.checkbox(&mut self.settings.hook_claim, "A drop is claimed").changed();
                ui.horizontal(|ui| {
                    changed |= ui.checkbox(&mut self.settings.hook_expiring, "A campaign ends within").changed();
                    changed |= ui.add(egui::DragValue::new(&mut self.settings.hook_expiring_hours).range(1..=72).suffix(" h")).changed();
                });
                changed |= ui.checkbox(&mut self.settings.hook_auth, "Your Twitch login expires").changed();
                if ui.add_enabled(ok, egui::Button::new("Send test")).clicked() {
                    do_test = true;
                }
                ui.label(RichText::new("The address is stored on this PC only and never written to the log or an export.").small().color(DIM));
            }),
            6 => card(ui, None, |ui| {
                ui.label(RichText::new("Shortcuts").strong());
                changed |= ui.checkbox(&mut self.settings.hotkeys, "Global hotkeys: Ctrl+Alt+P pause or resume, Ctrl+Alt+C compact").changed();
                if self.settings.hotkeys && crate::shell::hotkeys_failed() {
                    ui.label(RichText::new("Another program already uses one of these keys.").small().color(AMBER));
                }
                ui.label(RichText::new("Clicking the tray icon:").small().color(DIM));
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
                    ui.label(RichText::new("No game account is waiting to be linked.").small().color(GREEN));
                } else {
                    ui.label(RichText::new("These games need a linked account before drops can be claimed:").small().color(AMBER));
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
            2 => card(ui, None, |ui| {
                ui.label(RichText::new("Notifications").strong());
                changed |= ui.checkbox(&mut self.settings.notify_claim, "Windows toast when a drop is claimed").changed();
                changed |= ui.checkbox(&mut self.settings.notify_error, "Toast on sign-out or a blocked session").changed();
            }),
            3 => card(ui, None, |ui| {
                ui.label(RichText::new("Power").strong());
                changed |= ui.checkbox(&mut self.settings.pause_on_battery, "Pause mining while on battery").changed();
                ui.label(RichText::new("Mining resumes by itself once the PC is plugged in.").small().color(DIM));
            }),
            _ => card(ui, None, |ui| {
                ui.label(RichText::new("Diagnostics").strong());
                ui.horizontal_wrapped(|ui| {
                    if ui.button("Export log").on_hover_text("Writes a sanitised diagnostics file to the data folder").clicked() {
                        do_export = true;
                    }
                    if ui.button("Reset cache").on_hover_text("Forgets the saved campaign catalogue and link checks, then syncs").clicked() {
                        do_reset = true;
                    }
                    if ui.button("Open data folder").clicked() {
                        let _ = std::process::Command::new("explorer").arg(store::dir()).spawn();
                    }
                });
                if !self.note.is_empty() {
                    ui.label(RichText::new(&self.note).small().color(GREEN));
                }
                ui.add_space(4.0);
                ui.label(RichText::new(format!("About: DropDesk {}", env!("CARGO_PKG_VERSION"))).small().color(DIM));
                ui.horizontal_wrapped(|ui| {
                    changed |= ui.checkbox(&mut self.settings.check_updates, "Check for a newer build daily").changed();
                    if ui.button("Check now").clicked() {
                        do_check = true;
                    }
                });
                changed |= ui.checkbox(&mut self.settings.auto_update, "Install updates automatically (they start running at the next restart)").changed();
                if s.update_ready {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(&s.update_stage).small().color(GREEN));
                        if ui.button("Restart now").clicked() {
                            do_restart = true;
                        }
                    });
                } else if let Some(u) = &s.update {
                    ui.label(RichText::new(format!("Version {} is available.", u.version.trim_start_matches('v'))).small().color(GREEN));
                    if !s.update_stage.is_empty() {
                        ui.label(RichText::new(&s.update_stage).small().color(DIM));
                    }
                    if u.asset.is_some() && ui.button("Install now").clicked() {
                        do_install = true;
                    }
                    if !u.notes.is_empty() {
                        ui.label(RichText::new(&u.notes).small().color(DIM));
                    }
                    if !u.url.is_empty() && ui.small_button("Release notes").clicked() {
                        ui.ctx().open_url(egui::OpenUrl::new_tab(u.url.clone()));
                    }
                } else if !s.update_note.is_empty() {
                    ui.label(RichText::new(&s.update_note).small().color(DIM));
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

fn log_row(ui: &mut egui::Ui, e: &LogEntry) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 10.0;
        ui.add(egui::Label::new(RichText::new(clock(e)).monospace().small().color(DIM)).wrap_mode(egui::TextWrapMode::Extend));
        let c = match e.level {
            Level::Info => DIM,
            Level::Claim => GREEN,
            Level::Warn => AMBER,
            Level::Error => RED,
        };
        // fixed-width level tag so the messages line up
        ui.add_sized([46.0, 16.0], egui::Label::new(RichText::new(level_name(e.level)).small().strong().color(c)).wrap_mode(egui::TextWrapMode::Extend));
        ui.label(&e.text);
    });
}

#[allow(dead_code)]
fn _keep(_: Color32, _: Stroke) {}

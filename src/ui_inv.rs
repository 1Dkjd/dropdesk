//! Inventory tab: summary, filters, collapsible groups by game, CSV/JSON export.

use crate::state::*;
use crate::stats;
use crate::ui::*;
use chrono::{Duration, Utc};
use eframe::egui::{self, RichText, UiBuilder};

const ROW: f32 = 74.0;
const NO_GAME: &str = "Game not known";

impl App {
    pub(crate) fn inventory_view(&mut self, ui: &mut egui::Ui, s: &Shared) {
        if s.owned.is_empty() {
            card(ui, None, |ui| {
                ui.label(RichText::new("Nothing here yet").strong());
                ui.label(RichText::new("Rewards you've earned on Twitch show up here after the next sync.").color(DIM));
            });
            return;
        }
        let mut games: Vec<&str> = s.owned.iter().map(|r| r.game.as_str()).filter(|g| !g.is_empty()).collect();
        games.sort_by_key(|g| g.to_lowercase());
        games.dedup();
        let latest = s.owned.iter().filter_map(|r| r.last).max();

        card(ui, None, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(28.0, 10.0);
                // fixed-width blocks so the numbers and their labels never run into each other
                let stat = |ui: &mut egui::Ui, v: String, l: &str| {
                    ui.vertical(|ui| {
                        ui.set_min_width(96.0);
                        ui.spacing_mut().item_spacing.y = 2.0;
                        ui.add(egui::Label::new(RichText::new(v).size(20.0).strong().monospace()).wrap_mode(egui::TextWrapMode::Extend));
                        ui.add(egui::Label::new(RichText::new(l).small().color(DIM)).wrap_mode(egui::TextWrapMode::Extend));
                    });
                };
                stat(ui, s.owned.len().to_string(), "rewards");
                stat(ui, games.len().to_string(), "games known");
                stat(ui, latest.map(|t| t.with_timezone(&chrono::Local).format("%b %-d").to_string()).unwrap_or("-".into()), "latest drop");
            });
        });

        let now = Utc::now();
        let cutoff = match self.inv_range {
            DateRange::All => None,
            DateRange::Days30 => Some(now - Duration::days(30)),
            DateRange::Days90 => Some(now - Duration::days(90)),
            DateRange::Year => Some(now - Duration::days(365)),
        };
        ui.add_space(2.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(10.0, 8.0);
            ui.add(egui::TextEdit::singleline(&mut self.inv_q).hint_text("Search rewards").desired_width(200.0));
            egui::ComboBox::from_id_salt("inv_game")
                .selected_text(if self.inv_game.is_empty() { "All games".to_string() } else { self.inv_game.clone() })
                .width(170.0)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.inv_game, String::new(), "All games");
                    ui.selectable_value(&mut self.inv_game, NO_GAME.to_string(), NO_GAME);
                    for g in &games {
                        ui.selectable_value(&mut self.inv_game, g.to_string(), *g);
                    }
                });
            ui.checkbox(&mut self.inv_group, "Group by game");
            let unknown = s.owned.iter().filter(|r| r.game.is_empty()).count();
            if unknown > 0 && ui.button("Backfill game names").on_hover_text(format!("{unknown} rewards have no game. Matches them against every campaign we know of.")).clicked() {
                let _ = self.tx.send(crate::miner::Cmd::Backfill);
            }
        });
        if !s.backfill_note.is_empty() {
            ui.label(RichText::new(&s.backfill_note).small().color(DIM));
        }
        // date range on its own row so the pills have room
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(10.0, 8.0);
            ui.add_sized([46.0, 24.0], egui::Label::new(RichText::new("Earned").small().color(DIM)));
            for (f, label) in [(DateRange::All, "Any time"), (DateRange::Days30, "Last 30 days"), (DateRange::Days90, "Last 90 days"), (DateRange::Year, "Last year")] {
                if pill(ui, label, self.inv_range == f) {
                    self.inv_range = f;
                }
            }
        });
        let q = self.inv_q.trim().to_lowercase();
        let shown: Vec<&OwnedReward> = s
            .owned
            .iter()
            .filter(|r| q.is_empty() || r.key.contains(&q))
            .filter(|r| match self.inv_game.as_str() {
                "" => true,
                NO_GAME => r.game.is_empty(),
                g => r.game == g,
            })
            .filter(|r| cutoff.is_none_or(|c| r.last.is_some_and(|t| t >= c)))
            .collect();
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(10.0, 8.0);
            ui.add(egui::Label::new(RichText::new(format!("{} of {} rewards", shown.len(), s.owned.len())).small().color(DIM)).wrap_mode(egui::TextWrapMode::Extend));
            if ui.button("Export CSV").on_hover_text("Saves the rewards listed below in the data folder").clicked() {
                self.export("csv", stats::inventory_csv(&shown));
            }
            if ui.button("Export JSON").on_hover_text("Saves the rewards listed below in the data folder").clicked() {
                self.export("json", stats::inventory_json(&shown));
            }
        });
        if !self.note.is_empty() {
            ui.label(RichText::new(&self.note).small().color(GREEN));
        }
        if shown.is_empty() {
            ui.label(RichText::new("No reward matches these filters.").color(DIM));
            return;
        }
        if !self.inv_group {
            for r in &shown {
                self.reward_row(ui, r);
            }
            return;
        }
        // groups: known games A-Z, then the unknown pile last
        let mut groups: Vec<(&str, Vec<&OwnedReward>)> = Vec::new();
        for r in &shown {
            let g = r.game.as_str();
            match groups.iter_mut().find(|(n, _)| *n == g) {
                Some((_, v)) => v.push(r),
                None => groups.push((g, vec![r])),
            }
        }
        groups.sort_by_key(|(g, _)| (g.is_empty(), g.to_lowercase()));
        // a search or game filter narrows things down enough to open the groups
        let open = !q.is_empty() || !self.inv_game.is_empty();
        for (g, items) in groups {
            let name = if g.is_empty() { NO_GAME } else { g };
            let count: u32 = items.iter().map(|r| r.count).sum();
            let title = format!("{name}  ({} reward{}, {count} total)", items.len(), if items.len() == 1 { "" } else { "s" });
            egui::CollapsingHeader::new(RichText::new(title).strong().color(PURPLE_SOFT))
                .id_salt(("inv", name, open))
                .default_open(open)
                .show(ui, |ui| {
                    for r in items {
                        self.reward_row(ui, r);
                    }
                });
        }
    }

    /// One reward row with a fixed height, so only the visible rows are drawn (and only their pictures fetched).
    fn reward_row(&mut self, ui: &mut egui::Ui, r: &OwnedReward) {
        let w = ui.available_width();
        let (rect, _) = ui.allocate_exact_size(egui::vec2(w, ROW), egui::Sense::hover());
        if !ui.is_rect_visible(rect) {
            return;
        }
        ui.scope_builder(UiBuilder::new().max_rect(rect), |ui| {
            card(ui, None, |ui| {
                ui.horizontal(|ui| {
                    if !r.image.is_empty() {
                        picture(ui, &mut self.images, &r.image, egui::vec2(32.0, 32.0));
                    }
                    let name = if r.count > 1 { format!("{}  x{}", r.name, r.count) } else { r.name.clone() };
                    ui.vertical(|ui| {
                        ui.label(RichText::new(name).strong().color(PURPLE_SOFT));
                        if !r.game.is_empty() {
                            ui.label(RichText::new(&r.game).small().color(DIM));
                        }
                    });
                    right(ui, |ui| {
                        if let Some(t) = r.last {
                            ui.label(RichText::new(t.with_timezone(&chrono::Local).format("%b %-d, %Y").to_string()).small().monospace().color(DIM));
                        }
                    });
                });
            });
        });
    }

    fn export(&mut self, ext: &str, body: String) {
        let name = format!("inventory-{}.{ext}", chrono::Local::now().format("%Y%m%d-%H%M"));
        let path = crate::store::dir().join(&name);
        match std::fs::write(&path, body) {
            Ok(()) => {
                self.note = format!("Saved {name} in the data folder.");
                let _ = std::process::Command::new("explorer").arg(format!("/select,{}", path.display())).spawn();
            }
            Err(e) => self.note = format!("Export failed: {e}"),
        }
    }
}

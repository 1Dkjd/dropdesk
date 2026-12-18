#![cfg_attr(not(test), windows_subsystem = "windows")]

mod auth;
mod brand;
mod catalog;
mod consts;
mod dlog;
mod gql;
mod http;
mod imgs;
mod miner;
mod model;
mod rules;
mod shell;
mod state;
mod stats;
mod store;
mod ui;
mod ui_games;
mod ui_inv;
mod ui_misc;
mod watch;

fn main() -> eframe::Result {
    if !shell::single_instance() {
        return Ok(());
    }
    // started by Windows at logon: go straight to the tray
    let hidden = std::env::args().any(|a| a == "--minimized");
    let opts = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_visible(!hidden)
            .with_inner_size([460.0, 640.0])
            .with_min_inner_size([360.0, 420.0])
            .with_title("DropDesk")
            .with_icon(brand::window_icon()),
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };
    eframe::run_native("DropDesk", opts, Box::new(|cc| Ok(Box::new(ui::App::new(cc)))))
}

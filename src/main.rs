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
mod sha256;
mod shell;
mod state;
mod stats;
mod store;
mod theme;
mod ui;
mod ui_games;
mod ui_inv;
mod ui_misc;
mod watch;

fn main() -> eframe::Result {
    // after an update the old copy is still exiting: give it a moment to let go of the single-instance lock
    let restarted = std::env::args().any(|a| a == "--restarted");
    let mut tries = 0;
    while !shell::single_instance() {
        tries += 1;
        if !restarted || tries > 25 {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(300));
    }
    shell::remove_old_exe();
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

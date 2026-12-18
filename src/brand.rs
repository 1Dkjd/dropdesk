//! App icon and the two-tone "DropDesk" wordmark.
use eframe::egui::{self, Color32, FontFamily};
use std::sync::Arc;

pub const DROP: Color32 = Color32::from_rgb(0xA9, 0x70, 0xFF);
pub const DESK: Color32 = Color32::from_rgb(0xEF, 0xEF, 0xF1);

const ICON_256: &[u8] = include_bytes!("../assets/icon-256.png");
const ICON_64: &[u8] = include_bytes!("../assets/icon-64.png");
const ICON_32: &[u8] = include_bytes!("../assets/icon-32.png");

fn decode(png: &[u8]) -> (Vec<u8>, u32, u32) {
    let im = image::load_from_memory(png).expect("icon png").to_rgba8();
    let (w, h) = im.dimensions();
    (im.into_raw(), w, h)
}

/// Window / taskbar icon.
pub fn window_icon() -> egui::IconData {
    let (rgba, width, height) = decode(ICON_256);
    egui::IconData { rgba, width, height }
}

/// 32x32 RGBA pixels for the tray icon.
pub fn tray_pixels() -> Vec<u8> {
    decode(ICON_32).0
}

pub fn logo_texture(ctx: &egui::Context) -> egui::TextureHandle {
    let (rgba, w, h) = decode(ICON_64);
    let img = egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &rgba);
    ctx.load_texture("logo", img, egui::TextureOptions::LINEAR)
}

/// Wordmark fonts: Segoe UI Bold for "Drop", Segoe UI for "Desk", read from the Windows fonts folder
/// (nothing is bundled). If they are missing the default font is used.
pub fn wordmark_fonts(ctx: &egui::Context) -> (FontFamily, FontFamily) {
    let dir = std::env::var_os("WINDIR").map(|w| std::path::PathBuf::from(w).join("Fonts"));
    let Some(dir) = dir else { return (FontFamily::Proportional, FontFamily::Proportional) };
    let (Ok(bold), Ok(regular)) = (std::fs::read(dir.join("segoeuib.ttf")), std::fs::read(dir.join("segoeui.ttf"))) else {
        return (FontFamily::Proportional, FontFamily::Proportional);
    };
    let mut fd = egui::FontDefinitions::default();
    fd.font_data.insert("wm_bold".into(), Arc::new(egui::FontData::from_owned(bold)));
    fd.font_data.insert("wm_regular".into(), Arc::new(egui::FontData::from_owned(regular)));
    let (b, r) = (FontFamily::Name("wm_bold".into()), FontFamily::Name("wm_regular".into()));
    fd.families.insert(b.clone(), vec!["wm_bold".into()]);
    fd.families.insert(r.clone(), vec!["wm_regular".into()]);
    ctx.set_fonts(fd);
    (b, r)
}

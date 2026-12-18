//! Colour themes and the picture-size setting. The palette in use is global, so any drawing code can read it
//! with `pal()` without being handed the settings.

use eframe::egui::Color32;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicU8, AtomicU32, Ordering};

#[derive(Clone, Copy)]
pub struct Palette {
    pub light: bool,
    pub bg: Color32,
    pub side: Color32,
    pub card: Color32,
    pub line: Color32,
    pub accent: Color32,
    pub accent_soft: Color32,
    pub text: Color32,
    pub dim: Color32,
    pub green: Color32,
    pub amber: Color32,
    pub red: Color32,
}

const fn c(r: u8, g: u8, b: u8) -> Color32 {
    Color32::from_rgb(r, g, b)
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ThemeId {
    #[default]
    Twitch,
    Midnight,
    Forest,
    Ember,
    Light,
}

impl ThemeId {
    pub const ALL: [ThemeId; 5] = [ThemeId::Twitch, ThemeId::Midnight, ThemeId::Forest, ThemeId::Ember, ThemeId::Light];

    pub fn label(self) -> &'static str {
        match self {
            ThemeId::Twitch => "Twitch purple",
            ThemeId::Midnight => "Midnight blue",
            ThemeId::Forest => "Forest",
            ThemeId::Ember => "Ember",
            ThemeId::Light => "Light",
        }
    }

    pub fn palette(self) -> &'static Palette {
        &PALETTES[self as usize]
    }
}

static PALETTES: [Palette; 5] = [
    Palette {
        light: false,
        bg: c(14, 14, 16),
        side: c(18, 18, 22),
        card: c(24, 24, 28),
        line: c(42, 42, 50),
        accent: c(145, 70, 255),
        accent_soft: c(177, 140, 255),
        text: Color32::from_gray(232),
        dim: Color32::from_gray(140),
        green: c(70, 200, 110),
        amber: c(230, 170, 50),
        red: c(240, 100, 100),
    },
    Palette {
        light: false,
        bg: c(9, 13, 25),
        side: c(12, 17, 32),
        card: c(17, 24, 42),
        line: c(36, 49, 82),
        accent: c(58, 130, 246),
        accent_soft: c(125, 178, 255),
        text: c(230, 236, 248),
        dim: c(135, 148, 175),
        green: c(70, 200, 120),
        amber: c(230, 170, 50),
        red: c(240, 105, 105),
    },
    Palette {
        light: false,
        bg: c(12, 18, 14),
        side: c(15, 23, 17),
        card: c(20, 29, 23),
        line: c(37, 55, 42),
        accent: c(40, 150, 85),
        accent_soft: c(120, 212, 150),
        text: c(228, 238, 230),
        dim: c(133, 150, 138),
        green: c(90, 215, 125),
        amber: c(230, 175, 55),
        red: c(240, 105, 100),
    },
    Palette {
        light: false,
        bg: c(20, 13, 12),
        side: c(26, 17, 15),
        card: c(32, 22, 19),
        line: c(62, 42, 37),
        accent: c(224, 98, 40),
        accent_soft: c(255, 163, 112),
        text: c(242, 230, 224),
        dim: c(156, 138, 130),
        green: c(90, 205, 120),
        amber: c(236, 180, 60),
        red: c(242, 100, 100),
    },
    Palette {
        light: true,
        bg: c(243, 243, 247),
        side: c(233, 233, 240),
        card: c(255, 255, 255),
        line: c(216, 216, 226),
        accent: c(118, 52, 225),
        accent_soft: c(104, 56, 200),
        text: c(24, 24, 32),
        dim: c(100, 100, 114),
        green: c(18, 140, 66),
        amber: c(168, 104, 0),
        red: c(198, 48, 48),
    },
];

static CURRENT: AtomicU8 = AtomicU8::new(0);
/// Picture size multiplier, stored as f32 bits.
static IMAGE_SCALE: AtomicU32 = AtomicU32::new(0x3f80_0000); // 1.0

pub const SCALE_MIN: f32 = 0.6;
pub const SCALE_MAX: f32 = 2.0;

pub fn pal() -> &'static Palette {
    &PALETTES[CURRENT.load(Ordering::Relaxed) as usize % PALETTES.len()]
}

pub fn set_theme(t: ThemeId) {
    CURRENT.store(t as u8, Ordering::Relaxed);
}

pub fn set_scale(s: f32) {
    IMAGE_SCALE.store(s.clamp(SCALE_MIN, SCALE_MAX).to_bits(), Ordering::Relaxed);
}

pub fn scale() -> f32 {
    f32::from_bits(IMAGE_SCALE.load(Ordering::Relaxed))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_theme_has_a_palette_and_scale_is_clamped() {
        for t in ThemeId::ALL {
            assert_eq!(t.palette().light, t == ThemeId::Light);
            assert!(!t.label().is_empty());
        }
        set_scale(9.0);
        assert_eq!(scale(), SCALE_MAX);
        set_scale(0.0);
        assert_eq!(scale(), SCALE_MIN);
        set_scale(1.0);
    }

    #[test]
    fn an_old_settings_file_without_theme_still_loads() {
        let s: crate::store::Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(s.theme, ThemeId::Twitch);
        assert_eq!(s.image_scale, 1.0);
    }
}

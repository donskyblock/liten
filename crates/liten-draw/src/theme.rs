//! Colours, derived from the settings.

use std::sync::RwLock;

use crate::{config::Config, mix, wallpaper, Rgba};

#[derive(Clone, Copy)]
pub struct Theme {
    pub light: bool,
    /// Translucent panels over the wallpaper.
    pub base: Rgba,
    /// Popups.
    pub solid: Rgba,
    /// App windows: opaque.
    pub window: Rgba,
    pub sidebar: Rgba,
    /// Buttons, cards and fields.
    pub raised: Rgba,
    pub hover: Rgba,
    /// Hairlines.
    pub border: Rgba,
    pub text: Rgba,
    pub muted: Rgba,
    pub accent: Rgba,
    /// Text on the accent colour.
    pub ink: Rgba,
    pub danger: Rgba,
    pub success: Rgba,
    pub warning: Rgba,
}

const DARK: Theme = Theme {
    light: false,
    base: [20, 21, 29, 226],
    solid: [27, 28, 38, 250],
    window: [24, 25, 33, 255],
    sidebar: [31, 32, 43, 255],
    raised: [43, 45, 59, 255],
    hover: [58, 61, 79, 255],
    border: [255, 255, 255, 22],
    text: [233, 235, 245, 255],
    muted: [150, 154, 176, 255],
    accent: [137, 180, 250, 255],
    ink: [20, 22, 34, 255],
    danger: [243, 120, 140, 255],
    success: [130, 214, 150, 255],
    warning: [248, 200, 110, 255],
};

static CURRENT: RwLock<Theme> = RwLock::new(DARK);

pub fn theme() -> Theme {
    CURRENT.read().map_or(DARK, |t| *t)
}

impl Theme {
    /// The background of a selected item: a tint, so that text on it stays readable.
    pub fn selected(&self) -> Rgba {
        mix(self.window, self.accent, if self.light { 0.22 } else { 0.28 })
    }
}

/// The colour behind a name from the settings, as used in the dark themes.
pub fn accent_of(name: &str, config: &Config) -> Rgba {
    match name {
        "blue" => [137, 180, 250, 255],
        "purple" => [190, 160, 250, 255],
        "pink" => [245, 165, 210, 255],
        "red" => [245, 145, 150, 255],
        "green" => [140, 220, 160, 255],
        "teal" => [125, 215, 210, 255],
        "yellow" => [240, 210, 125, 255],
        "orange" => [250, 175, 115, 255],
        _ => wallpaper::accent(config),
    }
}

fn build(config: &Config) -> Theme {
    let mut t = DARK;
    match config.get("theme") {
        "light" => {
            t = Theme {
                light: true,
                base: [246, 247, 251, 232],
                solid: [250, 250, 253, 252],
                window: [252, 252, 254, 255],
                sidebar: [241, 242, 247, 255],
                raised: [232, 234, 241, 255],
                hover: [217, 220, 231, 255],
                border: [20, 24, 50, 28],
                text: [28, 30, 44, 255],
                muted: [98, 102, 124, 255],
                danger: [206, 52, 78, 255],
                success: [34, 142, 70, 255],
                warning: [178, 116, 10, 255],
                ..t
            }
        }
        "black" => {
            t.base = [0, 0, 0, 235];
            t.solid = [10, 10, 13, 252];
            t.window = [0, 0, 0, 255];
            t.sidebar = [10, 10, 13, 255];
            t.raised = [28, 28, 35, 255];
            t.hover = [44, 44, 55, 255];
        }
        _ => {}
    }
    t.accent = accent_of(config.get("accent"), config);
    // Pastels vanish on a light background: deepen them and switch to light lettering.
    if t.light {
        for c in &mut t.accent[..3] {
            *c = (*c as u16 * 58 / 100) as u8;
        }
        t.ink = [255, 255, 255, 255];
    }
    t
}

pub fn apply(config: &Config) {
    let built = build(config);
    if let Ok(mut current) = CURRENT.write() {
        *current = built;
    }
}

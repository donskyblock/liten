//! What each surface looks like. Drawing also says where things can be clicked.

mod bar;
mod calendar;
mod controls;
mod dock;
mod launcher;
mod other;
mod toasts;

use liten_draw::{border, icon, mix, round_rect, shadow, theme, Rgba, Text, Weight};
use liten_win::Rect;
use liten_draw::Sheet;

use crate::model::{Act, Area, Kind, Model};

pub use bar::BAR_H;
pub use dock::Geometry;
pub use launcher::{follow, move_selection};
pub use other::{matching, CLIP};

/// Room around a popup for its shadow.
pub const EDGE: f32 = 16.0;

/// One surface while it is being drawn.
pub struct Canvas<'a, 'b> {
    pub p: &'a mut Sheet<'b>,
    pub t: &'a Text,
    pub hover: Option<&'a Act>,
    pub areas: Vec<Area>,
}

impl Canvas<'_, '_> {
    /// Makes a place clickable, and says whether the pointer is on it.
    pub fn put(&mut self, rect: Rect, act: Act) -> bool {
        let hot = self.hover == Some(&act);
        self.areas.push(Area { rect, act });
        hot
    }

    /// Like `put`, but only the part inside `view` counts, for lists that scroll.
    pub fn put_in(&mut self, view: Rect, rect: Rect, act: Act) -> bool {
        let (top, bottom) = (rect.y.max(view.y), rect.bottom().min(view.bottom()));
        self.put(Rect::new(rect.x, top, rect.w, (bottom - top).max(0.0)), act)
    }

    /// The background of a popup.
    pub fn panel(&mut self, r: Rect, radius: f32) {
        let c = theme();
        shadow(self.p, r.x, r.y, r.w, r.h, radius, EDGE - 2.0);
        r.fill(self.p, radius, c.solid);
        r.outline(self.p, radius, 1.0, c.border);
        self.areas.push(Area { rect: r, act: Act::Nothing });
    }

    /// A round button with just an icon.
    pub fn round_button(&mut self, x: f32, y: f32, r: f32, name: &str, act: Act) {
        let c = theme();
        let hot = self.put(Rect::new(x - r, y - r, r * 2.0, r * 2.0), act);
        round_rect(self.p, x - r, y - r, r * 2.0, r * 2.0, r, if hot { c.hover } else { c.raised });
        icon(self.p, name, x, y, r * 1.05, c.text);
    }

    /// A small word that can be clicked, ending at `right`.
    pub fn link(&mut self, right: f32, mid: f32, label: &str, act: Act) {
        let c = theme();
        let w = self.t.width(label, 12.0) + 16.0;
        let r = Rect::new(right - w, mid - 12.0, w, 24.0);
        if self.put(r, act) {
            r.fill(self.p, 7.0, c.raised);
        }
        self.t.centre(self.p, label, r.mid().0, mid, 12.0, c.accent, Weight::Regular);
    }

    /// A track with a knob. The clickable part is taller than it looks.
    pub fn slider(&mut self, r: Rect, value: f32, dim: bool, act: Act) {
        let c = theme();
        let hot = self.put(Rect::new(r.x, r.y - 5.0, r.w, r.h + 10.0), act);
        let mid = r.mid().1;
        let value = value.clamp(0.0, 1.0);
        round_rect(self.p, r.x, mid - 3.0, r.w, 6.0, 3.0, c.hover);
        let knob = r.x + 8.0 + (r.w - 16.0) * value;
        let tint = if dim { c.muted } else { c.accent };
        round_rect(self.p, r.x, mid - 3.0, knob - r.x, 6.0, 3.0, tint);
        let size = if hot { 9.0 } else { 8.0 };
        round_rect(self.p, knob - size, mid - size, size * 2.0, size * 2.0, size, if dim { c.muted } else { mix(c.accent, [255, 255, 255, 255], 0.25) });
    }

    /// Draws a list that may stick out above or below `view`, and hides what does.
    pub fn clip(&mut self, view: Rect, draw: impl FnOnce(&mut Self)) {
        let scale = self.p.scale();
        let row = self.p.pixels().width() as usize * 4;
        let end = self.p.pixels().data_mut().len();
        let line = |y: f32| (y.max(0.0) * scale).round() as usize * row;
        let top = line(view.y).min(end);
        let bottom = line(view.bottom()).clamp(top, end);
        let above = self.p.pixels().data_mut()[..top].to_vec();
        let below = self.p.pixels().data_mut()[bottom..].to_vec();
        draw(self);
        self.p.pixels().data_mut()[..top].copy_from_slice(&above);
        self.p.pixels().data_mut()[bottom..].copy_from_slice(&below);
    }
}

/// "3 windows", "1 window".
pub fn count(n: usize, one: &str) -> String {
    if n == 1 { format!("1 {one}") } else { format!("{n} {one}s") }
}

/// The hairline between parts of a popup.
fn line(p: &mut Sheet, x: f32, y: f32, w: f32) {
    round_rect(p, x, y, w, 1.0, 0.0, theme().border);
}

fn outlined(p: &mut Sheet, r: Rect, radius: f32, back: Rgba) {
    r.fill(p, radius, back);
    border(p, r.x, r.y, r.w, r.h, radius, 1.0, theme().border);
}

/// How wide a surface is and how tall it may get. Zero means as wide as the screen.
pub fn room(kind: Kind, m: &Model) -> (u32, u32) {
    let popup = |w: f32, h: f32| ((w + EDGE * 2.0) as u32, (h + EDGE * 2.0) as u32);
    let tall = (m.screen.1 - BAR_H as f32 - 24.0).max(300.0);
    match kind {
        Kind::Wallpaper => (0, 0),
        Kind::Bar => (0, BAR_H),
        Kind::Dock => Geometry::of(m).surface(),
        Kind::Clock => (440, 140),
        Kind::Stats => (250, 158),
        Kind::Toasts => popup(360.0, tall.min(640.0)),
        Kind::Osd => popup(250.0, 52.0),
        Kind::Launcher => popup(680.0, 500.0f32.min(tall)),
        Kind::Controls => popup(controls::WIDTH, tall),
        Kind::Calendar => popup(calendar::WIDTH, tall),
        Kind::Clipboard => popup(460.0, 470.0f32.min(tall)),
        Kind::Help => popup(880.0f32.min(m.screen.0 - 60.0), tall),
        Kind::Power => popup(560.0, 190.0),
        Kind::Menu => m.menu.as_ref().map_or((1, 1), |menu| popup(menu.size().0, menu.size().1)),
    }
}

/// Draws a surface and returns how much of its height was used.
pub fn paint(kind: Kind, v: &mut Canvas, m: &mut Model) -> f32 {
    let full = v.p.height();
    match kind {
        Kind::Wallpaper => full,
        Kind::Bar => {
            bar::draw(v, m);
            full
        }
        Kind::Dock => {
            dock::draw(v, m);
            full
        }
        Kind::Clock => {
            other::clock(v, m);
            full
        }
        Kind::Stats => {
            other::stats(v, m);
            full
        }
        Kind::Toasts => toasts::draw(v, m),
        Kind::Osd => {
            other::osd(v, m);
            full
        }
        Kind::Launcher => {
            launcher::draw(v, m);
            full
        }
        Kind::Controls => controls::draw(v, m),
        Kind::Calendar => calendar::draw(v, m),
        Kind::Clipboard => {
            other::clipboard(v, m);
            full
        }
        Kind::Help => other::help(v, m),
        Kind::Power => {
            other::power(v, m);
            full
        }
        Kind::Menu => {
            if let Some(menu) = &m.menu {
                menu.draw(v.p, v.t);
            }
            full
        }
    }
}

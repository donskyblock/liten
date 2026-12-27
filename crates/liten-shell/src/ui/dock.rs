use liten_draw::{alpha, border, circle, icon, image_in, mix, round_rect, theme, Weight};
use liten_win::Rect;

use super::Canvas;
use crate::model::{Act, Model};

const SPACING: f32 = 10.0;
const PAD: f32 = 10.0;
/// Distance from the bottom of the screen.
const GAP: f32 = 8.0;
/// The line before the folders.
const BREAK: f32 = 17.0;
const LABEL: f32 = 34.0;

/// One thing in the dock.
#[derive(Clone, PartialEq, Debug)]
pub struct Slot {
    /// A desktop id, or the app id of windows that belong to no known program.
    pub id: String,
    pub app: Option<usize>,
    pub pinned: bool,
    pub folder: bool,
}

/// Where everything in the dock is.
pub struct Geometry {
    pub slots: Vec<Slot>,
    icon: f32,
    zoom: f32,
}

impl Geometry {
    pub fn of(m: &Model) -> Self {
        let mut slots: Vec<Slot> = Vec::new();
        for id in &m.pinned {
            if let Some(i) = m.apps.iter().position(|a| a.id == *id && !a.folder) {
                // "firefox" and "org.mozilla.firefox" may both be listed but are one program.
                let same = |s: &Slot| s.app.is_some_and(|a| m.apps[a].id == *id || m.apps[a].command.first() == m.apps[i].command.first() && m.apps[a].name == m.apps[i].name);
                if !slots.iter().any(same) {
                    slots.push(Slot { id: id.clone(), app: Some(i), pinned: true, folder: false });
                }
            }
        }
        for w in &m.windows {
            let app = m.app_of(&w.app_id).and_then(|a| m.apps.iter().position(|o| o.id == a.id));
            let id = app.map_or(w.app_id.clone(), |i| m.apps[i].id.clone());
            if !slots.iter().any(|s| s.id == id) {
                slots.push(Slot { id, app, pinned: false, folder: false });
            }
        }
        for (i, app) in m.apps.iter().enumerate().filter(|(_, a)| a.folder) {
            slots.push(Slot { id: app.id.clone(), app: Some(i), pinned: false, folder: true });
        }
        let icon = m.config.number("dock_size").clamp(24.0, 80.0);
        // Many programs on a small screen: shrink rather than run off the edge.
        let most = (m.home.0 - 60.0 - BREAK) / slots.len().max(1) as f32 - SPACING;
        Self { slots, icon: icon.min(most).max(20.0).round(), zoom: m.config.number("dock_zoom").clamp(0.0, 1.0) }
    }

    fn pinned(&self) -> usize {
        self.slots.iter().filter(|s| s.pinned).count()
    }

    /// Where the folders begin.
    fn folders(&self) -> usize {
        self.slots.iter().position(|s| s.folder).unwrap_or(self.slots.len())
    }

    fn width(&self) -> f32 {
        let gap = if self.folders() < self.slots.len() && self.folders() > 0 { BREAK } else { 0.0 };
        self.slots.len() as f32 * (self.icon + SPACING) + PAD * 2.0 - SPACING + gap
    }

    fn body(&self) -> f32 {
        self.icon + 20.0
    }

    /// How far magnified icons may push the ends out on each side.
    fn slack(&self) -> f32 {
        (self.icon * self.zoom * 2.6 + 20.0).ceil()
    }

    pub fn surface(&self) -> (u32, u32) {
        ((self.width() + self.slack() * 2.0) as u32, (self.icon * (1.0 + self.zoom) + 20.0 + LABEL + GAP + 14.0) as u32)
    }

    /// The part of the screen that windows keep clear of.
    pub fn zone(&self) -> i32 {
        (self.body() + GAP * 2.0) as i32
    }

    /// Where the dock takes clicks when it is at rest.
    pub fn region(&self) -> Rect {
        let (_, h) = self.surface();
        Rect::new(self.slack(), h as f32 - self.body() - GAP, self.width(), self.body() + GAP)
    }

    /// The left edge of a slot when nothing is magnified, measured from the dock's own edge.
    fn rest(&self, i: usize) -> f32 {
        PAD + i as f32 * (self.icon + SPACING) + if i >= self.folders() && self.folders() > 0 { BREAK } else { 0.0 }
    }

    /// The slot at a pointer position on the surface. Magnification keeps whatever is under the
    /// pointer under it, so the resting layout is all that is needed.
    pub fn at(&self, x: f32) -> Option<usize> {
        let x = x - self.slack();
        (0..self.slots.len()).find(|&i| x >= self.rest(i) - SPACING / 2.0 && x < self.rest(i) + self.icon + SPACING / 2.0)
    }

    /// Where among the pinned programs something dropped at `x` belongs.
    pub fn drop_at(&self, x: f32) -> usize {
        let x = x - self.slack();
        (0..self.pinned()).filter(|&i| self.rest(i) + self.icon / 2.0 < x).count()
    }

    /// Size and left edge of every icon with the pointer at `x`.
    fn layout(&self, x: f32, grown: f32) -> (Vec<(f32, f32)>, f32, f32) {
        let x = x - self.slack();
        let reach = (self.icon + SPACING) * 2.6;
        let size = |i: usize| {
            let far = ((self.rest(i) + self.icon / 2.0 - x) / reach).clamp(-1.0, 1.0);
            self.icon * (1.0 + self.zoom * grown * (far * std::f32::consts::FRAC_PI_2).cos().powi(2))
        };
        let sizes: Vec<f32> = (0..self.slots.len()).map(size).collect();
        // Where the point under the pointer would end up if everything grew to the right.
        let (mut shift, mut at) = (0.0, 0.0);
        for (i, s) in sizes.iter().enumerate() {
            let growth = s - self.icon;
            let inside = ((x - self.rest(i)) / self.icon).clamp(0.0, 1.0);
            shift += growth * inside;
        }
        let mut out = Vec::with_capacity(sizes.len());
        for (i, s) in sizes.iter().enumerate() {
            out.push((self.slack() + self.rest(i) + at - shift, *s));
            at += s - self.icon;
        }
        (out, self.slack() - shift, self.width() + at)
    }
}

pub fn draw(v: &mut Canvas, m: &mut Model) {
    let c = theme();
    let t = v.t;
    let g = Geometry::of(m);
    let h = v.p.height();
    let dragging = m.dock.drag.as_ref().filter(|d| d.moving);
    let x = m.dock.x.unwrap_or(m.dock.last_x);
    let (places, left, width) = g.layout(x, if dragging.is_some() { 0.0 } else { m.dock.grown });
    // Hidden, the whole dock sits below the edge of the screen.
    let down = (1.0 - m.dock.shown) * (g.body() + GAP + 4.0);
    let top = h - g.body() - GAP + down;
    let body = Rect::new(left, top, width, g.body());
    // Without a background the icons sit on the wallpaper, or on whatever window is there.
    let clear = m.config.get("dock_background") == "clear";
    for i in 0..if clear { 0 } else { 4 } {
        let grow = 4.0 - i as f32;
        round_rect(v.p, body.x - grow, body.y - grow + 2.0, body.w + grow * 2.0, body.h + grow * 2.0, 20.0 + grow, [0, 0, 0, 9]);
    }
    if !clear {
        body.fill(v.p, 20.0, c.base);
        border(v.p, body.x, body.y, body.w, body.h, 20.0, 1.0, c.border);
    }
    // Marks have to stand out against anything, so they are white with a dark edge.
    let ink = if clear { [255, 255, 255, 255] } else { c.text };
    let edge = |v: &mut Canvas, x: f32, y: f32, w: f32, h: f32| {
        if clear {
            round_rect(v.p, x - 1.0, y - 1.0, w + 2.0, h + 2.0, w.min(h) / 2.0 + 1.0, [0, 0, 0, 110]);
        }
    };

    let folders = g.folders();
    if folders > 0 && folders < places.len() {
        let x = (places[folders - 1].0 + places[folders - 1].1 + places[folders].0) / 2.0;
        round_rect(v.p, x - 0.5, top + 12.0, 1.0, g.body() - 24.0, 0.0, alpha(ink, if clear { 120 } else { 50 }));
    }
    let hovered = if dragging.is_none() { m.dock.x.and_then(|x| g.at(x)) } else { None };
    let mut label = None;
    for (i, slot) in g.slots.iter().enumerate() {
        let (mut x, size) = places[i];
        let mut y = top + g.body() - 11.0 - size;
        let act = Act::App(slot.id.clone());
        v.put(Rect::new(x - SPACING / 2.0, y.min(top), size + SPACING, h - y.min(top)), act);
        if let Some((_, since)) = m.dock.bounce.as_ref().filter(|(id, _)| *id == slot.id) {
            // Three hops while a program starts.
            y -= (since.elapsed().as_secs_f32() * std::f32::consts::PI * 2.5).sin().abs() * 14.0;
        }
        let mut fade = 1.0;
        if let Some(drag) = dragging.filter(|d| d.id == slot.id) {
            x = drag.at.0 - size / 2.0;
            y = (drag.at.1 - size / 2.0).clamp(0.0, y);
            // High above the dock it is let go of.
            fade = if drag.at.1 < 0.0 { 0.4 } else { 0.9 };
        }
        let pressed = hovered == Some(i) && m.dock.drag.is_some();
        let app = slot.app.map(|a| &m.apps[a]);
        match app.and_then(|a| a.icon.as_ref()) {
            Some(img) => image_in(v.p, img, x, y, size, size, if pressed { 0.75 } else { fade }),
            None => {
                round_rect(v.p, x, y, size, size, size * 0.24, mix(c.raised, c.accent, 0.25));
                let name = app.map_or(slot.id.as_str(), |a| a.name.as_str());
                let letter: String = name.rsplit('.').next().and_then(|n| n.chars().next()).map(|l| l.to_uppercase().collect()).unwrap_or_default();
                if letter.is_empty() {
                    icon(v.p, "window", x + size / 2.0, y + size / 2.0, size * 0.5, c.text);
                } else {
                    t.centre(v.p, &letter, x + size / 2.0, y + size / 2.0, size * 0.5, c.text, Weight::Bold);
                }
            }
        }
        // A dot for each window, up to three, and a dash under the one in use.
        let windows: Vec<_> = m.windows_of(&slot.id).collect();
        let (mid, low) = (places[i].0 + size / 2.0, top + g.body() - 5.5);
        if windows.iter().any(|w| w.focused) {
            edge(v, mid - 7.0, low - 1.5, 14.0, 3.0);
            round_rect(v.p, mid - 7.0, low - 1.5, 14.0, 3.0, 1.5, if clear { ink } else { c.accent });
        } else if !windows.is_empty() {
            let n = windows.len().min(3);
            let tint = if windows.iter().any(|w| w.urgent) { c.danger } else { alpha(ink, if clear { 255 } else { 190 }) };
            for dot in 0..n {
                let x = mid + (dot as f32 - (n - 1) as f32 / 2.0) * 6.0;
                edge(v, x - 1.9, low - 1.9, 3.8, 3.8);
                circle(v.p, x, low, 1.9, tint);
            }
        }
        if hovered == Some(i) && m.dock.shown > 0.9 {
            let name = app.map_or(slot.id.clone(), |a| a.name.clone());
            label = Some((name, mid, top + g.body() - 11.0 - size));
        }
    }
    if let Some((name, mid, above)) = label {
        let w = t.width(&name, 12.5) + 22.0;
        let x = (mid - w / 2.0).clamp(2.0, (v.p.width() - w - 2.0).max(2.0));
        let r = Rect::new(x, above.min(top) - LABEL + 1.0, w, 26.0);
        r.fill(v.p, 9.0, alpha(c.solid, 250));
        r.outline(v.p, 9.0, 1.0, c.border);
        t.centre(v.p, &name, r.mid().0, r.mid().1, 12.5, c.text, Weight::Regular);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dock(n: usize) -> Geometry {
        let slot = |i: usize| Slot { id: i.to_string(), app: None, pinned: i < n - 1, folder: i == n - 1 };
        Geometry { slots: (0..n).map(slot).collect(), icon: 48.0, zoom: 0.6 }
    }

    #[test]
    fn growing_icons_stay_under_the_pointer_and_on_the_surface() {
        let g = dock(9);
        for step in 0..=60 {
            let x = g.slack() + g.width() * step as f32 / 60.0;
            let (places, left, width) = g.layout(x, 1.0);
            assert!(left >= 0.0 && left + width <= g.surface().0 as f32, "at {x}: {left} {width}");
            assert!(places.windows(2).all(|p| p[0].0 + p[0].1 < p[1].0));
            if let Some(i) = g.at(x) {
                let (at, size) = places[i];
                assert!(x > at - SPACING && x < at + size + SPACING);
            }
        }
    }

    #[test]
    fn drops_land_between_icons() {
        let g = dock(4);
        assert_eq!(g.drop_at(0.0), 0);
        assert_eq!(g.drop_at(g.slack() + g.rest(1)), 1);
        assert_eq!(g.drop_at(9999.0), 3);
    }
}

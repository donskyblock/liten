//! The Displays page. What is connected comes from a file the compositor keeps up to date, and
//! changes go back the same way. Anything that could leave somebody looking at nothing is undone
//! unless they say within a few seconds that they can still see it.

use std::time::{Instant, SystemTime};

use liten_draw::displays::{self, natural_scale, snap, Display, Mode, Place, TRIAL};
use liten_win::widgets::Dialog;

use super::*;

/// The least and most that plain white can be set to, in candela per square metre.
const WHITES: (f32, f32) = (80.0, 480.0);
const TURNS: [&str; 4] = ["Normal", "Turned right", "Upside down", "Turned left"];

#[derive(Clone, PartialEq, Debug)]
pub enum Change {
    On(bool),
    Primary,
    Mode(Mode),
    Scale(f64),
    Turns(u8),
    Adaptive(bool),
    Hdr(bool),
}

#[derive(Clone, PartialEq, Debug)]
pub enum Hit {
    Pick(usize),
    Change(Change),
    Resolutions,
    Rates,
    Scales,
    Rotations,
    White,
}

/// A display on its way to another place in the picture.
struct Drag {
    display: usize,
    /// From its corner to where it was picked up, and where the corner would be now.
    grip: (f32, f32),
    at: (i32, i32),
    moved: bool,
}

#[derive(Default)]
pub struct Screens {
    all: Vec<Display>,
    picked: usize,
    seen: Option<SystemTime>,
    /// How to get from the desktop to the picture of it: first the size, then the offset.
    map: (f32, f32, f32),
    drag: Option<Drag>,
    /// Holding the slider, which is here.
    slider: Option<Rect>,
    /// When it last did something, to not write files faster than anyone can see.
    slid: Option<Instant>,
    trial: Option<Trial>,
}

struct Trial {
    until: Instant,
    before: Vec<Display>,
    dialog: Dialog<()>,
}

fn state_file() -> PathBuf {
    displays::state_file(&std::env::var("WAYLAND_DISPLAY").unwrap_or_default())
}

fn rate(mode: Mode) -> String {
    let hz = mode.rate as f64 / 1000.0;
    if (hz - hz.round()).abs() < 0.02 { format!("{hz:.0} Hz") } else { format!("{hz:.2} Hz") }
}

fn resolution(w: i32, h: i32) -> String {
    format!("{w} × {h}")
}

fn percent(scale: f64) -> String {
    format!("{:.0}%", scale * 100.0)
}

/// Every resolution once, largest first, with the mode to use for it.
fn resolutions(d: &Display) -> Vec<Mode> {
    let mut out: Vec<Mode> = Vec::new();
    for m in &d.modes {
        match out.iter_mut().find(|o| (o.w, o.h) == (m.w, m.h)) {
            Some(known) => known.rate = known.rate.max(m.rate),
            None => out.push(*m),
        }
    }
    out.sort_by_key(|m| std::cmp::Reverse((m.w * m.h, m.w)));
    out
}

/// Every refresh rate this resolution has, fastest first.
fn rates(d: &Display) -> Vec<Mode> {
    let now = d.mode();
    let mut out: Vec<Mode> = d.modes.iter().filter(|m| (m.w, m.h) == (now.w, now.h)).copied().collect();
    out.sort_by_key(|m| std::cmp::Reverse(m.rate));
    // Some come twice, a few thousandths apart. The one in use stays.
    out.dedup_by(|b, a| {
        let same = rate(*a) == rate(*b);
        if same && *b == now {
            *a = *b;
        }
        same
    });
    out
}

/// Makes a change, and says whether it could leave nothing to see.
fn change(all: &mut [Display], i: usize, change: &Change) -> bool {
    let old = all[i].clone();
    let setup = &mut all[i].setup;
    match change {
        Change::On(on) => {
            setup.on = *on;
            setup.primary &= *on;
            if *on {
                // It goes wherever there is room.
                setup.at = None;
            }
            if !all.iter().any(|d| d.setup.on && d.setup.primary) {
                if let Some(d) = all.iter_mut().find(|d| d.setup.on) {
                    d.setup.primary = true;
                }
            }
        }
        Change::Primary => all.iter_mut().enumerate().for_each(|(n, d)| d.setup.primary = n == i),
        Change::Mode(mode) => {
            setup.mode = Some(*mode);
            // A scale that suited the old resolution is not right for another one.
            if (mode.w, mode.h) != (old.mode().w, old.mode().h) && old.scale() == natural_scale(old.mode(), old.size) {
                setup.scale = None;
            }
        }
        Change::Scale(scale) => setup.scale = Some(*scale),
        Change::Turns(turns) => setup.turns = *turns,
        Change::Adaptive(on) => setup.adaptive = *on,
        Change::Hdr(on) => setup.hdr = *on,
    }
    tidy(all);
    *change != Change::Primary
}

/// Closes the gaps that a change of size leaves behind.
fn tidy(all: &mut [Display]) {
    // The main one comes first, as that one stays where it is.
    let mut on: Vec<usize> = (0..all.len()).filter(|&i| all[i].setup.on).collect();
    on.sort_by_key(|&i| !all[i].setup.primary);
    let wanted: Vec<_> = on.iter().map(|&i| (all[i].setup.at, all[i].room())).collect();
    for (i, at) in on.into_iter().zip(displays::arrange(&wanted)) {
        all[i].setup.at = Some(at);
    }
}

fn place(d: &Display) -> Place {
    let ((x, y), (w, h)) = (d.setup.at.unwrap_or_default(), d.room());
    (x, y, w, h)
}

impl Screens {
    /// Looks at what is connected. Returns whether that is new.
    pub fn refresh(&mut self) -> bool {
        let seen = state_file().metadata().and_then(|m| m.modified()).ok();
        if seen == self.seen || self.drag.is_some() || self.slider.is_some() {
            return false;
        }
        self.seen = seen;
        let mut all = displays::parse(&std::fs::read_to_string(state_file()).unwrap_or_default());
        // So that each keeps its number, wherever it stands.
        all.sort_by(|a, b| a.port.cmp(&b.port));
        let name = self.all.get(self.picked).map(|d| d.id.clone());
        self.picked = all.iter().position(|d| Some(&d.id) == name.as_ref()).or(all.iter().position(|d| d.setup.primary)).unwrap_or(0);
        self.all = all;
        true
    }

    fn others(&self, i: usize) -> Vec<Place> {
        self.all.iter().enumerate().filter(|(n, d)| *n != i && d.setup.on).map(|(_, d)| place(d)).collect()
    }

    /// Where a display that is being dragged would end up.
    fn target(&self, drag: &Drag) -> (i32, i32) {
        // Lines up from a few pixels away, whatever the size of the picture.
        snap(drag.at, self.all[drag.display].room(), &self.others(drag.display), (14.0 / self.map.0) as i32)
    }

    pub fn dialog(&mut self) -> Option<&mut Dialog<()>> {
        self.trial.as_mut().map(|t| &mut t.dialog)
    }

    /// Whether the pointer is holding on to something.
    pub fn busy(&self) -> bool {
        self.drag.is_some() || self.slider.is_some()
    }
}

impl Settings {
    /// Puts a new arrangement to use, at first only for a while if it is risky.
    fn use_displays(&mut self, before: Vec<Display>, risky: bool) {
        let mut done = displays::try_out(&self.screens.all);
        if done.is_ok() && !risky {
            done = displays::keep();
        }
        if let Err(err) = done {
            self.screens.all = before;
            self.toast = Some(Toast::new(format!("Not saved: {err}"), true));
        } else if risky {
            let mut dialog = Dialog::new("Keep these display settings?", "", (), "Keep", Style::Primary);
            dialog.buttons[0].0 = "Go back".into();
            self.screens.trial = Some(Trial { until: Instant::now() + TRIAL, before, dialog });
            self.count_down();
        }
    }

    /// Returns whether a trial is going on.
    fn count_down(&mut self) -> bool {
        let Some(trial) = &mut self.screens.trial else { return false };
        let left = trial.until.saturating_duration_since(Instant::now()).as_secs_f32().ceil() as u32;
        if left == 0 {
            self.end_trial(false);
        } else {
            trial.dialog.body = format!("They go back to how they were in {}, in case you cannot see this.", if left == 1 { "1 second".into() } else { format!("{left} seconds") });
        }
        true
    }

    pub fn end_trial(&mut self, keep: bool) {
        let Some(trial) = self.screens.trial.take() else { return };
        if !keep {
            displays::undo();
            self.screens.all = trial.before;
        } else if let Err(err) = displays::keep() {
            self.toast = Some(Toast::new(format!("Not saved: {err}"), true));
        }
    }

    /// Once a second.
    pub fn watch_displays(&mut self) -> bool {
        self.screens.refresh() | self.count_down()
    }

    pub fn change_display(&mut self, what: Change) {
        let i = self.screens.picked;
        if i < self.screens.all.len() {
            let before = self.screens.all.clone();
            let risky = change(&mut self.screens.all, i, &what);
            if self.screens.all != before {
                self.use_displays(before, risky);
            }
        }
    }

    pub fn hit_display(&mut self, hit: Hit, r: Rect, at: (f32, f32)) {
        let i = self.screens.picked;
        let Some(d) = self.screens.all.get(i).cloned() else { return };
        let mut items: Vec<Item<Choice>> = Vec::new();
        let mut offer = |what: Change, on: bool, label: String, hint: &str| items.push(Item::new(Choice::Display(what), if on { "check" } else { "" }, label, hint));
        let now = d.mode();
        match hit {
            Hit::Pick(n) => {
                self.screens.picked = n;
                let (d, (size, x, y)) = (&self.screens.all[n], self.screens.map);
                if d.setup.on && !self.screens.others(n).is_empty() {
                    let corner = d.setup.at.unwrap_or_default();
                    let grip = ((at.0 - x) / size - corner.0 as f32, (at.1 - y) / size - corner.1 as f32);
                    self.screens.drag = Some(Drag { display: n, grip, at: corner, moved: false });
                }
                return;
            }
            Hit::Change(what) => return self.change_display(what),
            Hit::White => {
                self.screens.slider = Some(r);
                self.drag_display(at.0, at.1);
                return;
            }
            Hit::Resolutions => {
                for m in resolutions(&d) {
                    let best = (m.w, m.h) == (d.preferred.w, d.preferred.h);
                    offer(Change::Mode(m), (m.w, m.h) == (now.w, now.h), resolution(m.w, m.h), if best { "Sharpest" } else { "" });
                }
            }
            Hit::Rates => rates(&d).into_iter().for_each(|m| offer(Change::Mode(m), m == now, rate(m), "")),
            Hit::Scales => {
                let best = natural_scale(now, d.size);
                d.scales().into_iter().for_each(|s| offer(Change::Scale(s), s == d.scale(), percent(s), if s == best { "Suggested" } else { "" }));
            }
            Hit::Rotations => (0..4).for_each(|n| offer(Change::Turns(n), n == d.setup.turns, TURNS[n as usize].into(), "")),
        }
        self.menu = Some(Menu::new(&self.text, items, r.x, r.bottom() + 4.0, self.window));
    }

    /// The pointer moved while holding a display or the slider.
    pub fn drag_display(&mut self, x: f32, y: f32) -> bool {
        let s = &mut self.screens;
        if let Some(r) = s.slider {
            let part = ((x - r.x - 8.0) / (r.w - 16.0)).clamp(0.0, 1.0);
            let white = ((WHITES.0 + (WHITES.1 - WHITES.0) * part) / 5.0).round() as u32 * 5;
            let new = std::mem::replace(&mut s.all[s.picked].setup.white, white) != white;
            if new && s.slid.is_none_or(|t| t.elapsed().as_millis() > 80) {
                s.slid = Some(Instant::now());
                let all = s.all.clone();
                self.use_displays(all, false);
            }
            return new;
        }
        let (size, left, top) = s.map;
        let Some(drag) = &mut s.drag else { return false };
        let at = ((((x - left) / size) - drag.grip.0).round() as i32, (((y - top) / size) - drag.grip.1).round() as i32);
        let from = s.all[drag.display].setup.at.unwrap_or_default();
        // A click with an unsteady hand is not a move.
        drag.moved |= ((at.0 - from.0).abs().max((at.1 - from.1).abs())) as f32 * size > 5.0;
        drag.at = at;
        drag.moved
    }

    pub fn drop_display(&mut self) {
        let before = self.screens.all.clone();
        if self.screens.slider.take().is_some() {
            return self.use_displays(before, false);
        }
        let Some(drag) = self.screens.drag.take().filter(|d| d.moved) else { return };
        self.screens.all[drag.display].setup.at = Some(self.screens.target(&drag));
        tidy(&mut self.screens.all);
        if self.screens.all != before {
            self.use_displays(before, false);
        }
    }

    // Drawing

    pub fn paint_displays(&mut self, p: &mut Sheet, x: f32, mut y: f32, w: f32) -> f32 {
        let c = theme();
        let Some(d) = self.screens.all.get(self.screens.picked).cloned() else {
            self.text.draw(p, "Displays can be set up here once Liten is running.", x, y + 10.0, 13.5, c.muted);
            return y + 40.0;
        };
        let back = mix(c.window, c.raised, 0.6);
        let several = self.screens.all.len() > 1;
        if several {
            y = self.paint_arrangement(p, x, y, w);
        }
        let inches = ((d.size.0.pow(2) + d.size.1.pow(2)) as f64).sqrt() / 25.4;
        let about = if inches > 5.0 { format!("{} · {inches:.0} inch", d.port) } else { d.port.clone() };
        self.text.bold(p, &self.text.fit(&d.id, 13.0, w * 0.6), x + 2.0, y + 10.0, 13.0, c.muted);
        self.text.right(p, &about, x + w - 2.0, y + 10.0, 12.0, c.muted);
        y += 26.0;

        let on = d.setup.on;
        let more = self.screens.all.iter().filter(|d| d.setup.on).count() > 1;
        let mut rows: Vec<(&str, String, Control)> = Vec::new();
        if several {
            let about = if on && !more { "The only one that is on" } else { "" };
            rows.push(("Use this display", about.into(), Control::Switch(on, (more || !on).then_some(Change::On(!on)))));
        }
        if on {
            if more {
                let main = d.setup.primary;
                rows.push(("Main display", "Has the dock and the notifications".into(), Control::Switch(main, (!main).then_some(Change::Primary))));
            }
            let now = d.mode();
            rows.push(("Resolution", String::new(), Control::List(resolution(now.w, now.h), Hit::Resolutions)));
            rows.push(("Refresh rate", String::new(), Control::List(rate(now), Hit::Rates)));
            rows.push(("Size of everything", "Text, buttons and windows".into(), Control::List(percent(d.scale()), Hit::Scales)));
            rows.push(("Rotation", String::new(), Control::List(TURNS[d.setup.turns as usize % 4].into(), Hit::Rotations)));
        }
        y = self.paint_rows(p, rows, x, y, w, back) + 22.0;
        if !on {
            return y;
        }
        self.text.bold(p, "Picture", x + 2.0, y + 10.0, 13.0, c.muted);
        y += 26.0;
        let mut rows = Vec::new();
        let hdr = d.setup.hdr && d.can_hdr;
        rows.push(if d.can_hdr {
            let peak = if d.peak > 0 { format!(". This one reaches {} nits", d.peak) } else { String::new() };
            ("HDR", format!("Brighter highlights and richer colours in films and games made for it{peak}"), Control::Switch(hdr, Some(Change::Hdr(!hdr))))
        } else {
            ("HDR", "This display does not have it".into(), Control::None)
        });
        if hdr {
            rows.push(("Brightness of everything else", format!("Plain white is {} nits", d.setup.white), Control::Slider((d.setup.white as f32 - WHITES.0) / (WHITES.1 - WHITES.0))));
        }
        rows.push(if d.can_adapt {
            let on = d.setup.adaptive;
            ("Adaptive sync", "The display waits for each frame, which makes games smoother. May flicker on some".into(), Control::Switch(on, Some(Change::Adaptive(!on))))
        } else {
            ("Adaptive sync", "Not available on this display".into(), Control::None)
        });
        self.paint_rows(p, rows, x, y, w, back) + 22.0
    }

    fn paint_rows(&mut self, p: &mut Sheet, rows: Vec<(&str, String, Control)>, x: f32, mut y: f32, w: f32, back: Rgba) -> f32 {
        let c = theme();
        let tall = |about: &str| if about.is_empty() { 50.0 } else { 62.0 };
        let total: f32 = rows.iter().map(|r| tall(&r.1)).sum();
        Rect::new(x, y, w, total).fill(p, 14.0, back);
        for (i, (label, about, control)) in rows.into_iter().enumerate() {
            let r = Rect::new(x, y, w, tall(&about));
            if i > 0 {
                round_rect(p, x + 18.0, y, w - 36.0, 1.0, 0.0, c.border);
            }
            let mid = r.mid().1;
            let wide = match &control {
                Control::None => 0.0,
                Control::Switch(..) => 40.0,
                Control::List(..) => (w * 0.4).clamp(130.0, 190.0),
                Control::Slider(_) => (w * 0.4).min(260.0),
            };
            let room = w - wide - 52.0;
            let ink = if matches!(control, Control::None) { c.muted } else { c.text };
            self.text.draw(p, &self.text.fit(label, 13.5, room), x + 18.0, if about.is_empty() { mid } else { mid - 10.0 }, 13.5, ink);
            self.text.draw(p, &self.text.fit(&about, 11.5, room), x + 18.0, mid + 10.0, 11.5, c.muted);
            let left = r.right() - 18.0 - wide;
            match control {
                Control::None => {}
                Control::Switch(on, next) => {
                    toggle(p, left, mid - 11.0, on);
                    match next {
                        Some(next) => {
                            self.put(r, Hot::Screen(Hit::Change(next)));
                        }
                        // Nothing to change, so it fades into the background.
                        None => Rect::new(left - 1.0, mid - 12.0, 42.0, 24.0).fill(p, 0.0, alpha(back, 130)),
                    }
                }
                Control::List(now, hit) => {
                    let field = Rect::new(left, mid - 16.0, wide, 32.0);
                    let hover = self.put(field, Hot::Screen(hit));
                    field.fill(p, 9.0, if hover { c.hover } else { c.window });
                    self.text.draw(p, &now, left + 13.0, mid, 13.0, c.text);
                    icon(p, "down", field.right() - 18.0, mid, 14.0, c.muted);
                }
                Control::Slider(value) => {
                    let track = Rect::new(left, mid - 14.0, wide, 28.0);
                    let hover = self.put(track, Hot::Screen(Hit::White)) || self.screens.slider.is_some();
                    round_rect(p, left, mid - 3.0, wide, 6.0, 3.0, c.hover);
                    let knob = left + 8.0 + (wide - 16.0) * value.clamp(0.0, 1.0);
                    round_rect(p, left, mid - 3.0, knob - left, 6.0, 3.0, c.accent);
                    circle(p, knob, mid, if hover { 9.0 } else { 8.0 }, mix(c.accent, [255, 255, 255, 255], 0.25));
                }
            }
            y += r.h;
        }
        y
    }

    /// A small picture of the desk, where displays can be dragged around.
    fn paint_arrangement(&mut self, p: &mut Sheet, x: f32, y: f32, w: f32) -> f32 {
        let c = theme();
        let on: Vec<usize> = (0..self.screens.all.len()).filter(|&i| self.screens.all[i].setup.on).collect();
        let off: Vec<usize> = (0..self.screens.all.len()).filter(|&i| !self.screens.all[i].setup.on).collect();
        let table = Rect::new(x, y, w, 230.0);
        table.fill(p, 14.0, mix(c.window, c.raised, 0.6));
        // The picture stands still while something in it moves.
        if self.screens.drag.is_none() {
            let places: Vec<Place> = on.iter().map(|&i| place(&self.screens.all[i])).collect();
            let wide = places.iter().map(|p| p.0 + p.2).max().unwrap_or(1).max(1) as f32;
            let tall = places.iter().map(|p| p.1 + p.3).max().unwrap_or(1).max(1) as f32;
            let size = ((table.w - 120.0) / wide).min((table.h - 60.0) / tall).min(0.09);
            self.screens.map = (size, table.x + (table.w - wide * size) / 2.0, table.y + (table.h - tall * size) / 2.0);
        }
        let (size, left, top) = self.screens.map;
        let on_table = |(x, y, w, h): Place| Rect::new(left + x as f32 * size, top + y as f32 * size, w as f32 * size, h as f32 * size).inset(2.0);
        let held = self.screens.drag.as_ref().filter(|d| d.moved);
        let held = held.map(|d| (d.display, d.at, self.screens.target(d)));
        if let Some((i, _, target)) = held {
            let (w, h) = self.screens.all[i].room();
            on_table((target.0, target.1, w, h)).outline(p, 8.0, 2.0, alpha(c.accent, 150));
        }
        // What is held goes on top.
        let mut order = on;
        order.sort_by_key(|i| held.is_some_and(|h| h.0 == *i));
        for i in order {
            let d = self.screens.all[i].clone();
            let mut at = place(&d);
            if let Some((_, (x, y), _)) = held.filter(|h| h.0 == i) {
                (at.0, at.1) = (x, y);
            }
            let r = on_table(at);
            let picked = i == self.screens.picked;
            let hover = self.put(r, Hot::Screen(Hit::Pick(i)));
            r.fill(p, 8.0, if picked { mix(c.window, c.accent, if c.light { 0.3 } else { 0.34 }) } else if hover { c.hover } else { c.raised });
            r.outline(p, 8.0, if picked { 2.0 } else { 1.0 }, if picked { c.accent } else { c.border });
            let (mx, my) = r.mid();
            let named = r.h > 58.0;
            self.text.centre(p, &(i + 1).to_string(), mx, if named { my - 10.0 } else { my }, 22.0, c.text, Weight::Bold);
            if named {
                self.text.centre(p, &self.text.fit(&d.id, 11.5, r.w - 16.0), mx, my + 13.0, 11.5, c.muted, Weight::Regular);
            }
            if d.setup.primary && r.w > 50.0 {
                // The dock marks the main one.
                round_rect(p, mx - r.w * 0.16, r.bottom() - 8.0, r.w * 0.32, 4.0, 2.0, if picked { c.accent } else { c.muted });
            }
        }
        let mut y = table.bottom() + 8.0;
        if held.is_none() && self.screens.all.len() - off.len() > 1 {
            self.text.centre(p, "Drag them to where they stand on your desk", table.mid().0, table.bottom() - 13.0, 11.5, c.muted, Weight::Regular);
        }
        for i in off {
            let r = Rect::new(x, y, w, 40.0);
            let hover = self.put(r, Hot::Screen(Hit::Pick(i)));
            let picked = i == self.screens.picked;
            r.fill(p, 11.0, if hover { c.hover } else { mix(c.window, c.raised, 0.6) });
            if picked {
                r.outline(p, 11.0, 2.0, c.accent);
            }
            icon(p, "desktop", x + 26.0, r.mid().1, 16.0, c.muted);
            self.text.draw(p, &self.text.fit(&self.screens.all[i].id, 13.0, w - 130.0), x + 46.0, r.mid().1, 13.0, c.text);
            self.text.right(p, "Off", r.right() - 18.0, r.mid().1, 12.5, c.muted);
            y += 48.0;
        }
        y + 14.0
    }
}

/// What is on the right of a row.
enum Control {
    None,
    /// Its state, and what a click does if anything.
    Switch(bool, Option<Change>),
    List(String, Hit),
    /// From 0 to 1.
    Slider(f32),
}

#[cfg(test)]
mod tests {
    use super::*;

    fn display(id: &str, modes: &[&str], at: (i32, i32)) -> Display {
        let modes: Vec<Mode> = modes.iter().map(|m| m.parse().unwrap()).collect();
        let setup = displays::Setup { mode: Some(modes[0]), scale: Some(1.0), at: Some(at), ..Default::default() };
        Display { id: id.into(), setup, preferred: modes[0], modes, size: (527, 296), ..Display::default() }
    }

    fn pair() -> Vec<Display> {
        let mut both = vec![display("a", &["1920x1080@60", "1920x1080@180", "1280x720@60"], (0, 0)), display("b", &["1920x1080@60"], (1920, 0))];
        both[0].setup.primary = true;
        both
    }

    #[test]
    fn lists_have_everything_once() {
        let d = display("a", &["1920x1080@60", "1920x1080@59.997", "1920x1080@59.94", "1920x1080@179.998", "1280x720@60"], (0, 0));
        assert_eq!(resolutions(&d).iter().map(|m| (m.w, m.rate)).collect::<Vec<_>>(), [(1920, 179998), (1280, 60000)]);
        assert_eq!(rates(&d).into_iter().map(rate).collect::<Vec<_>>(), ["180 Hz", "60 Hz", "59.94 Hz"]);
        assert!(rates(&d).contains(&d.mode()));
    }

    #[test]
    fn the_rest_moves_along() {
        let mut all = pair();
        assert!(change(&mut all, 0, &Change::Turns(1)));
        assert_eq!(all[1].setup.at, Some((1080, 0)));
        assert!(change(&mut all, 0, &Change::Scale(1.5)));
        assert_eq!(all[1].setup.at, Some((720, 0)));
    }

    #[test]
    fn there_is_always_a_main_display() {
        let mut all = pair();
        assert!(change(&mut all, 0, &Change::On(false)));
        assert!(all[1].setup.primary && !all[0].setup.primary);
        assert_eq!(all[1].setup.at, Some((0, 0)));
        assert!(change(&mut all, 0, &Change::On(true)));
        assert_eq!(all[0].setup.at, Some((1920, 0)));
        assert!(!change(&mut all, 0, &Change::Primary));
        assert!(all[0].setup.primary && !all[1].setup.primary);
    }
}

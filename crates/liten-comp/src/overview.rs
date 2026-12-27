//! Pictures of windows to choose from: Alt+Tab's row, and the overview of a workspace.

use std::time::{Duration, Instant};

use liten_draw::{alpha, border, round_rect, theme, Weight};
use smithay::{
    backend::renderer::{
        element::{
            utils::{Relocate, RelocateRenderElement, RescaleRenderElement},
            Id,
        },
        gles::GlesRenderer,
    },
    desktop::Window,
    input::keyboard::{keysyms, Keysym},
    output::Output,
    reexports::wayland_server::Resource,
    utils::{IsAlive, Logical, Point, Rectangle, Size},
};

use crate::{
    deco::{solid, title_height, Drawn, Element, Part},
    desktop::{app_id, title_of, WORKSPACES},
    paint::View,
    wm::{info, shown},
    Liten,
};

type Rect = Rectangle<i32, Logical>;

#[derive(Default)]
enum Mode {
    #[default]
    Off,
    /// The list is fixed while the keys are held, so that windows do not move about. It shows on
    /// one display.
    Switch(Vec<Window>, Output),
    All { since: Instant, leaving: bool },
}

#[derive(Default)]
pub struct Overview {
    mode: Mode,
    index: usize,
    dim: Option<Id>,
}

impl Overview {
    pub fn active(&self) -> bool {
        !matches!(self.mode, Mode::Off | Mode::All { leaving: true, .. })
    }

    /// Whether it takes the pointer away from everything else.
    pub fn covers(&self) -> bool {
        self.active()
    }

    /// Whether windows are drawn by the overview and not in their usual places.
    pub fn owns_windows(&self) -> bool {
        matches!(self.mode, Mode::All { .. })
    }

    pub fn switching(&self) -> bool {
        matches!(self.mode, Mode::Switch(..))
    }
}

const GAP: i32 = 28;
const LABEL: i32 = 30;
const STRIP: i32 = 76;
/// Size of a picture in the switcher, and of its cell.
const THUMB: (i32, i32) = (208, 130);
const CELL: (i32, i32) = (232, 184);

/// How much `size` has to shrink to fit in `room`. Never enlarges.
fn scale_for(size: Size<i32, Logical>, room: Rect) -> f64 {
    (room.size.w as f64 / size.w.max(1) as f64).min(room.size.h as f64 / size.h.max(1) as f64).min(1.0)
}

/// The largest size with the shape of `size` that fits in `room`, centred, up to `limit`.
fn fit(size: Size<i32, Logical>, room: Rect, limit: f64) -> Rect {
    let scale = scale_for(size, room).min(limit);
    let (w, h) = ((size.w as f64 * scale) as i32, (size.h as f64 * scale) as i32);
    let at = room.loc + Point::from(((room.size.w - w) / 2, (room.size.h - h) / 2));
    Rectangle::new(at, (w.max(1), h.max(1)).into())
}

/// Splits `area` into cells for `count` pictures so that they come out as large as possible.
/// The last row is centred.
fn grid(area: Rect, sizes: &[Size<i32, Logical>]) -> Vec<Rect> {
    let count = sizes.len() as i32;
    if count == 0 {
        return Vec::new();
    }
    let cells = |columns: i32| {
        let rows = (count + columns - 1) / columns;
        let (w, h) = ((area.size.w - GAP * (columns - 1)) / columns, (area.size.h - GAP * (rows - 1)) / rows);
        (0..count)
            .map(|i| {
                let (row, column) = (i / columns, i % columns);
                let missing = if row == rows - 1 { rows * columns - count } else { 0 };
                let x = column * (w + GAP) + missing * (w + GAP) / 2;
                Rectangle::new(area.loc + Point::from((x, row * (h + GAP))), (w.max(1), h.max(1)).into())
            })
            .collect::<Vec<Rect>>()
    };
    let shown_area = |cells: &[Rect]| {
        cells.iter().zip(sizes).map(|(c, s)| fit(*s, picture_room(*c), 1.0)).map(|r| r.size.w as i64 * r.size.h as i64).sum::<i64>()
    };
    (1..=count).map(cells).max_by_key(|c| shown_area(c)).unwrap_or_default()
}

fn picture_room(cell: Rect) -> Rect {
    Rectangle::new(cell.loc, (cell.size.w, (cell.size.h - LABEL).max(1)).into())
}

fn between(a: Rect, b: Rect, t: f64) -> Rect {
    let mix = |a: i32, b: i32| (a as f64 + (b - a) as f64 * t).round() as i32;
    Rectangle::new(
        (mix(a.loc.x, b.loc.x), mix(a.loc.y, b.loc.y)).into(),
        (mix(a.size.w, b.size.w).max(1), mix(a.size.h, b.size.h).max(1)).into(),
    )
}

/// One window in the list: its number there, its cell and where its picture goes.
struct Tile {
    index: usize,
    window: Window,
    cell: Rect,
    picture: Rect,
}

impl Liten {
    fn frame_size(&self, window: &Window) -> Size<i32, Logical> {
        let size = window.geometry().size;
        (size.w, size.h + title_height(window)).into()
    }

    fn listed(&self) -> Vec<Window> {
        match &self.overview.mode {
            Mode::Switch(list, _) => list.iter().filter(|w| w.alive()).cloned().collect(),
            _ => {
                let mut list: Vec<Window> =
                    self.space.elements().filter(|w| shown(w)).chain(self.desk.minimized_here()).cloned().collect();
                // One display after another.
                let place = |w: &Window| self.output_of(w).and_then(|o| self.outputs.heads.iter().position(|h| h.output == o));
                list.sort_by_cached_key(|w| (place(w), info(w).id));
                list
            }
        }
    }

    /// Where the row of Alt+Tab goes on this display, and how many columns it has.
    fn switcher_panel(&self, output: &Output, count: usize) -> (Rect, i32) {
        let screen = self.area_of(output);
        let columns = ((screen.size.w * 9 / 10 - 32) / CELL.0).clamp(1, count.max(1) as i32);
        let rows = (count as i32 + columns - 1) / columns;
        let size = Size::<i32, Logical>::from((columns * CELL.0 + 32, rows * CELL.1 + 32));
        let at = screen.loc + Point::from(((screen.size.w - size.w) / 2, (screen.size.h - size.h) / 2));
        (Rectangle::new(at, size), columns)
    }

    /// The tiles of every display, in the order of the list.
    fn all_tiles(&self) -> Vec<Tile> {
        self.outputs.heads.iter().flat_map(|h| self.tiles(&h.output)).collect()
    }

    fn tiles(&self, output: &Output) -> Vec<Tile> {
        let here = |w: &Window| match &self.overview.mode {
            Mode::Switch(_, on) => on == output,
            _ => self.output_of(w).as_ref() == Some(output),
        };
        let (numbers, list): (Vec<usize>, Vec<Window>) = self.listed().into_iter().enumerate().filter(|(_, w)| here(w)).unzip();
        let sizes: Vec<_> = list.iter().map(|w| self.frame_size(w)).collect();
        let cells: Vec<(Rect, Rect)> = if self.overview.switching() {
            let (panel, columns) = self.switcher_panel(output, list.len());
            (0..list.len() as i32)
                .map(|i| {
                    let at = panel.loc + Point::from((16 + i % columns * CELL.0, 16 + i / columns * CELL.1));
                    let room = Rectangle::new(at + Point::from(((CELL.0 - THUMB.0) / 2, 12)), THUMB.into());
                    (Rectangle::new(at, CELL.into()), room)
                })
                .collect()
        } else {
            let mut area = self.area_of(output);
            area.loc += Point::from((48, STRIP + 28));
            area.size -= (96, STRIP + 28 + 36).into();
            grid(area, &sizes).into_iter().map(|cell| (cell, picture_room(cell))).collect()
        };
        // Small windows stay smaller than big ones, or they would be hard to tell apart.
        let least = sizes.iter().zip(&cells).map(|(s, (_, room))| scale_for(*s, *room)).fold(1.0, f64::min);
        let limit = if self.overview.switching() { 1.0 } else { least * 1.35 };
        let place = |(((index, window), size), (cell, room)): (((usize, Window), Size<i32, Logical>), (Rect, Rect))| Tile {
            picture: fit(size, room, limit),
            index,
            window,
            cell,
        };
        numbers.into_iter().zip(list).zip(sizes).zip(cells).map(place).collect()
    }

    /// The buttons for the workspaces along the top of the overview.
    fn strip(&self, output: &Output) -> Vec<Rect> {
        let screen = self.area_of(output);
        let (w, h, gap) = (92, 48, 12);
        let left = screen.loc.x + (screen.size.w - (w + gap) * WORKSPACES as i32 + gap) / 2;
        (0..WORKSPACES as i32).map(|i| Rectangle::new((left + i * (w + gap), screen.loc.y + 22).into(), (w, h).into())).collect()
    }

    /// Alt+Tab: opens the row of windows, or goes to the next one.
    pub fn switch(&mut self, forward: bool) {
        if !self.overview.switching() {
            let Some(output) = self.active_output() else { return };
            let mut list: Vec<Window> =
                self.space.elements().rev().filter(|w| shown(w)).chain(self.desk.minimized_here()).cloned().collect();
            if list.is_empty() {
                return;
            }
            let focused = self.focused_window().and_then(|f| list.iter().position(|w| *w == f));
            if let Some(i) = focused {
                list[..=i].rotate_right(1);
            }
            // With nothing focused, the first window is already a change.
            self.overview.index = if focused.is_none() && forward { list.len() - 1 } else { 0 };
            self.overview.mode = Mode::Switch(list, output);
        }
        let count = self.listed().len().max(1);
        self.overview.index = (self.overview.index + if forward { 1 } else { count - 1 }) % count;
        self.dirty = true;
    }

    /// Letting go of the modifier chooses the marked window.
    pub fn finish_switch(&mut self) {
        if self.overview.switching() {
            self.choose(self.overview.index);
        }
    }

    pub fn toggle_overview(&mut self) {
        if self.overview.active() {
            self.leave_overview();
            return;
        }
        let focused = self.focused_window();
        self.overview.dim.get_or_insert_with(Id::new);
        self.overview.mode = Mode::All { since: Instant::now(), leaving: false };
        self.overview.index = self.listed().iter().position(|w| Some(w) == focused.as_ref()).unwrap_or(0);
        self.dirty = true;
    }

    pub fn leave_overview(&mut self) {
        match &mut self.overview.mode {
            Mode::All { since, leaving } if !*leaving => (*since, *leaving) = (Instant::now(), true),
            Mode::Switch(..) => self.overview.mode = Mode::Off,
            _ => {}
        }
        self.dirty = true;
    }

    fn choose(&mut self, index: usize) {
        let window = self.listed().get(index).cloned();
        self.leave_overview();
        if let Some(window) = window {
            self.reveal(&window);
        }
    }

    pub fn overview_motion(&mut self, pos: Point<f64, Logical>) {
        if let Some(tile) = self.all_tiles().iter().find(|t| t.cell.to_f64().contains(pos)) {
            self.overview.index = tile.index;
        }
        self.dirty = true;
    }

    /// Left click chooses, middle click closes.
    pub fn overview_click(&mut self, pos: Point<f64, Logical>, button: u32) {
        if !self.overview.switching() {
            let strip = self.output_at(pos).map(|o| self.strip(&o)).unwrap_or_default();
            if let Some(i) = strip.iter().position(|r| r.to_f64().contains(pos)) {
                self.switch_workspace(i);
                self.overview.index = 0;
                return;
            }
        }
        let hit = self.all_tiles().iter().find(|t| t.cell.to_f64().contains(pos)).map(|t| t.index);
        match (hit, button) {
            (Some(i), 0x112) => self.close_listed(i),
            (Some(i), _) => self.choose(i),
            (None, _) => self.leave_overview(),
        }
    }

    fn close_listed(&mut self, index: usize) {
        if let Some(t) = self.listed().get(index).and_then(Window::toplevel) {
            t.send_close();
        }
    }

    pub fn overview_key(&mut self, key: Keysym) {
        let tiles = self.all_tiles();
        let count = tiles.len().max(1);
        let index = self.overview.index.min(count - 1);
        // The nearest one in the row above or below, or the same one if there is none.
        let vertical = |down: bool| {
            let Some(here) = tiles.get(index).map(|t| t.cell) else { return index };
            let candidates = tiles.iter().enumerate().filter(|(_, t)| if down { t.cell.loc.y > here.loc.y } else { t.cell.loc.y < here.loc.y });
            let distance = |t: &Tile| ((t.cell.loc.y - here.loc.y).abs(), (t.cell.loc.x - here.loc.x).abs());
            candidates.min_by_key(|(_, t)| distance(t)).map_or(index, |(i, _)| i)
        };
        self.overview.index = match key.raw() {
            keysyms::KEY_Left | keysyms::KEY_ISO_Left_Tab => (index + count - 1) % count,
            keysyms::KEY_Right | keysyms::KEY_Tab => (index + 1) % count,
            keysyms::KEY_Up => vertical(false),
            keysyms::KEY_Down => vertical(true),
            keysyms::KEY_Return | keysyms::KEY_KP_Enter | keysyms::KEY_space => return self.choose(index),
            keysyms::KEY_Escape => return self.leave_overview(),
            keysyms::KEY_q | keysyms::KEY_Delete => {
                self.close_listed(index);
                index
            }
            _ => index,
        };
        self.dirty = true;
    }

    /// Draws the list, front to back. Returns whether another frame is needed for the movement.
    pub fn draw_overview(&mut self, renderer: &mut GlesRenderer, output: &Output, view: View, out: &mut Vec<Element>) -> bool {
        // 0 is every window in its own place, 1 is the finished overview.
        let progress = match &self.overview.mode {
            Mode::Off => return false,
            Mode::Switch(_, on) if on != output => return false,
            Mode::Switch(..) => 1.0,
            Mode::All { since, leaving } => {
                let length = Duration::from_millis(if self.desk.config.on("animations") { 180 } else { 0 });
                let t = if length.is_zero() { 1.0 } else { (since.elapsed().as_secs_f64() / length.as_secs_f64()).min(1.0) };
                let eased = 1.0 - (1.0 - t).powi(3);
                if *leaving { 1.0 - eased } else { eased }
            }
        };
        let leaving = matches!(self.overview.mode, Mode::All { leaving: true, .. });
        if leaving && progress <= 0.0 {
            self.overview.mode = Mode::Off;
            // One more frame everywhere, with the windows back in their places.
            self.dirty = true;
            return true;
        }
        let t = theme();
        let switching = self.overview.switching();
        let mut tiles = self.tiles(output);
        let listed = self.listed();
        self.overview.index = self.overview.index.min(listed.len().saturating_sub(1));
        if !switching && !leaving {
            self.draw_strip(renderer, output, view, out);
        }
        if tiles.is_empty() && !leaving {
            let screen = view.area;
            self.draw_label(renderer, view, out, "No open windows", 16.0, [255, 255, 255, 220], Rectangle::new(
                screen.loc + Point::from((0, screen.size.h / 2)), (screen.size.w, 30).into(),
            ));
        }
        // On the way in and out the window in front has to stay in front.
        if progress < 1.0 {
            let order: Vec<Window> = self.space.elements().cloned().collect();
            tiles.sort_by_key(|t| std::cmp::Reverse(order.iter().position(|w| *w == t.window)));
        }
        let marked = listed.get(self.overview.index).cloned();
        for tile in &tiles {
            let is_marked = marked.as_ref() == Some(&tile.window);
            let home = self.frame_of(&tile.window);
            let picture = match home {
                Some(home) if !switching => between(home, tile.picture, progress),
                _ => tile.picture,
            };
            // Minimised windows have no place to come from, so they fade.
            let opacity = if home.is_none() && !switching { progress as f32 } else { 1.0 };
            if progress >= 1.0 {
                let name = title_of(&tile.window);
                let name = if name.is_empty() { app_id(&tile.window).unwrap_or_default() } else { name };
                let color = if switching { if is_marked { t.text } else { t.muted } } else { [255, 255, 255, if is_marked { 255 } else { 190 }] };
                let y = if switching { tile.cell.loc.y + CELL.1 - 36 } else { tile.picture.loc.y + tile.picture.size.h + 6 };
                let place = Rectangle::new((tile.cell.loc.x + 8, y).into(), (tile.cell.size.w - 16, 22).into());
                self.draw_label(renderer, view, out, &name, 13.0, color, place);
            }
            self.draw_picture(renderer, out, &tile.window, view, picture, opacity);
            if is_marked && progress >= 1.0 {
                let around = if switching {
                    Rectangle::new(tile.cell.loc + Point::from((4, 4)), tile.cell.size - (8, 8).into())
                } else {
                    Rectangle::new(picture.loc - Point::from((8, 8)), picture.size + (16, 16).into())
                };
                if let Some(look) = self.desk.looks.get(view.scale) {
                    look.highlight.draw(renderer, view.rect(around), 1.0, true, |p| out.push(Element::Part(Part::Picture(p))));
                }
            }
        }
        if switching {
            let (panel, _) = self.switcher_panel(output, tiles.len());
            if let Some(look) = self.desk.looks.get(view.scale) {
                look.panel.draw(renderer, view.rect(panel), 1.0, true, |p| out.push(Element::Part(Part::Picture(p))));
            }
        } else {
            let dark = 0.62 * progress as f32;
            out.extend(solid(&self.overview.dim, view.whole(), [0.02 * dark, 0.02 * dark, 0.05 * dark, dark]));
        }
        progress < 1.0 || leaving
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_label(&mut self, renderer: &mut GlesRenderer, view: View, out: &mut Vec<Element>, line: &str, px: f32, color: liten_draw::Rgba, place: Rect) {
        let Some(text) = &self.desk.text else { return };
        if let Some(image) = self.desk.labels.text(text, line, px, place.size.w, color, Weight::Regular, view.scale) {
            out.extend(image.at(renderer, view.point(place.loc.to_f64()), 1.0).map(|p| Element::Part(Part::Picture(p))));
        }
    }

    fn draw_strip(&mut self, renderer: &mut GlesRenderer, output: &Output, view: View, out: &mut Vec<Element>) {
        let t = theme();
        let here = self.desk.active;
        for (i, rect) in self.strip(output).into_iter().enumerate() {
            let count = if i == here { self.listed().len() } else { self.desk.on_workspace(i) };
            let Some(text) = &self.desk.text else { return };
            let key = format!("strip {i} {count} {}", i == here);
            let image = self.desk.labels.get(&key, (rect.size.w, rect.size.h), view.scale, |p| {
                let (w, h) = (rect.size.w as f32, rect.size.h as f32);
                round_rect(p, 0.0, 0.0, w, h, 12.0, if i == here { t.accent } else { alpha([40, 42, 58, 255], 210) });
                border(p, 0.0, 0.0, w, h, 12.0, 1.0, [255, 255, 255, 30]);
                let color = if i == here { t.ink } else { [255, 255, 255, 230] };
                text.centre(p, &(i + 1).to_string(), w / 2.0, h / 2.0 - 8.0, 15.0, color, Weight::Bold);
                let note = match count {
                    0 => "Empty".to_string(),
                    1 => "1 window".into(),
                    n => format!("{n} windows"),
                };
                text.centre(p, &note, w / 2.0, h / 2.0 + 10.0, 11.0, alpha(color, 200), Weight::Regular);
            });
            if let Some(image) = image {
                out.extend(image.at(renderer, view.point(rect.loc.to_f64()), 1.0).map(|p| Element::Part(Part::Picture(p))));
            }
        }
    }

    /// Draws a whole window, frame and all, scaled into `target`.
    pub fn draw_picture(&mut self, renderer: &mut GlesRenderer, out: &mut Vec<Element>, window: &Window, view: View, target: Rect, opacity: f32) {
        if window.toplevel().is_none_or(|t| !t.wl_surface().is_alive()) {
            return;
        }
        let target = view.rect(target);
        let (title, size) = self.frame_pixels(window, view.scale);
        let scale = (target.size.w as f64 / size.w.max(1) as f64, target.size.h as f64 / size.h.max(1) as f64);
        // Drawn with its corner at zero, so that shrinking does not move it.
        let how = Drawn { at: (0, title).into(), scale: view.scale, light: view.light, opacity, popups: false };
        for part in self.window_parts(renderer, window, how) {
            let scaled = RescaleRenderElement::from_element(part, Point::default(), scale);
            out.push(Element::Scaled(RelocateRenderElement::from_element(scaled, target.loc, Relocate::Relative)));
        }
        if let Some(look) = self.desk.looks.get(view.scale) {
            look.shadow_weak.draw(renderer, target, opacity, false, |p| out.push(Element::Part(Part::Picture(p))));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_fit_without_overlapping() {
        let area = Rectangle::new((40, 100).into(), (1200, 600).into());
        // A display may well have no windows.
        assert!(grid(area, &[]).is_empty());
        for count in 1..10 {
            let sizes: Vec<Size<i32, Logical>> = (0..count).map(|i| (400 + i * 90, 700 - i * 40).into()).collect();
            let cells = grid(area, &sizes);
            assert_eq!(cells.len(), count as usize);
            for (i, a) in cells.iter().enumerate() {
                assert!(area.contains_rect(*a), "{count}: {a:?}");
                assert!(a.contains_rect(fit(sizes[i], picture_room(*a), 1.0)));
                assert!(cells[i + 1..].iter().all(|b| !a.overlaps(*b)));
            }
        }
    }
}

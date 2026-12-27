//! What a frame is made of: title bars, shadows, windows and panels, front to back.

use std::cell::RefCell;

use liten_draw::{alpha, circle, mix, round_rect, theme, Rgba, Sheet, Text, Weight};
use smithay::{
    backend::renderer::{
        element::{
            render_elements,
            solid::SolidColorRenderElement,
            surface::WaylandSurfaceRenderElement,
            utils::{RelocateRenderElement, RescaleRenderElement},
            Id, Kind,
        },
        gles::GlesRenderer,
    },
    desktop::{layer_map_for_output, PopupManager, Window},
    output::Output,
    reexports::wayland_protocols::xdg::{
        decoration::zv1::server::zxdg_toplevel_decoration_v1::Mode, shell::server::xdg_toplevel::State,
    },
    utils::{Logical, Physical, Point, Rectangle, Size},
    wayland::shell::wlr_layer::Layer,
};
use tiny_skia::{PathBuilder, Stroke};

use crate::{
    desktop::title_of,
    paint::{pixels, Image, Light, Picture, Pixels, View, RADIUS, SHADOW},
    shot::Selection,
    surface::{surface_parts, Corners, Shaped, Style},
    wm::{info, shown, Hit, Place},
    Liten,
};

pub const TITLE_H: i32 = 34;

/// Button centres as x offsets, in the order minimise, maximise, close.
pub fn buttons(width: i32, left: bool) -> [i32; 3] {
    // On the left the order follows macOS: close, minimise, maximise.
    if left { [41, 63, 19] } else { [width - 63, width - 41, width - 19] }
}

render_elements! {
    pub Part<=GlesRenderer>;
    Surface=WaylandSurfaceRenderElement<GlesRenderer>,
    Shaped=Shaped,
    Picture=Picture,
}

render_elements! {
    pub Element<=GlesRenderer>;
    Part=Part,
    Solid=SolidColorRenderElement,
    Scaled=RelocateRenderElement<RescaleRenderElement<Part>>,
}

#[derive(PartialEq, Clone)]
struct Key {
    width: i32,
    title: String,
    focused: bool,
    hover: Option<Hit>,
    left: bool,
    square: bool,
    /// Changes with the theme.
    colors: [Rgba; 3],
    /// Of the display.
    scale: f64,
}

#[derive(Default)]
struct Cache(RefCell<Vec<(Key, Image)>>);

/// A window between two displays of different density has a title bar for each.
const CACHED: usize = 2;

/// Whether the title bar is ours to draw.
pub fn decorated(window: &Window) -> bool {
    window.toplevel().is_some_and(|t| {
        t.with_pending_state(|s| s.decoration_mode == Some(Mode::ServerSide) && !s.states.contains(State::Fullscreen))
    })
}

pub fn title_height(window: &Window) -> i32 {
    if decorated(window) { TITLE_H } else { 0 }
}

fn paint_title(p: &mut Sheet, text: &Text, key: &Key) {
    let t = theme();
    let (w, h, mid) = (key.width as f32, TITLE_H as f32, TITLE_H as f32 / 2.0);
    let [bg, fg, idle] = key.colors;
    // Rounded at the top only: the lower half is squared off to meet the window.
    let radius = if key.square { 0.0 } else { RADIUS as f32 };
    round_rect(p, 0.0, 0.0, w, h, radius, bg);
    round_rect(p, 0.0, mid, w, mid, 0.0, bg);

    // Centred on the window, but never under the buttons.
    let title = text.fit(&key.title, 13.0, w - 176.0);
    let weight = if key.focused { Weight::Bold } else { Weight::Regular };
    text.centre(p, &title, w / 2.0, mid, 13.0, fg, weight);

    let bright: [Rgba; 3] = [[254, 188, 46, 255], [40, 200, 64, 255], [255, 95, 87, 255]];
    let over = [Hit::Minimize, Hit::Maximize, Hit::Close];
    let any = key.hover.is_some_and(|h| over.contains(&h));
    for (i, offset) in buttons(key.width, key.left).iter().enumerate() {
        let x = *offset as f32;
        let pointed = key.hover == Some(over[i]);
        if pointed {
            circle(p, x, mid, 9.5, alpha(if t.light { [0, 0, 0, 255] } else { [255, 255, 255, 255] }, 26));
        }
        circle(p, x, mid, if pointed { 7.5 } else { 6.5 }, if key.focused || any { bright[i] } else { idle });
        if !any {
            continue;
        }
        let mut path = PathBuilder::new();
        let mut line = |a: (f32, f32), b: (f32, f32)| {
            path.move_to(x + a.0, mid + a.1);
            path.line_to(x + b.0, mid + b.1);
        };
        match i {
            0 => line((-3.2, 0.0), (3.2, 0.0)),
            1 => {
                line((-3.2, 0.0), (3.2, 0.0));
                line((0.0, -3.2), (0.0, 3.2));
            }
            _ => {
                line((-2.6, -2.6), (2.6, 2.6));
                line((-2.6, 2.6), (2.6, -2.6));
            }
        }
        if let Some(path) = path.finish() {
            let mut paint = tiny_skia::Paint::default();
            paint.set_color_rgba8(50, 30, 20, 210);
            paint.anti_alias = true;
            let stroke = Stroke { width: 1.5, ..Stroke::default() };
            p.stroke(&path, &paint, &stroke);
        }
    }
}

/// How far along a window's opening movement is, from 0 to 1.
fn opening(window: &Window) -> f64 {
    const LENGTH: f64 = 0.16;
    info(window).opened.map_or(0.0, |at| (at.elapsed().as_secs_f64() / LENGTH).min(1.0))
}

/// How to draw a window: where it comes in pixels, and in what way.
#[derive(Clone, Copy)]
pub struct Drawn {
    /// The top left of the window itself, below the title bar.
    pub at: Point<i32, Physical>,
    pub scale: f64,
    pub light: Light,
    pub opacity: f32,
    pub popups: bool,
}

/// A plain area. The number changes whenever the colour does.
pub fn solid(id: &Option<Id>, area: Pixels, color: [f32; 4]) -> Option<Element> {
    let commit = color.iter().fold(0usize, |sum, c| sum * 1009 + (c * 1000.0) as usize);
    Some(Element::Solid(SolidColorRenderElement::new(id.clone()?, area, commit, color, Kind::Unspecified)))
}

impl Liten {
    /// The size of a window in pixels: the title bar's height, and the whole frame.
    pub fn frame_pixels(&self, window: &Window, scale: f64) -> (i32, Size<i32, Physical>) {
        let size = window.geometry().size;
        let title = pixels(title_height(window), scale);
        (title, (pixels(size.w, scale).max(1), pixels(size.h, scale) + title).into())
    }

    /// The title bar and the window itself, front to back.
    pub fn window_parts(&mut self, renderer: &mut GlesRenderer, window: &Window, how: Drawn) -> Vec<Part> {
        let mut out: Vec<Part> = Vec::new();
        let Some(surface) = window.toplevel().map(|t| t.wl_surface().clone()) else { return out };
        let Drawn { at, scale, light, opacity, popups } = how;
        let geometry = window.geometry();
        // Everything is counted from the corner of the window in whole pixels, so that a picture
        // from a program is never drawn half a pixel off.
        let inside = |by: Point<i32, Logical>| at + by.to_f64().to_physical(scale).to_i32_round();
        let style = Style { opacity, ..Style::plain(scale, light) };
        if popups {
            for (popup, offset) in PopupManager::popups_for_surface(&surface) {
                out.extend(surface_parts(renderer, popup.wl_surface(), inside(offset - popup.geometry().loc), style));
            }
        }
        let square = info(window).place != Place::Free && !self.desk.tiling;
        let (title, frame) = self.frame_pixels(window, scale);
        let visible = Rectangle::new(at, (frame.w, frame.h - title).into());
        let corners = (title > 0 && !square).then_some(Corners { window: visible, radius: (RADIUS as f64 * scale) as f32 });
        out.extend(surface_parts(renderer, &surface, inside(Point::default() - geometry.loc), Style { corners, ..style }));
        if title == 0 {
            return out;
        }

        let t = theme();
        let focused = self.focused_window().as_ref() == Some(window);
        let bg = if focused { mix(t.window, t.text, 0.055) } else { mix(t.window, t.text, 0.02) };
        let key = Key {
            width: geometry.size.w.max(1),
            title: title_of(window),
            focused,
            hover: self.hover.as_ref().filter(|(w, _)| w == window).map(|(_, hit)| *hit),
            left: self.desk.config.get("buttons") == "left",
            square,
            colors: [bg, if focused { t.text } else { t.muted }, mix(bg, t.text, 0.22)],
            scale,
        };
        window.user_data().insert_if_missing(Cache::default);
        let Some(cache) = window.user_data().get::<Cache>() else { return out };
        let mut cache = cache.0.borrow_mut();
        let found = cache.iter().position(|(k, _)| *k == key);
        let entry = match found {
            Some(i) => cache.remove(i),
            None => {
                let Some(text) = self.desk.text.as_ref() else { return out };
                let Some(image) = Image::paint((key.width, TITLE_H), scale, |p| paint_title(p, text, &key)) else { return out };
                (key, image)
            }
        };
        out.extend(entry.1.at(renderer, at - Point::from((0, title)), opacity).map(Part::Picture));
        cache.insert(0, entry);
        cache.truncate(CACHED);
        out
    }

    fn draw_window(&mut self, renderer: &mut GlesRenderer, window: &Window, view: View, out: &mut Vec<Element>) {
        let (Some(location), Some(frame)) = (self.space.element_location(window), self.frame_of(window)) else { return };
        if !shown(window) {
            return;
        }
        // Menus may reach further than the window.
        let reach = self.space.element_bbox(window).unwrap_or(frame).merge(frame);
        let around = Rectangle::new(reach.loc - Point::from((SHADOW, SHADOW)), reach.size + (SHADOW * 2, SHADOW * 2).into());
        if !view.area.overlaps(around) {
            return;
        }
        let t = if self.desk.config.on("animations") { opening(window) } else { 1.0 };
        if t < 1.0 {
            self.moving = true;
            let ease = 1.0 - (1.0 - t).powi(3);
            let scale = 0.94 + 0.06 * ease;
            let size = Size::<i32, Logical>::from(((frame.size.w as f64 * scale) as i32, (frame.size.h as f64 * scale) as i32));
            let at = frame.loc + Point::from(((frame.size.w - size.w) / 2, (frame.size.h - size.h) / 2));
            self.draw_picture(renderer, out, window, view, Rectangle::new(at, size), ease as f32);
            return;
        }
        let at = view.point(location.to_f64());
        let how = Drawn { at, scale: view.scale, light: view.light, opacity: 1.0, popups: true };
        let parts = self.window_parts(renderer, window, how);
        out.extend(parts.into_iter().map(Element::Part));
        let place = info(window).place;
        let Some(look) = self.desk.looks.get(view.scale).filter(|_| decorated(window)) else { return };
        let focused = self.focused_window().as_ref() == Some(window);
        let (title, size) = self.frame_pixels(window, view.scale);
        let frame = Rectangle::new(at - Point::from((0, title)), size);
        let mut push = |p| out.push(Element::Part(Part::Picture(p)));
        if self.desk.tiling && focused {
            look.frame.draw(renderer, frame, 1.0, false, &mut push);
        }
        if place == Place::Free || self.desk.tiling {
            let shadow = if focused { &look.shadow } else { &look.shadow_weak };
            shadow.draw(renderer, frame, 1.0, false, &mut push);
        }
    }

    fn draw_layer(&self, renderer: &mut GlesRenderer, output: &Output, view: View, layer: Layer, out: &mut Vec<Element>) {
        let layers = layer_map_for_output(output);
        let style = Style::plain(view.scale, view.light);
        for surface in crate::live::front_to_back(&layers, layer).into_iter().filter(|s| !self.lock.is_live(s.wl_surface())) {
            let at = view.area.loc + layers.layer_geometry(surface).unwrap_or_default().loc;
            for (popup, offset) in PopupManager::popups_for_surface(surface.wl_surface()) {
                let at = view.point((at + offset - popup.geometry().loc).to_f64());
                out.extend(surface_parts(renderer, popup.wl_surface(), at, style).into_iter().map(Element::Part));
            }
            out.extend(surface_parts(renderer, surface.wl_surface(), view.point(at.to_f64()), style).into_iter().map(Element::Part));
        }
    }

    /// Everything to draw on one display, front to back. `picture` is for screenshots, which have
    /// neither the pointer nor the night light.
    pub fn scene(&mut self, renderer: &mut GlesRenderer, output: &Output, picture: bool) -> Vec<Element> {
        self.moving = false;
        let mut view = self.view(output);
        if picture {
            view.light = Light::PLAIN;
        }
        self.desk.looks.prepare(view.scale);
        let whole = view.whole();
        let mut out = Vec::new();
        if !picture {
            self.draw_cursor(renderer, view, &mut out);
        }
        if self.lock.locked {
            if let Some(surface) = self.lock.surface_on(output) {
                let parts = surface_parts(renderer, surface.wl_surface(), (0, 0).into(), Style::plain(view.scale, view.light));
                out.extend(parts.into_iter().map(Element::Part));
            }
            if let Some(live) = self.lock_backdrop(output) {
                let style = Style::plain(view.scale, view.light);
                out.extend(surface_parts(renderer, live.wl_surface(), (0, 0).into(), style).into_iter().map(Element::Part));
            }
            // Solid backdrop, so nothing shows through even without a locker surface.
            out.extend(solid(&self.desk.backdrop, whole, [0.04, 0.04, 0.07, 1.0]));
            return out;
        }
        if self.desk.config.on("night_light") && !picture {
            // Premultiplied: a faint orange wash that removes some blue.
            out.extend(solid(&self.desk.night, whole, [0.12, 0.05, 0.0, 0.16]));
        }
        let pointer = self.seat.get_pointer().map(|p| p.current_location()).unwrap_or_default();
        if let (Selection::Dragging(start), Some(look)) = (&self.desk.selection, self.desk.looks.get(view.scale)) {
            let area = view.rect(crate::shot::span(*start, pointer));
            look.target.draw(renderer, area, 1.0, true, |p| out.push(Element::Part(Part::Picture(p))));
        }
        self.draw_layer(renderer, output, view, Layer::Overlay, &mut out);

        self.moving |= self.draw_overview(renderer, output, view, &mut out);
        // The overview has the screen to itself, without the bar and the dock.
        if !self.overview.owns_windows() {
            let full = self.fullscreen_window(output);
            if full.is_none() {
                self.draw_layer(renderer, output, view, Layer::Top, &mut out);
            }
            let target = self.desk.target.clone().filter(|(_, o)| o == output).and_then(|(p, o)| p.rect(self.work_area(&o), view.area));
            let windows: Vec<Window> = self.space.elements().rev().cloned().collect();
            for (i, window) in windows.iter().enumerate() {
                // Another window may reach over from the display next to this one, but not into a
                // game or a film.
                if full.as_ref().is_some_and(|f| f != window) {
                    continue;
                }
                self.draw_window(renderer, window, view, &mut out);
                // The place a dragged window would go shows just below that window.
                if let (0, Some(rect), Some(look)) = (i, target, self.desk.looks.get(view.scale)) {
                    let inset = view.rect(Rectangle::new(rect.loc + Point::from((6, 6)), rect.size - (12, 12).into()));
                    look.target.draw(renderer, inset, 1.0, true, |p| out.push(Element::Part(Part::Picture(p))));
                }
                // Nothing behind a full screen window can be seen.
                if full.is_some() && !self.moving {
                    out.extend(solid(&self.desk.backdrop, whole, [0.0, 0.0, 0.0, 1.0]));
                    return out;
                }
            }
        }
        self.draw_layer(renderer, output, view, Layer::Bottom, &mut out);
        self.draw_layer(renderer, output, view, Layer::Background, &mut out);
        out
    }
}

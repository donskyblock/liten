//! The pointer picture: the user's cursor theme, the pictures programs draw themselves, and
//! whatever is being dragged along.

use std::{collections::HashMap, rc::Rc, time::Duration};

use smithay::{
    backend::renderer::{element::Kind, gles::GlesRenderer},
    input::pointer::{CursorIcon, CursorImageStatus, CursorImageSurfaceData},
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::{IsAlive, Physical, Point},
    wayland::compositor::with_states,
};

use crate::{
    deco::{Element, Part},
    paint::{Image, View},
    surface::{surface_parts, Style},
    Liten,
};

/// The picture and the point in it that clicks.
type Shape = Rc<(Image, Point<i32, Physical>)>;

pub struct Cursors {
    theme: xcursor::CursorTheme,
    size: u32,
    /// By the size in pixels, as dense displays need larger ones. `None` for an icon the theme
    /// does not have.
    loaded: HashMap<(CursorIcon, u32), Option<Shape>>,
    /// What a program shows next to the pointer during drag and drop.
    pub dragged: Option<WlSurface>,
}

/// An arrow pointer, for systems without any cursor theme: white with a dark edge.
fn arrow(scale: f64) -> Option<Shape> {
    let mut path = tiny_skia::PathBuilder::new();
    path.move_to(1.0, 1.0);
    for (x, y) in [(1.0, 19.0), (5.5, 15.0), (8.5, 22.0), (11.5, 20.5), (8.5, 14.0), (14.0, 14.0)] {
        path.line_to(x, y);
    }
    path.close();
    let path = path.finish()?;
    let image = Image::paint((16, 24), scale, |p| {
        let mut paint = tiny_skia::Paint { anti_alias: true, ..Default::default() };
        paint.set_color_rgba8(255, 255, 255, 255);
        p.fill(&path, &paint);
        paint.set_color_rgba8(20, 20, 30, 255);
        p.stroke(&path, &paint, &tiny_skia::Stroke { width: 1.3, ..Default::default() });
    })?;
    Some(Rc::new((image, (scale.round() as i32, scale.round() as i32).into())))
}

impl Cursors {
    pub fn new() -> Self {
        let name = std::env::var("XCURSOR_THEME").unwrap_or_else(|_| "Adwaita".into());
        let size = std::env::var("XCURSOR_SIZE").ok().and_then(|s| s.parse().ok()).unwrap_or(24);
        Self {
            theme: xcursor::CursorTheme::load(&name),
            size,
            loaded: HashMap::new(),
            dragged: None,
        }
    }

    fn load(&self, icon: CursorIcon, size: u32) -> Option<Shape> {
        let path = std::iter::once(icon.name())
            .chain(icon.alt_names().iter().copied())
            .find_map(|name| self.theme.load_icon(name))?;
        let images = xcursor::parser::parse_xcursor(&std::fs::read(path).ok()?)?;
        let best = images.iter().min_by_key(|i| i.size.abs_diff(size))?;
        let image = Image::new(&best.pixels_rgba, (best.width as i32, best.height as i32));
        Some(Rc::new((image, (best.xhot as i32, best.yhot as i32).into())))
    }

    fn shape(&mut self, icon: CursorIcon, scale: f64) -> Option<Shape> {
        let size = (self.size as f64 * scale).round() as u32;
        for icon in [icon, CursorIcon::Default] {
            if !self.loaded.contains_key(&(icon, size)) {
                let shape = self.load(icon, size).or_else(|| if icon == CursorIcon::Default { arrow(scale) } else { None });
                self.loaded.insert((icon, size), shape);
            }
            if let Some(Some(shape)) = self.loaded.get(&(icon, size)) {
                return Some(shape.clone());
            }
        }
        None
    }
}

impl Liten {
    /// The pointer and what it drags, front to back.
    pub fn draw_cursor(&mut self, renderer: &mut GlesRenderer, view: View, out: &mut Vec<Element>) {
        let Some(pos) = self.seat.get_pointer().map(|p| p.current_location()) else { return };
        let at = view.point(pos);
        let style = Style { kind: Kind::Cursor, ..Style::plain(view.scale, view.light) };
        match self.cursor_status.clone() {
            CursorImageStatus::Hidden => {}
            CursorImageStatus::Surface(s) if s.alive() => {
                let hotspot = with_states(&s, |states| {
                    let data = states.data_map.get::<CursorImageSurfaceData>()?.lock().ok()?;
                    Some(data.hotspot)
                });
                let by = hotspot.unwrap_or_default().to_f64().to_physical(view.scale).to_i32_round();
                out.extend(surface_parts(renderer, &s, at - by, style).into_iter().map(Element::Part));
            }
            // A window of another desktop shows that desktop's pointer.
            _ if !self.draw_cursor => {}
            status => {
                let icon = if let CursorImageStatus::Named(icon) = status { icon } else { CursorIcon::Default };
                if let Some(shape) = self.cursors.shape(icon, view.scale) {
                    out.extend(shape.0.at(renderer, at - shape.1, 1.0).map(|p| Element::Part(Part::Picture(p))));
                }
            }
        }
        if let Some(icon) = self.cursors.dragged.clone().filter(IsAlive::alive) {
            out.extend(surface_parts(renderer, &icon, at, style).into_iter().map(Element::Part));
        }
    }

    /// Lets animated pointers and drag pictures draw their next frame.
    pub fn cursor_frames(&self, output: &smithay::output::Output, time: Duration) {
        let mut surfaces = Vec::new();
        if let CursorImageStatus::Surface(s) = &self.cursor_status {
            surfaces.push(s.clone());
        }
        surfaces.extend(self.cursors.dragged.clone());
        for surface in surfaces.iter().filter(|s| s.alive()) {
            Self::tell_scale(surface, output);
            smithay::desktop::utils::send_frames_surface_tree(surface, output, time, Some(Duration::ZERO), |_, _| Some(output.clone()));
        }
    }
}

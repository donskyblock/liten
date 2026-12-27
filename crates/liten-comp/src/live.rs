//! Wallpapers that another program draws, such as those from WallpaperEngine-Linux. They take the
//! place of the shell's own: under the widgets, with the same menu, and with a still that the
//! theme, the lock screen and Settings use like any other picture.

use std::time::{Duration, Instant};

use smithay::{
    backend::renderer::{gles::GlesRenderer, utils::with_renderer_surface_state},
    desktop::{layer_map_for_output, LayerMap, LayerSurface, WindowSurfaceType},
    input::pointer::MotionEvent,
    output::Output,
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::{Logical, Point, SERIAL_COUNTER},
    wayland::shell::wlr_layer::Layer,
};

use crate::{
    deco::Element,
    paint::{Light, View},
    surface::{surface_parts, Style},
    Liten,
};

/// The shell's own, which stays below as something to fall back on.
const OWN: &str = "liten-wallpaper";
/// When a still is taken. Enough for most to have loaded and faded in, and once more for those
/// that take their time.
const STILLS: [Duration; 2] = [Duration::from_secs(2), Duration::from_secs(12)];
/// Changing to another wallpaper usually means that the program starts over.
const CHANGING: Duration = Duration::from_secs(5);

/// One that is shown now, or was a moment ago.
pub struct Shown {
    port: String,
    surface: WlSurface,
    since: Instant,
    gone: Option<Instant>,
    /// How many stills there have been of it.
    kept: usize,
}

/// Whether another program shows its wallpaper with this. Never anything else, as this is also
/// what can be seen while the screen is locked.
pub fn is_wallpaper(layer: &LayerSurface) -> bool {
    const PAINTERS: [&str; 4] = ["paper", "swww", "awww", "wbg"];
    layer.layer() == Layer::Background && layer.namespace() != OWN && PAINTERS.iter().any(|p| layer.namespace().contains(p))
}

/// Everything on a layer, front to back. Whichever came first, our own wallpaper is the last.
pub fn front_to_back(layers: &LayerMap, layer: Layer) -> Vec<&LayerSurface> {
    let mut all: Vec<_> = layers.layers_on(layer).rev().collect();
    all.sort_by_key(|l| l.namespace() == OWN);
    all
}

pub fn drawn(layer: &LayerSurface) -> bool {
    with_renderer_surface_state(layer.wl_surface(), |s| s.buffer().is_some()) == Some(true)
}

impl Liten {
    /// The wallpaper of another program on this display, once there is something to see.
    pub fn live_wallpaper(&self, output: &Output) -> Option<LayerSurface> {
        let layers = layer_map_for_output(output);
        let found = front_to_back(&layers, Layer::Background).into_iter().find(|l| is_wallpaper(l) && drawn(l) && !self.lock.is_live(l.wl_surface())).cloned();
        found
    }

    /// Called once a second: notices what came and went.
    pub fn tend_wallpapers(&mut self) {
        let now: Vec<(Output, Option<LayerSurface>)> = self.space.outputs().map(|o| (o.clone(), self.live_wallpaper(o))).collect();
        for (output, layer) in &now {
            let port = output.name();
            let Some(layer) = layer else { continue };
            match self.desk.live.iter_mut().find(|s| s.port == port) {
                Some(shown) if shown.surface == *layer.wl_surface() => shown.gone = None,
                shown => {
                    let new = Shown { port, surface: layer.wl_surface().clone(), since: Instant::now(), gone: None, kept: 0 };
                    match shown {
                        Some(shown) => *shown = new,
                        None => self.desk.live.push(new),
                    }
                    if let Err(err) = liten_draw::live::begin() {
                        tracing::warn!(%err, "the theme will not follow the wallpaper");
                    }
                }
            }
        }
        let still_there = |s: &Shown| now.iter().any(|(o, l)| o.name() == s.port && l.is_some());
        let main = self.primary_output().map(|o| o.name());
        self.desk.live.retain_mut(|shown| {
            if still_there(shown) {
                return true;
            }
            if shown.gone.get_or_insert_with(Instant::now).elapsed() < CHANGING {
                return true;
            }
            liten_draw::live::forget(&shown.port, main.as_ref() == Some(&shown.port));
            false
        });
        if self.desk.live.is_empty() && liten_draw::live::active() {
            liten_draw::live::clear();
        }
        // A still is taken along with the next frame.
        let due: Vec<Output> = now.into_iter().map(|(o, _)| o).filter(|o| self.still_due(o)).collect();
        due.iter().for_each(|o| self.redraw(Some(o)));
    }

    fn still_due(&self, output: &Output) -> bool {
        self.desk.live.iter().any(|s| s.port == output.name() && s.gone.is_none() && STILLS.get(s.kept).is_some_and(|after| s.since.elapsed() >= *after))
    }

    /// Called before a frame, like `capture`.
    pub fn take_stills(&mut self, renderer: &mut GlesRenderer) {
        if self.desk.live.iter().all(|s| s.kept == STILLS.len()) {
            return;
        }
        for output in self.space.outputs().cloned().collect::<Vec<_>>() {
            if !self.still_due(&output) {
                continue;
            }
            let Some(layer) = self.live_wallpaper(&output) else { continue };
            let port = output.name();
            self.desk.live.iter_mut().filter(|s| s.port == port).for_each(|s| s.kept += 1);
            let view = View { light: Light::PLAIN, ..self.view(&output) };
            let parts = surface_parts(renderer, layer.wl_surface(), (0, 0).into(), Style::plain(view.scale, view.light));
            let parts: Vec<Element> = parts.into_iter().map(Element::Part).collect();
            let size = crate::outputs::real_size(&output, &view);
            let pixels = match crate::shot::read(renderer, &parts, size, view.scale) {
                Ok(pixels) => pixels,
                Err(err) => {
                    tracing::warn!(%err, "could not take a still of the wallpaper");
                    continue;
                }
            };
            let main = self.primary_output().as_ref() == Some(&output);
            // Making a file of it takes a while.
            std::thread::spawn(move || {
                let size = tiny_skia::IntSize::from_wh(size.w as u32, size.h as u32);
                let Some(picture) = size.and_then(|s| tiny_skia::Pixmap::from_vec(pixels, s)) else { return };
                // It may have been replaced by one of our own in the meantime.
                if liten_draw::live::active() {
                    if let Err(err) = liten_draw::live::save(&port, main, &picture) {
                        tracing::warn!(%err, "could not keep a still of the wallpaper");
                    }
                }
            });
        }
    }

    /// A click on the wallpaper of another program, which only has a use for the left button. The
    /// others go to our own below it, and with that the menu of the desktop.
    pub fn click_through(&mut self, at: Point<f64, Logical>, time: u32) {
        let Some(output) = self.output_at(at) else { return };
        let origin = self.area_of(&output).loc;
        let own = {
            let layers = layer_map_for_output(&output);
            let own = layers.layers_on(Layer::Background).find(|l| l.namespace() == OWN).cloned();
            own.and_then(|l| Some((l.wl_surface().clone(), (layers.layer_geometry(&l)?.loc + origin).to_f64())))
        };
        let (Some(own), Some(pointer)) = (own, self.seat.get_pointer()) else { return };
        pointer.motion(self, Some(own), &MotionEvent { location: at, serial: SERIAL_COUNTER.next_serial(), time });
        pointer.frame(self);
    }

    pub fn is_live_wallpaper(&self, surface: &WlSurface) -> bool {
        self.space.outputs().any(|o| layer_map_for_output(o).layer_for_surface(surface, WindowSurfaceType::ALL).is_some_and(is_wallpaper))
    }
}

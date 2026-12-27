//! Runs as a window on another desktop, to try things out.
//!
//! `LITEN_OUTPUTS` puts several make-believe displays next to each other in that window, such as
//! `1280x720,800x600@1.5,1920x1080@1:hdr`. When it names a file instead, displays come and go as
//! that file changes.

use std::{
    cell::RefCell,
    rc::Rc,
    time::{Duration, SystemTime},
};

use liten_draw::displays::{Display, Mode, Setup};
use smithay::{
    backend::{
        allocator::dmabuf::Dmabuf,
        input::{AbsolutePositionEvent, Event, InputEvent},
        renderer::{damage::OutputDamageTracker, gles::GlesRenderer, Color32F, Frame, ImportDma, Renderer},
        winit::{self, WinitEvent, WinitGraphicsBackend},
    },
    input::pointer::CursorImageStatus,
    output::Output,
    reexports::{
        calloop::{
            timer::{TimeoutAction, Timer},
            EventLoop,
        },
        winit::{dpi::PhysicalSize, window::Window as HostWindow},
    },
    utils::{Physical, Point, Rectangle, Size, Transform},
};

use crate::{outputs::Backend, surface::Canvas, Liten};

/// Between make-believe displays, in pixels.
const GAP: i32 = 10;
/// Around them.
const BACK: Color32F = Color32F::new(0.2, 0.2, 0.22, 1.0);

/// A display and the part of the window it is shown in.
struct Tile {
    port: String,
    place: Rectangle<i32, Physical>,
    scale: f64,
    /// Whether it pretends to be in HDR mode.
    deep: bool,
    canvas: Option<Canvas>,
}

struct Nested {
    host: RefCell<WinitGraphicsBackend<GlesRenderer>>,
    tiles: RefCell<Vec<Tile>>,
}

impl Backend for Nested {
    fn set_up(&self, _state: &mut Liten, plan: &mut [Display]) {
        let mut x = 0;
        let tiles = plan.iter().filter(|d| d.setup.on).map(|d| {
            let m = d.mode();
            // Shown upright, though a real display would be lying on its side.
            let size = if d.setup.turns % 2 == 1 { (m.h, m.w) } else { (m.w, m.h) };
            let place = Rectangle::new((x, 0).into(), size.into());
            x += size.0 + GAP;
            Tile { port: d.port.clone(), place, scale: d.scale(), deep: d.setup.hdr, canvas: None }
        });
        *self.tiles.borrow_mut() = tiles.collect();
    }

    fn render(&self, state: &mut Liten, output: &Output) {
        state.settle_pointer();
        let mut host = self.host.borrow_mut();
        state.capture(host.renderer());
        let elements = state.scene(host.renderer(), output, false);
        let mut tiles = self.tiles.borrow_mut();
        if let Some(tile) = tiles.iter_mut().find(|t| t.port == output.name()) {
            if tile.canvas.is_none() {
                let tracker = OutputDamageTracker::new(tile.place.size, tile.scale, Transform::Normal);
                match Canvas::new(host.renderer(), tile.place.size, tracker, tile.deep) {
                    Ok(canvas) => tile.canvas = Some(canvas),
                    Err(err) => return tracing::warn!(%err, "nothing to draw on"),
                }
            }
            match tile.canvas.as_mut().map(|c| c.compose(host.renderer(), &elements)) {
                Some(Ok(true)) => host.window().request_redraw(),
                Some(Err(err)) => tracing::warn!(%err, "frame failed"),
                _ => {}
            }
        }
        match &state.cursor_status {
            CursorImageStatus::Named(icon) => {
                host.window().set_cursor_visible(true);
                host.window().set_cursor(*icon);
            }
            // Drawn by us, or not at all.
            _ => host.window().set_cursor_visible(false),
        }
        drop(host);
        drop(tiles);
        state.after_frame(output);
    }

    fn import(&self, buffer: &Dmabuf) -> bool {
        self.host.borrow_mut().renderer().import_dmabuf(buffer, None).is_ok()
    }

    fn with_renderer(&self, draw: &mut dyn FnMut(&mut GlesRenderer)) {
        draw(self.host.borrow_mut().renderer());
    }
}

impl Nested {
    /// Puts all displays into the window.
    fn show(&self) -> Result<(), Box<dyn std::error::Error>> {
        let mut host = self.host.borrow_mut();
        let size = host.window_size();
        {
            let (renderer, mut target) = host.bind()?;
            let mut frame = renderer.render(&mut target, size, Transform::Flipped180)?;
            frame.clear(BACK, &[Rectangle::from_size(size)])?;
            for tile in self.tiles.borrow().iter() {
                if let Some(canvas) = &tile.canvas {
                    canvas.show(&mut frame, tile.place.loc)?;
                }
            }
            let _ = frame.finish()?;
        }
        host.submit(None)?;
        Ok(())
    }

    /// Where on the desktop a point in the window is.
    fn find(&self, state: &Liten, at: Point<f64, Physical>) -> Option<Point<f64, smithay::utils::Logical>> {
        let tiles = self.tiles.borrow();
        let apart = |t: &&Tile| {
            let middle = t.place.loc.x as f64 + t.place.size.w as f64 / 2.0;
            ((at.x - middle).abs() - t.place.size.w as f64 / 2.0).max(0.0)
        };
        let tile = tiles.iter().min_by(|a, b| apart(a).total_cmp(&apart(b)))?;
        let head = state.outputs.heads.iter().find(|h| h.display.port == tile.port)?;
        Some(state.area_of(&head.output).loc.to_f64() + (at - tile.place.loc.to_f64()).to_logical(tile.scale))
    }
}

/// `1280x720@1.5:hdr`: size, scale and what else it can do.
fn pretend(list: &str) -> Vec<Display> {
    let one = |(i, text): (usize, &str)| {
        let (text, extra) = text.split_once(':').unwrap_or((text, ""));
        let (size, scale) = text.split_once('@').unwrap_or((text, "1"));
        let own: Mode = format!("{size}@60").parse().ok()?;
        let mut modes = vec![own, Mode { rate: 120_000, ..own }];
        modes.extend(["1280x720@60", "1024x768@75", "800x600@60"].iter().filter_map(|m| m.parse().ok()).filter(|m: &Mode| m.w < own.w));
        let hdr = extra.contains("hdr");
        Some(Display {
            id: format!("Test Display {}", i + 1),
            setup: Setup { scale: scale.parse().ok(), ..Setup::default() },
            port: format!("TEST-{}", i + 1),
            preferred: own,
            modes,
            size: (0, 0),
            can_adapt: hdr,
            can_hdr: hdr,
            peak: if hdr { 600 } else { 0 },
        })
    };
    list.split([',', '\n']).map(str::trim).enumerate().filter_map(one).collect()
}

fn window_display(size: Size<i32, Physical>) -> Display {
    let mode = Mode { w: size.w.max(1), h: size.h.max(1), rate: 60_000 };
    Display { id: "Liten Window".into(), port: "winit".into(), preferred: mode, modes: vec![mode], ..Display::default() }
}

pub fn init_winit(event_loop: &mut EventLoop<'static, Liten>, state: &mut Liten) -> Result<(), Box<dyn std::error::Error>> {
    let wanted = std::env::var("LITEN_OUTPUTS").ok().filter(|l| !l.trim().is_empty());
    let file = wanted.clone().filter(|w| w.starts_with('/'));
    let read = |file: &str| pretend(&std::fs::read_to_string(file).unwrap_or_default());
    let several = file.as_deref().map(read).or(wanted.as_deref().map(pretend)).filter(|l| !l.is_empty());

    let size = several.as_ref().map_or((1280, 800), |list| {
        let width: i32 = list.iter().map(|d| d.preferred.w + GAP).sum();
        (width - GAP, list.iter().map(|d| d.preferred.h).max().unwrap_or(800))
    });
    let attributes = HostWindow::default_attributes()
        .with_inner_size(PhysicalSize::new(size.0 as u32, size.1 as u32))
        .with_title("Liten");
    let (host, winit) = winit::init_from_attributes::<GlesRenderer>(attributes)?;
    let alone = several.is_none();
    let first = several.unwrap_or_else(|| vec![window_display(host.window_size())]);

    let nested = Rc::new(Nested { host: RefCell::new(host), tiles: RefCell::default() });
    state.offer_dmabuf(nested.host.borrow_mut().renderer());
    state.backend = Some(nested.clone());
    state.displays_connected(first);

    if let Some(file) = file {
        let time = |file: &str| std::fs::metadata(file).and_then(|m| m.modified()).ok();
        let mut seen: Option<SystemTime> = time(&file);
        event_loop.handle().insert_source(Timer::from_duration(Duration::from_millis(300)), move |_, _, state| {
            let now = time(&file);
            if now != seen {
                seen = now;
                state.displays_connected(read(&file));
            }
            TimeoutAction::ToDuration(Duration::from_millis(300))
        })?;
    }

    event_loop.handle().insert_source(winit, move |event, _, state| match event {
        WinitEvent::Resized { size, .. } if alone => state.displays_connected(vec![window_display(size)]),
        WinitEvent::Resized { .. } => nested.host.borrow().window().request_redraw(),
        WinitEvent::Input(InputEvent::PointerMotionAbsolute { event }) => {
            state.input_seen();
            let size = nested.host.borrow().window_size();
            let at = event.position_transformed((size.w, size.h).into());
            if let Some(at) = nested.find(state, (at.x, at.y).into()) {
                state.pointer_at(at, event.time_msec());
            }
        }
        WinitEvent::Input(event) => state.process_input_event(event),
        WinitEvent::Redraw => {
            if let Err(err) = nested.show() {
                tracing::warn!(%err, "frame lost");
            }
        }
        WinitEvent::CloseRequested => state.loop_signal.stop(),
        WinitEvent::Focus(_) => {}
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn make_believe_displays() {
        let list = pretend("1280x720,800x600@1.5:hdr,junk");
        assert_eq!(list.len(), 2);
        assert_eq!((list[0].scale(), list[0].can_hdr), (1.0, false));
        assert_eq!((list[1].scale(), list[1].can_hdr, list[1].port.as_str()), (1.5, true, "TEST-2"));
        assert_eq!(list[1].room(), (534, 400));
    }
}

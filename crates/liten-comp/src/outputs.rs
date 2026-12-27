//! The displays: which are on, how they are arranged and what happens to windows when one comes or
//! goes. The backends only have to say what is connected and draw.

use std::{
    rc::Rc,
    time::{Duration, Instant, SystemTime},
};

use liten_draw::{
    config,
    displays::{self, Display, TRIAL},
};
use smithay::{
    backend::{allocator::dmabuf::Dmabuf, renderer::gles::GlesRenderer},
    desktop::{layer_map_for_output, Window, WindowSurfaceType},
    output::{Mode, Output, PhysicalProperties, Scale, Subpixel},
    reexports::{
        calloop::{
            generic::Generic,
            timer::{TimeoutAction, Timer},
            Interest, Mode as Polling, PostAction,
        },
        rustix::fs::inotify,
        wayland_server::{backend::GlobalId, protocol::wl_surface::WlSurface},
    },
    utils::{Logical, Physical, Point, Rectangle, Size, Transform},
    wayland::{
        compositor::{get_parent, send_surface_state, with_states},
        fractional_scale::{with_fractional_scale, FractionalScaleHandler},
    },
};

use crate::{
    deco::title_height,
    keys::Side,
    paint::{Light, View},
    wm::{info, Place},
    Liten,
};

type Rect = Rectangle<i32, Logical>;

/// Drives the displays: the real ones, or a window that stands in for them.
pub trait Backend {
    /// Makes the displays as planned. Where that does not work it changes the plan to what does.
    fn set_up(&self, state: &mut Liten, plan: &mut [Display]);
    /// Draws a frame.
    fn render(&self, state: &mut Liten, output: &Output);
    /// Takes in graphics memory from a program.
    fn import(&self, buffer: &Dmabuf) -> bool;
    /// For drawing something that does not go to a display.
    fn with_renderer(&self, draw: &mut dyn FnMut(&mut GlesRenderer));
}

/// A display that is on.
pub struct Head {
    pub output: Output,
    pub display: Display,
    pub light: Light,
    /// The room for windows when they were last arranged.
    pub work: Rect,
    /// Has shown a frame since the screen was locked.
    pub covered: bool,
    global: GlobalId,
    /// Something may look different there: draw a frame.
    dirty: bool,
    /// A frame is on its way.
    scheduled: bool,
    last_frame: Instant,
    frame_time: Duration,
}

#[derive(Default)]
pub struct Outputs {
    pub heads: Vec<Head>,
    /// Everything that is plugged in, without anyone's wishes.
    connected: Vec<Display>,
    /// How it was all set up last.
    now: Vec<Display>,
    /// When the files with the settings last changed.
    seen: [Option<SystemTime>; 2],
    pub lid_closed: bool,
}

fn built_in(port: &str) -> bool {
    ["eDP", "LVDS", "DSI"].iter().any(|kind| port.starts_with(kind))
}

/// Brings together what is connected and what is wanted. The result is complete: nothing is left
/// open, exactly one display is the main one and at least one is on.
fn plan(connected: &[Display], wanted: &[Display], lid_closed: bool) -> Vec<Display> {
    let mut out: Vec<Display> = connected.to_vec();
    for d in &mut out {
        if let Some(w) = wanted.iter().find(|w| w.id == d.id) {
            d.setup = w.setup.clone();
        }
        let mode = d.setup.mode.and_then(|m| d.nearest(m.w, m.h, m.rate)).unwrap_or(d.preferred);
        d.setup.mode = Some(mode);
        d.setup.scale = Some(d.scale());
        d.setup.hdr &= d.can_hdr;
        d.setup.adaptive &= d.can_adapt;
    }
    if lid_closed && out.iter().any(|d| d.setup.on && !built_in(&d.port)) {
        out.iter_mut().filter(|d| built_in(&d.port)).for_each(|d| d.setup.on = false);
    }
    if !out.iter().any(|d| d.setup.on) {
        out.iter_mut().for_each(|d| d.setup.on = true);
    }
    mark_primary(&mut out);
    out
}

/// The one that was asked for if it is on, then the one in the laptop, then any.
fn mark_primary(plan: &mut [Display]) {
    let on = |d: &&Display| d.setup.on;
    let chosen = plan.iter().filter(on).find(|d| d.setup.primary).or_else(|| plan.iter().filter(on).find(|d| built_in(&d.port)));
    let port = chosen.or_else(|| plan.iter().find(on)).map(|d| d.port.clone());
    plan.iter_mut().for_each(|d| d.setup.primary = Some(&d.port) == port.as_ref());
}

/// Gives every display that is on a position, without gaps or overlaps.
fn place(plan: &mut [Display]) {
    let mut on: Vec<&mut Display> = plan.iter_mut().filter(|d| d.setup.on).collect();
    on.sort_by_key(|d| !d.setup.primary);
    let list: Vec<_> = on.iter().map(|d| (d.setup.at, d.room())).collect();
    for (d, at) in on.iter_mut().zip(displays::arrange(&list)) {
        d.setup.at = Some(at);
    }
}

/// Two monitors of the same make are told apart by where they are plugged in.
fn tell_apart(connected: &mut [Display]) {
    let ids: Vec<String> = connected.iter().map(|d| d.id.clone()).collect();
    for d in connected {
        if ids.iter().filter(|id| **id == d.id).count() > 1 {
            d.id = format!("{} ({})", d.id, d.port);
        }
    }
}

/// How the picture has to be turned when the display itself was turned clockwise `turns` times.
pub fn transform(turns: u8) -> Transform {
    match turns % 4 {
        0 => Transform::Normal,
        1 => Transform::_90,
        2 => Transform::_180,
        _ => Transform::_270,
    }
}

fn apart(area: Rect, at: Point<f64, Logical>) -> f64 {
    let area = area.to_f64();
    let x = (area.loc.x - at.x).max(at.x - area.loc.x - area.size.w).max(0.0);
    let y = (area.loc.y - at.y).max(at.y - area.loc.y - area.size.h).max(0.0);
    x.hypot(y)
}

/// The nearest point inside any of `areas`. The last pixel belongs to a display, the edge after it
/// does not.
fn nearest(areas: impl Iterator<Item = Rect>, at: Point<f64, Logical>) -> Point<f64, Logical> {
    let best = areas.filter(|a| !a.is_empty()).min_by(|a, b| apart(*a, at).total_cmp(&apart(*b, at)));
    best.map_or(at, |a| {
        let (from, to) = (a.loc.to_f64(), (a.loc + a.size.to_point()).to_f64());
        // Between the last pixel and the edge is still the last pixel, as far as programs care.
        (at.x.clamp(from.x, to.x - 0.1), at.y.clamp(from.y, to.y - 0.1)).into()
    })
}

/// Where a window was before the displays changed.
struct Was {
    window: Window,
    loc: Point<i32, Logical>,
    display: Option<(String, Rect)>,
}

/// How many pixels a display shows, the way round that it hangs.
pub fn real_size(output: &Output, view: &View) -> Size<i32, Physical> {
    output.current_mode().map_or(view.whole().size, |m| output.current_transform().transform_size(m.size))
}

impl Liten {
    // Finding displays

    pub fn area_of(&self, output: &Output) -> Rect {
        self.space.output_geometry(output).unwrap_or_default()
    }

    pub fn primary_output(&self) -> Option<Output> {
        let heads = &self.outputs.heads;
        heads.iter().find(|h| h.display.setup.primary).or(heads.first()).map(|h| h.output.clone())
    }

    /// The display with the pointer, which is where new things appear.
    pub fn active_output(&self) -> Option<Output> {
        let at = self.seat.get_pointer().map(|p| p.current_location());
        at.and_then(|at| self.output_at(at)).or_else(|| self.primary_output())
    }

    pub fn output_at(&self, at: Point<f64, Logical>) -> Option<Output> {
        self.space.output_under(at).next().cloned()
    }

    fn output_near(&self, at: Point<f64, Logical>) -> Option<Output> {
        self.space.outputs().min_by(|a, b| apart(self.area_of(a), at).total_cmp(&apart(self.area_of(b), at))).cloned()
    }

    /// The display that shows most of `rect`, or else the closest one.
    pub fn output_for(&self, rect: Rect) -> Option<Output> {
        let part = |o: &Output| self.area_of(o).intersection(rect).map_or(0, |r| r.size.w as i64 * r.size.h as i64);
        let most = self.space.outputs().max_by_key(|o| part(o)).filter(|o| part(o) > 0).cloned();
        most.or_else(|| self.output_near((rect.loc + Point::from((rect.size.w / 2, rect.size.h / 2))).to_f64()))
    }

    pub fn location_of(&self, window: &Window) -> Option<Point<i32, Logical>> {
        self.space.element_location(window).or_else(|| self.desk.parked_location(window))
    }

    /// The display a window is on, also while it is minimised or on another workspace.
    pub fn output_of(&self, window: &Window) -> Option<Output> {
        let placed = info(window).place != Place::Free || self.desk.tiling;
        let port = info(window).port.clone().filter(|_| placed);
        if let Some(head) = port.and_then(|p| self.outputs.heads.iter().find(|h| h.display.port == p)) {
            return Some(head.output.clone());
        }
        let title = title_height(window);
        let size = window.geometry().size;
        let loc = self.location_of(window)? - Point::from((0, title));
        self.output_for(Rectangle::new(loc, (size.w.max(1), size.h + title.max(1)).into()))
    }

    /// The display a window, panel or menu is on.
    pub fn output_showing(&self, surface: &WlSurface) -> Option<Output> {
        let mut root = surface.clone();
        while let Some(parent) = get_parent(&root) {
            root = parent;
        }
        if let Some(popup) = self.popups.find_popup(&root) {
            root = smithay::desktop::find_popup_root_surface(&popup).ok()?;
        }
        if let Some(window) = self.window_for(&root) {
            return self.output_of(&window);
        }
        let on = |o: &&Output| layer_map_for_output(o).layer_for_surface(&root, WindowSurfaceType::TOPLEVEL).is_some();
        self.space.outputs().find(on).cloned()
    }

    /// The part of a display not taken up by the bar or dock.
    pub fn work_area(&self, output: &Output) -> Rect {
        let mut zone = layer_map_for_output(output).non_exclusive_zone();
        zone.loc += self.area_of(output).loc;
        zone
    }

    pub fn view(&self, output: &Output) -> View {
        let light = self.outputs.heads.iter().find(|h| h.output == *output).map_or(Light::PLAIN, |h| h.light);
        View { area: self.area_of(output), scale: output.current_scale().fractional_scale(), light }
    }

    /// Keeps a point on the displays.
    pub fn on_screen(&self, at: Point<f64, Logical>) -> Point<f64, Logical> {
        nearest(self.space.outputs().map(|o| self.area_of(o)), at)
    }

    // Drawing

    /// Has one display draw a frame, or all of them if it is not known which.
    pub fn redraw(&mut self, output: Option<&Output>) {
        match output {
            Some(output) => self.outputs.heads.iter_mut().filter(|h| h.output == *output).for_each(|h| h.dirty = true),
            None => self.dirty = true,
        }
    }

    /// Has every display draw that shows part of `rect`.
    pub fn redraw_area(&mut self, rect: Rect) {
        for i in 0..self.outputs.heads.len() {
            let area = self.area_of(&self.outputs.heads[i].output);
            self.outputs.heads[i].dirty |= area.overlaps(rect);
        }
    }

    /// Runs after each round of events: draws where something changed, at most once per refresh.
    pub fn pump(&mut self) {
        let all = std::mem::take(&mut self.dirty);
        for i in 0..self.outputs.heads.len() {
            let head = &mut self.outputs.heads[i];
            head.dirty |= all;
            if !head.dirty || head.scheduled {
                continue;
            }
            (head.dirty, head.scheduled) = (false, true);
            let wait = (head.last_frame + head.frame_time).saturating_duration_since(Instant::now());
            let output = head.output.clone();
            let timer = self.handle.insert_source(Timer::from_duration(wait), move |_, _, state| {
                state.draw(&output);
                TimeoutAction::Drop
            });
            if timer.is_err() {
                self.outputs.heads[i].scheduled = false;
            }
        }
        self.take_pictures();
        let _ = self.display_handle.flush_clients();
    }

    fn draw(&mut self, output: &Output) {
        // It may have been unplugged in the meantime.
        let Some(head) = self.outputs.heads.iter_mut().find(|h| h.output == *output) else { return };
        (head.scheduled, head.last_frame) = (false, Instant::now());
        if let Some(backend) = self.backend.clone() {
            backend.render(self, output);
        }
        self.capture.display_changed(output);
    }

    // Setting up

    /// Called by the backend when it starts and whenever something is plugged in or out.
    pub fn displays_connected(&mut self, mut connected: Vec<Display>) {
        tell_apart(&mut connected);
        self.outputs.connected = connected;
        self.set_up_displays();
    }

    /// Looks at the settings again if they have changed. Also ends a trial that nobody confirmed.
    pub fn check_displays(&mut self) {
        let time = |path| std::fs::metadata(path).and_then(|m| m.modified()).ok();
        let trial = time(displays::trial_file());
        let over = trial.is_some_and(|t| t.elapsed().is_ok_and(|age| age > TRIAL + Duration::from_secs(3)));
        let seen = [time(displays::saved_file()), trial];
        if over || seen != self.outputs.seen {
            self.outputs.seen = seen;
            self.set_up_displays();
        }
    }

    /// Hears about changed settings at once instead of within a second.
    pub fn watch_settings(&mut self) -> Result<(), Box<dyn std::error::Error>> {
        use inotify::{CreateFlags, WatchFlags};
        std::fs::create_dir_all(config::dir())?;
        let fd = inotify::init(CreateFlags::CLOEXEC | CreateFlags::NONBLOCK)?;
        inotify::add_watch(&fd, config::dir(), WatchFlags::CLOSE_WRITE | WatchFlags::MOVED_TO | WatchFlags::DELETE)?;
        self.handle.insert_source(Generic::new(fd, Interest::READ, Polling::Level), |_, fd, state| {
            // What happened does not matter, only that something did.
            let mut buffer = [0u8; 4096];
            while smithay::reexports::rustix::io::read(&*fd, &mut buffer).is_ok_and(|n| n > 0) {}
            state.reload_settings(false);
            state.check_displays();
            Ok(PostAction::Continue)
        })?;
        Ok(())
    }

    pub fn set_up_displays(&mut self) {
        let Some(backend) = self.backend.clone() else { return };
        let mut plan = plan(&self.outputs.connected, &displays::wanted(), self.outputs.lid_closed);
        backend.set_up(self, &mut plan);
        mark_primary(&mut plan);
        place(&mut plan);
        if plan == self.outputs.now {
            return;
        }
        let first = self.outputs.heads.is_empty();
        let before = self.window_places();
        self.sync_heads(&plan);
        self.outputs.now = plan;
        self.move_windows_along(before);
        self.keep_pointer(first);
        self.report_displays();
        self.arrange();
        self.dirty = true;
    }

    /// Makes `heads` and what programs know about displays match the plan.
    fn sync_heads(&mut self, plan: &[Display]) {
        let wanted = |port: &str| plan.iter().any(|d| d.setup.on && d.port == port);
        let (keep, gone): (Vec<Head>, Vec<Head>) = std::mem::take(&mut self.outputs.heads).into_iter().partition(|h| wanted(&h.display.port));
        self.outputs.heads = keep;
        for head in gone {
            tracing::info!(port = head.display.port, "display off");
            for layer in layer_map_for_output(&head.output).layers() {
                layer.layer_surface().send_close();
            }
            self.space.unmap_output(&head.output);
            self.forget_lock_surfaces(&head.output);
            // Programs that are just about to use it get some time to hear that it is gone.
            self.display_handle.disable_global::<Self>(head.global.clone());
            let global = head.global;
            let _ = self.handle.insert_source(Timer::from_duration(Duration::from_secs(5)), move |_, _, state| {
                state.display_handle.remove_global::<Liten>(global.clone());
                TimeoutAction::Drop
            });
        }
        for d in plan.iter().filter(|d| d.setup.on) {
            let old = self.outputs.heads.iter().position(|h| h.display.port == d.port);
            let index = old.unwrap_or_else(|| {
                let head = self.new_head(d);
                self.outputs.heads.push(head);
                self.outputs.heads.len() - 1
            });
            let mode = d.mode();
            let light = match d.setup.hdr {
                true => {
                    let white = d.setup.white as f32;
                    let peak = if d.peak > 0 { d.peak as f32 } else { 600.0 };
                    Light { white, peak: (peak / white).max(1.2) }
                }
                false => Light::PLAIN,
            };
            let output = self.outputs.heads[index].output.clone();
            let real = Mode { size: (mode.w, mode.h).into(), refresh: mode.rate };
            let scale = d.scale();
            let at: Point<i32, Logical> = d.setup.at.unwrap_or_default().into();
            output.change_current_state(Some(real), Some(transform(d.setup.turns)), Some(Scale::Fractional(scale)), Some(at));
            self.space.map_output(&output, at);
            layer_map_for_output(&output).arrange();
            tracing::info!(port = d.port, %mode, scale, ?at, hdr = d.setup.hdr, "display on");
            let head = &mut self.outputs.heads[index];
            let changed = std::mem::replace(&mut head.light, light) != light;
            head.display = d.clone();
            head.dirty = true;
            // A little under one refresh: the wait for the screen itself sets the pace.
            head.frame_time = Duration::from_micros(750_000_000 / mode.rate.max(1000) as u64);
            if changed && old.is_some() {
                self.output_colour_changed(&output);
            }
        }
        self.outputs.heads.sort_by_key(|h| h.display.setup.at);
        self.resize_lock_surfaces();
    }

    fn new_head(&self, d: &Display) -> Head {
        let (make, model) = d.id.split_once(' ').unwrap_or(("Unknown", &d.id));
        let output = Output::new(
            d.port.clone(),
            PhysicalProperties { size: d.size.into(), subpixel: Subpixel::Unknown, make: make.into(), model: model.into() },
        );
        for m in &d.modes {
            output.add_mode(Mode { size: (m.w, m.h).into(), refresh: m.rate });
        }
        output.set_preferred(Mode { size: (d.preferred.w, d.preferred.h).into(), refresh: d.preferred.rate });
        Head {
            global: output.create_global::<Self>(&self.display_handle),
            output,
            display: d.clone(),
            light: Light::PLAIN,
            work: Rect::default(),
            covered: false,
            dirty: true,
            scheduled: false,
            last_frame: Instant::now(),
            frame_time: Duration::ZERO,
        }
    }

    fn window_places(&self) -> Vec<Was> {
        let all = self.space.elements().chain(self.desk.parked());
        all.filter_map(|w| {
            let head = self.output_of(w).and_then(|o| self.outputs.heads.iter().find(|h| h.output == o));
            let display = head.map(|h| (h.display.id.clone(), self.area_of(&h.output)));
            Some(Was { window: w.clone(), loc: self.location_of(w)?, display })
        })
        .collect()
    }

    /// Windows stay on their display wherever that goes. Those on one that is gone move to the
    /// main one, and back when it returns.
    fn move_windows_along(&mut self, before: Vec<Was>) {
        let heads: Vec<(String, String, Rect)> =
            self.outputs.heads.iter().map(|h| (h.display.id.clone(), h.display.port.clone(), self.area_of(&h.output))).collect();
        let find = |id: &str| heads.iter().find(|h| h.0 == id);
        let main = self.primary_output().and_then(|o| self.outputs.heads.iter().find(|h| h.output == o)).map(|h| h.display.id.clone());
        for Was { window, loc, display } in before {
            // Before the first display there was no place to be.
            let Some((id, area)) = display else { continue };
            let away = info(&window).away.clone();
            let back = away.as_ref().and_then(|(id, spot)| Some((find(id)?, *spot)));
            let (head, to) = if let Some((head, spot)) = back {
                info(&window).away = None;
                (head, head.2.loc + spot)
            } else if let Some(head) = find(&id) {
                (head, loc - area.loc + head.2.loc)
            } else {
                let Some(head) = main.as_deref().and_then(find) else { continue };
                if away.is_none() {
                    info(&window).away = Some((id, loc - area.loc));
                }
                (head, loc - area.loc + head.2.loc)
            };
            {
                let mut info = info(&window);
                info.port = Some(head.1.clone());
                if let Some(rect) = info.restore.as_mut() {
                    rect.loc += to - loc;
                }
            }
            if to != loc {
                self.put_at(&window, to);
            }
        }
    }

    fn put_at(&mut self, window: &Window, to: Point<i32, Logical>) {
        if self.space.element_location(window).is_some() {
            self.space.map_element(window.clone(), to, false);
        } else {
            self.desk.park_at(window, to);
        }
    }

    fn keep_pointer(&mut self, centre: bool) {
        let Some(pointer) = self.seat.get_pointer() else { return };
        let middle = |r: Rect| (r.loc + Point::from((r.size.w / 2, r.size.h / 2))).to_f64();
        let at = match self.primary_output().filter(|_| centre) {
            Some(output) => middle(self.area_of(&output)),
            None => self.on_screen(pointer.current_location()),
        };
        pointer.set_location(at);
    }

    /// Tells Settings and the shell.
    pub fn report_displays(&mut self) {
        let file = displays::state_file(&self.socket_name.to_string_lossy());
        if let Err(err) = config::write_atomic(&file, &displays::write(&self.outputs.now, true)) {
            tracing::warn!(%err, "could not say which displays there are");
        }
        if let Some(head) = self.outputs.heads.iter().find(|h| h.display.setup.primary) {
            let line = format!("primary {}", head.display.port);
            self.tell_shell(&line);
        }
    }

    // Moving between displays

    /// The display next to another one.
    pub fn neighbour(&self, output: &Output, side: Side) -> Option<Output> {
        let here = self.area_of(output);
        let middle = |r: Rect| (r.loc.x * 2 + r.size.w, r.loc.y * 2 + r.size.h);
        let from = middle(here);
        let far = |o: &Output| {
            let r = self.area_of(o);
            let to = middle(r);
            let (x, y) = (to.0 - from.0, to.1 - from.1);
            // How far that way, and how far to the side of it, which counts double.
            let (along, across) = match side {
                Side::Left => (-x, y),
                Side::Right => (x, y),
                Side::Up => (-y, x),
                Side::Down => (y, x),
            };
            let beyond = match side {
                Side::Left => r.loc.x + r.size.w <= here.loc.x,
                Side::Right => r.loc.x >= here.loc.x + here.size.w,
                Side::Up => r.loc.y + r.size.h <= here.loc.y,
                Side::Down => r.loc.y >= here.loc.y + here.size.h,
            };
            beyond.then_some(along + across.abs() * 2)
        };
        self.space.outputs().filter(|o| *o != output).filter_map(|o| Some((far(o)?, o))).min_by_key(|(d, _)| *d).map(|(_, o)| o.clone())
    }

    /// Takes a window to another display, at the same place there.
    pub fn move_to_output(&mut self, window: &Window, to: &Output) {
        let Some(from) = self.output_of(window).filter(|o| o != to) else { return };
        let (old, new) = (self.area_of(&from), self.area_of(to));
        let shift = |loc: Point<i32, Logical>, size: i32, high: i32| {
            // The middle stays as far across, so it also works between sizes.
            let along = |at: i32, len: i32, from: (i32, i32), to: (i32, i32)| {
                to.0 + ((at + len / 2 - from.0) as i64 * to.1 as i64 / from.1.max(1) as i64) as i32 - len / 2
            };
            Point::from((
                along(loc.x, size, (old.loc.x, old.size.w), (new.loc.x, new.size.w)),
                along(loc.y, high, (old.loc.y, old.size.h), (new.loc.y, new.size.h)),
            ))
        };
        // Something that fills a large display is too much for a small one.
        let (area, title) = (self.work_area(to), title_height(window));
        let work = area.size;
        // It arrives whole, not with an end left behind on the old one.
        let inside = |loc: Point<i32, Logical>, size: Size<i32, Logical>| {
            let far = area.loc + Point::from((work.w - size.w, work.h - size.h));
            Point::from((loc.x.min(far.x).max(area.loc.x), loc.y.min(far.y).max(area.loc.y + title)))
        };
        let fit = |size: Size<i32, Logical>| Size::from((size.w.min(work.w), size.h.min((work.h - title).max(1))));
        {
            let mut info = info(window);
            info.away = None;
            info.port = Some(to.name());
            if let Some(rect) = info.restore.as_mut() {
                rect.size = fit(rect.size);
                rect.loc = inside(shift(rect.loc, rect.size.w, rect.size.h), rect.size);
            }
        }
        let place = info(window).place;
        if let Some(loc) = self.space.element_location(window) {
            let old = window.geometry().size;
            let size = fit(old);
            let there = inside(shift(loc, size.w, size.h), size);
            self.space.map_element(window.clone(), there, true);
            if place == Place::Free && size != old {
                if let Some(toplevel) = window.toplevel() {
                    toplevel.with_pending_state(|s| s.size = Some(size));
                    toplevel.send_pending_configure();
                }
            }
            if place != Place::Free {
                self.set_place(window, place);
            }
        }
        self.retile();
        self.dirty = true;
    }

    // Density

    /// Tells a surface how many pixels to draw for each unit of length.
    pub fn tell_scale(surface: &WlSurface, output: &Output) {
        let scale = output.current_scale();
        with_states(surface, |states| {
            send_surface_state(surface, states, scale.integer_scale(), Transform::Normal);
            with_fractional_scale(states, |f| f.set_preferred_scale(scale.fractional_scale()));
        });
    }
}

impl FractionalScaleHandler for Liten {
    fn new_fractional_scale(&mut self, surface: WlSurface) {
        // A new window opens where the pointer is.
        if let Some(output) = self.output_showing(&surface).or_else(|| self.active_output()) {
            Self::tell_scale(&surface, &output);
        }
    }
}
smithay::delegate_fractional_scale!(Liten);

/// The backend in use, which is shared so that it can be called with the state.
pub type AnyBackend = Rc<dyn Backend>;

#[cfg(test)]
mod tests {
    use super::*;
    use liten_draw::displays::Setup;

    fn display(id: &str, port: &str) -> Display {
        let mode = |w, h, rate| displays::Mode { w, h, rate };
        Display {
            id: id.into(),
            port: port.into(),
            preferred: mode(1920, 1080, 60_000),
            modes: vec![mode(1920, 1080, 60_000), mode(1920, 1080, 143_990), mode(1280, 720, 60_000)],
            ..Display::default()
        }
    }

    fn check(plan: &[Display]) {
        assert_eq!(plan.iter().filter(|d| d.setup.primary).count(), 1);
        assert!(plan.iter().any(|d| d.setup.on && d.setup.primary));
    }

    #[test]
    fn plans_are_complete_and_possible() {
        let two = [display("a", "DP-1"), display("b", "HDMI-A-1")];
        let mut made = plan(&two, &[], false);
        check(&made);
        place(&mut made);
        assert_eq!(made.iter().map(|d| d.setup.at.unwrap()).collect::<Vec<_>>(), [(0, 0), (1920, 0)]);

        // A rate that has since become slightly different, and things the display can not do.
        let odd = Setup { mode: "1920x1080@144".parse().ok(), hdr: true, adaptive: true, primary: true, ..Setup::default() };
        let wanted = [Display { setup: odd, ..display("b", "") }];
        let mut made = plan(&two, &wanted, false);
        check(&made);
        assert_eq!(made[1].mode().rate, 143_990);
        assert!(made[1].setup.primary && !made[1].setup.hdr && !made[1].setup.adaptive);
        // The main one is the one that stays put.
        place(&mut made);
        assert_eq!(made[1].setup.at, Some((0, 0)));
    }

    #[test]
    fn something_always_stays_on() {
        let off = |id: &str| Display { setup: Setup { on: false, primary: true, ..Setup::default() }, ..display(id, "") };
        let two = [display("a", "eDP-1"), display("b", "DP-1")];
        let made = plan(&two, &[off("a"), off("b")], false);
        check(&made);
        assert!(made.iter().all(|d| d.setup.on));
        // The lid only matters while there is another display.
        assert!(!plan(&two, &[], true)[0].setup.on);
        assert!(plan(&two[..1], &[], true)[0].setup.on);
        assert!(plan(&two, &[off("b")], true)[0].setup.on);
        assert_eq!(plan(&[], &[], true), []);
    }

    #[test]
    fn twins_are_told_apart() {
        let mut list = [display("a", "DP-1"), display("a", "DP-2"), display("b", "DP-3")];
        tell_apart(&mut list);
        assert_eq!(list.map(|d| d.id), ["a (DP-1)", "a (DP-2)", "b"]);
    }

    #[test]
    fn the_pointer_stays_on_a_display() {
        let areas = [Rectangle::new((0, 0).into(), (100, 100).into()), Rectangle::new((100, 50).into(), (100, 100).into())];
        let go = |x: f64, y: f64| {
            let p = nearest(areas.into_iter(), (x, y).into());
            assert!(areas.iter().any(|a| a.to_f64().contains(p)), "{p:?}");
            (p.x.round() as i32, p.y.round() as i32)
        };
        assert_eq!(go(50.0, 50.0), (50, 50));
        assert_eq!(go(100.0, 60.0), (100, 60));
        // Above the second one is a wall next to the first.
        assert_eq!(go(105.0, 20.0), (100, 20));
        assert_eq!(go(500.0, 500.0), (200, 150));
        assert_eq!(nearest(std::iter::empty(), (3.0, 4.0).into()), (3.0, 4.0).into());
    }
}

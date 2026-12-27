//! The surfaces: opening, drawing, animating and pointing at them.

use std::{
    collections::VecDeque,
    io::Write,
    path::PathBuf,
    sync::mpsc,
    time::{Duration, Instant, SystemTime},
};

use liten_draw::{
    config::{self, Config},
    live, wallpaper, Text,
};
use liten_win::{
    scale::{Scaled, Scales, Scaling},
    CursorIcon, Modifiers, Rect, Sender, Sheet,
};
use smithay_client_toolkit::{
    compositor::{CompositorState, Region},
    output::OutputState,
    registry::RegistryState,
    seat::{pointer::ThemedPointer, SeatState},
    shell::{
        wlr_layer::{Anchor, KeyboardInteractivity, Layer, LayerShell, LayerSurface},
        WaylandSurface,
    },
    shm::{slot::SlotPool, Shm},
};
use wayland_client::{
    globals::GlobalList,
    protocol::{wl_keyboard, wl_output, wl_shm, wl_surface},
    Connection, QueueHandle,
};

use crate::{
    apps, clip, media,
    model::{hit, Act, Area, Kind, Model},
    notify, portal, sys, tray,
    ui::{self, Canvas, Geometry, BAR_H, EDGE},
    Loop, TICK,
};

pub const LEFT: u32 = 0x110;
pub const RIGHT: u32 = 0x111;
pub const MIDDLE: u32 = 0x112;

/// Everything that works on other threads.
pub struct Links {
    pub system: sys::System,
    pub media: Option<mpsc::Sender<media::Ask>>,
    pub notes: Option<notify::Service>,
    pub note_sender: Sender<notify::Event>,
    pub portal: portal::Service,
    /// Programs waiting for a screenshot, in the order they asked.
    pub shots: VecDeque<mpsc::Sender<String>>,
    pub tray: Option<mpsc::Sender<tray::Command>>,
    pub apps: Sender<Vec<apps::App>>,
    pub clips: Sender<String>,
    pub wallpaper: Sender<Painted>,
}

/// A finished wallpaper, already in the order Wayland wants. The size is in real pixels.
pub struct Painted {
    size: (u32, u32),
    wanted: String,
    pixels: Vec<u8>,
}

/// One display.
pub struct Screen {
    output: wl_output::WlOutput,
    /// What the compositor calls it, such as "DP-2".
    port: String,
    size: (f32, f32),
}

pub struct Surface {
    pub kind: Kind,
    pub layer: LayerSurface,
    output: wl_output::WlOutput,
    scaled: Scaled,
    /// For a wallpaper, what it was made from.
    painted: String,
    size: (u32, u32),
    ready: bool,
    /// A frame is on its way to the screen, so there is no point in drawing another yet.
    waiting: bool,
    dirty: bool,
    opened: Instant,
    pub areas: Vec<Area>,
}

/// What the pressed button is holding on to.
#[derive(Clone)]
pub enum Held {
    Slider(Kind, Act, Rect),
    Bar(Kind),
    Text(Kind, Rect),
}

impl Held {
    fn kind(&self) -> Kind {
        match self {
            Held::Slider(k, ..) | Held::Bar(k) | Held::Text(k, _) => *k,
        }
    }
}

pub struct Shell {
    pub registry: RegistryState,
    pub seats: SeatState,
    pub outputs: OutputState,
    pub compositor: CompositorState,
    pub shm: Shm,
    pub handle: Loop,
    pub keyboard: Option<wl_keyboard::WlKeyboard>,
    pub pointer: Option<ThemedPointer>,
    pub modifiers: Modifiers,
    pub shape: Option<CursorIcon>,
    pub exit: bool,
    conn: Connection,
    qh: QueueHandle<Shell>,
    layers: LayerShell,
    scaling: Scaling,
    pool: SlotPool,
    scratch: Vec<u8>,
    pub text: Text,
    pub surfaces: Vec<Surface>,
    screens: Vec<Screen>,
    /// The port of the main display, with the dock and notifications.
    primary: String,
    /// The port of the display in use, where popups open.
    at: String,
    pub m: Model,
    pub links: Links,
    pub over: Option<(Kind, f32, f32)>,
    /// The surface the pointer is on, as there is a bar on every display.
    on: Option<wl_surface::WlSurface>,
    pub hover: Option<Act>,
    pub held: Option<Held>,
    click: (u32, f32, f32, u32, u8),
    /// Adds up small touchpad steps for things that move one at a time.
    pub steps: f32,
    /// Where the visible part of a menu goes.
    pub menu_at: (f32, f32),
    /// Messages for the compositor to send in a moment.
    pub later: Vec<(Instant, String)>,
    watch: Option<clip::Watch>,
    config_time: [Option<SystemTime>; 2],
    apps_time: Vec<Option<SystemTime>>,
    ticks: u32,
    ticked: Instant,
    pumped: Instant,
    stepped: Instant,
    dock_shape: (Rect, i32),
}

/// Sends a request to the compositor, which reads our stdout.
pub fn tell(message: &str) {
    let mut out = std::io::stdout();
    let _ = writeln!(out, "{message}").and_then(|_| out.flush());
}

/// Moves `value` towards `goal`, fast at first.
fn ease(value: &mut f32, goal: f32, dt: f32, speed: f32) -> bool {
    *value += (goal - *value) * (1.0 - (-dt * speed).exp());
    if (*value - goal).abs() < 0.01 {
        *value = goal;
    }
    *value != goal
}

impl Shell {
    pub fn new(config: Config, conn: Connection, globals: &GlobalList, qh: &QueueHandle<Self>, handle: Loop, links: Links) -> Result<Self, Box<dyn std::error::Error>> {
        let shm = Shm::bind(globals, qh)?;
        let now = Instant::now();
        Ok(Self {
            registry: RegistryState::new(globals),
            seats: SeatState::new(globals, qh),
            outputs: OutputState::new(globals, qh),
            compositor: CompositorState::bind(globals, qh)?,
            layers: LayerShell::bind(globals, qh)?,
            scaling: Scaling::bind(globals, qh),
            pool: SlotPool::new(4 * 1024 * 1024, &shm)?,
            shm,
            handle,
            keyboard: None,
            pointer: None,
            modifiers: Modifiers::default(),
            shape: None,
            exit: false,
            conn,
            qh: qh.clone(),
            scratch: Vec::new(),
            text: Text::load()?,
            surfaces: Vec::new(),
            screens: Vec::new(),
            primary: String::new(),
            at: String::new(),
            m: Model::new(config),
            links,
            over: None,
            on: None,
            hover: None,
            held: None,
            click: (0, 0.0, 0.0, 0, 0),
            steps: 0.0,
            menu_at: (0.0, 0.0),
            later: Vec::new(),
            watch: None,
            config_time: config::modified(),
            apps_time: Vec::new(),
            ticks: 0,
            ticked: now,
            pumped: now,
            stepped: now,
            dock_shape: (Rect::default(), 0),
        })
    }

    pub fn start(&mut self) {
        self.settle();
        self.load_apps();
        self.links.system.ask(sys::Ask::Radios);
    }

    /// Opens and closes what the settings and the displays ask for.
    fn settle(&mut self) {
        self.arrange();
        if !self.m.config.on("clipboard_history") {
            self.watch = None;
            self.m.clips.clear();
        } else if self.watch.is_none() {
            self.watch = clip::watch(self.links.clips.clone());
        }
    }

    // Displays

    /// The main display: the one the compositor named, or any until it has.
    fn home(&self) -> Option<&Screen> {
        self.screens.iter().find(|s| s.port == self.primary).or(self.screens.first())
    }

    /// The display in use.
    fn here(&self) -> Option<&Screen> {
        self.screens.iter().find(|s| s.port == self.at).or_else(|| self.home())
    }

    pub fn primary_is(&mut self, port: &str) {
        if self.primary != port {
            self.primary = port.into();
            self.arrange();
        }
    }

    /// Popups open on this display from now on.
    pub fn look_at(&mut self, port: &str) {
        self.at = port.into();
        self.measure();
    }

    fn measure(&mut self) {
        let sizes = (self.here().map(|s| s.size), self.home().map(|s| s.size));
        if let (Some(here), Some(home)) = sizes {
            (self.m.screen, self.m.home) = (here, home);
        }
    }

    pub fn screen_changed(&mut self, output: &wl_output::WlOutput) {
        let Some(info) = self.outputs.info(output) else { return };
        let mode = info.modes.iter().find(|m| m.current).map(|m| m.dimensions);
        let Some((w, h)) = info.logical_size.or(mode).filter(|(w, h)| *w > 0 && *h > 0) else { return };
        let screen = Screen { output: output.clone(), port: info.name.unwrap_or_default(), size: (w as f32, h as f32) };
        match self.screens.iter_mut().find(|s| s.output == *output) {
            Some(known) => *known = screen,
            None => self.screens.push(screen),
        }
        self.arrange();
        self.dirty_all();
    }

    pub fn screen_gone(&mut self, output: &wl_output::WlOutput) {
        self.screens.retain(|s| s.output != *output);
        self.arrange();
        self.dirty_all();
    }

    /// Puts everything that is always there on the displays it belongs on.
    fn arrange(&mut self) {
        self.measure();
        // LITEN_NO_WALLPAPER leaves the background to another program.
        let picture = self.m.config.get("wallpaper") != "none" && std::env::var_os("LITEN_NO_WALLPAPER").is_none();
        let everywhere = self.m.config.get("bar_displays") == "all";
        let Some(home) = self.home().map(|s| s.output.clone()) else {
            self.surfaces.clear();
            return;
        };
        let mut wanted = Vec::new();
        for screen in &self.screens {
            let main = screen.output == home;
            let kinds = [
                (Kind::Wallpaper, picture),
                (Kind::Bar, main || everywhere),
                (Kind::Dock, main),
                (Kind::Clock, main && self.m.config.on("desktop_clock")),
                (Kind::Stats, main && self.m.config.on("desktop_stats")),
                (Kind::Toasts, main && !self.m.toasts.is_empty()),
            ];
            wanted.extend(kinds.into_iter().filter(|(_, on)| *on).map(|(kind, _)| (kind, screen.output.clone())));
        }
        if self.surfaces.iter().any(|s| s.kind.popup() && !self.screens.iter().any(|o| o.output == s.output)) {
            self.close_popup();
        }
        self.surfaces.retain(|s| s.kind.popup() || s.kind == Kind::Osd && self.screens.iter().any(|o| o.output == s.output) || wanted.iter().any(|w| w.0 == s.kind && w.1 == s.output));
        for (kind, output) in wanted {
            if !self.surfaces.iter().any(|s| s.kind == kind && s.output == output) {
                self.open_on(kind, output);
            }
        }
        if picture {
            self.paint_wallpaper();
        }
    }

    pub fn is_open(&self, kind: Kind) -> bool {
        self.surfaces.iter().any(|s| s.kind == kind)
    }

    pub fn popup(&self) -> Option<Kind> {
        self.surfaces.iter().map(|s| s.kind).find(|k| k.popup())
    }

    pub fn kind_of(&self, surface: &wl_surface::WlSurface) -> Option<Kind> {
        self.surfaces.iter().find(|s| s.layer.wl_surface() == surface).map(|s| s.kind)
    }

    pub fn open(&mut self, kind: Kind) {
        let screen = if kind.popup() || kind == Kind::Osd { self.here() } else { self.home() };
        if let Some(output) = screen.map(|s| s.output.clone()) {
            self.open_on(kind, output);
        }
    }

    fn open_on(&mut self, kind: Kind, output: wl_output::WlOutput) {
        let (above, name, anchor) = match kind {
            Kind::Wallpaper => (Layer::Background, "liten-wallpaper", Anchor::all()),
            Kind::Clock => (Layer::Bottom, "liten-clock", Anchor::TOP),
            Kind::Stats => (Layer::Bottom, "liten-stats", Anchor::TOP | Anchor::LEFT),
            Kind::Bar => (Layer::Top, "liten-bar", Anchor::TOP | Anchor::LEFT | Anchor::RIGHT),
            Kind::Dock => (Layer::Top, "liten-dock", Anchor::BOTTOM),
            Kind::Toasts => (Layer::Overlay, "liten-toasts", Anchor::TOP | Anchor::RIGHT),
            Kind::Osd => (Layer::Overlay, "liten-osd", Anchor::BOTTOM),
            Kind::Launcher => (Layer::Overlay, "liten-launcher", Anchor::empty()),
            Kind::Controls => (Layer::Overlay, "liten-controls", Anchor::TOP | Anchor::RIGHT),
            Kind::Calendar => (Layer::Overlay, "liten-calendar", Anchor::TOP),
            Kind::Clipboard => (Layer::Overlay, "liten-clipboard", Anchor::empty()),
            Kind::Help => (Layer::Overlay, "liten-help", Anchor::empty()),
            Kind::Power => (Layer::Overlay, "liten-power", Anchor::empty()),
            Kind::Menu => (Layer::Overlay, "liten-menu", Anchor::TOP | Anchor::LEFT),
        };
        let size = ui::room(kind, &self.m);
        let surface = self.compositor.create_surface(&self.qh);
        let scaled = self.scaling.watch(&surface, &self.qh);
        let layer = self.layers.create_layer_surface(&self.qh, surface, above, Some(name), Some(&output));
        if kind == Kind::Dock {
            self.dock_shape = (Rect::default(), 0);
        }
        layer.set_anchor(anchor);
        layer.set_size(size.0, size.1);
        layer.set_keyboard_interactivity(if kind.popup() { KeyboardInteractivity::Exclusive } else { KeyboardInteractivity::None });
        // The shadow around a popup counts as part of the gap to the bar and the screen's edge.
        let edge = EDGE as i32;
        match kind {
            Kind::Wallpaper => layer.set_exclusive_zone(-1),
            Kind::Bar => layer.set_exclusive_zone(BAR_H as i32),
            Kind::Dock => layer.set_exclusive_zone(0),
            Kind::Clock => layer.set_margin(80, 0, 0, 0),
            Kind::Stats => layer.set_margin(24, 0, 0, 24),
            Kind::Controls | Kind::Toasts => layer.set_margin(6 - edge, 8 - edge, 0, 0),
            Kind::Calendar => layer.set_margin(6 - edge, 0, 0, 0),
            Kind::Osd => layer.set_margin(0, 0, 24, 0),
            Kind::Menu => {
                let (w, h) = (size.0 as f32, size.1 as f32);
                let x = (self.menu_at.0 - EDGE).clamp(-EDGE, (self.m.screen.0 - w + EDGE).max(-EDGE));
                let y = (self.menu_at.1 - EDGE).clamp(-EDGE, (self.m.screen.1 - h + EDGE).max(-EDGE));
                layer.set_exclusive_zone(-1);
                layer.set_margin(y as i32, 0, 0, x as i32);
            }
            _ => {}
        }
        if matches!(kind, Kind::Clock | Kind::Stats | Kind::Osd) {
            // Clicks go straight through to what is below.
            if let Ok(region) = Region::new(&self.compositor) {
                layer.set_input_region(Some(region.wl_region()));
            }
        }
        layer.commit();
        self.surfaces.push(Surface { kind, layer, output, scaled, painted: String::new(), size, ready: false, waiting: false, dirty: true, opened: Instant::now(), areas: Vec::new() });
    }

    pub fn close(&mut self, kind: Kind) {
        self.surfaces.retain(|s| s.kind != kind);
        if self.over.is_some_and(|o| o.0 == kind) {
            self.over = None;
            self.hover = None;
        }
        if self.held.as_ref().is_some_and(|h| h.kind() == kind) {
            self.held = None;
        }
    }

    pub fn close_popup(&mut self) {
        if let Some(kind) = self.popup() {
            self.close(kind);
            self.m.reset_popup();
            if kind == Kind::Menu && self.over.is_none_or(|o| o.0 != Kind::Dock) {
                self.m.dock.left.get_or_insert_with(Instant::now);
            }
            self.dirty(Kind::Dock);
        }
    }

    pub fn dirty(&mut self, kind: Kind) {
        self.surfaces.iter_mut().filter(|s| s.kind == kind).for_each(|s| s.dirty = true);
    }

    pub fn dirty_popup(&mut self) {
        if let Some(kind) = self.popup() {
            self.dirty(kind);
        }
    }

    pub fn dirty_all(&mut self) {
        self.surfaces.iter_mut().filter(|s| s.kind != Kind::Wallpaper).for_each(|s| s.dirty = true);
    }

    pub fn configured(&mut self, layer: &LayerSurface, size: (u32, u32)) {
        let Some(s) = self.surfaces.iter_mut().find(|s| &s.layer == layer) else { return };
        if size.0 != 0 {
            s.size.0 = size.0;
        }
        if size.1 != 0 {
            s.size.1 = size.1;
        }
        let first = !std::mem::replace(&mut s.ready, true);
        s.dirty |= first || ui::room(s.kind, &self.m).0 == 0;
        if s.kind == Kind::Wallpaper {
            self.paint_wallpaper();
        }
    }

    pub fn shown(&mut self, surface: &wl_surface::WlSurface) {
        if let Some(s) = self.surfaces.iter_mut().find(|s| s.layer.wl_surface() == surface) {
            s.waiting = false;
        }
    }

    /// Starts painting the wallpapers that are not what the settings and displays ask for.
    fn paint_wallpaper(&mut self) {
        let config = self.m.config.clone();
        let mut started = Vec::new();
        for s in self.surfaces.iter_mut().filter(|s| s.kind == Kind::Wallpaper && s.ready && s.size.0 > 0 && s.size.1 > 0) {
            let (size, scale) = (s.size, s.scaled.scale);
            let port = self.screens.iter().find(|o| o.output == s.output).map_or(String::new(), |o| o.port.clone());
            let still = live::still(Some(&port));
            let file = still.clone().or_else(|| wallpaper::custom_file(&config));
            let stamp = file.and_then(|f| f.metadata().and_then(|m| m.modified()).ok());
            let wanted = format!("{size:?} {scale} {} {still:?} {stamp:?}", config.get("wallpaper"));
            if wanted == s.painted {
                continue;
            }
            s.painted.clone_from(&wanted);
            // Displays of the same size share one.
            if started.contains(&wanted) {
                continue;
            }
            started.push(wanted.clone());
            let (done, config) = (self.links.wallpaper.clone(), config.clone());
            // Decoding and scaling a large picture takes a while; the desktop is usable meanwhile.
            std::thread::spawn(move || {
                let real = Sheet::pixels_for(size, scale);
                let mut pixels = vec![0; (real.0 * real.1 * 4) as usize];
                if let Some(mut p) = Sheet::over(&mut pixels, size, scale) {
                    wallpaper::paint(&mut p, &config, &port);
                }
                pixels.chunks_exact_mut(4).for_each(|px| px.swap(0, 2));
                let _ = done.send(Painted { size: real, wanted, pixels });
            });
        }
    }

    pub fn wallpaper_painted(&mut self, painted: Painted) {
        let (w, h) = (painted.size.0 as i32, painted.size.1 as i32);
        // Nothing matches if something newer is already on its way.
        for s in self.surfaces.iter().filter(|s| s.kind == Kind::Wallpaper && s.painted == painted.wanted) {
            let Ok((buffer, canvas)) = self.pool.create_buffer(w, h, w * 4, wl_shm::Format::Xrgb8888) else { return };
            canvas[..painted.pixels.len()].copy_from_slice(&painted.pixels);
            let surface = s.layer.wl_surface();
            surface.damage_buffer(0, 0, w, h);
            if buffer.attach_to(surface).is_ok() {
                s.scaled.show_as(s.size);
                s.layer.commit();
            }
        }
    }

    /// Whether the dock should be up, when it hides by itself.
    fn dock_wanted(&self) -> bool {
        let d = &self.m.dock;
        let busy = d.x.is_some() || d.drag.is_some() || d.bounce.is_some() || self.popup() == Some(Kind::Menu);
        busy || !self.m.config.on("dock_autohide") || d.left.is_some_and(|t| t.elapsed() < Duration::from_millis(450))
    }

    /// Moves everything that is moving a little further. Returns whether the dock still is.
    fn step_dock(&mut self) -> bool {
        let dt = self.stepped.elapsed().as_secs_f32().min(0.05);
        self.stepped = Instant::now();
        let (still, wanted) = (!self.m.config.on("animations"), self.dock_wanted());
        let d = &mut self.m.dock;
        if d.bounce.as_ref().is_some_and(|(_, t)| still || t.elapsed() > Duration::from_millis(1200)) {
            d.bounce = None;
        }
        let (grown, shown) = (if d.x.is_some() { 1.0 } else { 0.0 }, if wanted { 1.0 } else { 0.0 });
        if still {
            (d.grown, d.shown) = (grown, shown);
        }
        let growing = ease(&mut d.grown, grown, dt, 18.0);
        let sliding = ease(&mut d.shown, shown, dt, 14.0);
        growing || sliding || d.bounce.is_some()
    }

    /// Tells the compositor where the dock takes clicks and how much room it needs.
    fn shape_dock(&mut self) {
        let g = Geometry::of(&self.m);
        let (w, h) = g.surface();
        let mut region = g.region();
        if !self.dock_wanted() {
            // Only the very edge of the screen brings it back.
            region = Rect::new(0.0, h as f32 - 3.0, w as f32, 3.0);
        }
        let zone = if self.m.config.on("dock_autohide") { 0 } else { g.zone() };
        if self.dock_shape == (region, zone) {
            return;
        }
        let Some(s) = self.surfaces.iter().find(|s| s.kind == Kind::Dock) else { return };
        s.layer.set_exclusive_zone(zone);
        if let Ok(new) = Region::new(&self.compositor) {
            new.add(region.x as i32, region.y as i32, region.w as i32, region.h as i32 + 1);
            s.layer.set_input_region(Some(new.wl_region()));
        }
        self.dock_shape = (region, zone);
    }

    fn draw(&mut self, i: usize) {
        let kind = self.surfaces[i].kind;
        let moving = kind == Kind::Dock && {
            let moving = self.step_dock();
            self.shape_dock();
            moving
        };
        // How much room there is depends on the display this is on, not on the one in use.
        let size = self.screens.iter().find(|s| s.output == self.surfaces[i].output).map_or(self.m.screen, |s| s.size);
        let in_use = std::mem::replace(&mut self.m.screen, size);
        self.draw_on(i, kind, moving);
        self.m.screen = in_use;
    }

    fn draw_on(&mut self, i: usize, kind: Kind, moving: bool) {
        let (wide, tall) = ui::room(kind, &self.m);
        let s = &mut self.surfaces[i];
        let (w, h) = (if wide == 0 { s.size.0 } else { wide }, tall);
        if w == 0 || h == 0 || w > 16384 || h > 16384 {
            return;
        }
        let scale = s.scaled.scale;
        let real = Sheet::pixels_for((w, h), scale);
        self.scratch.clear();
        self.scratch.resize((real.0 * real.1 * 4) as usize, 0);
        let Some(mut p) = Sheet::over(&mut self.scratch, (w, h), scale) else { return };
        let over = self.on.as_ref() == Some(s.layer.wl_surface()) && self.held.is_none();
        let mut canvas = Canvas { p: &mut p, t: &self.text, hover: self.hover.as_ref().filter(|_| over), areas: Vec::new() };
        let used = (ui::paint(kind, &mut canvas, &mut self.m).ceil() as u32).clamp(1, h);
        s.areas = canvas.areas;

        // Popups appear quickly but not suddenly.
        let age = s.opened.elapsed().as_secs_f32() / 0.12;
        let fading = age < 1.0 && (kind.popup() || kind == Kind::Osd) && self.m.config.on("animations");
        let shown = if fading { 1.0 - (1.0 - age).powi(2) } else { 1.0 };
        let (sw, sh) = (real.0 as i32, Sheet::pixels_for((w, used), scale).1.min(real.1) as i32);
        if s.size != (w, used) && wide != 0 {
            s.layer.set_size(w, used);
            s.size = (w, used);
        }
        let Ok((buffer, canvas)) = self.pool.create_buffer(sw, sh, sw * 4, wl_shm::Format::Argb8888) else {
            eprintln!("liten-shell: could not allocate a buffer");
            return;
        };
        // Colours are stored the other way round in Wayland's buffers.
        let fade = (shown * 256.0) as u16;
        for (to, from) in canvas.chunks_exact_mut(4).zip(self.scratch.chunks_exact(4)) {
            let px = if fade >= 256 { [from[2], from[1], from[0], from[3]] } else { [from[2], from[1], from[0], from[3]].map(|c| (c as u16 * fade >> 8) as u8) };
            to.copy_from_slice(&px);
        }
        let surface = s.layer.wl_surface();
        surface.damage_buffer(0, 0, sw, sh);
        if buffer.attach_to(surface).is_ok() {
            s.scaled.show_as((w, used));
            surface.frame(&self.qh, surface.clone());
            s.waiting = true;
            s.layer.commit();
        }
        let sliding = kind == Kind::Toasts && self.m.config.on("animations") && self.m.toasts.iter().any(|t| t.born.elapsed() < Duration::from_millis(200));
        s.dirty = moving || fading || sliding;
    }

    /// Does what is due, draws what changed, and returns how long nothing will need doing.
    pub fn pump(&mut self) -> Duration {
        let now = Instant::now();
        let passed = now - std::mem::replace(&mut self.pumped, now);
        if now - self.ticked >= TICK - Duration::from_millis(20) {
            self.ticked = now;
            self.tick();
        }
        for (_, message) in self.later.extract_if(.., |(at, _)| *at <= now) {
            match message.strip_prefix('!') {
                Some("suspend") => self.links.system.ask(sys::Ask::Machine("suspend")),
                _ => tell(&message),
            }
        }
        // Notifications wait while someone is reading them.
        if self.over.is_none_or(|o| o.0 != Kind::Toasts) {
            let mut gone = Vec::new();
            for toast in &mut self.m.toasts {
                if let Some(left) = &mut toast.left {
                    *left = left.saturating_sub(passed);
                    if left.is_zero() {
                        gone.push(toast.note.id);
                    }
                }
            }
            gone.into_iter().for_each(|id| self.toast_over(id));
        }
        if self.m.osd.as_ref().is_some_and(|o| o.until <= now) {
            self.m.osd = None;
            self.close(Kind::Osd);
        }
        if self.m.dock.left.is_some_and(|t| t.elapsed() >= Duration::from_millis(450)) {
            self.m.dock.left = None;
            self.dirty(Kind::Dock);
        }
        for i in 0..self.surfaces.len() {
            let s = &self.surfaces[i];
            if s.dirty && s.ready && !s.waiting && s.kind != Kind::Wallpaper {
                self.draw(i);
            }
        }
        self.point();

        let mut wait = (self.ticked + TICK).saturating_duration_since(now);
        let mut sooner = |d: Duration| wait = wait.min(d);
        if self.over.is_none_or(|o| o.0 != Kind::Toasts) {
            self.m.toasts.iter().filter_map(|t| t.left).for_each(&mut sooner);
        }
        self.m.osd.iter().for_each(|o| sooner(o.until.saturating_duration_since(now)));
        self.later.iter().for_each(|(at, _)| sooner(at.saturating_duration_since(now)));
        self.m.dock.left.iter().for_each(|t| sooner((*t + Duration::from_millis(451)).saturating_duration_since(now)));
        wait
    }

    /// Once a second: settings, the clock, and meters when something shows them.
    fn tick(&mut self) {
        self.ticks = self.ticks.wrapping_add(1);
        let modified = config::modified();
        if modified != self.config_time {
            self.config_time = modified;
            self.m.config = liten_win::settings();
            self.settle();
            self.dirty_all();
        }
        let status = sys::status(self.m.config.get("clock"));
        if status != self.m.status {
            if status.link != self.m.status.link || status.battery != self.m.status.battery {
                self.dirty(Kind::Controls);
            }
            if std::mem::discriminant(&status.link) != std::mem::discriminant(&self.m.status.link) {
                self.links.system.ask(sys::Ask::Radios);
            }
            self.warn_battery(&status);
            self.m.status = status;
            self.dirty(Kind::Bar);
            self.dirty(Kind::Clock);
        }
        let watched = self.is_open(Kind::Controls);
        if self.ticks % 2 == 0 && (watched || self.is_open(Kind::Stats)) {
            self.m.stats.sample();
            self.dirty(Kind::Stats);
            self.dirty(Kind::Controls);
        }
        if watched && self.ticks % 2 == 0 {
            self.ask_media(media::Ask::Poll);
        }
        if self.ticks % if watched { 5 } else { 60 } == 0 {
            self.links.system.ask(sys::Ask::Radios);
        }
        if self.ticks % 3 == 0 && !self.apps_time.is_empty() && apps::stamp() != self.apps_time {
            self.load_apps();
        }
    }

    fn load_apps(&mut self) {
        self.apps_time = apps::stamp();
        let done = self.links.apps.clone();
        std::thread::spawn(move || {
            let _ = done.send(apps::load());
        });
    }

    pub fn ask_media(&self, ask: media::Ask) {
        if let Some(media) = &self.links.media {
            let _ = media.send(ask);
        }
    }

    // Pointer

    pub fn clicks(&mut self, time: u32, x: f32, y: f32, button: u32) -> u8 {
        let (t, px, py, b, n) = self.click;
        let again = b == button && time.wrapping_sub(t) < 400 && (px - x).abs() < 6.0 && (py - y).abs() < 6.0;
        let n = if again { n.saturating_add(1) } else { 1 };
        self.click = (time, x, y, button, n);
        n
    }

    pub fn area(&self, kind: Kind, x: f32, y: f32) -> Option<Area> {
        let under = self.surfaces.iter().find(|s| s.kind == kind && self.on.as_ref() == Some(s.layer.wl_surface()));
        hit(&under.or(self.surfaces.iter().find(|s| s.kind == kind))?.areas, x, y).cloned()
    }

    /// Called before anything else that happens with the pointer.
    pub fn pointing_at(&mut self, surface: &wl_surface::WlSurface, pressed: bool) {
        if self.on.as_ref() != Some(surface) {
            self.on = Some(surface.clone());
        }
        if pressed {
            let output = self.surfaces.iter().find(|s| s.layer.wl_surface() == surface).map(|s| &s.output);
            if let Some(port) = self.screens.iter().find(|s| Some(&s.output) == output).map(|s| s.port.clone()) {
                self.look_at(&port);
            }
        }
    }

    pub fn moved(&mut self, kind: Kind, x: f32, y: f32) {
        self.over = Some((kind, x, y));
        if let Some(held) = self.held.clone() {
            return self.drag(held, x, y);
        }
        if kind == Kind::Menu {
            if self.m.menu.as_mut().is_some_and(|menu| menu.moved(x, y)) {
                self.dirty(kind);
            }
            return;
        }
        if kind == Kind::Dock {
            let d = &mut self.m.dock;
            d.x = Some(x);
            d.last_x = x;
            d.left = None;
            if let Some(drag) = &mut d.drag {
                drag.at = (x, y);
                drag.moving |= (x - drag.start.0).abs() > 8.0 || (y - drag.start.1).abs() > 14.0;
            }
            return self.dirty(kind);
        }
        let hover = self.area(kind, x, y).map(|a| a.act).filter(|a| *a != Act::Nothing);
        if hover != self.hover {
            self.hover = hover;
            self.dirty(kind);
        }
    }

    pub fn left(&mut self, kind: Kind) {
        self.over = None;
        self.on = None;
        self.hover = None;
        if kind == Kind::Dock && self.m.dock.drag.is_none() {
            self.m.dock.x = None;
            self.m.dock.left = Some(Instant::now());
        }
        if let Some(menu) = self.m.menu.as_mut().filter(|_| kind == Kind::Menu) {
            menu.moved(-1.0, -1.0);
        }
        self.dirty(kind);
    }

    /// Shows a hand over things that can be clicked and a bar over text.
    fn point(&mut self) {
        let Some((kind, x, y)) = self.over else { return };
        let shape = match self.hover {
            Some(Act::Field) => CursorIcon::Text,
            Some(Act::Row(_)) | None => CursorIcon::Default,
            _ if matches!(kind, Kind::Bar | Kind::Menu) => CursorIcon::Default,
            _ => CursorIcon::Pointer,
        };
        let shape = if kind == Kind::Dock && Geometry::of(&self.m).at(x).is_some() && y > 0.0 { CursorIcon::Pointer } else { shape };
        if self.shape != Some(shape) {
            if let Some(pointer) = &self.pointer {
                let _ = pointer.set_cursor(&self.conn, shape);
            }
            self.shape = Some(shape);
        }
    }

    pub fn save(&mut self, key: &str, value: &str) {
        match Config::update(key, value) {
            Ok(config) => self.m.config = config,
            Err(err) => eprintln!("liten-shell: cannot save settings: {err}"),
        }
        liten_draw::apply(&self.m.config);
        self.config_time = config::modified();
        self.settle();
        self.dirty_all();
    }

    pub fn show_osd(&mut self, icon: &'static str, level: Option<f32>, text: String) {
        self.m.osd = Some(crate::model::Osd { icon, level, text, until: Instant::now() + Duration::from_millis(1500) });
        if self.is_open(Kind::Osd) { self.dirty(Kind::Osd) } else { self.open(Kind::Osd) }
    }
}

impl Scales for Shell {
    fn scale_changed(&mut self, surface: &wl_surface::WlSurface, scale: f32) {
        let Some(s) = self.surfaces.iter_mut().find(|s| s.layer.wl_surface() == surface) else { return };
        if s.scaled.scale != scale {
            s.scaled.scale = scale;
            s.dirty = true;
            if s.kind == Kind::Wallpaper {
                self.paint_wallpaper();
            }
        }
    }
}

/// Paths are shown and passed on as text.
pub fn text_of(path: &PathBuf) -> String {
    path.display().to_string()
}

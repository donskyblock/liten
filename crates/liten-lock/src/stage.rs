//! Everything about Wayland: a surface on each display that nothing else can be on top of, what is
//! drawn there, and the keyboard and pointer. The lock screen and the login screen both use it.

use std::{io::BufRead, time::Duration};

use liten_draw::Sheet;
use liten_win::{
    channel,
    scale::{Scaled, Scales, Scaling},
    Sender,
};
use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState},
    delegate_compositor, delegate_keyboard, delegate_output, delegate_pointer, delegate_registry, delegate_seat, delegate_session_lock,
    delegate_shm,
    output::{OutputHandler, OutputState},
    reexports::{
        calloop::{channel::Event, EventLoop, LoopHandle},
        calloop_wayland_source::WaylandSource,
    },
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    seat::{
        keyboard::KeyboardHandler,
        pointer::{PointerData, PointerEvent, PointerEventKind, PointerHandler, ThemeSpec, ThemedPointer},
        Capability, SeatHandler, SeatState,
    },
    session_lock::{SessionLock, SessionLockHandler, SessionLockState, SessionLockSurface, SessionLockSurfaceConfigure},
    shm::{slot::SlotPool, Shm, ShmHandler},
};
use wayland_client::{
    globals::registry_queue_init,
    protocol::{wl_keyboard, wl_output, wl_pointer, wl_seat, wl_shm, wl_surface},
    Connection, QueueHandle,
};

pub use smithay_client_toolkit::seat::{
    keyboard::{KeyEvent, Keysym, Modifiers},
    pointer::CursorIcon,
};

use crate::{
    back::{Back, Source},
    look::Slide,
};

/// What is on the stage.
pub trait Act: Sized + 'static {
    /// What other threads have to say.
    type News: Send + 'static;

    fn hear(&mut self, news: Self::News);
    fn key(&mut self, key: &KeyEvent, held: &Modifiers, repeat: bool);
    fn caps(&mut self, on: bool);
    /// The pointer is at this point of the main display, or not on it. Returns whether that changes
    /// what is shown.
    fn point(&mut self, at: Option<(f32, f32)>) -> bool;
    /// A click. Returns whether it was on something.
    fn press(&mut self, at: Option<(f32, f32)>) -> bool;
    /// Nothing to hide it.
    fn cursor(&self) -> Option<CursorIcon>;
    /// Called at least twice a second. Returns whether something changed.
    fn tick(&mut self) -> bool;
    /// Another picture to put behind everything, if it should change.
    fn behind(&mut self) -> Option<Source> {
        None
    }
    /// A picture for one display only.
    fn behind_on(&self, _port: &str) -> Option<Source> {
        None
    }
    /// From the clock to the password.
    fn slide(&self) -> Slide;
    fn moving(&self) -> bool;
    /// Everything in front of the wallpaper, on the main display. `back` is missing where a live
    /// wallpaper shows through.
    fn draw(&mut self, p: &mut Sheet, back: Option<&Back>, slide: f32);
    /// Whether to let go of the screen. Only ever true once the system agreed.
    fn open(&self) -> bool;
}

/// One display.
struct Pane {
    output: wl_output::WlOutput,
    port: String,
    lock: SessionLockSurface,
    scaled: Scaled,
    size: (u32, u32),
    back: Option<Back>,
    /// What the live wallpaper of the desktop looks like here, if there is one and it is wanted.
    still: Option<Source>,
    /// A live wallpaper is running behind our surface, which fades to let it through.
    live: Slide,
    dirty: bool,
    /// The last frame has not been shown yet.
    waiting: bool,
}

struct Stage<A: Act> {
    act: A,
    registry: RegistryState,
    seats: SeatState,
    outputs: OutputState,
    shm: Shm,
    pool: SlotPool,
    compositor: CompositorState,
    scaling: Scaling,
    conn: Connection,
    qh: QueueHandle<Self>,
    handle: LoopHandle<'static, Self>,
    session: SessionLock,
    panes: Vec<Pane>,
    /// The display with the clock and the password.
    home: Option<String>,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    pointer: Option<ThemedPointer<PointerData>>,
    modifiers: Modifiers,
    source: Option<Source>,
    animated: bool,
    exit: bool,
}

/// Runs until the act is over. `news` is the other end of what the act gave to its threads.
pub fn run<A: Act>(act: A, animated: bool, news: liten_win::Channel<A::News>) -> Result<(), Box<dyn std::error::Error>> {
    let conn = Connection::connect_to_env()?;
    let (globals, mut queue) = registry_queue_init(&conn)?;
    let qh: QueueHandle<Stage<A>> = queue.handle();
    let mut events: EventLoop<Stage<A>> = EventLoop::try_new()?;
    let handle = events.handle();

    // The compositor says which displays have a live wallpaper.
    let (said, lines): (Sender<String>, _) = channel();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            if said.send(line).is_err() {
                return;
            }
        }
    });

    let shm = Shm::bind(&globals, &qh)?;
    let locks = SessionLockState::new(&globals, &qh);
    let mut stage = Stage {
        act,
        registry: RegistryState::new(&globals),
        seats: SeatState::new(&globals, &qh),
        outputs: OutputState::new(&globals, &qh),
        pool: SlotPool::new(1920 * 1080 * 4 * 2, &shm)?,
        shm,
        compositor: CompositorState::bind(&globals, &qh)?,
        scaling: Scaling::bind(&globals, &qh),
        // Everything is hidden from here on.
        session: locks.lock(&qh)?,
        conn: conn.clone(),
        qh: qh.clone(),
        handle: handle.clone(),
        panes: Vec::new(),
        home: std::env::var("LITEN_PRIMARY").ok().filter(|p| !p.is_empty()),
        keyboard: None,
        pointer: None,
        modifiers: Modifiers::default(),
        source: None,
        animated,
        exit: false,
    };
    stage.act.tick();
    stage.change_behind();
    // Learns which displays there are.
    queue.roundtrip(&mut stage)?;
    WaylandSource::new(conn, queue).insert(handle.clone())?;
    handle.insert_source(news, |event, _, stage| {
        if let Event::Msg(news) = event {
            stage.act.hear(news);
            stage.all_dirty();
        }
    })?;
    handle.insert_source(lines, |event, _, stage| {
        if let Event::Msg(line) = event {
            stage.told(&line);
        }
    })?;
    while !stage.exit {
        stage.change_behind();
        stage.pump();
        events.dispatch(Duration::from_millis(500), &mut stage)?;
        if stage.act.tick() {
            stage.all_dirty();
        }
        if stage.act.open() && stage.session.is_locked() {
            stage.session.unlock();
            // It has to arrive before we leave, or the screen would stay locked.
            stage.conn.roundtrip()?;
            return Ok(());
        }
    }
    Ok(())
}

impl<A: Act> Stage<A> {
    fn told(&mut self, line: &str) {
        let (word, port) = line.split_once(' ').unwrap_or((line, ""));
        if let ("live" | "still", Some(pane)) = (word, self.panes.iter_mut().find(|p| p.port == port)) {
            pane.live.go(word == "live");
            pane.dirty = true;
        }
    }

    fn change_behind(&mut self) {
        if let Some(source) = self.act.behind() {
            self.source = Some(source);
            self.panes.iter_mut().for_each(|p| p.back = None);
            self.all_dirty();
        }
    }

    fn all_dirty(&mut self) {
        self.panes.iter_mut().for_each(|p| p.dirty = true);
    }

    fn add_pane(&mut self, output: wl_output::WlOutput) {
        if self.panes.iter().any(|p| p.output == output) {
            return;
        }
        let port = self.outputs.info(&output).and_then(|i| i.name).unwrap_or_default();
        let surface = self.compositor.create_surface(&self.qh);
        let scaled = self.scaling.watch(&surface, &self.qh);
        let lock = self.session.create_lock_surface(surface, &output, &self.qh);
        let live = Slide::new(if self.animated { 0.6 } else { 0.0 });
        let still = self.act.behind_on(&port);
        self.panes.push(Pane { output, port, lock, scaled, size: (0, 0), back: None, still, live, dirty: false, waiting: false });
        self.all_dirty();
    }

    /// Where the clock and the password are: the main display while there is one.
    fn home(&self) -> Option<usize> {
        self.panes.iter().position(|p| Some(&p.port) == self.home.as_ref()).or(if self.panes.is_empty() { None } else { Some(0) })
    }

    /// Draws whatever needs it.
    fn pump(&mut self) {
        let home = self.home();
        let Some(source) = &self.source else { return };
        let slide = self.act.slide();
        for (i, pane) in self.panes.iter_mut().enumerate() {
            if !pane.dirty || pane.waiting || pane.size.0 == 0 {
                continue;
            }
            // Asked before drawing: if something still moves now, this is not the last frame of it.
            pane.dirty = pane.live.moving() || slide.moving() || home == Some(i) && self.act.moving();
            let t = slide.value();
            let (w, h) = Sheet::pixels_for(pane.size, pane.scaled.scale);
            if pane.back.as_ref().is_none_or(|b| (b.sharp.width(), b.sharp.height()) != (w, h)) {
                pane.back = Back::new(pane.still.as_ref().unwrap_or(source), (w, h));
            }
            let bytes = (w * h * 4) as usize;
            let Ok((buffer, canvas)) = self.pool.create_buffer(w as i32, h as i32, w as i32 * 4, wl_shm::Format::Argb8888) else { continue };
            // The pool may give more than was asked for.
            let canvas = &mut canvas[..bytes];
            let live = pane.live.value();
            match &pane.back {
                Some(back) => back.fill(canvas, t, live),
                None => canvas.chunks_exact_mut(4).for_each(|px| px.copy_from_slice(&[0, 0, 0, 255])),
            }
            if home == Some(i) {
                if let Some(mut sheet) = Sheet::over(canvas, pane.size, pane.scaled.scale) {
                    self.act.draw(&mut sheet, pane.back.as_ref().filter(|_| live <= 0.0), t);
                }
            }
            canvas.chunks_exact_mut(4).for_each(|px| px.swap(0, 2));
            let surface = pane.lock.wl_surface();
            surface.damage_buffer(0, 0, w as i32, h as i32);
            pane.scaled.show_as(pane.size);
            if buffer.attach_to(surface).is_ok() {
                surface.frame(&self.qh, surface.clone());
                pane.waiting = true;
                surface.commit();
            }
        }
    }

    fn pane_of(&mut self, surface: &wl_surface::WlSurface) -> Option<&mut Pane> {
        self.panes.iter_mut().find(|p| p.lock.wl_surface() == surface)
    }
}

impl<A: Act> SessionLockHandler for Stage<A> {
    fn locked(&mut self, _: &Connection, _: &QueueHandle<Self>, _: SessionLock) {}

    /// Refused, because another program has locked the screen already.
    fn finished(&mut self, _: &Connection, _: &QueueHandle<Self>, _: SessionLock) {
        self.exit = true;
    }

    fn configure(&mut self, _: &Connection, _: &QueueHandle<Self>, surface: SessionLockSurface, configure: SessionLockSurfaceConfigure, _: u32) {
        if let Some(pane) = self.pane_of(surface.wl_surface()) {
            pane.size = configure.new_size;
            pane.dirty = true;
            pane.waiting = false;
        }
    }
}

impl<A: Act> Scales for Stage<A> {
    fn scale_changed(&mut self, surface: &wl_surface::WlSurface, scale: f32) {
        if let Some(pane) = self.pane_of(surface).filter(|p| p.scaled.scale != scale) {
            pane.scaled.scale = scale;
            pane.dirty = true;
        }
    }
}

impl<A: Act> KeyboardHandler for Stage<A> {
    fn enter(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: &wl_surface::WlSurface, _: u32, _: &[u32], _: &[Keysym]) {}
    fn leave(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: &wl_surface::WlSurface, _: u32) {}
    fn press_key(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: u32, event: KeyEvent) {
        self.act.key(&event, &self.modifiers, false);
        self.all_dirty();
    }
    fn release_key(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: u32, _: KeyEvent) {}
    fn update_modifiers(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: u32, modifiers: Modifiers, _: u32) {
        if self.modifiers.caps_lock != modifiers.caps_lock {
            self.act.caps(modifiers.caps_lock);
            self.all_dirty();
        }
        self.modifiers = modifiers;
    }
}

impl<A: Act> PointerHandler for Stage<A> {
    fn pointer_frame(&mut self, conn: &Connection, _: &QueueHandle<Self>, _: &wl_pointer::WlPointer, events: &[PointerEvent]) {
        for event in events {
            let Some(port) = self.pane_of(&event.surface).map(|p| p.port.clone()) else { continue };
            let at_home = self.home().is_some_and(|h| self.panes[h].port == port);
            let at = Some((event.position.0 as f32, event.position.1 as f32)).filter(|_| at_home);
            match event.kind {
                PointerEventKind::Enter { .. } | PointerEventKind::Motion { .. } => {
                    if self.act.point(at) {
                        self.all_dirty();
                    }
                    if let Some(pointer) = &self.pointer {
                        let _ = match self.act.cursor() {
                            Some(shape) => pointer.set_cursor(conn, shape),
                            None => pointer.hide_cursor(),
                        };
                    }
                }
                PointerEventKind::Press { .. } => {
                    // Whichever display is clicked gets the password.
                    if !self.act.press(at) {
                        self.home = Some(port);
                    }
                    if let (Some(pointer), Some(shape)) = (&self.pointer, self.act.cursor()) {
                        let _ = pointer.set_cursor(conn, shape);
                    }
                    self.all_dirty();
                }
                _ => {}
            }
        }
    }
}

impl<A: Act> SeatHandler for Stage<A> {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seats
    }
    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
    fn new_capability(&mut self, _: &Connection, qh: &QueueHandle<Self>, seat: wl_seat::WlSeat, capability: Capability) {
        if capability == Capability::Keyboard && self.keyboard.is_none() {
            let repeat = Box::new(|stage: &mut Self, _: &wl_keyboard::WlKeyboard, event: KeyEvent| {
                stage.act.key(&event, &stage.modifiers, true);
                stage.all_dirty();
            });
            self.keyboard = self.seats.get_keyboard_with_repeat(qh, &seat, None, self.handle.clone(), repeat).ok();
        }
        if capability == Capability::Pointer && self.pointer.is_none() {
            let surface = self.compositor.create_surface(qh);
            self.pointer = self.seats.get_pointer_with_theme(qh, &seat, self.shm.wl_shm(), surface, ThemeSpec::default()).ok();
        }
    }
    fn remove_capability(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat, capability: Capability) {
        match capability {
            Capability::Pointer => self.pointer = None,
            Capability::Keyboard => self.keyboard = None,
            _ => {}
        }
    }
    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
}

impl<A: Act> CompositorHandler for Stage<A> {
    fn scale_factor_changed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: i32) {}
    fn transform_changed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: wl_output::Transform) {}
    fn frame(&mut self, _: &Connection, _: &QueueHandle<Self>, surface: &wl_surface::WlSurface, _: u32) {
        if let Some(pane) = self.pane_of(surface) {
            pane.waiting = false;
        }
    }
    fn surface_enter(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: &wl_output::WlOutput) {}
    fn surface_leave(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: &wl_output::WlOutput) {}
}

impl<A: Act> OutputHandler for Stage<A> {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.outputs
    }
    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, output: wl_output::WlOutput) {
        self.add_pane(output);
    }
    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, output: wl_output::WlOutput) {
        self.panes.retain(|p| p.output != output);
        self.all_dirty();
    }
}

impl<A: Act> ShmHandler for Stage<A> {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

impl<A: Act> ProvidesRegistryState for Stage<A> {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry
    }
    registry_handlers![OutputState, SeatState];
}

delegate_compositor!(@<A: Act> Stage<A>);
delegate_output!(@<A: Act> Stage<A>);
delegate_shm!(@<A: Act> Stage<A>);
delegate_seat!(@<A: Act> Stage<A>);
delegate_pointer!(@<A: Act> Stage<A>);
delegate_keyboard!(@<A: Act> Stage<A>);
delegate_session_lock!(@<A: Act> Stage<A>);
delegate_registry!(@<A: Act> Stage<A>);
liten_win::delegate_scaling!([<A: Act>] Stage<A>);

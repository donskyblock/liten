//! One software-drawn toplevel window with keyboard and pointer, shared by Liten's own apps,
//! plus the widgets they are built from.

pub mod scale;
pub mod widgets;

use std::{
    process::{Command, Stdio},
    time::{Duration, Instant},
};

pub use smithay_client_toolkit::reexports::calloop::channel::{channel, Channel, Sender};
pub use smithay_client_toolkit::seat::keyboard::{KeyEvent, Keysym, Modifiers};
pub use smithay_client_toolkit::seat::pointer::CursorIcon;
pub use liten_draw::Sheet;
pub use widgets::Rect;

use liten_draw::config::Config;
use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState},
    delegate_compositor, delegate_keyboard, delegate_output, delegate_pointer, delegate_registry,
    delegate_seat, delegate_shm, delegate_xdg_shell, delegate_xdg_window,
    output::{OutputHandler, OutputState},
    reexports::{
        calloop::{channel, EventLoop, LoopHandle},
        calloop_wayland_source::WaylandSource,
    },
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    seat::{
        keyboard::KeyboardHandler,
        pointer::{PointerData, PointerEvent, PointerEventKind, PointerHandler, ThemeSpec, ThemedPointer},
        Capability, SeatHandler, SeatState,
    },
    shell::{
        xdg::{
            window::{Window, WindowConfigure, WindowDecorations, WindowHandler},
            XdgShell,
        },
        WaylandSurface,
    },
    shm::{slot::SlotPool, Shm, ShmHandler},
};
use wayland_client::{
    globals::registry_queue_init,
    protocol::{wl_keyboard, wl_output, wl_pointer, wl_seat, wl_shm, wl_surface},
    Connection, QueueHandle,
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Button {
    Left,
    Right,
    Middle,
    Back,
    Forward,
}

#[derive(Clone, Copy, Debug)]
pub enum Pointer {
    /// `clicks` counts quick presses in one place: 2 is a double click.
    Press { x: f32, y: f32, button: Button, clicks: u8 },
    Release { x: f32, y: f32, button: Button },
    /// `held` is set while the left button is down.
    Move { x: f32, y: f32, held: bool },
    Leave,
    /// Distances in pixels; positive is down and right.
    Scroll { x: f32, y: f32, dx: f32, dy: f32 },
}

pub trait App: 'static {
    type Message: 'static;
    fn draw(&mut self, pixmap: &mut Sheet);
    fn key(&mut self, key: &KeyEvent, modifiers: Modifiers);
    /// Returns whether the window needs drawing again.
    fn pointer(&mut self, _event: Pointer, _modifiers: Modifiers) -> bool {
        false
    }
    fn message(&mut self, _message: Self::Message) {}
    fn title(&self) -> String;
    /// The pointer's shape at its last position.
    fn cursor(&self) -> CursorIcon {
        CursorIcon::Default
    }
    /// Called about once a second. Returns whether the window needs drawing again.
    fn tick(&mut self) -> bool {
        false
    }
    fn focus(&mut self, _focused: bool) {}
    /// The settings file changed. Colours are already updated.
    fn settings(&mut self, _config: &Config) {}
    fn fullscreen(&self) -> bool {
        false
    }
    fn finished(&self) -> bool {
        false
    }
    /// Return false to stay open, for example when there is unsaved work.
    fn can_close(&mut self) -> bool {
        true
    }
}

struct State<A: App> {
    registry: RegistryState,
    seats: SeatState,
    outputs: OutputState,
    shm: Shm,
    pool: SlotPool,
    window: Window,
    scaled: scale::Scaled,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    pointer: Option<ThemedPointer<PointerData>>,
    compositor: CompositorState,
    conn: Connection,
    qh: QueueHandle<State<A>>,
    shape: Option<CursorIcon>,
    modifiers: Modifiers,
    size: (u32, u32),
    title: String,
    configured: bool,
    dirty: bool,
    exit: bool,
    held: bool,
    /// When, where and which button was last pressed, and how many clicks that made.
    click: Option<(u32, f32, f32, u32, u8)>,
    /// The compositor has not shown our last frame yet.
    waiting: bool,
    fullscreen: bool,
    loop_handle: LoopHandle<'static, State<A>>,
    app: A,
}

/// Reads the settings and colours. Call before drawing anything.
pub fn settings() -> Config {
    liten_draw::config::migrate();
    let config = Config::load();
    liten_draw::apply(&config);
    config
}

/// Starts a program and forgets about it, without leaving a zombie behind.
pub fn spawn(command: &mut Command) -> std::io::Result<()> {
    let mut child = command.stdin(Stdio::null()).spawn()?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

/// Clipboard access through wl-clipboard.
pub fn copy(text: &str) {
    copy_as("text/plain;charset=utf-8", text.as_bytes().to_vec());
}

pub fn copy_as(kind: &str, data: Vec<u8>) {
    wl_copy(&["--type", kind], data);
}

/// Offers text for middle-click paste.
pub fn select(text: &str) {
    wl_copy(&["--primary", "--type", "text/plain;charset=utf-8"], text.as_bytes().to_vec());
}

fn wl_copy(args: &[&str], data: Vec<u8>) {
    use std::io::Write;
    let child = Command::new("wl-copy").args(args).stdin(Stdio::piped()).stdout(Stdio::null()).spawn();
    if let Ok(mut child) = child {
        // Off the drawing thread: a big copy would fill the pipe and stall the window.
        std::thread::spawn(move || {
            if let Some(mut input) = child.stdin.take() {
                let _ = input.write_all(&data);
            }
            let _ = child.wait();
        });
    }
}

fn wl_paste(args: &[&str]) -> Option<Vec<u8>> {
    let out = Command::new("timeout").args(["1", "wl-paste"]).args(args).stderr(Stdio::null()).output().ok()?;
    out.status.success().then_some(out.stdout)
}

pub fn paste() -> Option<String> {
    wl_paste(&["-n", "-t", "text"]).map(|b| String::from_utf8_lossy(&b).into_owned())
}

pub fn paste_as(kind: &str) -> Option<Vec<u8>> {
    wl_paste(&["-t", kind])
}

/// What was last selected with the mouse, for middle-click paste.
pub fn paste_primary() -> Option<String> {
    wl_paste(&["-p", "-n", "-t", "text"]).map(|b| String::from_utf8_lossy(&b).into_owned())
}

/// The formats on offer, such as `text/uri-list`.
pub fn paste_kinds() -> Vec<String> {
    wl_paste(&["-l"]).map(|b| String::from_utf8_lossy(&b).lines().map(String::from).collect()).unwrap_or_default()
}

/// The printable characters a key press produced.
pub fn typed(key: &KeyEvent, modifiers: Modifiers) -> String {
    if modifiers.ctrl || modifiers.alt || modifiers.logo {
        return String::new();
    }
    key.utf8.iter().flat_map(|t| t.chars()).filter(|c| !c.is_control()).collect()
}

pub fn run<A: App>(
    app_id: &str,
    size: (u32, u32),
    app: A,
    messages: Channel<A::Message>,
) -> Result<(), Box<dyn std::error::Error>> {
    let conn = Connection::connect_to_env()?;
    let (globals, queue) = registry_queue_init(&conn)?;
    let qh: QueueHandle<State<A>> = queue.handle();
    let compositor = CompositorState::bind(&globals, &qh)?;
    let shm = Shm::bind(&globals, &qh)?;
    let surface = compositor.create_surface(&qh);
    let scaled = scale::Scaling::bind(&globals, &qh).watch(&surface, &qh);
    let window = XdgShell::bind(&globals, &qh)?.create_window(surface, WindowDecorations::RequestServer, &qh);
    window.set_app_id(app_id);
    window.set_title(app.title());
    window.set_min_size(Some((300, 220)));
    window.commit();

    let mut event_loop: EventLoop<State<A>> = EventLoop::try_new()?;
    settings();
    let pool = SlotPool::new((size.0 * size.1 * 8) as usize, &shm)?;
    let mut state = State {
        registry: RegistryState::new(&globals),
        seats: SeatState::new(&globals, &qh),
        outputs: OutputState::new(&globals, &qh),
        shm,
        pool,
        window,
        scaled,
        keyboard: None,
        pointer: None,
        compositor,
        conn: conn.clone(),
        qh: qh.clone(),
        shape: None,
        modifiers: Modifiers::default(),
        size,
        title: String::new(),
        configured: false,
        dirty: true,
        exit: false,
        held: false,
        click: None,
        waiting: false,
        fullscreen: false,
        loop_handle: event_loop.handle(),
        app,
    };
    WaylandSource::new(conn, queue).insert(event_loop.handle())?;
    event_loop.handle().insert_source(messages, |event, _, state| {
        if let channel::Event::Msg(message) = event {
            state.app.message(message);
            state.dirty = true;
        }
    })?;
    let mut seen = liten_draw::config::modified();
    let mut ticked = Instant::now();
    while !state.exit && !state.app.finished() {
        event_loop.dispatch(Duration::from_secs(1), &mut state)?;
        if ticked.elapsed() >= Duration::from_millis(950) {
            ticked = Instant::now();
            // Follow theme changes made in Settings while running.
            let modified = liten_draw::config::modified();
            if modified != seen {
                seen = modified;
                let config = settings();
                state.app.settings(&config);
                state.dirty = true;
            }
            state.dirty |= state.app.tick();
        }
        state.sync();
        // Draw at most once per screen refresh, and only if something changed.
        if state.dirty && state.configured && !state.waiting {
            state.present();
        }
    }
    Ok(())
}

impl<A: App> State<A> {
    /// Passes on what the app wants from the window system.
    fn sync(&mut self) {
        let shape = self.app.cursor();
        if self.shape.is_some_and(|s| s != shape) {
            if let Some(pointer) = &self.pointer {
                let _ = pointer.set_cursor(&self.conn, shape);
            }
            self.shape = Some(shape);
        }
        if self.app.fullscreen() != self.fullscreen {
            self.fullscreen = !self.fullscreen;
            if self.fullscreen { self.window.set_fullscreen(None) } else { self.window.unset_fullscreen() }
        }
    }

    fn present(&mut self) {
        self.dirty = false;
        let title = self.app.title();
        if title != self.title {
            self.window.set_title(title.clone());
            self.title = title;
        }
        // At 150% a window of 800 by 600 is drawn with 1200 by 900 pixels.
        let (w, h) = Sheet::pixels_for(self.size, self.scaled.scale);
        let (w, h) = (w as i32, h as i32);
        let Ok((buffer, canvas)) = self.pool.create_buffer(w, h, w * 4, wl_shm::Format::Argb8888) else {
            return;
        };
        canvas.fill(0);
        if let Some(mut sheet) = Sheet::over(canvas, self.size, self.scaled.scale) {
            self.app.draw(&mut sheet);
        }
        for px in canvas.chunks_exact_mut(4) {
            px.swap(0, 2);
        }
        let surface = self.window.wl_surface();
        surface.damage_buffer(0, 0, w, h);
        self.scaled.show_as(self.size);
        if buffer.attach_to(surface).is_ok() {
            surface.frame(&self.qh, surface.clone());
            self.waiting = true;
            self.window.commit();
        }
    }
}

impl<A: App> WindowHandler for State<A> {
    fn request_close(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &Window) {
        self.exit = self.app.can_close();
        self.dirty = true;
    }
    fn configure(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &Window, c: WindowConfigure, _: u32) {
        if let Some(w) = c.new_size.0 {
            self.size.0 = w.get();
        }
        if let Some(h) = c.new_size.1 {
            self.size.1 = h.get();
        }
        self.configured = true;
        self.dirty = true;
        // Answer a resize at once, even if the previous frame was never shown.
        self.waiting = false;
    }
}

impl<A: App> scale::Scales for State<A> {
    fn scale_changed(&mut self, _: &wl_surface::WlSurface, scale: f32) {
        self.dirty |= self.scaled.scale != scale;
        self.scaled.scale = scale;
    }
}

impl<A: App> KeyboardHandler for State<A> {
    fn enter(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: &wl_surface::WlSurface, _: u32, _: &[u32], _: &[Keysym]) {
        self.app.focus(true);
        self.dirty = true;
    }
    fn leave(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: &wl_surface::WlSurface, _: u32) {
        self.app.focus(false);
        self.dirty = true;
    }
    fn press_key(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: u32, event: KeyEvent) {
        self.app.key(&event, self.modifiers);
        self.dirty = true;
    }
    fn release_key(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: u32, _: KeyEvent) {}
    fn update_modifiers(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: u32, modifiers: Modifiers, _: u32) {
        self.modifiers = modifiers;
    }
}

fn button_of(code: u32) -> Option<Button> {
    Some(match code {
        0x110 => Button::Left,
        0x111 => Button::Right,
        0x112 => Button::Middle,
        0x113 | 0x116 => Button::Back,
        0x114 | 0x115 => Button::Forward,
        _ => return None,
    })
}

impl<A: App> PointerHandler for State<A> {
    fn pointer_frame(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_pointer::WlPointer, events: &[PointerEvent]) {
        for e in events {
            let (x, y) = (e.position.0 as f32, e.position.1 as f32);
            let event = match e.kind {
                PointerEventKind::Press { button, time, .. } => {
                    let clicks = match self.click {
                        Some((t, px, py, b, n)) if b == button && time.wrapping_sub(t) < 400 && (px - x).abs() < 6.0 && (py - y).abs() < 6.0 => n.saturating_add(1),
                        _ => 1,
                    };
                    self.click = Some((time, x, y, button, clicks));
                    let Some(button) = button_of(button) else { continue };
                    self.held |= button == Button::Left;
                    Pointer::Press { x, y, button, clicks }
                }
                PointerEventKind::Release { button, .. } => {
                    let Some(button) = button_of(button) else { continue };
                    if button == Button::Left {
                        self.held = false;
                    }
                    Pointer::Release { x, y, button }
                }
                PointerEventKind::Enter { .. } => {
                    // The shape has to be set again every time the pointer comes in.
                    let shape = self.app.cursor();
                    if let Some(pointer) = &self.pointer {
                        let _ = pointer.set_cursor(&self.conn, shape);
                    }
                    self.shape = Some(shape);
                    Pointer::Move { x, y, held: self.held }
                }
                PointerEventKind::Leave { .. } => {
                    self.shape = None;
                    Pointer::Leave
                }
                PointerEventKind::Motion { .. } => Pointer::Move { x, y, held: self.held },
                PointerEventKind::Axis { horizontal, vertical, source, .. } => {
                    // A wheel notch is about 15 units, which feels slow; touchpads send real pixels.
                    let speed = if source == Some(wl_pointer::AxisSource::Finger) { 1.3 } else { 5.0 };
                    let (dx, dy) = (horizontal.absolute as f32 * speed, vertical.absolute as f32 * speed);
                    if dx == 0.0 && dy == 0.0 {
                        continue;
                    }
                    if self.modifiers.shift && dx == 0.0 {
                        Pointer::Scroll { x, y, dx: dy, dy: 0.0 }
                    } else {
                        Pointer::Scroll { x, y, dx, dy }
                    }
                }
            };
            self.dirty |= self.app.pointer(event, self.modifiers);
        }
    }
}

impl<A: App> SeatHandler for State<A> {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seats
    }
    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
    fn new_capability(&mut self, _: &Connection, qh: &QueueHandle<Self>, seat: wl_seat::WlSeat, c: Capability) {
        if c == Capability::Keyboard && self.keyboard.is_none() {
            // With repeat, so holding Backspace or an arrow key behaves as expected.
            self.keyboard = self
                .seats
                .get_keyboard_with_repeat(qh, &seat, None, self.loop_handle.clone(), Box::new(|state: &mut Self, _, event| {
                    state.app.key(&event, state.modifiers);
                    state.dirty = true;
                }))
                .ok();
        }
        if c == Capability::Pointer && self.pointer.is_none() {
            let surface = self.compositor.create_surface(qh);
            self.pointer = self.seats.get_pointer_with_theme(qh, &seat, self.shm.wl_shm(), surface, ThemeSpec::default()).ok();
        }
    }
    fn remove_capability(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat, _: Capability) {}
    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
}

impl<A: App> CompositorHandler for State<A> {
    fn scale_factor_changed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: i32) {}
    fn transform_changed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: wl_output::Transform) {}
    fn frame(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: u32) {
        self.waiting = false;
    }
    fn surface_enter(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: &wl_output::WlOutput) {}
    fn surface_leave(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: &wl_output::WlOutput) {}
}

impl<A: App> OutputHandler for State<A> {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.outputs
    }
    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
}

impl<A: App> ShmHandler for State<A> {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

impl<A: App> ProvidesRegistryState for State<A> {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry
    }
    registry_handlers![OutputState, SeatState];
}

delegate_compositor!(@<A: App> State<A>);
delegate_output!(@<A: App> State<A>);
delegate_shm!(@<A: App> State<A>);
delegate_seat!(@<A: App> State<A>);
delegate_keyboard!(@<A: App> State<A>);
delegate_pointer!(@<A: App> State<A>);
delegate_xdg_shell!(@<A: App> State<A>);
delegate_xdg_window!(@<A: App> State<A>);
delegate_registry!(@<A: App> State<A>);
delegate_scaling!([<A: App>] State<A>);

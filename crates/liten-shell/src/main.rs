//! Liten shell: the wallpaper, top bar, dock and everything that pops up, as layer surfaces.
//! The compositor starts it and talks to it over stdin and stdout, one line per message.

mod act;
mod apps;
mod clip;
mod find;
mod media;
mod model;
mod notify;
mod portal;
mod shell;
mod sys;
mod tray;
mod ui;

use std::{io::BufRead, time::Duration};

use smithay_client_toolkit::{
    compositor::CompositorHandler,
    delegate_compositor, delegate_keyboard, delegate_layer, delegate_output, delegate_pointer, delegate_registry, delegate_seat,
    delegate_shm,
    output::{OutputHandler, OutputState},
    reexports::{
        calloop::{
            channel::{channel, Event, Sender},
            EventLoop, LoopHandle,
        },
        calloop_wayland_source::WaylandSource,
    },
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    seat::{
        keyboard::{KeyEvent, KeyboardHandler, Keysym, Modifiers},
        pointer::{PointerEvent, PointerEventKind, PointerHandler, ThemeSpec},
        Capability, SeatHandler, SeatState,
    },
    shell::wlr_layer::{LayerShellHandler, LayerSurface, LayerSurfaceConfigure},
    shm::{Shm, ShmHandler},
};
use wayland_client::{
    globals::registry_queue_init,
    protocol::{wl_keyboard, wl_output, wl_pointer, wl_seat, wl_surface},
    Connection, QueueHandle,
};

use shell::Shell;

type Loop = LoopHandle<'static, Shell>;

/// A channel whose messages are handled on the main thread.
fn inbox<T: 'static>(handle: &Loop, act: fn(&mut Shell, T)) -> Result<Sender<T>, Box<dyn std::error::Error>> {
    let (sender, receiver) = channel::<T>();
    handle.insert_source(receiver, move |event, _, shell| {
        if let Event::Msg(message) = event {
            act(shell, message);
        }
    })?;
    Ok(sender)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let config = liten_win::settings();
    let conn = Connection::connect_to_env()?;
    let (globals, queue) = registry_queue_init(&conn)?;
    let qh: QueueHandle<Shell> = queue.handle();
    let mut events: EventLoop<Shell> = EventLoop::try_new()?;
    let handle = events.handle();
    WaylandSource::new(conn.clone(), queue).insert(handle.clone())?;

    let lines = inbox(&handle, |shell, line: String| shell.message(&line))?;
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            if lines.send(line).is_err() {
                return;
            }
        }
        // The compositor has gone, and so has our reason to be here.
        std::process::exit(0);
    });
    let notes = inbox(&handle, Shell::notice)?;
    let tray = tray::serve(inbox(&handle, Shell::tray_event)?, apps::load_icon);
    let links = shell::Links {
        system: sys::System::start(inbox(&handle, Shell::reply)?),
        media: media::serve(inbox(&handle, Shell::media)?),
        // Held so that the name on the bus stays ours.
        notes: notify::serve(notes.clone()),
        note_sender: notes,
        portal: portal::serve(inbox(&handle, Shell::asked)?),
        shots: Default::default(),
        tray,
        apps: inbox(&handle, Shell::apps_loaded)?,
        clips: inbox(&handle, Shell::copied)?,
        wallpaper: inbox(&handle, Shell::wallpaper_painted)?,
    };
    let mut shell = Shell::new(config, conn, &globals, &qh, handle, links)?;
    shell.start();
    while !shell.exit {
        let wait = shell.pump();
        events.dispatch(wait, &mut shell)?;
    }
    Ok(())
}

impl LayerShellHandler for Shell {
    fn closed(&mut self, _: &Connection, _: &QueueHandle<Self>, layer: &LayerSurface) {
        self.surfaces.retain(|s| &s.layer != layer);
    }

    fn configure(&mut self, _: &Connection, _: &QueueHandle<Self>, layer: &LayerSurface, configure: LayerSurfaceConfigure, _: u32) {
        self.configured(layer, configure.new_size);
    }
}

impl PointerHandler for Shell {
    fn pointer_frame(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_pointer::WlPointer, events: &[PointerEvent]) {
        for event in events {
            let Some(kind) = self.kind_of(&event.surface) else { continue };
            let (x, y) = (event.position.0 as f32, event.position.1 as f32);
            self.pointing_at(&event.surface, matches!(event.kind, PointerEventKind::Press { .. }));
            match event.kind {
                PointerEventKind::Enter { .. } => {
                    self.shape = None;
                    self.moved(kind, x, y);
                }
                PointerEventKind::Motion { .. } => self.moved(kind, x, y),
                PointerEventKind::Leave { .. } => self.left(kind),
                PointerEventKind::Press { button, time, .. } => {
                    let clicks = self.clicks(time, x, y, button);
                    self.pressed(kind, x, y, button, clicks);
                }
                PointerEventKind::Release { button: shell::LEFT, .. } => self.released(x, y),
                PointerEventKind::Release { .. } => {}
                PointerEventKind::Axis { vertical, source, .. } => {
                    // A wheel notch is about 15 units, which feels slow; touchpads send real pixels.
                    let speed = if source == Some(wl_pointer::AxisSource::Finger) { 1.3 } else { 5.0 };
                    let by = vertical.absolute as f32 * speed;
                    if by != 0.0 {
                        self.wheel(kind, x, y, by);
                    }
                }
            }
        }
    }
}

impl KeyboardHandler for Shell {
    fn enter(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: &wl_surface::WlSurface, _: u32, _: &[u32], _: &[Keysym]) {}
    fn leave(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, surface: &wl_surface::WlSurface, _: u32) {
        // Clicking a window takes the keyboard away from a popup, which then has no more business.
        if self.kind_of(surface).is_some_and(|k| k.popup()) {
            self.close_popup();
        }
    }
    fn press_key(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: u32, event: KeyEvent) {
        self.key(&event);
    }
    fn release_key(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: u32, _: KeyEvent) {}
    fn update_modifiers(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: u32, modifiers: Modifiers, _: u32) {
        self.modifiers = modifiers;
    }
}

impl SeatHandler for Shell {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seats
    }
    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
    fn new_capability(&mut self, _: &Connection, qh: &QueueHandle<Self>, seat: wl_seat::WlSeat, capability: Capability) {
        if capability == Capability::Keyboard && self.keyboard.is_none() {
            let repeat = Box::new(|shell: &mut Self, _: &wl_keyboard::WlKeyboard, event: KeyEvent| shell.key(&event));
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

impl CompositorHandler for Shell {
    fn scale_factor_changed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: i32) {}
    fn transform_changed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: wl_output::Transform) {}
    fn frame(&mut self, _: &Connection, _: &QueueHandle<Self>, surface: &wl_surface::WlSurface, _: u32) {
        self.shown(surface);
    }
    fn surface_enter(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: &wl_output::WlOutput) {}
    fn surface_leave(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: &wl_output::WlOutput) {}
}

impl OutputHandler for Shell {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.outputs
    }
    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, output: wl_output::WlOutput) {
        self.screen_changed(&output);
    }
    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, output: wl_output::WlOutput) {
        self.screen_changed(&output);
    }
    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, output: wl_output::WlOutput) {
        self.screen_gone(&output);
    }
}

impl ShmHandler for Shell {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

impl ProvidesRegistryState for Shell {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry
    }
    registry_handlers![OutputState, SeatState];
}

delegate_compositor!(Shell);
delegate_output!(Shell);
delegate_shm!(Shell);
delegate_seat!(Shell);
delegate_pointer!(Shell);
delegate_keyboard!(Shell);
delegate_layer!(Shell);
delegate_registry!(Shell);
liten_win::delegate_scaling!([] Shell);

/// Often enough for the clock to be right.
const TICK: Duration = Duration::from_secs(1);

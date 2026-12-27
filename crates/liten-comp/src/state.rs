//! Everything the compositor keeps track of.

use std::{
    ffi::OsString,
    process::Command,
    sync::Arc,
    time::Instant,
};

use smithay::{
    desktop::{PopupManager, Space, Window},
    input::{pointer::CursorImageStatus, Seat, SeatState},
    reexports::{
        calloop::{
            generic::Generic,
            EventLoop, Interest, LoopHandle, LoopSignal, Mode, PostAction, RegistrationToken,
        },
        input as libinput,
        wayland_server::{
            backend::{ClientData, ClientId, DisconnectReason},
            Display, DisplayHandle,
        },
    },
    wayland::{
        compositor::{CompositorClientState, CompositorState},
        cursor_shape::CursorShapeManagerState,
        dmabuf::DmabufState,
        foreign_toplevel_list::ForeignToplevelListState,
        fractional_scale::FractionalScaleManagerState,
        idle_inhibit::IdleInhibitManagerState,
        idle_notify::IdleNotifierState,
        output::OutputManagerState,
        pointer_constraints::PointerConstraintsState,
        pointer_gestures::PointerGesturesState,
        relative_pointer::RelativePointerManagerState,
        selection::{data_device::DataDeviceState, primary_selection::PrimarySelectionState, wlr_data_control::DataControlState},
        shell::{
            wlr_layer::WlrLayerShellState,
            xdg::{decoration::XdgDecorationState, XdgShellState},
        },
        shm::ShmState,
        single_pixel_buffer::SinglePixelBufferState,
        socket::ListeningSocketSource,
        viewporter::ViewporterState,
        xdg_activation::XdgActivationState,
        xdg_foreign::XdgForeignState,
    },
};

use crate::{
    cursor::Cursors,
    desktop::Desk,
    handlers::{
        capture::{self, Capture, Trust},
        colour,
        lock::Lock,
    },
    outputs::{AnyBackend, Outputs},
    overview::Overview,
    wm::Hit,
};

pub struct Liten {
    pub start_time: Instant,
    pub socket_name: OsString,
    pub display_handle: DisplayHandle,
    pub handle: LoopHandle<'static, Liten>,
    pub loop_signal: LoopSignal,

    pub space: Space<Window>,
    pub popups: PopupManager,
    pub desk: Desk,
    pub overview: Overview,
    pub lock: Lock,
    /// The title bar part under the pointer.
    pub hover: Option<(Window, Hit)>,

    pub outputs: Outputs,
    pub backend: Option<AnyBackend>,
    /// Something may look different on any display: draw a frame on all of them.
    pub dirty: bool,
    /// Something is moving on the display just drawn, so its next frame is needed as well.
    pub moving: bool,

    pub compositor_state: CompositorState,
    pub xdg_shell_state: XdgShellState,
    pub shm_state: ShmState,
    pub dmabuf_state: DmabufState,
    pub seat_state: SeatState<Liten>,
    pub data_device_state: DataDeviceState,
    pub layer_shell_state: WlrLayerShellState,
    pub primary_selection_state: PrimarySelectionState,
    pub data_control_state: DataControlState,
    pub activation_state: XdgActivationState,
    pub foreign_state: XdgForeignState,
    pub idle_state: IdleNotifierState<Liten>,
    pub colours: colour::Listeners,
    pub window_list: ForeignToplevelListState,
    pub capture: Capture,

    pub seat: Seat<Self>,
    pub cursor_status: CursorImageStatus,
    pub cursors: Cursors,
    /// Whether the pointer is ours to draw: not inside another desktop's window.
    pub draw_cursor: bool,
    /// The shortcut key went down and nothing else has happened since.
    pub tapped: bool,
    /// The held-down key that repeats a shortcut, and its timer.
    pub repeating: Option<(u32, RegistrationToken)>,
    /// A three-finger swipe so far, if one is going on.
    pub swipe: Option<(f64, f64)>,
    /// Wheel movement with the shortcut key held, until it makes up a step.
    pub wheel: f64,

    /// There is nobody yet: this is the login screen and not a desktop.
    pub greeter: bool,
    pub session: Option<smithay::backend::session::libseat::LibSeatSession>,
    pub devices: Vec<libinput::Device>,
    pub x_display: Option<String>,
}

impl Liten {
    pub fn new(event_loop: &mut EventLoop<'static, Liten>, display: Display<Self>) -> Self {
        let dh = display.handle();
        let handle = event_loop.handle();

        let mut seat_state = SeatState::new();
        let mut seat: Seat<Self> = seat_state.new_wl_seat(&dh, "seat0");
        seat.add_keyboard(Default::default(), 300, 30).expect("the default keyboard layout always loads");
        seat.add_pointer();

        let primary_selection_state = PrimarySelectionState::new::<Self>(&dh);
        let data_control_state = DataControlState::new::<Self, _>(&dh, Some(&primary_selection_state), |_| true);

        // These need no state of their own; the globals stay for as long as the display lives.
        OutputManagerState::new_with_xdg_output::<Self>(&dh);
        XdgDecorationState::new::<Self>(&dh);
        IdleInhibitManagerState::new::<Self>(&dh);
        ViewporterState::new::<Self>(&dh);
        FractionalScaleManagerState::new::<Self>(&dh);
        colour::offer(&dh);
        SinglePixelBufferState::new::<Self>(&dh);
        CursorShapeManagerState::new::<Self>(&dh);
        RelativePointerManagerState::new::<Self>(&dh);
        PointerConstraintsState::new::<Self>(&dh);
        PointerGesturesState::new::<Self>(&dh);

        Self {
            lock: Lock::new(&dh),
            compositor_state: CompositorState::new_v6::<Self>(&dh),
            xdg_shell_state: XdgShellState::new::<Self>(&dh),
            shm_state: ShmState::new::<Self>(&dh, vec![]),
            dmabuf_state: DmabufState::new(),
            data_device_state: DataDeviceState::new::<Self>(&dh),
            layer_shell_state: WlrLayerShellState::new::<Self>(&dh),
            activation_state: XdgActivationState::new::<Self>(&dh),
            foreign_state: XdgForeignState::new::<Self>(&dh),
            idle_state: IdleNotifierState::new(&dh, handle.clone()),
            colours: colour::Listeners::default(),
            window_list: capture::offer(&dh),
            capture: Capture::default(),
            primary_selection_state,
            data_control_state,
            seat_state,
            seat,

            space: Space::default(),
            popups: PopupManager::default(),
            desk: Desk::new(),
            overview: Overview::default(),
            hover: None,

            outputs: Outputs::default(),
            backend: None,
            dirty: true,
            moving: false,

            cursor_status: CursorImageStatus::default_named(),
            cursors: Cursors::new(),
            draw_cursor: false,
            tapped: false,
            repeating: None,
            swipe: None,
            wheel: 0.0,

            greeter: false,
            session: None,
            devices: Vec::new(),
            x_display: None,

            start_time: Instant::now(),
            socket_name: Self::listen(display, &handle),
            display_handle: dh,
            loop_signal: event_loop.get_signal(),
            handle,
        }
    }

    fn listen(display: Display<Liten>, handle: &LoopHandle<'static, Liten>) -> OsString {
        let socket = ListeningSocketSource::new_auto().expect("no free Wayland socket in XDG_RUNTIME_DIR");
        let name = socket.socket_name().to_os_string();
        handle
            .insert_source(socket, |stream, _, state| {
                let client = ClientState { trust: capture::trust(&stream), ..ClientState::default() };
                if let Err(err) = state.display_handle.insert_client(stream, Arc::new(client)) {
                    tracing::warn!(%err, "a program could not connect");
                }
            })
            .expect("the event loop accepts new sources");
        handle
            .insert_source(Generic::new(display, Interest::READ, Mode::Level), |_, display, state| {
                // SAFETY: the display is owned by this source and never dropped by us.
                if let Err(err) = unsafe { display.get_mut() }.dispatch_clients(state) {
                    tracing::warn!(%err, "could not read from a program");
                }
                Ok(PostAction::Continue)
            })
            .expect("the event loop accepts new sources");
        name
    }

    /// Milliseconds on the clock that input events use.
    pub fn now(&self) -> u32 {
        smithay::utils::Clock::<smithay::utils::Monotonic>::new().now().as_millis()
    }

    pub fn spawn(&self, program: impl AsRef<std::ffi::OsStr>) {
        self.spawn_command(self.command(program));
    }

    pub fn spawn_command(&self, mut command: Command) {
        match command.spawn() {
            // Reap the child so it does not linger as a zombie.
            Ok(mut child) => {
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
            }
            Err(err) => tracing::warn!(program = ?command.get_program(), %err, "failed to launch"),
        }
    }
}

#[derive(Default)]
pub struct ClientState {
    pub compositor_state: CompositorClientState,
    /// Set for the few that may see the screen.
    pub trust: Option<Trust>,
}

impl ClientData for ClientState {
    fn initialized(&self, _client_id: ClientId) {}
    fn disconnected(&self, _client_id: ClientId, _reason: DisconnectReason) {}
}

//! The real session: draws straight to the displays with DRM/GBM and reads input with libinput.
//! Drives everything that is plugged into one graphics card.

use std::{
    cell::RefCell,
    collections::HashMap,
    path::PathBuf,
    rc::Rc,
    time::{Duration, Instant},
};

use liten_draw::displays::{self, Display};
use smithay::{
    backend::{
        allocator::{
            dmabuf::Dmabuf,
            gbm::{GbmAllocator, GbmBufferFlags, GbmDevice},
            Fourcc,
        },
        drm::{DrmDevice, DrmDeviceFd, DrmEvent, GbmBufferedSurface, VrrSupport},
        egl::{EGLContext, EGLDisplay},
        input::InputEvent,
        libinput::{LibinputInputBackend, LibinputSessionInterface},
        renderer::{damage::OutputDamageTracker, gles::GlesRenderer, Bind, ImportDma},
        session::{libseat::LibSeatSession, Event as SessionEvent, Session},
        udev::{all_gpus, primary_gpu, UdevBackend, UdevEvent},
    },
    output::{Mode, Output},
    reexports::{
        calloop::EventLoop,
        drm::{
            control::{
                atomic::AtomicModeReq, connector, crtc, property, AtomicCommitFlags, Device as ControlDevice, Mode as DrmMode,
                ModeFlags, ModeTypeFlags, ResourceHandles,
            },
            Device as BasicDevice,
        },
        input::Libinput,
        rustix::fs::OFlags,
    },
    utils::DeviceFd,
};

use crate::{
    edid::Edid,
    outputs::Backend,
    surface::{Canvas, BACKGROUND},
    Liten,
};

type Surface = GbmBufferedSurface<GbmAllocator<DrmDeviceFd>, ()>;

const ORDINARY: &[Fourcc] = &[Fourcc::Argb8888, Fourcc::Xrgb8888, Fourcc::Abgr8888];
/// HDR spreads far more light over the same numbers, so eight bits would show steps.
const DEEP: &[Fourcc] =
    &[Fourcc::Xrgb2101010, Fourcc::Xbgr2101010, Fourcc::Argb2101010, Fourcc::Abgr2101010, Fourcc::Xbgr16161616f, Fourcc::Abgr16161616f];

/// Something plugged into the card.
struct Port {
    name: String,
    connector: connector::Handle,
    /// The parts of the card that can feed it.
    crtcs: Vec<crtc::Handle>,
    modes: Vec<DrmMode>,
    edid: Edid,
}

/// A display we are drawing on.
struct Screen {
    port: String,
    connector: connector::Handle,
    crtc: crtc::Handle,
    surface: Surface,
    mode: DrmMode,
    hdr: bool,
    adaptive: bool,
    /// Made with the first frame, when Smithay's output exists.
    tracker: Option<OutputDamageTracker>,
    canvas: Option<Canvas>,
    /// When the frame that is waiting to be shown was handed over.
    pending: Option<Instant>,
    /// Something changed in the meantime, so another one has to follow.
    again: bool,
}

struct Card {
    screens: Vec<Screen>,
    drm: DrmDevice,
    gbm: GbmDevice<DrmDeviceFd>,
    renderer: GlesRenderer,
    ports: Vec<Port>,
    libinput: Libinput,
    active: bool,
}

struct Udev(RefCell<Card>);

/// Reads the properties of a connector by name.
fn properties(card: &impl ControlDevice, connector: connector::Handle) -> HashMap<String, (property::Info, u64)> {
    let Ok(set) = card.get_properties(connector) else { return HashMap::new() };
    let named = |(handle, value): (&property::Handle, &u64)| {
        let info = card.get_property(*handle).ok()?;
        Some((info.name().to_string_lossy().into_owned(), (info, *value)))
    };
    set.iter().filter_map(named).collect()
}

/// Everything that is connected, with what it can do.
fn scan(card: &(impl ControlDevice + BasicDevice), resources: &ResourceHandles, probe: bool) -> Vec<(Port, Display)> {
    let mut out = Vec::new();
    for &connector in resources.connectors() {
        let Ok(info) = card.get_connector(connector, probe) else { continue };
        if info.state() != connector::State::Connected {
            continue;
        }
        let known = properties(card, connector);
        // Headsets for virtual reality are not for the desktop.
        if known.get("non-desktop").is_some_and(|(_, v)| *v == 1) {
            continue;
        }
        let blob = |name: &str| known.get(name).filter(|(_, v)| *v != 0).and_then(|(_, v)| card.get_property_blob(*v).ok());
        let name = format!("{}-{}", info.interface().as_str(), info.interface_id());
        let edid = blob("EDID").and_then(|data| Edid::parse(&data)).unwrap_or_else(|| Edid { name: format!("Display {name}"), ..Edid::default() });
        let mut modes: Vec<DrmMode> = info.modes().to_vec();
        modes.retain(|m| !m.flags().intersects(ModeFlags::INTERLACE | ModeFlags::DBLSCAN));
        let plain = |m: &DrmMode| {
            let m = Mode::from(*m);
            displays::Mode { w: m.size.w, h: m.size.h, rate: m.refresh }
        };
        let Some(preferred) = modes.iter().find(|m| m.mode_type().contains(ModeTypeFlags::PREFERRED)).or(modes.first()).map(plain) else {
            tracing::warn!(name, "it does not say which resolutions it has");
            continue;
        };
        let mut list: Vec<displays::Mode> = modes.iter().map(plain).collect();
        list.sort_by_key(|m| std::cmp::Reverse((m.w * m.h, m.w, m.rate)));
        list.dedup();
        let crtcs = info.encoders().iter().filter_map(|&e| card.get_encoder(e).ok()).flat_map(|e| resources.filter_crtcs(e.possible_crtcs()));
        let mut crtcs: Vec<crtc::Handle> = crtcs.collect();
        crtcs.sort_by_key(|c| u32::from(*c));
        crtcs.dedup();
        let (w, h) = info.size().unwrap_or((0, 0));
        let display = Display {
            id: edid.name.clone(),
            port: name.clone(),
            modes: list,
            preferred,
            size: (w as i32, h as i32),
            can_adapt: known.get("vrr_capable").is_some_and(|(_, v)| *v == 1),
            can_hdr: edid.hdr && known.contains_key("HDR_OUTPUT_METADATA") && known.contains_key("Colorspace"),
            peak: edid.brightest,
            ..Display::default()
        };
        out.push((Port { name, connector, crtcs, modes, edid }, display));
    }
    out
}

/// Finds a part of the card for each port, moving earlier ones aside where that helps.
/// `options` are in order of preference.
fn assign<T: Copy + PartialEq>(options: &[Vec<T>]) -> Vec<Option<T>> {
    fn seat<T: Copy + PartialEq>(i: usize, options: &[Vec<T>], taken: &mut Vec<(T, usize)>, tried: &mut Vec<T>) -> bool {
        for option in &options[i] {
            if tried.contains(option) {
                continue;
            }
            tried.push(*option);
            match taken.iter().position(|(t, _)| t == option) {
                None => {
                    taken.push((*option, i));
                    return true;
                }
                Some(at) if seat(taken[at].1, options, taken, tried) => {
                    // Its new seat was added at the end; the old one is ours now.
                    taken[at].1 = i;
                    return true;
                }
                Some(_) => {}
            }
        }
        false
    }
    let mut taken = Vec::new();
    for i in 0..options.len() {
        seat(i, options, &mut taken, &mut Vec::new());
    }
    (0..options.len()).map(|i| taken.iter().find(|(_, who)| *who == i).map(|(t, _)| *t)).collect()
}

/// `hdr_output_metadata` in the kernel's `drm_mode.h`: what the display hears about the picture.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Metadata {
    kind: u32,
    curve: u8,
    descriptor: u8,
    /// Red, green, blue and white in steps of 0.00002.
    colours: [[u16; 2]; 4],
    brightest: u16,
    darkest: u16,
    brightest_pixel: u16,
    average: u16,
}

impl Metadata {
    fn new(edid: &Edid) -> Self {
        let step = |v: f32| (v * 50_000.0).round() as u16;
        Self {
            // PQ, with a description of the first type.
            curve: 2,
            colours: crate::colour::BT2020.map(|(x, y)| [step(x), step(y)]),
            brightest: edid.brightest.min(10_000) as u16,
            darkest: edid.darkest.min(u16::MAX as u32) as u16,
            brightest_pixel: edid.brightest.min(10_000) as u16,
            average: edid.average.min(10_000) as u16,
            ..Self::default()
        }
    }
}

/// Switches a display into or out of HDR mode. It takes effect with the next frame.
fn announce(card: &impl ControlDevice, connector: connector::Handle, edid: &Edid, hdr: bool) -> std::io::Result<()> {
    let known = properties(card, connector);
    let mut request = AtomicModeReq::new();
    let mut any = false;
    let mut set = |info: &property::Info, from: u64, to: u64| {
        if from != to {
            request.add_raw_property(connector.into(), info.handle(), to);
            any = true;
        }
    };
    if let Some((info, now)) = known.get("HDR_OUTPUT_METADATA") {
        let blob = if hdr { card.create_property_blob(&Metadata::new(edid))?.into() } else { 0 };
        set(info, *now, blob);
    }
    let choose = |info: &property::Info, name: &str| match info.value_type() {
        property::ValueType::Enum(values) => values.values().1.iter().find(|v| v.name().to_str() == Ok(name)).map(|v| v.value()),
        _ => None,
    };
    if let Some((info, now)) = known.get("Colorspace") {
        if let Some(value) = choose(info, if hdr { "BT2020_RGB" } else { "Default" }) {
            set(info, *now, value);
        } else if hdr {
            return Err(std::io::Error::other("the card can not send BT.2020 to this display"));
        }
    }
    if let Some((info, now)) = known.get("max bpc") {
        if let property::ValueType::UnsignedRange(low, high) = info.value_type() {
            // Ten bits are enough and need less of the cable than twelve.
            set(info, *now, if hdr { 10u64.clamp(low, high) } else { (*now).max(8).clamp(low, high) });
        }
    }
    if any {
        card.atomic_commit(AtomicCommitFlags::ALLOW_MODESET, request)?;
    }
    Ok(())
}

impl Card {
    fn scan(&mut self, probe: bool) -> Vec<Display> {
        let resources = match self.drm.resource_handles() {
            Ok(resources) => resources,
            Err(err) => {
                tracing::warn!(%err, "could not ask the graphics card for displays");
                return Vec::new();
            }
        };
        let (ports, displays) = scan(self.drm.device_fd(), &resources, probe).into_iter().unzip();
        self.ports = ports;
        displays
    }

    /// The mode of the display that was meant, then others that are more likely to work.
    fn candidates(port: &Port, wanted: displays::Mode, preferred: displays::Mode) -> Vec<DrmMode> {
        let mut modes = port.modes.clone();
        let of = |m: &DrmMode| (Mode::from(*m).size.w, Mode::from(*m).size.h, Mode::from(*m).refresh);
        let rank = |m: &DrmMode| {
            let (w, h, rate) = of(m);
            let same = |o: displays::Mode| (w, h) == (o.w, o.h);
            if same(wanted) && rate == wanted.rate {
                (0, 0)
            } else if same(preferred) && rate == preferred.rate {
                (1, 0)
            } else {
                // A cable that is too weak is most often the reason, so slower ones come first.
                (2 + i32::from(!same(preferred)) + i32::from(w * h > preferred.w * preferred.h), rate)
            }
        };
        modes.sort_by_key(rank);
        modes.dedup_by_key(|m| of(m));
        modes.truncate(8);
        modes
    }

    fn open(&mut self, d: &mut Display, crtc: crtc::Handle) -> Result<Screen, String> {
        let port = self.ports.iter().find(|p| p.name == d.port).ok_or("it is gone")?;
        let modes = Self::candidates(port, d.mode(), d.preferred);
        let mut last = String::from("it has no modes");
        for hdr in if d.setup.hdr { vec![true, false] } else { vec![false] } {
            if let Err(err) = announce(self.drm.device_fd(), port.connector, &port.edid, hdr) {
                tracing::warn!(port = d.port, hdr, %err, "could not switch HDR");
                if hdr {
                    continue;
                }
            }
            for mode in &modes {
                let allocator = GbmAllocator::new(self.gbm.clone(), GbmBufferFlags::RENDERING | GbmBufferFlags::SCANOUT);
                let formats = self.renderer.egl_context().dmabuf_render_formats().clone();
                let made = self.drm.create_surface(crtc, *mode, &[port.connector]).map_err(|e| e.to_string()).and_then(|surface| {
                    GbmBufferedSurface::new(surface, allocator, if hdr { DEEP } else { ORDINARY }, formats).map_err(|e| e.to_string())
                });
                match made {
                    Ok(surface) => {
                        let real = Mode::from(*mode);
                        d.setup.mode = Some(displays::Mode { w: real.size.w, h: real.size.h, rate: real.refresh });
                        d.setup.hdr = hdr;
                        tracing::info!(port = d.port, format = ?surface.format(), "display opened");
                        return Ok(Screen {
                            port: d.port.clone(), connector: port.connector, crtc, surface, mode: *mode, hdr, adaptive: false,
                            tracker: None, canvas: None, pending: None, again: false,
                        });
                    }
                    Err(err) => {
                        tracing::warn!(port = d.port, mode = ?mode.name(), hdr, err, "this mode does not work");
                        last = err;
                    }
                }
            }
        }
        Err(last)
    }

    fn set_up(&mut self, plan: &mut [Display]) {
        if !self.active {
            return;
        }
        // Which part of the card feeds which display. What works already keeps its own if possible.
        let on: Vec<usize> = (0..plan.len()).filter(|&i| plan[i].setup.on).collect();
        let options: Vec<Vec<crtc::Handle>> = on
            .iter()
            .map(|&i| {
                let mut list = self.ports.iter().find(|p| p.name == plan[i].port).map(|p| p.crtcs.clone()).unwrap_or_default();
                let now = self.screens.iter().find(|s| s.port == plan[i].port).map(|s| s.crtc);
                list.sort_by_key(|c| Some(*c) != now);
                list
            })
            .collect();
        let given = assign(&options);
        let find = |port: &str| on.iter().position(|&i| plan[i].port == port).map(|n| (on[n], given[n]));

        // Everything that has to go goes first, to make room.
        let ports = &self.ports;
        self.screens.retain(|s| {
            let plugged = ports.iter().any(|p| p.name == s.port && p.connector == s.connector);
            plugged && find(&s.port).is_some_and(|(i, crtc)| crtc == Some(s.crtc) && plan[i].setup.hdr == s.hdr)
        });
        for (&i, crtc) in on.iter().zip(given) {
            let d = &mut plan[i];
            let Some(crtc) = crtc else {
                tracing::warn!(port = d.port, "the graphics card can not drive this many displays");
                d.setup.on = false;
                continue;
            };
            if let Some(screen) = self.screens.iter_mut().find(|s| s.port == d.port) {
                let real = Mode::from(screen.mode);
                let now = displays::Mode { w: real.size.w, h: real.size.h, rate: real.refresh };
                if d.mode() == now {
                    screen.use_adaptive(d);
                    continue;
                }
                let port = d.port.clone();
                self.screens.retain(|s| s.port != port);
            }
            match self.open(d, crtc) {
                Ok(mut screen) => {
                    screen.use_adaptive(d);
                    self.screens.push(screen);
                }
                Err(err) => {
                    tracing::warn!(port = d.port, err, "could not switch this display on");
                    d.setup.on = false;
                }
            }
        }
    }

    /// Returns false when it is not this display's turn.
    fn render(&mut self, state: &mut Liten, output: &Output) -> bool {
        let Some(index) = self.screens.iter().position(|s| s.port == output.name()).filter(|_| self.active) else { return false };
        let screen = &mut self.screens[index];
        match screen.pending {
            // A screen that was asleep may never say that it showed the last one.
            Some(since) if since.elapsed() > Duration::from_secs(1) => screen.surface.reset_buffers(),
            Some(_) => {
                screen.again = true;
                return false;
            }
            None => {}
        }
        state.settle_pointer();
        state.capture(&mut self.renderer);
        match screen.draw(&mut self.renderer, state, output) {
            Ok(queued) => screen.pending = queued.then(Instant::now),
            Err(err) => {
                tracing::warn!(port = screen.port, %err, "frame failed");
                screen.surface.reset_buffers();
                screen.canvas = None;
                screen.pending = None;
                state.redraw(Some(output));
            }
        }
        true
    }
}

impl Screen {
    /// Has the display wait for frames, if it can and somebody wants that.
    fn use_adaptive(&mut self, d: &mut Display) {
        // Some need to go dark for a moment to change it, which is fine here.
        let can = !matches!(self.surface.vrr_supported(self.connector), Ok(VrrSupport::NotSupported) | Err(_));
        let wanted = d.setup.adaptive && can;
        if wanted != self.adaptive {
            match self.surface.use_vrr(wanted) {
                Ok(()) => self.adaptive = wanted,
                Err(err) => tracing::warn!(port = self.port, %err, "could not change adaptive sync"),
            }
        }
        d.setup.adaptive = self.adaptive;
    }

    /// Returns whether there was anything new to show.
    fn draw(&mut self, renderer: &mut GlesRenderer, state: &mut Liten, output: &Output) -> Result<bool, Box<dyn std::error::Error>> {
        let elements = state.scene(renderer, output, false);
        if self.hdr {
            let size = Mode::from(self.mode).size;
            if self.canvas.is_none() {
                self.canvas = Some(Canvas::new(renderer, size, OutputDamageTracker::from_output(output), true)?);
            }
            let Some(canvas) = &mut self.canvas else { return Ok(false) };
            if !canvas.compose(renderer, &elements)? {
                return Ok(false);
            }
            let (mut buffer, _) = self.surface.next_buffer()?;
            let mut target = renderer.bind(&mut buffer)?;
            let sync = canvas.finish(renderer, &mut target, state.view(output).light)?;
            self.surface.queue_buffer(Some(sync), None, ())?;
            return Ok(true);
        }
        let (mut buffer, age) = self.surface.next_buffer()?;
        let mut target = renderer.bind(&mut buffer)?;
        let tracker = self.tracker.get_or_insert_with(|| OutputDamageTracker::from_output(output));
        let frame = tracker.render_output(renderer, &mut target, age as usize, &elements, BACKGROUND)?;
        // Nothing changed: leave the display alone and save the power.
        let Some(damage) = frame.damage else { return Ok(false) };
        self.surface.queue_buffer(Some(frame.sync.clone()), Some(damage.clone()), ())?;
        Ok(true)
    }
}

impl Backend for Udev {
    fn set_up(&self, _state: &mut Liten, plan: &mut [Display]) {
        self.0.borrow_mut().set_up(plan);
    }

    fn render(&self, state: &mut Liten, output: &Output) {
        let drawn = self.0.borrow_mut().render(state, output);
        if drawn {
            state.after_frame(output);
        }
    }

    fn import(&self, buffer: &Dmabuf) -> bool {
        self.0.borrow_mut().renderer.import_dmabuf(buffer, None).is_ok()
    }

    fn with_renderer(&self, draw: &mut dyn FnMut(&mut GlesRenderer)) {
        let udev = &mut *self.0.borrow_mut();
        // The card belongs to another session while that one is in front.
        if udev.active {
            draw(&mut udev.renderer);
        }
    }
}

fn open_card(session: &mut LibSeatSession, path: &PathBuf) -> Result<DrmDeviceFd, Box<dyn std::error::Error>> {
    let fd = session.open(path, OFlags::RDWR | OFlags::CLOEXEC | OFlags::NOCTTY | OFlags::NONBLOCK)?;
    Ok(DrmDeviceFd::new(DeviceFd::from(fd)))
}

/// The main graphics card, unless only another one has a display plugged in.
fn pick_card(session: &mut LibSeatSession) -> Result<DrmDeviceFd, Box<dyn std::error::Error>> {
    let seat = session.seat();
    let mut paths: Vec<PathBuf> = primary_gpu(&seat)?.into_iter().collect();
    for path in all_gpus(&seat)? {
        if !paths.contains(&path) {
            paths.push(path);
        }
    }
    let mut first = None;
    for path in &paths {
        let card = match open_card(session, path) {
            Ok(card) => card,
            Err(err) => {
                tracing::warn!(?path, %err, "can not use this graphics card");
                continue;
            }
        };
        let connected = |c: &connector::Handle| card.get_connector(*c, true).is_ok_and(|c| c.state() == connector::State::Connected);
        if card.resource_handles().is_ok_and(|r| r.connectors().iter().any(connected)) {
            return Ok(card);
        }
        first.get_or_insert(card);
    }
    first.ok_or_else(|| "no graphics card found".into())
}

pub fn init(event_loop: &mut EventLoop<'static, Liten>, state: &mut Liten) -> Result<(), Box<dyn std::error::Error>> {
    let (mut session, session_events) = LibSeatSession::new()?;
    let seat = session.seat();
    let fd = pick_card(&mut session)?;
    let (drm, drm_events) = DrmDevice::new(fd.clone(), true)?;
    let gbm = GbmDevice::new(fd)?;
    // SAFETY: the GBM device outlives the display, and this is the only EGL context we create.
    let egl = unsafe { EGLDisplay::new(gbm.clone())? };
    let renderer = unsafe { GlesRenderer::new(EGLContext::new(&egl)?)? };

    let mut libinput = Libinput::new_with_udev::<LibinputSessionInterface<LibSeatSession>>(session.clone().into());
    libinput.udev_assign_seat(&seat).map_err(|_| "libinput could not use the seat")?;
    event_loop.handle().insert_source(LibinputInputBackend::new(libinput.clone()), |event, _, state| match event {
        InputEvent::DeviceAdded { device } => state.device_added(device),
        InputEvent::DeviceRemoved { device } => state.devices.retain(|d| *d != device),
        event => state.process_input_event(event),
    })?;

    state.session = Some(session);
    state.draw_cursor = true;
    state.offer_dmabuf(&renderer);
    let device = drm.device_id();
    let udev = Rc::new(Udev(RefCell::new(Card { screens: Vec::new(), drm, gbm, renderer, ports: Vec::new(), libinput, active: true })));
    state.backend = Some(udev.clone());
    let connected = udev.0.borrow_mut().scan(true);
    if connected.is_empty() {
        return Err("no display is connected".into());
    }
    state.displays_connected(connected);
    if udev.0.borrow().screens.is_empty() {
        return Err("no display could be switched on".into());
    }

    let card = udev.clone();
    event_loop.handle().insert_source(drm_events, move |event, _, state| match event {
        DrmEvent::VBlank(crtc) => {
            let mut card = card.0.borrow_mut();
            let Some(screen) = card.screens.iter_mut().find(|s| s.crtc == crtc) else { return };
            if let Err(err) = screen.surface.frame_submitted() {
                tracing::warn!(%err, "page flip failed");
            }
            screen.pending = None;
            if std::mem::take(&mut screen.again) {
                let output = state.outputs.heads.iter().find(|h| h.display.port == screen.port).map(|h| h.output.clone());
                state.redraw(output.as_ref());
            }
        }
        DrmEvent::Error(err) => tracing::warn!(%err, "display error"),
    })?;

    // Displays that are plugged in or out.
    let card = udev.clone();
    event_loop.handle().insert_source(UdevBackend::new(&seat)?, move |event, _, state| {
        if matches!(event, UdevEvent::Changed { device_id } if device_id == device) && card.0.borrow().active {
            let connected = card.0.borrow_mut().scan(true);
            state.displays_connected(connected);
        }
    })?;

    event_loop.handle().insert_source(session_events, move |event, _, state| match event {
        SessionEvent::PauseSession => {
            let mut card = udev.0.borrow_mut();
            card.libinput.suspend();
            card.drm.pause();
            card.active = false;
        }
        SessionEvent::ActivateSession => {
            let connected = {
                let mut card = udev.0.borrow_mut();
                if card.libinput.resume().is_err() {
                    tracing::warn!("input did not resume");
                }
                if let Err(err) = card.drm.activate(false) {
                    tracing::warn!(%err, "display did not resume");
                }
                card.active = true;
                card.resume();
                // Anything may have been plugged in or out while we were away.
                card.scan(true)
            };
            state.displays_connected(connected);
            state.dirty = true;
        }
    })?;
    Ok(())
}

impl Card {
    /// Another desktop has used the displays in the meantime.
    fn resume(&mut self) {
        for screen in &mut self.screens {
            if let Some(port) = self.ports.iter().find(|p| p.connector == screen.connector) {
                if let Err(err) = announce(self.drm.device_fd(), port.connector, &port.edid, screen.hdr) {
                    tracing::warn!(port = screen.port, %err, "HDR did not resume");
                }
            }
            if let Err(err) = screen.surface.surface().reset_state() {
                tracing::warn!(port = screen.port, %err, "display did not resume");
            }
            screen.surface.reset_buffers();
            (screen.pending, screen.again) = (None, false);
        }
    }
}

impl Drop for Card {
    /// Whoever comes next should not find a display that expects HDR.
    fn drop(&mut self) {
        if !self.active {
            return;
        }
        for screen in self.screens.iter().filter(|s| s.hdr) {
            if let Some(port) = self.ports.iter().find(|p| p.connector == screen.connector) {
                let _ = announce(self.drm.device_fd(), port.connector, &port.edid, false);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_display_gets_a_part_of_the_card() {
        assert_eq!(assign(&[vec![1, 2], vec![1]]), [Some(2), Some(1)]);
        assert_eq!(assign(&[vec![1, 2], vec![2, 1], vec![1, 3]]), [Some(1), Some(2), Some(3)]);
        assert_eq!(assign(&[vec![1, 2], vec![1, 2], vec![1, 3], vec![3, 4]]).iter().flatten().count(), 4);
        // One too many: the first ones keep theirs.
        assert_eq!(assign(&[vec![1], vec![1], vec![]]), [Some(1), None, None]);
    }

    #[test]
    fn metadata_is_laid_out_like_the_kernel_expects() {
        assert_eq!(std::mem::size_of::<Metadata>(), 32);
        let edid = Edid { brightest: 302, average: 250, darkest: 1000, ..Edid::default() };
        let made = Metadata::new(&edid);
        assert_eq!(made.colours[0], [35_400, 14_600]);
        assert_eq!(made.colours[3], [15_635, 16_450]);
        assert_eq!((made.curve, made.brightest, made.darkest, made.average), (2, 302, 1000, 250));
    }

    /// Run by hand with `cargo test -p liten-comp real_displays -- --ignored --nocapture`: shows what is
    /// plugged into this computer. Changes nothing.
    #[test]
    #[ignore = "needs a graphics card"]
    fn real_displays() {
        for entry in std::fs::read_dir("/dev/dri").unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with("card")) {
            let Ok(file) = std::fs::File::options().read(true).write(true).open(entry.path()) else { continue };
            let card = DrmDeviceFd::new(DeviceFd::from(std::os::fd::OwnedFd::from(file)));
            let _ = card.set_client_capability(smithay::reexports::drm::ClientCapability::UniversalPlanes, true);
            let _ = card.set_client_capability(smithay::reexports::drm::ClientCapability::Atomic, true);
            println!("{:?}: {:?}", entry.path(), card.get_driver().map(|d| d.name().to_owned()));
            let resources = card.resource_handles().unwrap();
            let mut options = Vec::new();
            for (port, display) in scan(&card, &resources, false) {
                println!("{}{:?}\n{:?}", displays::write(&[display], true), port.edid, port.crtcs);
                for (name, (info, value)) in properties(&card, port.connector) {
                    println!("    {name} = {value}, {:?}", info.value_type());
                }
                options.push(port.crtcs);
            }
            println!("{:?}", assign(&options));
            for plane in card.plane_handles().unwrap() {
                let plane = card.get_plane(plane).unwrap();
                let codes: Vec<_> = plane.formats().iter().filter_map(|f| Fourcc::try_from(*f).ok()).filter(|f| DEEP.contains(f)).collect();
                println!("plane {:?} {:?}", plane.handle(), codes);
            }
        }
    }
}

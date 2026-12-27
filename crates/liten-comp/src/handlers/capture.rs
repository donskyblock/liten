//! Screen sharing: hands pictures of a display or a window to the desktop portal, which passes them
//! on to whichever program was allowed to have them (ext-image-copy-capture-v1). Nobody else gets
//! to see these protocols, so a program can not look at the screen behind the user's back.

use std::{
    os::unix::{fs::MetadataExt, net::UnixStream},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

use smithay::{
    backend::{
        allocator::{dmabuf::Dmabuf, Buffer as _, Fourcc, Modifier},
        renderer::{
            damage::OutputDamageTracker,
            gles::{GlesError, GlesRenderer},
            sync::SyncPoint,
            Bind, ExportMem, Frame as _, Renderer,
        },
    },
    desktop::{PopupManager, Window},
    output::Output,
    reexports::{
        calloop::{generic::Generic, Interest, Mode, PostAction},
        wayland_protocols::ext::{
            image_capture_source::v1::server::{
                ext_foreign_toplevel_image_capture_source_manager_v1::{self as window_sources, ExtForeignToplevelImageCaptureSourceManagerV1},
                ext_image_capture_source_v1::{self as source, ExtImageCaptureSourceV1},
                ext_output_image_capture_source_manager_v1::{self as output_sources, ExtOutputImageCaptureSourceManagerV1},
            },
            image_copy_capture::v1::server::{
                ext_image_copy_capture_cursor_session_v1::{self as cursor, ExtImageCopyCaptureCursorSessionV1},
                ext_image_copy_capture_frame_v1::{self as frame, ExtImageCopyCaptureFrameV1, FailureReason},
                ext_image_copy_capture_manager_v1::{self as manager, ExtImageCopyCaptureManagerV1, Options},
                ext_image_copy_capture_session_v1::{self as session, ExtImageCopyCaptureSessionV1},
            },
        },
        wayland_server::{
            backend::ClientId,
            protocol::{wl_buffer::WlBuffer, wl_output, wl_shm, wl_surface::WlSurface},
            Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource, WEnum,
        },
    },
    utils::{Buffer, IsAlive, Logical, Monotonic, Physical, Point, Rectangle, Size, Transform},
    wayland::{
        dmabuf::get_dmabuf,
        foreign_toplevel_list::{ForeignToplevelHandle, ForeignToplevelListHandler, ForeignToplevelListState},
        shm::with_buffer_contents_mut,
    },
};

use crate::{
    deco::Element,
    desktop::{app_id, title_of},
    outputs::real_size,
    paint::{pixels, Light, View},
    state::ClientState,
    surface::{surface_parts, Canvas, Style},
    wm::{info, shown},
    Liten,
};

// Who may do this

/// The two programs that get to see the screen.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Trust {
    /// The part of the desktop portal that shares the screen.
    Portal,
    /// Our own window where the user picks what to share.
    Picker,
}

const PORTAL: &str = "xdg-desktop-portal-wlr";
pub const PICKER: &str = "liten-share";

/// A program in a sandbox can call itself anything, so it has to be the very file we know.
fn same_file(running: &Path, known: &Path) -> bool {
    let id = |path: &Path| std::fs::metadata(path).map(|m| (m.dev(), m.ino())).ok();
    id(running).is_some_and(|a| Some(a) == id(known))
}

/// What the program at the other end of a connection may do.
pub fn trust(stream: &UnixStream) -> Option<Trust> {
    let pid = rustix::net::sockopt::socket_peercred(stream).ok()?.pid.as_raw_nonzero();
    let running = PathBuf::from(format!("/proc/{pid}/exe"));
    let path = std::fs::read_link(&running).ok()?;
    if !same_file(&running, &path) {
        return None;
    }
    if path == liten_draw::config::sibling(PICKER) {
        return Some(Trust::Picker);
    }
    // Only as installed by the system: anyone can put a file of that name in their home folder.
    let system = std::fs::metadata(&path).is_ok_and(|m| m.uid() == 0 && m.mode() & 0o022 == 0);
    let testing = cfg!(debug_assertions) && std::env::var_os("LITEN_PORTAL").is_some_and(|p| Path::new(&p) == path);
    (path.file_name()? == PORTAL && (system || testing)).then_some(Trust::Portal)
}

fn trust_of(client: &Client) -> Option<Trust> {
    client.get_data::<ClientState>()?.trust
}

// What is going on

/// What a picture is taken of.
#[derive(Clone, PartialEq)]
pub enum Target {
    Display(Output),
    Window(Window),
}

/// One picture that was asked for.
struct Wanted {
    object: ExtImageCopyCaptureFrameV1,
    buffer: Option<WlBuffer>,
    /// The request is complete, so it can be taken.
    ready: bool,
}

/// Someone who keeps taking pictures of the same thing.
struct Session {
    object: ExtImageCopyCaptureSessionV1,
    target: Target,
    pointer: bool,
    trust: Option<Trust>,
    size: Size<i32, Physical>,
    /// The last picture, which tells whether there is a new one.
    canvas: Option<Canvas>,
    wanted: Option<Wanted>,
    /// There may be something new to see.
    due: bool,
}

#[derive(Default)]
pub struct Capture {
    sessions: Vec<Session>,
    /// The graphics card, and what it can draw to: a format and its modifiers, as bytes.
    card: Option<(Vec<u8>, Vec<(u32, Vec<u8>)>)>,
    /// What the shell was last told.
    told: bool,
}

/// In this order of preference. Nothing we hand out is see-through.
const FORMATS: [Fourcc; 4] = [Fourcc::Xrgb8888, Fourcc::Argb8888, Fourcc::Xbgr8888, Fourcc::Abgr8888];

impl Capture {
    /// Whether the user is sharing something. Looking for something to share does not count.
    pub fn sharing(&self) -> bool {
        self.sessions.iter().any(|s| s.trust == Some(Trust::Portal))
    }

    /// Called when there is a graphics card to share pictures through.
    pub fn use_card(&mut self, device: u64, renderer: &GlesRenderer) {
        let all = renderer.egl_context().dmabuf_render_formats();
        let formats = FORMATS.iter().filter_map(|code| {
            let mut modifiers: Vec<Modifier> = all.iter().filter(|f| f.code == *code).map(|f| f.modifier).collect();
            // "Whatever the driver likes" only if there is nothing better.
            if modifiers.iter().any(|m| *m != Modifier::Invalid) {
                modifiers.retain(|m| *m != Modifier::Invalid);
            }
            let bytes: Vec<u8> = modifiers.iter().flat_map(|m| u64::from(*m).to_ne_bytes()).collect();
            (!bytes.is_empty()).then_some((*code as u32, bytes))
        });
        self.card = Some((device.to_ne_bytes().to_vec(), formats.collect()));
    }

    fn describe(&self, session: &Session) {
        let object = &session.object;
        object.buffer_size(session.size.w as u32, session.size.h as u32);
        object.shm_format(wl_shm::Format::Xrgb8888);
        object.shm_format(wl_shm::Format::Argb8888);
        if let Some((device, formats)) = self.card.as_ref().filter(|(_, f)| !f.is_empty()) {
            object.dmabuf_device(device.clone());
            for (code, modifiers) in formats {
                object.dmabuf_format(*code, modifiers.clone());
            }
        }
        object.done();
    }

    /// Something was drawn on a display.
    pub fn display_changed(&mut self, output: &Output) {
        self.sessions.iter_mut().filter(|s| matches!(&s.target, Target::Display(o) if o == output)).for_each(|s| s.due = true);
    }

    /// A window drew something, wherever it is.
    pub fn window_changed(&mut self, window: &Window) {
        self.sessions.iter_mut().filter(|s| matches!(&s.target, Target::Window(w) if w == window)).for_each(|s| s.due = true);
    }

    /// The pointer is part of the picture of a window.
    pub fn pointer_moved(&mut self) {
        self.sessions.iter_mut().filter(|s| s.pointer && matches!(s.target, Target::Window(_))).for_each(|s| s.due = true);
    }
}

/// Copies a picture into memory shared with a program, from RGBA to what everyone else calls it.
fn fill(buffer: &WlBuffer, size: Size<i32, Physical>, rgba: &[u8]) -> Result<(), FailureReason> {
    let copied = with_buffer_contents_mut(buffer, |ptr, len, data| {
        let row = size.w as usize * 4;
        let (offset, stride) = (usize::try_from(data.offset).ok()?, usize::try_from(data.stride).ok()?);
        let known = matches!(data.format, wl_shm::Format::Xrgb8888 | wl_shm::Format::Argb8888);
        let fits = offset + stride * (size.h as usize).max(1) <= len && stride >= row && rgba.len() >= row * size.h as usize;
        if !known || !fits || (data.width, data.height) != (size.w, size.h) {
            return None;
        }
        for (y, line) in rgba.chunks_exact(row).take(size.h as usize).enumerate() {
            // SAFETY: checked above to lie within the `len` bytes that `ptr` points to. The program may
            // write there at the same time, which only spoils its own picture.
            let to = unsafe { std::slice::from_raw_parts_mut(ptr.add(offset + y * stride), row) };
            for (to, from) in to.chunks_exact_mut(4).zip(line.chunks_exact(4)) {
                to.copy_from_slice(&[from[2], from[1], from[0], 255]);
            }
        }
        Some(())
    });
    match copied {
        Ok(Some(())) => Ok(()),
        Ok(None) => Err(FailureReason::BufferConstraints),
        Err(_) => Err(FailureReason::Unknown),
    }
}

/// Puts a finished picture where the program wants it.
fn hand_over(renderer: &mut GlesRenderer, canvas: &mut Canvas, buffer: &WlBuffer) -> Result<SyncPoint, FailureReason> {
    let failed = |err: GlesError| {
        tracing::warn!(%err, "could not share a picture");
        FailureReason::Unknown
    };
    let size = canvas.size();
    let Ok(memory) = get_dmabuf(buffer) else {
        let all = Rectangle::from_size(Size::<i32, Buffer>::from((size.w, size.h)));
        let mapping = canvas.read(|texture| {
            let target = renderer.bind(texture)?;
            renderer.copy_framebuffer(&target, all, Fourcc::Abgr8888)
        });
        let mapping = mapping.map_err(failed)?;
        fill(buffer, size, renderer.map_texture(&mapping).map_err(failed)?)?;
        return Ok(SyncPoint::signaled());
    };
    hand_over_on_card(renderer, canvas, memory).unwrap_or_else(|err| Err(failed(err)))
}

/// The same without the picture ever leaving the graphics card.
fn hand_over_on_card(renderer: &mut GlesRenderer, canvas: &Canvas, memory: &Dmabuf) -> Result<Result<SyncPoint, FailureReason>, GlesError> {
    let size = canvas.size();
    if (memory.width(), memory.height()) != (size.w as u32, size.h as u32) || !FORMATS.contains(&memory.format().code) {
        return Ok(Err(FailureReason::BufferConstraints));
    }
    let mut memory = memory.clone();
    let mut target = renderer.bind(&mut memory)?;
    let mut frame = renderer.render(&mut target, size, Transform::Normal)?;
    canvas.show(&mut frame, (0, 0).into())?;
    frame.finish().map(Ok)
}

/// Says that a picture is there. All of it counts as new.
fn announce(object: &ExtImageCopyCaptureFrameV1, size: Size<i32, Physical>, time: Duration) {
    let seconds = time.as_secs();
    object.transform(wl_output::Transform::Normal);
    object.damage(0, 0, size.w, size.h);
    object.presentation_time((seconds >> 32) as u32, seconds as u32, time.subsec_nanos());
    object.ready();
}

impl Liten {
    /// The part of the desktop a picture shows, or nothing if that is gone.
    fn captured(&self, target: &Target) -> Option<View> {
        match target {
            Target::Display(output) => {
                let here = self.space.outputs().any(|o| o == output);
                here.then(|| View { light: Light::PLAIN, ..self.view(output) })
            }
            Target::Window(window) => {
                let scale = self.output_of(window).or_else(|| self.primary_output()).map(|o| self.view(&o).scale)?;
                let at = self.location_of(window).unwrap_or_default();
                window.alive().then(|| View { area: Rectangle::new(at, window.geometry().size), scale, light: Light::PLAIN })
            }
        }
    }

    /// Always every pixel there is. A display is asked how many that are: going by its size on the
    /// desktop could be one off with a scale such as 1.5.
    fn captured_size(target: &Target, view: &View) -> Size<i32, Physical> {
        match target {
            Target::Display(output) => real_size(output, view),
            Target::Window(_) => (pixels(view.area.size.w, view.scale).max(1), pixels(view.area.size.h, view.scale).max(1)).into(),
        }
    }

    /// Everything in a picture, front to back.
    fn captured_parts(&mut self, renderer: &mut GlesRenderer, target: &Target, view: View, pointer: bool) -> Vec<Element> {
        let mut out = Vec::new();
        match target {
            Target::Display(output) => {
                if pointer {
                    self.draw_cursor(renderer, view, &mut out);
                }
                // What moves goes on moving at the pace of the display itself.
                let moving = self.moving;
                out.extend(self.scene(renderer, output, true));
                self.moving = moving;
            }
            Target::Window(window) => {
                let Some(surface) = window.toplevel().map(|t| t.wl_surface().clone()) else { return out };
                let over = self.seat.get_pointer().and_then(|p| p.current_focus());
                let over = over.is_some_and(|s| self.window_with(&s).as_ref() == Some(window));
                if pointer && over && self.space.element_location(window).is_some() {
                    self.draw_cursor(renderer, view, &mut out);
                }
                let style = Style::plain(view.scale, view.light);
                let inside = |by: Point<i32, Logical>| by.to_f64().to_physical(view.scale).to_i32_round();
                for (popup, offset) in PopupManager::popups_for_surface(&surface) {
                    let at = inside(offset - popup.geometry().loc);
                    out.extend(surface_parts(renderer, popup.wl_surface(), at, style).into_iter().map(Element::Part));
                }
                let at = inside(Point::default() - window.geometry().loc);
                out.extend(surface_parts(renderer, &surface, at, style).into_iter().map(Element::Part));
            }
        }
        out
    }

    /// The window that a surface, or a menu it is in, belongs to.
    fn window_with(&self, surface: &WlSurface) -> Option<Window> {
        let mut root = surface.clone();
        while let Some(parent) = smithay::wayland::compositor::get_parent(&root) {
            root = parent;
        }
        if let Some(popup) = self.popups.find_popup(&root) {
            root = smithay::desktop::find_popup_root_surface(&popup).ok()?;
        }
        self.window_for(&root)
    }

    /// A window drew something: it may be shared, even if it is not on the screen right now.
    pub fn shared_window_changed(&mut self, surface: &WlSurface) {
        if self.capture.sessions.is_empty() {
            return;
        }
        if let Some(window) = self.window_with(surface) {
            self.capture.window_changed(&window);
        }
    }

    /// Takes the pictures that were asked for and for which there is something new to see. Runs
    /// after each round of events.
    pub fn take_pictures(&mut self) {
        if self.capture.sessions.is_empty() && !self.capture.told {
            return;
        }
        for i in (0..self.capture.sessions.len()).rev() {
            if self.captured(&self.capture.sessions[i].target).is_none() {
                self.end_capture(i);
            }
        }
        if self.capture.told != self.capture.sharing() {
            self.capture.told = self.capture.sharing();
            self.tell_sharing();
        }
        let ready = |s: &Session| s.due && s.wanted.as_ref().is_some_and(|w| w.ready);
        // While locked the last picture stands still.
        if self.lock.locked || !self.capture.sessions.iter().any(ready) {
            return;
        }
        let Some(backend) = self.backend.clone() else { return };
        backend.with_renderer(&mut |renderer| {
            for i in 0..self.capture.sessions.len() {
                if ready(&self.capture.sessions[i]) {
                    self.take_picture(renderer, i);
                }
            }
        });
    }

    fn take_picture(&mut self, renderer: &mut GlesRenderer, i: usize) {
        let session = &mut self.capture.sessions[i];
        session.due = false;
        let (target, pointer) = (session.target.clone(), session.pointer);
        let Some(view) = self.captured(&target) else { return };
        let size = Self::captured_size(&target, &view);
        if size != self.capture.sessions[i].size {
            let session = &mut self.capture.sessions[i];
            (session.size, session.canvas, session.due) = (size, None, true);
            let wanted = session.wanted.take();
            self.capture.describe(&self.capture.sessions[i]);
            if let Some(wanted) = wanted {
                wanted.object.failed(FailureReason::BufferConstraints);
            }
            return;
        }
        let parts = self.captured_parts(renderer, &target, view, pointer);
        let session = &mut self.capture.sessions[i];
        let drawn = (|| {
            if session.canvas.is_none() {
                let tracker = OutputDamageTracker::new(size, view.scale, Transform::Normal);
                session.canvas = Some(Canvas::new(renderer, size, tracker, false).map_err(|e| e.to_string())?);
            }
            let Some(canvas) = &mut session.canvas else { return Ok(false) };
            canvas.compose(renderer, &parts).map_err(|e| e.to_string())
        })();
        let result = match drawn {
            // Nothing new after all. The request waits until there is.
            Ok(false) => return,
            Ok(true) => {
                let buffer = session.wanted.as_ref().and_then(|w| w.buffer.clone());
                match (session.canvas.as_mut(), buffer) {
                    (Some(canvas), Some(buffer)) => hand_over(renderer, canvas, &buffer),
                    _ => Err(FailureReason::Unknown),
                }
            }
            Err(err) => {
                tracing::warn!(err, "could not take a picture to share");
                Err(FailureReason::Unknown)
            }
        };
        let Some(wanted) = session.wanted.take() else { return };
        let time = Duration::from(smithay::utils::Clock::<Monotonic>::new().now());
        let sync = match result {
            Ok(sync) => sync,
            Err(reason) => {
                // The next one starts over.
                (session.canvas, session.due) = (None, true);
                return wanted.object.failed(reason);
            }
        };
        // The graphics card may still be busy with it. Waiting here would hold up everything else.
        let object = wanted.object.clone();
        if let Some(fence) = sync.export().filter(|_| !sync.is_reached()) {
            let done = Generic::new(fence, Interest::READ, Mode::OneShot);
            let waiting = self.handle.insert_source(done, move |_, _, _| {
                announce(&object, size, time);
                Ok(PostAction::Remove)
            });
            if waiting.is_ok() {
                return;
            }
        }
        let _ = sync.wait();
        announce(&wanted.object, size, time);
    }

    fn end_capture(&mut self, i: usize) {
        let session = self.capture.sessions.remove(i);
        if let Some(wanted) = session.wanted {
            wanted.object.failed(FailureReason::Stopped);
        }
        session.object.stopped();
    }

    /// The user has had enough of being watched.
    pub fn stop_sharing(&mut self) {
        for i in (0..self.capture.sessions.len()).rev() {
            if self.capture.sessions[i].trust == Some(Trust::Portal) {
                self.end_capture(i);
            }
        }
    }

    pub fn tell_sharing(&mut self) {
        let line = format!("sharing {}", u8::from(self.capture.sharing()));
        self.tell_shell(&line);
    }

    /// Keeps the list of windows to choose from up to date.
    pub fn list_windows(&mut self) {
        let windows: Vec<Window> = self.space.elements().chain(self.desk.parked()).filter(|w| shown(w)).cloned().collect();
        for window in windows {
            // The portal passes these on a line at a time.
            let clean = |text: String| text.replace(char::is_control, " ");
            let (title, app) = (clean(title_of(&window)), clean(app_id(&window).unwrap_or_default()));
            let listed = info(&window).listed.clone();
            match listed {
                Some(entry) => {
                    if entry.title() != title || entry.app_id() != app {
                        entry.send_title(&title);
                        entry.send_app_id(&app);
                        entry.send_done();
                    }
                }
                None => info(&window).listed = Some(self.window_list.new_toplevel::<Self>(title, app)),
            }
        }
    }

    pub fn unlist_window(&mut self, window: &Window) {
        if let Some(entry) = info(window).listed.take() {
            self.window_list.remove_toplevel(&entry);
        }
    }
}

// The protocols

pub fn offer(dh: &DisplayHandle) -> ForeignToplevelListState {
    dh.create_global::<Liten, ExtOutputImageCaptureSourceManagerV1, ()>(1, ());
    dh.create_global::<Liten, ExtForeignToplevelImageCaptureSourceManagerV1, ()>(1, ());
    dh.create_global::<Liten, ExtImageCopyCaptureManagerV1, ()>(1, ());
    ForeignToplevelListState::new_with_filter::<Liten>(dh, |client| trust_of(client).is_some())
}

impl ForeignToplevelListHandler for Liten {
    fn foreign_toplevel_list_state(&mut self) -> &mut ForeignToplevelListState {
        &mut self.window_list
    }
}
smithay::delegate_foreign_toplevel_list!(Liten);

macro_rules! for_the_trusted {
    ($($manager:ty),*) => {$(
        impl GlobalDispatch<$manager, ()> for Liten {
            fn bind(_: &mut Self, _: &DisplayHandle, _: &Client, resource: New<$manager>, _: &(), init: &mut DataInit<'_, Self>) {
                init.init(resource, ());
            }

            fn can_view(client: Client, _: &()) -> bool {
                trust_of(&client).is_some()
            }
        }
    )*};
}
for_the_trusted!(ExtOutputImageCaptureSourceManagerV1, ExtForeignToplevelImageCaptureSourceManagerV1, ExtImageCopyCaptureManagerV1);

/// Nothing if it was gone before anyone took a picture of it.
type Source = Option<Target>;

impl Dispatch<ExtOutputImageCaptureSourceManagerV1, ()> for Liten {
    fn request(
        _: &mut Self, _: &Client, _: &ExtOutputImageCaptureSourceManagerV1, request: output_sources::Request, _: &(),
        _: &DisplayHandle, init: &mut DataInit<'_, Self>,
    ) {
        if let output_sources::Request::CreateSource { source, output } = request {
            init.init(source, Output::from_resource(&output).map(Target::Display));
        }
    }
}

impl Dispatch<ExtForeignToplevelImageCaptureSourceManagerV1, ()> for Liten {
    fn request(
        state: &mut Self, _: &Client, _: &ExtForeignToplevelImageCaptureSourceManagerV1, request: window_sources::Request, _: &(),
        _: &DisplayHandle, init: &mut DataInit<'_, Self>,
    ) {
        if let window_sources::Request::CreateSource { source, toplevel_handle } = request {
            let name = ForeignToplevelHandle::from_resource(&toplevel_handle).map(|h| h.identifier());
            let is = |w: &&Window| name.is_some() && info(w).listed.as_ref().map(|l| l.identifier()) == name;
            let window = state.space.elements().chain(state.desk.parked()).find(is).cloned();
            init.init(source, window.map(Target::Window));
        }
    }
}

impl Dispatch<ExtImageCaptureSourceV1, Source> for Liten {
    fn request(
        _: &mut Self, _: &Client, _: &ExtImageCaptureSourceV1, _: source::Request, _: &Source, _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
    }
}

impl Dispatch<ExtImageCopyCaptureManagerV1, ()> for Liten {
    fn request(
        state: &mut Self, client: &Client, object: &ExtImageCopyCaptureManagerV1, request: manager::Request, _: &(),
        _: &DisplayHandle, init: &mut DataInit<'_, Self>,
    ) {
        match request {
            manager::Request::CreateSession { session, source, options } => {
                let WEnum::Value(options) = options else {
                    // It has to exist even so.
                    init.init(session, ());
                    return object.post_error(manager::Error::InvalidOption, "unknown option");
                };
                let target = source.data::<Source>().cloned().flatten();
                let session = init.init(session, ());
                let view = target.as_ref().and_then(|t| state.captured(t));
                let (Some(target), Some(view)) = (target, view) else { return session.stopped() };
                let session = Session {
                    size: Self::captured_size(&target, &view),
                    object: session,
                    target,
                    pointer: options.contains(Options::PaintCursors),
                    trust: trust_of(client),
                    canvas: None,
                    wanted: None,
                    due: true,
                };
                state.capture.describe(&session);
                state.capture.sessions.push(session);
            }
            // The pointer on its own. Nobody we serve uses it, so it never comes into view.
            manager::Request::CreatePointerCursorSession { session, .. } => {
                init.init(session, AtomicBool::new(false));
            }
            _ => {}
        }
    }
}

impl Dispatch<ExtImageCopyCaptureCursorSessionV1, AtomicBool> for Liten {
    fn request(
        _: &mut Self, _: &Client, object: &ExtImageCopyCaptureCursorSessionV1, request: cursor::Request, asked: &AtomicBool,
        _: &DisplayHandle, init: &mut DataInit<'_, Self>,
    ) {
        if let cursor::Request::GetCaptureSession { session } = request {
            let session = init.init(session, ());
            if asked.swap(true, Ordering::Relaxed) {
                return object.post_error(cursor::Error::DuplicateSession, "there is one already");
            }
            session.stopped();
        }
    }
}

impl Dispatch<ExtImageCopyCaptureSessionV1, ()> for Liten {
    fn request(
        state: &mut Self, _: &Client, object: &ExtImageCopyCaptureSessionV1, request: session::Request, _: &(),
        _: &DisplayHandle, init: &mut DataInit<'_, Self>,
    ) {
        let session::Request::CreateFrame { frame } = request else { return };
        // By the book, a second request before the first is destroyed is an error. But xdg-desktop-portal-wlr
        // loses track of one whenever PipeWire pauses, and an error would end it for good. So the newer one
        // counts, and the older one hears nothing: it would take that for an answer to the newer.
        let frame = init.init(frame, ());
        let Some(session) = state.capture.sessions.iter_mut().find(|s| s.object == *object) else {
            return frame.failed(FailureReason::Stopped);
        };
        session.wanted = Some(Wanted { object: frame, buffer: None, ready: false });
    }

    fn destroyed(state: &mut Self, _: ClientId, object: &ExtImageCopyCaptureSessionV1, _: &()) {
        state.capture.sessions.retain(|s| s.object != *object);
    }
}

impl Dispatch<ExtImageCopyCaptureFrameV1, ()> for Liten {
    fn request(
        state: &mut Self, _: &Client, object: &ExtImageCopyCaptureFrameV1, request: frame::Request, _: &(), _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        let session = state.capture.sessions.iter_mut().find(|s| s.wanted.as_ref().is_some_and(|w| w.object == *object));
        // Those that were already answered have nothing left to say.
        let Some(session) = session else { return };
        let Some(wanted) = &mut session.wanted else { return };
        match request {
            frame::Request::Destroy => session.wanted = None,
            _ if wanted.ready => object.post_error(frame::Error::AlreadyCaptured, "already asked for"),
            frame::Request::AttachBuffer { buffer } => wanted.buffer = Some(buffer),
            // We always fill the whole buffer, so what is out of date in it does not matter.
            frame::Request::DamageBuffer { x, y, width, height } => {
                if x < 0 || y < 0 || width <= 0 || height <= 0 {
                    object.post_error(frame::Error::InvalidBufferDamage, "not a rectangle");
                }
            }
            frame::Request::Capture => {
                if wanted.buffer.is_none() {
                    return object.post_error(frame::Error::NoBuffer, "nowhere to put it");
                }
                wanted.ready = true;
                // Windows out of sight are not asked to draw. This one is being watched.
                if let Target::Window(window) = session.target.clone() {
                    let away = state.space.element_location(&window).is_none();
                    if let Some(output) = state.primary_output().filter(|_| away) {
                        window.send_frame(&output, state.start_time.elapsed(), Some(Duration::ZERO), |_, _| Some(output.clone()));
                    }
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_very_same_file_will_do() {
        let dir = std::env::temp_dir().join(format!("liten-trust-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (real, copy) = (dir.join("a"), dir.join("b"));
        std::fs::write(&real, "x").unwrap();
        std::fs::copy(&real, &copy).unwrap();
        assert!(same_file(&real, &real));
        assert!(!same_file(&copy, &real));
        assert!(!same_file(&real, &dir.join("missing")));
        assert!(!same_file(&dir.join("missing"), &dir.join("missing")));
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Memory made the way the portal makes it, on every card there is.
    #[test]
    #[ignore = "needs a graphics card"]
    fn pictures_stay_on_the_card() {
        use smithay::{
            backend::{
                allocator::{dmabuf::AsDmabuf, gbm::{GbmAllocator, GbmBufferFlags, GbmDevice}, Allocator},
                egl::{EGLContext, EGLDisplay},
                renderer::{element::{solid::SolidColorRenderElement, Id, Kind}, ExportMem},
            },
            utils::DeviceFd,
        };
        let nodes = std::fs::read_dir("/dev/dri").unwrap().flatten().map(|e| e.path());
        for node in nodes.filter(|p| p.to_string_lossy().contains("renderD")) {
            let file = std::fs::File::options().read(true).write(true).open(&node).unwrap();
            let gbm = GbmDevice::new(DeviceFd::from(std::os::fd::OwnedFd::from(file))).unwrap();
            let display = unsafe { EGLDisplay::new(gbm.clone()).unwrap() };
            let mut renderer = unsafe { GlesRenderer::new(EGLContext::new(&display).unwrap()).unwrap() };
            let renderer = &mut renderer;
            let size = Size::from((70, 34));
            let mut canvas = Canvas::new(renderer, size, OutputDamageTracker::new(size, 1.0, Transform::Normal), false).unwrap();
            let red = Rectangle::new((0, 0).into(), (20, 10).into());
            let red = SolidColorRenderElement::new(Id::new(), red, 0, [1.0, 0.0, 0.0, 1.0], Kind::Unspecified);
            assert!(canvas.compose(renderer, &[red]).unwrap());

            let mut capture = Capture::default();
            capture.use_card(0, renderer);
            let formats = capture.card.unwrap().1;
            assert!(!formats.is_empty(), "{}: nothing to share pictures through", node.display());
            for (code, modifiers) in formats {
                let code = Fourcc::try_from(code).unwrap();
                let modifiers: Vec<Modifier> = modifiers.chunks(8).map(|m| u64::from_ne_bytes(m.try_into().unwrap()).into()).collect();
                let mut allocator = GbmAllocator::new(gbm.clone(), GbmBufferFlags::RENDERING);
                let buffer = allocator.create_buffer(70, 34, code, &modifiers).unwrap();
                let mut memory = buffer.export().unwrap();
                hand_over_on_card(renderer, &canvas, &memory).unwrap().unwrap().wait().unwrap();
                let target = renderer.bind(&mut memory).unwrap();
                let mapping = renderer.copy_framebuffer(&target, Rectangle::from_size((70, 34).into()), Fourcc::Abgr8888).unwrap();
                let data = renderer.map_texture(&mapping).unwrap();
                let at = |x: usize, y: usize| &data[(y * 70 + x) * 4..][..3];
                assert_eq!((at(3, 3), at(19, 9)), (&[255, 0, 0][..], &[255, 0, 0][..]), "{} {code}", node.display());
                assert_ne!(at(20, 3), [255, 0, 0], "{} {code}", node.display());
                assert_ne!(at(3, 30), [255, 0, 0], "{} {code} is upside down", node.display());
                // One made for another size is turned down.
                let other = allocator.create_buffer(64, 34, code, &modifiers).unwrap().export().unwrap();
                assert!(hand_over_on_card(renderer, &canvas, &other).unwrap().is_err());
            }
        }
    }

    #[test]
    fn strangers_get_nothing() {
        // Both ends are this test, which is neither the portal nor the picker.
        let (a, _b) = UnixStream::pair().unwrap();
        assert_eq!(trust(&a), None);
    }
}

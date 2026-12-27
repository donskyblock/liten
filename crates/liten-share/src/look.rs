//! Takes one small picture of every display and window to choose from.

use std::{
    collections::HashMap,
    fs::File,
    os::{fd::AsFd, unix::fs::FileExt},
};

use liten_win::Sender;
use tiny_skia::Pixmap;
use wayland_client::{
    globals::{registry_queue_init, GlobalListContents},
    protocol::{
        wl_buffer::{self, WlBuffer},
        wl_output::{self, WlOutput},
        wl_registry::{self, WlRegistry},
        wl_shm::{self, WlShm},
        wl_shm_pool::{self, WlShmPool},
    },
    Connection, Dispatch, Proxy, QueueHandle,
};
use wayland_protocols::ext::{
    foreign_toplevel_list::v1::client::{
        ext_foreign_toplevel_handle_v1::{self as handle, ExtForeignToplevelHandleV1},
        ext_foreign_toplevel_list_v1::{self as list, ExtForeignToplevelListV1},
    },
    image_capture_source::v1::client::{
        ext_foreign_toplevel_image_capture_source_manager_v1::{self as windows, ExtForeignToplevelImageCaptureSourceManagerV1},
        ext_image_capture_source_v1::{self as source, ExtImageCaptureSourceV1},
        ext_output_image_capture_source_manager_v1::{self as outputs, ExtOutputImageCaptureSourceManagerV1},
    },
    image_copy_capture::v1::client::{
        ext_image_copy_capture_frame_v1::{self as frame, ExtImageCopyCaptureFrameV1},
        ext_image_copy_capture_manager_v1::{self as manager, ExtImageCopyCaptureManagerV1, Options},
        ext_image_copy_capture_session_v1::{self as session, ExtImageCopyCaptureSessionV1},
    },
};

/// The name of a display or the identifier of a window, with what it looks like.
pub type Seen = (String, Pixmap);

/// Longest side of a picture. Twice what is shown, for displays with small pixels.
const SIZE: u32 = 440;

struct Shot {
    name: String,
    size: (u32, u32),
    memory: Option<File>,
}

struct Looker {
    out: Sender<Seen>,
    shm: WlShm,
    names: HashMap<u32, String>,
    windows: Vec<(ExtForeignToplevelHandleV1, String)>,
    shots: Vec<Shot>,
    /// How many are still to come.
    left: usize,
}

/// Runs until every picture is taken.
pub fn look(wanted: Vec<String>, out: Sender<Seen>) -> Result<(), Box<dyn std::error::Error>> {
    let conn = Connection::connect_to_env()?;
    let (globals, mut queue) = registry_queue_init::<Looker>(&conn)?;
    let qh = queue.handle();
    let shm: WlShm = globals.bind(&qh, 1..=1, ())?;
    let capture: ExtImageCopyCaptureManagerV1 = globals.bind(&qh, 1..=1, ())?;
    let of_output: ExtOutputImageCaptureSourceManagerV1 = globals.bind(&qh, 1..=1, ())?;
    let of_window: ExtForeignToplevelImageCaptureSourceManagerV1 = globals.bind(&qh, 1..=1, ())?;
    let _list: ExtForeignToplevelListV1 = globals.bind(&qh, 1..=1, ())?;
    let mut displays = Vec::new();
    for global in globals.contents().clone_list().into_iter().filter(|g| g.interface == WlOutput::interface().name && g.version >= 4) {
        displays.push((global.name, globals.registry().bind::<WlOutput, _, _>(global.name, 4, &qh, global.name)));
    }
    let mut looker = Looker { out, shm, names: HashMap::new(), windows: Vec::new(), shots: Vec::new(), left: 0 };
    queue.roundtrip(&mut looker)?;

    let mut sources = Vec::new();
    for (global, output) in &displays {
        if let Some(name) = looker.names.get(global) {
            sources.push((name.clone(), of_output.create_source(output, &qh, ())));
        }
    }
    for (window, id) in &looker.windows {
        sources.push((id.clone(), of_window.create_source(window, &qh, ())));
    }
    for (name, source) in sources.into_iter().filter(|(name, _)| wanted.contains(name)) {
        capture.create_session(&source, Options::empty(), &qh, looker.shots.len());
        looker.shots.push(Shot { name, size: (0, 0), memory: None });
        looker.left += 1;
    }
    while looker.left > 0 {
        queue.blocking_dispatch(&mut looker)?;
    }
    Ok(())
}

/// Averages blocks of pixels, from what screens call XRGB to RGBA. Skipping pixels would leave
/// text in shreds.
fn reduce(data: &[u8], (w, h): (u32, u32)) -> Option<Pixmap> {
    let step = (w.max(h).div_ceil(SIZE)).max(1);
    let (width, height) = ((w / step).max(1), (h / step).max(1));
    let mut out = Pixmap::new(width, height)?;
    for (i, to) in out.data_mut().chunks_exact_mut(4).enumerate() {
        let (x, y) = (i as u32 % width * step, i as u32 / width * step);
        let (mut sum, mut count) = ([0u32; 3], 0);
        for row in y..(y + step).min(h) {
            for column in x..(x + step).min(w) {
                let at = ((row * w + column) * 4) as usize;
                let from = data.get(at..at + 3)?;
                sum.iter_mut().zip(from.iter().rev()).for_each(|(s, c)| *s += u32::from(*c));
                count += 1;
            }
        }
        to.copy_from_slice(&[(sum[0] / count) as u8, (sum[1] / count) as u8, (sum[2] / count) as u8, 255]);
    }
    Some(out)
}

impl Looker {
    /// Asks for the picture once its size is known.
    fn ask(&mut self, session: &ExtImageCopyCaptureSessionV1, i: usize, qh: &QueueHandle<Self>) -> Option<()> {
        let shot = &mut self.shots[i];
        let (w, h) = (shot.size.0 as i32, shot.size.1 as i32);
        let length = w.checked_mul(h)?.checked_mul(4).filter(|l| *l > 0)?;
        let memory = File::from(rustix::fs::memfd_create("liten-share", rustix::fs::MemfdFlags::CLOEXEC).ok()?);
        memory.set_len(length as u64).ok()?;
        let pool = self.shm.create_pool(memory.as_fd(), length, qh, ());
        let buffer = pool.create_buffer(0, w, h, w * 4, wl_shm::Format::Xrgb8888, qh, ());
        pool.destroy();
        let frame = session.create_frame(qh, i);
        frame.attach_buffer(&buffer);
        frame.damage_buffer(0, 0, w, h);
        frame.capture();
        shot.memory = Some(memory);
        Some(())
    }

    fn done(&mut self, i: usize) {
        self.left = self.left.saturating_sub(1);
        let shot = &mut self.shots[i];
        let Some(memory) = shot.memory.take() else { return };
        let mut data = vec![0; shot.size.0 as usize * shot.size.1 as usize * 4];
        if memory.read_exact_at(&mut data, 0).is_ok() {
            if let Some(picture) = reduce(&data, shot.size) {
                let _ = self.out.send((shot.name.clone(), picture));
            }
        }
    }
}

impl Dispatch<WlRegistry, GlobalListContents> for Looker {
    fn event(_: &mut Self, _: &WlRegistry, _: wl_registry::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {}
}

impl Dispatch<WlOutput, u32> for Looker {
    fn event(state: &mut Self, _: &WlOutput, event: wl_output::Event, global: &u32, _: &Connection, _: &QueueHandle<Self>) {
        if let wl_output::Event::Name { name } = event {
            state.names.insert(*global, name);
        }
    }
}

impl Dispatch<ExtForeignToplevelListV1, ()> for Looker {
    fn event(state: &mut Self, _: &ExtForeignToplevelListV1, event: list::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let list::Event::Toplevel { toplevel } = event {
            state.windows.push((toplevel, String::new()));
        }
    }

    wayland_client::event_created_child!(Looker, ExtForeignToplevelListV1, [
        list::EVT_TOPLEVEL_OPCODE => (ExtForeignToplevelHandleV1, ()),
    ]);
}

impl Dispatch<ExtForeignToplevelHandleV1, ()> for Looker {
    fn event(state: &mut Self, window: &ExtForeignToplevelHandleV1, event: handle::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let handle::Event::Identifier { identifier } = event {
            state.windows.iter_mut().filter(|(w, _)| w == window).for_each(|(_, id)| *id = identifier.clone());
        }
    }
}

impl Dispatch<ExtImageCopyCaptureSessionV1, usize> for Looker {
    fn event(state: &mut Self, session: &ExtImageCopyCaptureSessionV1, event: session::Event, i: &usize, _: &Connection, qh: &QueueHandle<Self>) {
        match event {
            session::Event::BufferSize { width, height } => state.shots[*i].size = (width, height),
            // Only once: what changes its size at this very moment goes without a picture.
            session::Event::Done if state.shots[*i].memory.is_none() => {
                if state.ask(session, *i, qh).is_none() {
                    state.left = state.left.saturating_sub(1);
                }
            }
            session::Event::Stopped if state.shots[*i].memory.is_none() => state.left = state.left.saturating_sub(1),
            _ => {}
        }
    }
}

impl Dispatch<ExtImageCopyCaptureFrameV1, usize> for Looker {
    fn event(state: &mut Self, frame: &ExtImageCopyCaptureFrameV1, event: frame::Event, i: &usize, _: &Connection, _: &QueueHandle<Self>) {
        match event {
            frame::Event::Ready => state.done(*i),
            frame::Event::Failed { .. } => state.left = state.left.saturating_sub(1),
            _ => return,
        }
        frame.destroy();
    }
}

macro_rules! silent {
    ($($object:ty: $event:ty),*) => {$(
        impl Dispatch<$object, ()> for Looker {
            fn event(_: &mut Self, _: &$object, _: $event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
        }
    )*};
}
silent!(
    WlShm: wl_shm::Event, WlShmPool: wl_shm_pool::Event, WlBuffer: wl_buffer::Event,
    ExtImageCopyCaptureManagerV1: manager::Event, ExtImageCaptureSourceV1: source::Event,
    ExtOutputImageCaptureSourceManagerV1: outputs::Event, ExtForeignToplevelImageCaptureSourceManagerV1: windows::Event
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_get_smaller_and_keep_their_colours() {
        let (w, h) = (1000, 500);
        let data: Vec<u8> = (0..w * h).flat_map(|i| if i % w < w / 2 { [10, 20, 30, 0] } else { [200, 100, 50, 0] }).collect();
        let out = reduce(&data, (w, h)).unwrap();
        assert!(out.width() <= SIZE && out.width() > SIZE / 2);
        assert_eq!(&out.data()[..4], [30, 20, 10, 255]);
        assert_eq!(&out.data()[out.data().len() - 4..], [50, 100, 200, 255]);
        assert!(reduce(&data[..100], (w, h)).is_none());
        assert_eq!(reduce(&[1, 2, 3, 4], (1, 1)).unwrap().data(), [3, 2, 1, 255]);
    }
}

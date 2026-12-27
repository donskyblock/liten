//! Small pictures of files, made on background threads and kept on disk between runs.

use std::{
    collections::HashMap,
    hash::{Hash, Hasher},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, Condvar, Mutex},
    time::SystemTime,
};

use liten_draw::{config, shrink, wallpaper::{is_picture, load_image}};
use liten_win::Sender;
use tiny_skia::Pixmap;

use crate::{kinds::Kind, Message};

const SIZE: u32 = 256;

type Queue = Arc<(Mutex<Vec<(PathBuf, SystemTime)>>, Condvar)>;

struct Entry {
    time: SystemTime,
    /// `None` while it is being made, or if the file could not be read.
    full: Option<Pixmap>,
    /// Scaled to the icon size in use.
    sized: Option<(u32, Pixmap)>,
}

pub struct Thumbs {
    queue: Queue,
    entries: HashMap<PathBuf, Entry>,
}

fn wanted(path: &Path) -> bool {
    is_picture(path) || matches!(Kind::of(&path.to_string_lossy()), Kind::Pdf | Kind::Video)
}

fn cache_file(path: &Path, time: SystemTime) -> PathBuf {
    let mut hasher = std::hash::DefaultHasher::new();
    (path, time).hash(&mut hasher);
    config::cache_dir().join("thumbs").join(format!("{:016x}.png", hasher.finish()))
}

/// Tools read untrusted files here, so they get a time limit.
fn external(path: &Path, out: &Path) -> Option<Pixmap> {
    let size = SIZE.to_string();
    let mut command = Command::new("timeout");
    match Kind::of(&path.to_string_lossy()) {
        // pdftoppm adds ".png" itself.
        Kind::Pdf => command.args(["10", "pdftoppm", "-png", "-singlefile", "-scale-to", &size]).arg(path).arg(out.with_extension("")),
        _ => command.args(["10", "ffmpegthumbnailer", "-s", &size, "-i"]).arg(path).arg("-o").arg(out),
    };
    let ok = command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success());
    ok.then(|| load_image(out, SIZE)).flatten()
}

fn make(path: &Path, time: SystemTime) -> Option<Pixmap> {
    let file = cache_file(path, time);
    if let Some(done) = load_image(&file, SIZE) {
        return Some(done);
    }
    std::fs::create_dir_all(file.parent()?).ok()?;
    if !is_picture(path) {
        return external(path, &file);
    }
    let small = load_image(path, SIZE)?;
    let _ = small.save_png(&file);
    Some(small)
}

/// Drops the oldest files once the cache gets large.
fn prune() {
    let files = std::fs::read_dir(config::cache_dir().join("thumbs")).into_iter().flatten().flatten();
    let mut files: Vec<_> = files.filter_map(|f| Some((f.metadata().ok()?.modified().ok()?, f.path()))).collect();
    if files.len() > 3000 {
        files.sort();
        for (_, path) in &files[..files.len() - 2000] {
            let _ = std::fs::remove_file(path);
        }
    }
}

impl Thumbs {
    pub fn new(sender: Sender<Message>) -> Self {
        let queue = Queue::default();
        std::thread::spawn(prune);
        for _ in 0..std::thread::available_parallelism().map_or(1, |n| (n.get() / 2).clamp(1, 4)) {
            let (queue, sender) = (queue.clone(), sender.clone());
            std::thread::spawn(move || loop {
                let (path, time) = {
                    let Ok(mut list) = queue.0.lock() else { return };
                    loop {
                        // Newest first: that is what is on screen now.
                        if let Some(next) = list.pop() {
                            break next;
                        }
                        list = match queue.1.wait(list) {
                            Ok(list) => list,
                            Err(_) => return,
                        };
                    }
                };
                // A decoder that panics on a broken file must not take the thread with it.
                let made = std::panic::catch_unwind(|| make(&path, time)).ok().flatten();
                if sender.send(Message::Thumb(path, time, made)).is_err() {
                    return;
                }
            });
        }
        Thumbs { queue, entries: HashMap::new() }
    }

    /// Forgets requests for a folder that is no longer shown.
    pub fn cancel(&mut self) {
        if let Ok(mut list) = self.queue.0.lock() {
            for (path, _) in list.drain(..) {
                self.entries.remove(&path);
            }
        }
        if self.entries.len() > 800 {
            self.entries.clear();
        }
    }

    pub fn finished(&mut self, path: PathBuf, time: SystemTime, made: Option<Pixmap>) {
        self.entries.insert(path, Entry { time, full: made, sized: None });
    }

    /// The thumbnail scaled to `size`, or `None` for now while it is made in the background.
    pub fn get(&mut self, path: &Path, time: SystemTime, size: u32) -> Option<&Pixmap> {
        if !wanted(path) {
            return None;
        }
        if self.entries.get(path).is_none_or(|e| e.time != time) {
            self.entries.insert(path.into(), Entry { time, full: None, sized: None });
            if let Ok(mut list) = self.queue.0.lock() {
                list.push((path.into(), time));
                self.queue.1.notify_one();
            }
            return None;
        }
        let entry = self.entries.get_mut(path)?;
        let full = entry.full.as_ref()?;
        if entry.sized.as_ref().is_none_or(|s| s.0 != size) {
            entry.sized = Some((size, shrink(full, size)?));
        }
        entry.sized.as_ref().map(|s| &s.1)
    }
}

//! Liten Image Viewer. Pictures are read in the background, and the next one ahead of time.

use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{mpsc, Arc, Mutex},
    time::{Duration, Instant},
};

use liten_draw::{
    icon, round_rect, shrink,
    wallpaper::{self, is_picture, load_image},
    Text, Weight,
};
use liten_win::{
    channel,
    widgets::{Answer, Dialog, Item, Menu, Picked, Style, Toast},
    Button, CursorIcon, KeyEvent, Keysym, Modifiers, Sheet, Pointer, Rect, Sender,
};
use tiny_skia::{FilterQuality, Pixmap, PixmapPaint, Transform};

/// Dark in every theme, so that colours can be judged.
const BACK: [u8; 4] = [16, 16, 20, 255];
const SLIDE: Duration = Duration::from_secs(4);

#[derive(Clone, Copy, PartialEq, Debug)]
enum Act {
    Previous,
    Next,
    In,
    Out,
    Fit,
    Actual,
    Rotate,
    Slides,
    Full,
    Wallpaper,
    Copy,
    Open,
    Trash,
}

struct Loaded(PathBuf, Option<Pixmap>);

struct Viewer {
    text: Text,
    files: Vec<PathBuf>,
    index: usize,
    /// Pictures near the current one. None means it could not be read.
    ready: HashMap<PathBuf, Option<Pixmap>>,
    ask: mpsc::Sender<PathBuf>,
    asked: Vec<PathBuf>,
    /// The current picture shrunk to this many pixels, since shrinking on every frame is slow.
    small: Option<(PathBuf, u32, Pixmap)>,
    /// None fits the picture to the window.
    zoom: Option<f32>,
    /// The picture's middle, away from the window's.
    pan: (f32, f32),
    turns: u32,
    window: (f32, f32),
    full: bool,
    slides: Option<Instant>,
    drag: Option<(f32, f32)>,
    moved: Instant,
    controls: bool,
    pointer: (f32, f32),
    hot: Vec<(Rect, Act)>,
    hover: Option<Act>,
    menu: Option<Menu<Act>>,
    dialog: Option<Dialog<Act>>,
    toast: Option<Toast>,
    closed: bool,
}

impl Viewer {
    fn path(&self) -> Option<&PathBuf> {
        self.files.get(self.index)
    }

    fn picture(&self) -> Option<&Pixmap> {
        self.ready.get(self.path()?)?.as_ref()
    }

    /// Asks for the current picture and its neighbours, and forgets the ones further away.
    fn request(&mut self) {
        let n = self.files.len();
        if n == 0 {
            return;
        }
        let near: Vec<PathBuf> = [0, 1, n - 1].iter().map(|d| self.files[(self.index + d) % n].clone()).collect();
        self.ready.retain(|p, _| near.contains(p));
        self.asked.retain(|p| near.contains(p));
        for path in near {
            if !self.ready.contains_key(&path) && !self.asked.contains(&path) {
                self.asked.push(path.clone());
                let _ = self.ask.send(path);
            }
        }
    }

    fn step(&mut self, by: isize) {
        if self.files.is_empty() {
            return;
        }
        self.index = (self.index as isize + by).rem_euclid(self.files.len() as isize) as usize;
        (self.zoom, self.pan, self.turns) = (None, (0.0, 0.0), 0);
        if self.slides.is_some() {
            self.slides = Some(Instant::now());
        }
        self.request();
    }

    /// The picture's size as it is turned.
    fn size(&self) -> Option<(f32, f32)> {
        let img = self.picture()?;
        let (w, h) = (img.width() as f32, img.height() as f32);
        Some(if self.turns % 2 == 1 { (h, w) } else { (w, h) })
    }

    fn fitting(&self) -> f32 {
        // Small pictures are left at their own size.
        self.size().map_or(1.0, |(w, h)| (self.window.0 / w).min(self.window.1 / h).min(1.0))
    }

    fn scale(&self) -> f32 {
        self.zoom.unwrap_or_else(|| self.fitting())
    }

    /// Zooms while keeping what is under (x, y) in its place.
    fn zoom_at(&mut self, scale: f32, x: f32, y: f32) {
        let old = self.scale();
        let new = scale.clamp(self.fitting().min(0.05), 32.0);
        let (dx, dy) = (x - self.window.0 / 2.0, y - self.window.1 / 2.0);
        let keep = |pan: f32, d: f32| d - (d - pan) * new / old;
        self.pan = (keep(self.pan.0, dx), keep(self.pan.1, dy));
        self.zoom = if (new - self.fitting()).abs() < 0.001 { None } else { Some(new) };
        self.hold();
    }

    /// Stops the picture from being dragged out of the window.
    fn hold(&mut self) {
        let Some((w, h)) = self.size() else { return };
        let s = self.scale();
        let limit = |size: f32, room: f32| ((size * s - room) / 2.0).max(0.0);
        let (x, y) = (limit(w, self.window.0), limit(h, self.window.1));
        self.pan = (self.pan.0.clamp(-x, x), self.pan.1.clamp(-y, y));
    }

    fn say(&mut self, text: impl Into<String>, error: bool) {
        self.toast = Some(Toast::new(text, error));
    }

    fn act(&mut self, act: Act) {
        let middle = (self.window.0 / 2.0, self.window.1 / 2.0);
        match act {
            Act::Previous => self.step(-1),
            Act::Next => self.step(1),
            Act::In => self.zoom_at(self.scale() * 1.25, middle.0, middle.1),
            Act::Out => self.zoom_at(self.scale() / 1.25, middle.0, middle.1),
            Act::Fit => (self.zoom, self.pan) = (None, (0.0, 0.0)),
            Act::Actual => self.zoom_at(1.0, middle.0, middle.1),
            Act::Rotate => {
                self.turns = (self.turns + 1) % 4;
                self.pan = (0.0, 0.0);
            }
            Act::Slides => {
                self.slides = if self.slides.is_some() { None } else { Some(Instant::now()) };
                self.full = self.slides.is_some();
            }
            Act::Full => {
                self.full = !self.full;
                self.slides = None;
            }
            Act::Wallpaper => {
                let Some(path) = self.path().cloned() else { return };
                match wallpaper::choose(&path) {
                    Ok(_) => self.say("This is now your wallpaper", false),
                    Err(err) => self.say(format!("Could not use it: {err}"), true),
                }
            }
            Act::Copy => {
                let Some(path) = self.path().cloned() else { return };
                match fs::read(&path) {
                    // Other programs understand PNG best, so convert everything to that.
                    Ok(data) if data.starts_with(b"\x89PNG") => liten_win::copy_as("image/png", data),
                    Ok(_) => match self.picture().and_then(|p| p.encode_png().ok()) {
                        Some(data) => liten_win::copy_as("image/png", data),
                        None => return,
                    },
                    Err(err) => return self.say(err.to_string(), true),
                }
                self.say("Copied", false);
            }
            Act::Open => {
                if let Some(folder) = self.path().and_then(|p| p.parent()) {
                    let _ = liten_win::spawn(Command::new(liten_draw::config::sibling("liten-files")).arg(folder));
                }
            }
            Act::Trash => {
                if let Some(path) = self.path() {
                    let name = path.file_name().unwrap_or_default().to_string_lossy();
                    self.dialog = Some(Dialog::new("Move to Trash?", format!("“{name}” can be brought back from the Trash later."), Act::Trash, "Move to Trash", Style::Danger));
                }
            }
        }
    }

    fn trash(&mut self) {
        let Some(path) = self.path().cloned() else { return };
        let done = Command::new("gio").arg("trash").arg("--").arg(&path).stdin(Stdio::null()).output();
        match done {
            Ok(out) if out.status.success() => {
                self.files.remove(self.index);
                self.index = self.index.min(self.files.len().saturating_sub(1));
                self.step(0);
                self.say("Moved to Trash", false);
            }
            Ok(out) => self.say(String::from_utf8_lossy(&out.stderr).trim().to_string(), true),
            Err(err) => self.say(format!("Could not move it: {err}"), true),
        }
    }

    fn open_menu(&mut self, x: f32, y: f32) {
        let some = self.picture().is_some();
        let items = vec![
            Item::new(Act::Copy, "copy", "Copy picture", "Ctrl+C").when(some),
            Item::new(Act::Wallpaper, "desktop", "Use as wallpaper", "W").when(some),
            Item::new(Act::Open, "folder", "Show folder", "").when(!self.files.is_empty()),
            Item::line(),
            Item::new(Act::Actual, "expand", "Actual size", "1").when(some),
            Item::new(Act::Rotate, "rotate", "Rotate", "R").when(some),
            Item::new(Act::Slides, "play", "Slide show", "S").when(self.files.len() > 1),
            Item::new(Act::Full, "window", if self.full { "Leave full screen" } else { "Full screen" }, "F"),
            Item::line(),
            Item::new(Act::Trash, "trash", "Move to Trash", "Del").when(!self.files.is_empty()).danger(),
        ];
        self.menu = Some(Menu::new(&self.text, items, x, y, self.window));
    }

    fn paint_picture(&mut self, p: &mut Sheet) -> bool {
        let Some(path) = self.path().cloned() else { return false };
        let scale = self.scale();
        let Some(img) = self.ready.get(&path).and_then(|i| i.as_ref()) else { return false };
        let (w, h) = (img.width() as f32, img.height() as f32);
        // Bilinear filtering alone skips pixels when shrinking by a lot.
        let want = (w.max(h) * scale).ceil() as u32;
        if scale < 0.75 && self.small.as_ref().is_none_or(|s| s.0 != path || s.1 != want) {
            self.small = shrink(img, want).map(|s| (path.clone(), want, s));
        }
        let (source, scale) = match &self.small {
            Some((of, size, small)) if scale < 0.75 && *of == path && *size == want => (small, w * scale / small.width() as f32),
            _ => (img, scale),
        };
        let (w, h) = (source.width() as f32, source.height() as f32);
        let (x, y) = (self.window.0 / 2.0 + self.pan.0, self.window.1 / 2.0 + self.pan.1);
        let mut t = Transform::from_translate(-w / 2.0, -h / 2.0).post_scale(scale, scale).post_rotate(self.turns as f32 * 90.0).post_translate(x, y);
        // Half a pixel off would blur everything.
        if self.turns == 0 {
            (t.tx, t.ty) = (t.tx.round(), t.ty.round());
        }
        // Show the actual pixels when looking closely.
        let quality = if scale >= 3.0 { FilterQuality::Nearest } else { FilterQuality::Bilinear };
        p.image(source, &PixmapPaint { quality, ..Default::default() }, t);
        true
    }

    fn paint_controls(&mut self, p: &mut Sheet) {
        let (w, h) = self.window;
        let white = [240, 240, 246, 255];
        let name = self.path().and_then(|f| f.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let size = self.picture().map(|i| format!("{} × {}", i.width(), i.height())).unwrap_or_default();
        let label = format!("{name}     {size}     {} of {}", self.index + 1, self.files.len());
        let label = self.text.fit(&label, 12.5, w - 60.0);
        let lw = self.text.width(&label, 12.5) + 28.0;
        round_rect(p, (w - lw) / 2.0, 12.0, lw, 30.0, 15.0, [20, 20, 26, 205]);
        self.text.centre(p, &label, w / 2.0, 27.0, 12.5, white, Weight::Regular);

        let tools = [
            ("left", Act::Previous),
            ("right", Act::Next),
            ("zoom-out", Act::Out),
            ("", Act::Fit),
            ("zoom-in", Act::In),
            ("rotate", Act::Rotate),
            (if self.slides.is_some() { "pause" } else { "play" }, Act::Slides),
            ("desktop", Act::Wallpaper),
            ("expand", Act::Full),
            ("trash", Act::Trash),
        ];
        let width = tools.len() as f32 * 38.0 + 30.0;
        let bar = Rect::new(((w - width) / 2.0).round(), h - 58.0, width, 44.0);
        bar.fill(p, 22.0, [20, 20, 26, 215]);
        bar.outline(p, 22.0, 1.0, [255, 255, 255, 26]);
        let mut x = bar.x + 8.0;
        for (name, act) in tools {
            let r = Rect::new(x, bar.y + 4.0, if act == Act::Fit { 52.0 } else { 36.0 }, 36.0);
            x = r.right() + 2.0;
            if self.hover == Some(act) {
                r.fill(p, 18.0, [255, 255, 255, 34]);
            }
            if act == Act::Fit {
                let percent = format!("{:.0}%", self.scale() * 100.0);
                self.text.centre(p, &percent, r.mid().0, r.mid().1, 12.5, white, Weight::Regular);
            } else {
                icon(p, name, r.mid().0, r.mid().1, 18.0, white);
            }
            self.hot.push((r, act));
        }
    }
}

impl liten_win::App for Viewer {
    type Message = Loaded;

    fn draw(&mut self, p: &mut Sheet) {
        self.window = (p.width(), p.height());
        self.hold();
        self.hot.clear();
        liten_draw::clear(p, BACK);
        if !self.paint_picture(p) {
            let (w, h) = self.window;
            let (name, line) = match self.path() {
                None => ("image", "No pictures here"),
                Some(path) if self.ready.contains_key(path) => ("warning", "This picture cannot be shown"),
                _ => ("", "Loading…"),
            };
            icon(p, name, w / 2.0, h / 2.0 - 30.0, 52.0, [150, 150, 165, 255]);
            self.text.centre(p, line, w / 2.0, h / 2.0 + 18.0, 14.0, [180, 180, 195, 255], Weight::Regular);
        }
        if self.controls && !self.files.is_empty() {
            self.paint_controls(p);
        }
        if let Some(menu) = &self.menu {
            menu.draw(p, &self.text);
        }
        if let Some(dialog) = &mut self.dialog {
            dialog.draw(p, &self.text);
        }
        if let Some(toast) = &self.toast {
            toast.draw(p, &self.text, self.window.0 / 2.0, self.window.1 - 72.0);
        }
    }

    fn message(&mut self, Loaded(path, picture): Loaded) {
        self.asked.retain(|p| *p != path);
        self.ready.insert(path, picture);
    }

    fn key(&mut self, key: &KeyEvent, mods: Modifiers) {
        if let Some(mut dialog) = self.dialog.take() {
            match dialog.key(key, mods) {
                Answer::Open(_) => self.dialog = Some(dialog),
                Answer::Given(..) => self.trash(),
                Answer::Cancelled => {}
            }
            return;
        }
        if let Some(menu) = &mut self.menu {
            match menu.key(key) {
                Picked::Open(_) => {}
                Picked::Closed => self.menu = None,
                Picked::Action(act) => {
                    self.menu = None;
                    self.act(act);
                }
            }
            return;
        }
        let pannable = self.scale() > self.fitting() + 0.001;
        let push = |v: &mut Self, x: f32, y: f32| {
            v.pan = (v.pan.0 + x, v.pan.1 + y);
            v.hold();
        };
        match key.keysym {
            Keysym::Left if pannable && !mods.ctrl => push(self, 80.0, 0.0),
            Keysym::Right if pannable && !mods.ctrl => push(self, -80.0, 0.0),
            Keysym::Up if pannable => push(self, 0.0, 80.0),
            Keysym::Down if pannable => push(self, 0.0, -80.0),
            Keysym::Left | Keysym::Up | Keysym::Page_Up | Keysym::BackSpace => self.act(Act::Previous),
            Keysym::Right | Keysym::Down | Keysym::Page_Down | Keysym::space => self.act(Act::Next),
            Keysym::Home => self.step(-(self.index as isize)),
            Keysym::End => self.step(self.files.len() as isize - 1 - self.index as isize),
            Keysym::plus | Keysym::equal | Keysym::KP_Add => self.act(Act::In),
            Keysym::minus | Keysym::KP_Subtract => self.act(Act::Out),
            Keysym::_0 | Keysym::KP_0 => self.act(Act::Fit),
            Keysym::_1 | Keysym::KP_1 => self.act(Act::Actual),
            Keysym::r => self.act(Act::Rotate),
            Keysym::s => self.act(Act::Slides),
            Keysym::f | Keysym::F11 => self.act(Act::Full),
            Keysym::w if mods.ctrl => self.closed = true,
            Keysym::w => self.act(Act::Wallpaper),
            Keysym::c if mods.ctrl => self.act(Act::Copy),
            Keysym::Delete => self.act(Act::Trash),
            Keysym::Escape if self.full => (self.full, self.slides) = (false, None),
            Keysym::Escape => self.closed = true,
            _ => {}
        }
    }

    fn pointer(&mut self, event: Pointer, mods: Modifiers) -> bool {
        if let Some(mut dialog) = self.dialog.take() {
            let answer = match event {
                Pointer::Move { x, y, held } => Answer::Open(dialog.moved(&self.text, x, y, held)),
                Pointer::Press { x, y, clicks, .. } => dialog.press(&self.text, x, y, clicks),
                _ => Answer::Open(false),
            };
            match answer {
                Answer::Open(dirty) => {
                    self.dialog = Some(dialog);
                    return dirty;
                }
                Answer::Given(..) => self.trash(),
                Answer::Cancelled => {}
            }
            return true;
        }
        if let Some(menu) = &mut self.menu {
            match event {
                Pointer::Move { x, y, .. } => return menu.moved(x, y),
                Pointer::Press { x, y, .. } => match menu.press(x, y) {
                    Picked::Open(dirty) => return dirty,
                    Picked::Closed => self.menu = None,
                    Picked::Action(act) => {
                        self.menu = None;
                        self.act(act);
                    }
                },
                _ => return false,
            }
            return true;
        }
        match event {
            Pointer::Scroll { x, y, dy, dx } => {
                if mods.shift {
                    self.step(if dx + dy > 0.0 { 1 } else { -1 });
                } else {
                    // Follows the amount, so that touchpads zoom smoothly.
                    self.zoom_at(self.scale() * (-dy / 340.0).exp(), x, y);
                }
                true
            }
            Pointer::Press { x, y, button, clicks } => {
                match button {
                    Button::Left => {
                        if let Some((_, act)) = self.hot.iter().find(|(r, _)| r.has(x, y)) {
                            self.act(*act);
                        } else if clicks == 2 {
                            if self.zoom.is_some() { self.act(Act::Fit) } else { self.zoom_at(1.0f32.max(self.fitting() * 2.0), x, y) }
                        } else {
                            self.drag = Some((x, y));
                        }
                    }
                    Button::Right => self.open_menu(x, y),
                    Button::Back => self.step(-1),
                    Button::Forward => self.step(1),
                    Button::Middle => self.act(Act::Fit),
                }
                true
            }
            Pointer::Release { .. } => self.drag.take().is_some(),
            Pointer::Move { x, y, held } => {
                self.pointer = (x, y);
                self.moved = Instant::now();
                let shown = std::mem::replace(&mut self.controls, true);
                if let Some(from) = self.drag.filter(|_| held) {
                    self.pan = (self.pan.0 + x - from.0, self.pan.1 + y - from.1);
                    self.hold();
                    self.drag = Some((x, y));
                    return true;
                }
                let hover = self.hot.iter().find(|(r, _)| r.has(x, y)).map(|(_, a)| *a);
                let changed = hover != self.hover || !shown;
                self.hover = hover;
                changed
            }
            Pointer::Leave => {
                self.hover = None;
                self.moved = Instant::now() - Duration::from_secs(9);
                std::mem::replace(&mut self.controls, false)
            }
        }
    }

    fn tick(&mut self) -> bool {
        let mut dirty = false;
        if self.toast.as_ref().is_some_and(Toast::over) {
            self.toast = None;
            dirty = true;
        }
        if self.controls && self.hover.is_none() && self.moved.elapsed() > Duration::from_secs(2) {
            self.controls = false;
            dirty = true;
        }
        let waiting = self.path().is_some_and(|p| !self.ready.contains_key(p));
        if !waiting && self.slides.is_some_and(|s| s.elapsed() >= SLIDE) {
            self.step(1);
            dirty = true;
        }
        dirty
    }

    fn title(&self) -> String {
        self.path().and_then(|f| f.file_name()).map_or("Image Viewer".into(), |n| n.to_string_lossy().into_owned())
    }

    fn cursor(&self) -> CursorIcon {
        match () {
            _ if self.hover.is_some() || self.menu.is_some() || self.dialog.is_some() => CursorIcon::Default,
            _ if self.drag.is_some() && self.zoom.is_some() => CursorIcon::Grabbing,
            _ if self.scale() > self.fitting() + 0.001 => CursorIcon::Grab,
            _ => CursorIcon::Default,
        }
    }

    fn fullscreen(&self) -> bool {
        self.full
    }

    fn finished(&self) -> bool {
        self.closed
    }
}

/// The pictures in a folder, in the order people expect: photo2 before photo10.
fn pictures(folder: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = fs::read_dir(folder).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| is_picture(p)).collect();
    files.sort_by_cached_key(|p| order(&p.file_name().unwrap_or_default().to_string_lossy()));
    files
}

/// Splits a name so that its numbers compare as numbers.
fn order(name: &str) -> Vec<(u64, String)> {
    let mut parts = Vec::new();
    let mut rest = name.to_lowercase();
    while !rest.is_empty() {
        let digits = rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len());
        let number = rest[..digits].parse().unwrap_or(0);
        rest.drain(..digits);
        let letters = rest.find(|c: char| c.is_ascii_digit()).unwrap_or(rest.len());
        parts.push((number, rest.drain(..letters).collect()));
    }
    parts
}

fn loader(asked: Arc<Mutex<mpsc::Receiver<PathBuf>>>, done: Sender<Loaded>) {
    loop {
        // The lock is only held while waiting, not while reading the picture.
        let next = asked.lock().ok().and_then(|a| a.recv().ok());
        let Some(path) = next else { return };
        // A broken file must not take the thread down with it.
        let picture = std::panic::catch_unwind(|| load_image(&path, 6000)).ok().flatten();
        if done.send(Loaded(path, picture)).is_err() {
            return;
        }
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    liten_win::settings();
    let args: Vec<PathBuf> = std::env::args().skip(1).map(PathBuf::from).collect();
    let target = args.first().cloned().unwrap_or_else(|| liten_draw::config::home().join("Pictures"));
    let target = std::path::absolute(&target).unwrap_or(target);
    let (files, index) = if args.len() > 1 {
        // Several were named, so show just those.
        (args, 0)
    } else if target.is_dir() {
        (pictures(&target), 0)
    } else {
        let mut files = pictures(target.parent().unwrap_or(Path::new("/")));
        // Asked for by name, so try it even if the name does not look like a picture's.
        let at = files.iter().position(|f| *f == target).unwrap_or_else(|| {
            files.insert(0, target);
            0
        });
        (files, at)
    };
    let (sender, messages) = channel();
    let (ask, asked) = mpsc::channel();
    // Two threads, so that the picture asked for does not wait behind the next one.
    let asked = Arc::new(Mutex::new(asked));
    for _ in 0..2 {
        let (asked, sender) = (asked.clone(), sender.clone());
        std::thread::spawn(move || loader(asked, sender));
    }
    let mut app = Viewer {
        text: Text::load()?,
        files,
        index,
        ready: HashMap::new(),
        ask,
        asked: Vec::new(),
        small: None,
        zoom: None,
        pan: (0.0, 0.0),
        turns: 0,
        window: (900.0, 620.0),
        full: false,
        slides: None,
        drag: None,
        moved: Instant::now(),
        controls: true,
        pointer: (0.0, 0.0),
        hot: Vec::new(),
        hover: None,
        menu: None,
        dialog: None,
        toast: None,
        closed: false,
    };
    app.request();
    liten_win::run("liten-view", (900, 620), app, messages)
}

#[cfg(test)]
mod tests {
    #[test]
    fn numbers_sort_as_numbers() {
        let mut names = vec!["photo10.jpg", "Photo2.jpg", "a.png", "photo2b.jpg"];
        names.sort_by_cached_key(|n| super::order(n));
        assert_eq!(names, ["a.png", "Photo2.jpg", "photo2b.jpg", "photo10.jpg"]);
    }
}

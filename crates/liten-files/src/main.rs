//! Liten Files: tabs, search, thumbnails, background copying and undo.

mod kinds;
mod ops;
mod places;
mod tab;
mod thumbs;
mod view;

use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
        Arc,
    },
    time::{Duration, Instant, SystemTime},
};

use kinds::Kind;
use liten_draw::{config::{self, home}, live, lock, wallpaper, Text};
use liten_win::{
    channel, spawn, typed,
    widgets::{Answer, Dialog, Edit, Field, Item, Menu, Picked, Scroll, Style, Toast},
    Button, CursorIcon, KeyEvent, Keysym, Modifiers, Sheet, Pointer, Rect, Sender,
};
use ops::{exists, name_of, trash_dir, Op, Outcome, Progress, Undo};
use places::{Row, Target};
use tab::{Entry, Order, Sort, Tab};
use tiny_skia::Pixmap;

pub enum Message {
    Thumb(PathBuf, SystemTime, Option<Pixmap>),
    /// The folder on screen changed.
    Changed,
    Found(u64, Vec<Entry>),
    SearchOver(u64),
    Disks(Vec<places::Disk>),
    Mounted(Result<Option<PathBuf>, String>),
    Done(u64, Box<Outcome>),
    Progress,
    Size(u64, u64, u64, bool),
    Preview(PathBuf, Content),
}

/// Everything a menu entry, button or shortcut can ask for.
#[derive(Clone, PartialEq, Debug)]
pub enum Act {
    Open,
    OpenTab,
    OpenWindow,
    OpenWith,
    Run,
    Edit,
    Cut,
    Copy,
    Paste,
    CopyPath,
    Rename,
    Duplicate,
    Link,
    Trash,
    Delete,
    Restore,
    EmptyTrash,
    NewFolder,
    NewFile,
    Terminal,
    Compress,
    Extract,
    Details,
    Preview,
    Wallpaper,
    LockWallpaper,
    Bookmark(PathBuf),
    SelectAll,
    Invert,
    Hidden,
    SortBy(Sort),
    ListView(bool),
    Zoom(i32),
    Undo,
    Redo,
    Refresh,
    Back,
    Forward,
    Up,
    Go(PathBuf),
    GoTab(PathBuf),
    NewTab,
    CloseTab(usize),
    Search,
    Mount(String),
    Eject(String),
}

/// Something under the pointer other than a file.
#[derive(Clone, PartialEq, Debug)]
pub enum Hot {
    Act(Act),
    Place(usize),
    Tab(usize),
    CancelJob(u64),
    ViewMenu,
    PathBox,
    Field,
}

#[derive(Clone)]
pub enum Ask {
    Delete(Vec<PathBuf>),
    EmptyTrash,
    Compress(Vec<PathBuf>),
    BulkRename(Vec<PathBuf>),
    Run(PathBuf),
}

pub enum Content {
    Loading,
    Image(Pixmap),
    Text(Vec<String>),
    Nothing,
}

pub struct Details {
    pub path: PathBuf,
    pub many: usize,
    pub rows: Vec<(&'static str, String)>,
    pub id: u64,
    pub executable: Option<bool>,
    stop: Arc<AtomicBool>,
    pub card: Rect,
}

pub struct OpenWith {
    pub files: Vec<PathBuf>,
    pub field: Field,
    pub apps: Vec<kinds::App>,
    pub fit: usize,
    pub at: usize,
    pub always: bool,
    pub scroll: Scroll,
    pub card: Rect,
    pub rows: Vec<(Rect, usize)>,
}

impl OpenWith {
    pub fn list(&self) -> Vec<usize> {
        let q = self.field.text().to_lowercase();
        (0..self.apps.len()).filter(|&i| self.apps[i].name.to_lowercase().contains(&q)).collect()
    }
}

pub enum Overlay {
    None,
    Menu(Menu<Act>),
    Dialog(Dialog<Ask>),
    Details(Details),
    OpenWith(OpenWith),
    Preview(PathBuf, Content),
}

#[derive(Clone, Copy, PartialEq)]
enum Because {
    Asked,
    Undo,
    Redo,
}

pub struct Job {
    id: u64,
    pub title: String,
    pub progress: Arc<Progress>,
    pub started: Instant,
    because: Because,
    cut: bool,
    then_rename: bool,
}

/// What the left button is doing.
#[derive(PartialEq)]
pub enum Drag {
    None,
    /// Pressed on an item, not moved yet. The flag says to select only it if it stays put.
    Item { from: (f32, f32), at: usize, narrow: bool },
    /// Carrying the selection.
    Carry { at: (f32, f32) },
    /// Selecting with a rectangle, from a point in the content.
    Band { from: (f32, f32), at: (f32, f32), kept: Vec<usize> },
    Text,
}

pub struct Files {
    text: Text,
    mono: Text,
    tabs: Vec<Tab>,
    tab: usize,
    order: Order,
    list_view: bool,
    zoom: usize,
    size: (f32, f32),
    sender: Sender<Message>,
    thumbs: thumbs::Thumbs,
    watcher: Option<Watcher>,
    disks: Vec<places::Disk>,
    rows: Vec<Row>,
    side_scroll: Scroll,
    hot: Vec<(Rect, Hot)>,
    over: Option<usize>,
    pointer: (f32, f32),
    hover: Option<Hot>,
    drag: Drag,
    drop: Option<PathBuf>,
    overlay: Overlay,
    renaming: Option<(PathBuf, Field, Rect)>,
    path_box: Option<Field>,
    searching: Option<Field>,
    field_rect: Rect,
    search_id: Arc<AtomicU64>,
    search_busy: bool,
    clip: Option<(Vec<PathBuf>, bool)>,
    jobs: Vec<Job>,
    next: u64,
    undo: Vec<Undo>,
    redo: Vec<Undo>,
    toast: Option<Toast>,
    prefix: (String, Instant),
    space: Option<(u64, u64)>,
    ticks: u32,
    mods: Modifiers,
}

/// Tells us when the folder on screen changes, through inotify.
struct Watcher {
    fd: Arc<rustix::fd::OwnedFd>,
    watch: Option<i32>,
}

impl Watcher {
    fn new(sender: Sender<Message>) -> Option<Self> {
        use rustix::fs::inotify;
        let fd = Arc::new(inotify::init(inotify::CreateFlags::CLOEXEC).ok()?);
        let reader = fd.clone();
        std::thread::spawn(move || {
            let mut buffer = [0u8; 8192];
            while rustix::io::read(&reader, &mut buffer).is_ok_and(|n| n > 0) {
                if sender.send(Message::Changed).is_err() {
                    return;
                }
                // A big copy makes thousands of events; gather them up.
                std::thread::sleep(Duration::from_millis(200));
            }
        });
        Some(Watcher { fd, watch: None })
    }

    fn follow(&mut self, dir: &Path) {
        use rustix::fs::inotify::{self, WatchFlags};
        if let Some(old) = self.watch.take() {
            let _ = inotify::remove_watch(&*self.fd, old);
        }
        let what = WatchFlags::CREATE | WatchFlags::DELETE | WatchFlags::MOVE | WatchFlags::CLOSE_WRITE | WatchFlags::ATTRIB | WatchFlags::DELETE_SELF | WatchFlags::MOVE_SELF;
        self.watch = inotify::add_watch(&*self.fd, dir, what).ok();
    }
}

pub fn human(size: u64) -> String {
    match size {
        0..=999 => format!("{size} B"),
        1_000..=999_999 => format!("{:.0} KB", size as f64 / 1e3),
        1_000_000..=999_999_999 => format!("{:.1} MB", size as f64 / 1e6),
        1_000_000_000..=999_999_999_999 => format!("{:.1} GB", size as f64 / 1e9),
        _ => format!("{:.2} TB", size as f64 / 1e12),
    }
}

pub fn when(time: SystemTime) -> String {
    let (time, now) = (chrono::DateTime::<chrono::Local>::from(time), chrono::Local::now());
    let days = now.date_naive().signed_duration_since(time.date_naive()).num_days();
    match days {
        0 => time.format("Today %H:%M").to_string(),
        1 => time.format("Yesterday %H:%M").to_string(),
        2..=300 => time.format("%-d %b %H:%M").to_string(),
        _ => time.format("%-d %b %Y").to_string(),
    }
}

fn state_file() -> PathBuf {
    config::state_dir().join("files")
}

fn open_program(name: &str, arg: &Path) -> std::io::Result<()> {
    spawn(Command::new(config::sibling(name)).arg(arg))
}

/// Walks below `dir` for names holding every word of `query`, sending finds in small batches.
fn find(dir: PathBuf, query: String, hidden: bool, id: u64, current: Arc<AtomicU64>, sender: Sender<Message>) {
    let words: Vec<String> = query.to_lowercase().split_whitespace().map(String::from).collect();
    let mut queue = std::collections::VecDeque::from([dir.clone()]);
    let (mut batch, mut total, mut sent) = (Vec::new(), 0, Instant::now());
    while let Some(folder) = queue.pop_front() {
        for entry in fs::read_dir(&folder).into_iter().flatten().flatten() {
            if current.load(Relaxed) != id || total >= 3000 {
                break;
            }
            let name = entry.file_name().to_string_lossy().to_lowercase();
            if !hidden && name.starts_with('.') {
                continue;
            }
            // The folder itself is already listed.
            if folder != dir && words.iter().all(|w| name.contains(w)) {
                batch.extend(Entry::read(entry.path()));
                total += 1;
            }
            let path = entry.path();
            if entry.file_type().is_ok_and(|t| t.is_dir()) && !["/proc", "/sys", "/dev"].iter().any(|p| path == Path::new(p)) {
                queue.push_back(path);
            }
        }
        if current.load(Relaxed) != id {
            return;
        }
        if !batch.is_empty() && sent.elapsed() > Duration::from_millis(150) {
            sent = Instant::now();
            if sender.send(Message::Found(id, std::mem::take(&mut batch))).is_err() {
                return;
            }
        }
    }
    let _ = sender.send(Message::Found(id, batch));
    let _ = sender.send(Message::SearchOver(id));
}

fn preview(path: &Path) -> Content {
    use std::io::Read;
    if wallpaper::is_picture(path) {
        return wallpaper::load_image(path, 1600).map_or(Content::Nothing, Content::Image);
    }
    if path.is_dir() {
        let mut names: Vec<String> = fs::read_dir(path).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| !n.starts_with('.')).collect();
        names.sort_by(|a, b| tab::natural(a, b));
        return Content::Text(names.into_iter().take(200).collect());
    }
    let mut start = Vec::new();
    // Only regular files: reading a pipe or device could wait for ever.
    if !path.metadata().is_ok_and(|m| m.is_file()) || fs::File::open(path).and_then(|f| f.take(64 * 1024).read_to_end(&mut start)).is_err() || start.contains(&0) {
        return Content::Nothing;
    }
    let text = String::from_utf8_lossy(&start);
    Content::Text(text.lines().take(400).map(|l| l.chars().take(300).collect::<String>().replace('\t', "    ")).collect())
}

impl Files {
    fn new(dir: PathBuf, select: Option<PathBuf>, sender: Sender<Message>) -> Result<Self, String> {
        let saved = fs::read_to_string(state_file()).unwrap_or_default();
        let has = |word: &str| saved.split_whitespace().any(|w| w == word);
        let by = [("size", Sort::Size), ("kind", Sort::Kind), ("modified", Sort::Modified)].into_iter().find(|s| has(s.0)).map_or(Sort::Name, |s| s.1);
        let mut files = Files {
            text: Text::load()?,
            mono: Text::mono()?,
            tabs: vec![Tab::new(dir)],
            tab: 0,
            order: Order { by, reverse: has("reverse"), hidden: has("hidden") },
            list_view: has("list"),
            zoom: saved.split_whitespace().find_map(|w| w.strip_prefix("zoom=")?.parse().ok()).unwrap_or(1usize).min(view::ZOOMS.len() - 1),
            size: (940.0, 600.0),
            thumbs: thumbs::Thumbs::new(sender.clone()),
            watcher: Watcher::new(sender.clone()),
            disks: Vec::new(),
            rows: places::rows(&[]),
            side_scroll: Scroll::default(),
            hot: Vec::new(),
            over: None,
            pointer: (-1.0, -1.0),
            hover: None,
            drag: Drag::None,
            drop: None,
            overlay: Overlay::None,
            renaming: None,
            path_box: None,
            searching: None,
            field_rect: Rect::default(),
            search_id: Arc::default(),
            search_busy: false,
            clip: None,
            jobs: Vec::new(),
            next: 1,
            undo: Vec::new(),
            redo: Vec::new(),
            toast: None,
            prefix: (String::new(), Instant::now()),
            space: None,
            ticks: 0,
            mods: Modifiers::default(),
            sender,
        };
        files.arrive();
        if let Some(path) = select {
            files.tab_mut().pick(&[path]);
        }
        files.look_for_disks();
        Ok(files)
    }

    fn tab(&self) -> &Tab {
        &self.tabs[self.tab]
    }

    fn tab_mut(&mut self) -> &mut Tab {
        &mut self.tabs[self.tab]
    }

    fn in_trash(&self) -> bool {
        self.tab().dir == trash_dir()
    }

    fn say(&mut self, text: impl Into<String>) {
        self.toast = Some(Toast::new(text, false));
    }

    fn fail(&mut self, text: impl Into<String>) {
        self.toast = Some(Toast::new(text, true));
    }

    fn save_state(&self) {
        let by = match self.order.by {
            Sort::Name => "name",
            Sort::Size => "size",
            Sort::Kind => "kind",
            Sort::Modified => "modified",
        };
        let mut text = format!("{by} zoom={}", self.zoom);
        for (word, on) in [("list", self.list_view), ("reverse", self.order.reverse), ("hidden", self.order.hidden)] {
            if on {
                text += &format!(" {word}");
            }
        }
        let _ = config::write_atomic(&state_file(), &text);
    }

    fn look_for_disks(&self) {
        let sender = self.sender.clone();
        std::thread::spawn(move || sender.send(Message::Disks(places::disks())));
    }

    /// Lists the current tab's folder and starts watching it.
    fn arrive(&mut self) {
        let order = self.order;
        self.thumbs.cancel();
        self.tab_mut().reload(order);
        let dir = self.tab().dir.clone();
        if let Some(watcher) = &mut self.watcher {
            watcher.follow(&dir);
        }
        self.space = rustix::fs::statvfs(&dir).ok().map(|s| (s.f_bavail * s.f_frsize, s.f_blocks * s.f_frsize));
        self.renaming = None;
    }

    fn stop_search(&mut self) {
        self.search_id.fetch_add(1, Relaxed);
        self.search_busy = false;
        self.searching = None;
        if !self.tab().query.is_empty() {
            let order = self.order;
            self.tab_mut().search("", order);
        }
    }

    fn show(&mut self, dir: PathBuf) {
        self.stop_search();
        self.path_box = None;
        let from = std::mem::replace(&mut self.tab_mut().dir, dir);
        self.tab_mut().clear();
        self.tab_mut().scroll.offset = 0.0;
        self.arrive();
        // Going up leaves the folder we came from selected.
        if from.parent() == Some(&self.tab().dir) {
            self.tab_mut().pick(&[from]);
            self.reveal();
        }
    }

    fn go(&mut self, dir: PathBuf) {
        if dir != self.tab().dir {
            let here = self.tab().dir.clone();
            self.tab_mut().back.push(here);
            self.tab_mut().forward.clear();
            self.show(dir);
        } else if !self.tab().query.is_empty() {
            self.stop_search();
        }
    }

    fn history(&mut self, forward: bool) {
        let here = self.tab().dir.clone();
        let tab = self.tab_mut();
        let target = if forward { tab.forward.pop() } else { tab.back.pop() };
        if let Some(target) = target {
            if forward { tab.back.push(here) } else { tab.forward.push(here) }
            self.show(target);
        }
    }

    fn switch(&mut self, tab: usize) {
        if tab < self.tabs.len() && tab != self.tab {
            self.stop_search();
            self.path_box = None;
            self.tab = tab;
            self.arrive();
        }
    }

    fn new_tab(&mut self, dir: PathBuf, focus: bool) {
        self.tabs.insert(self.tab + 1, Tab::new(dir));
        if focus {
            self.switch(self.tab + 1);
        }
    }

    fn start(&mut self, op: Op) -> u64 {
        self.launch(op, Because::Asked, false, false)
    }

    fn launch(&mut self, op: Op, because: Because, cut: bool, then_rename: bool) -> u64 {
        let id = self.next;
        self.next += 1;
        let progress = Arc::new(Progress::default());
        self.jobs.push(Job { id, title: op.title(), progress: progress.clone(), started: Instant::now(), because, cut, then_rename });
        let sender = self.sender.clone();
        std::thread::spawn(move || {
            let over = Arc::new(AtomicBool::new(false));
            let (seen, ticker) = (over.clone(), sender.clone());
            std::thread::spawn(move || {
                while !seen.load(Relaxed) && ticker.send(Message::Progress).is_ok() {
                    std::thread::sleep(Duration::from_millis(120));
                }
            });
            let outcome = ops::run(op, &progress);
            over.store(true, Relaxed);
            let _ = sender.send(Message::Done(id, Box::new(outcome)));
        });
        id
    }

    fn finished_job(&mut self, id: u64, outcome: Outcome) {
        let Some(i) = self.jobs.iter().position(|j| j.id == id) else { return };
        let job = self.jobs.remove(i);
        match job.because {
            Because::Asked => {
                self.redo.clear();
                self.undo.extend(outcome.undo);
            }
            Because::Undo => self.redo.extend(outcome.undo),
            Because::Redo => self.undo.extend(outcome.undo),
        }
        if job.cut && outcome.error.is_none() {
            self.clip = None;
            let _ = spawn(Command::new("wl-copy").arg("--clear"));
        }
        let order = self.order;
        self.tab_mut().reload(order);
        let dir = self.tab().dir.clone();
        let here: Vec<PathBuf> = outcome.made.into_iter().filter(|p| p.parent() == Some(&dir)).collect();
        if !here.is_empty() {
            self.tab_mut().pick(&here);
            self.reveal();
        }
        match outcome.error {
            Some(err) if err == "Cancelled" => self.say("Cancelled"),
            Some(err) => self.fail(err),
            None if job.then_rename => self.start_rename(),
            None if job.started.elapsed() > Duration::from_secs(4) => self.say(format!("Finished {}", job.title.to_lowercase())),
            None => {}
        }
    }

    /// Scrolls the cursor into view.
    fn reveal(&mut self) {
        if let Some(i) = self.tab().cursor {
            let r = self.item_rect(i);
            self.tab_mut().scroll.show(r.y - 6.0, r.bottom() + 6.0);
        }
    }

    fn open_file(&mut self, path: &Path) {
        let name = name_of(path);
        let kind = Kind::of(&name);
        let result = if let Some(app) = kinds::chosen(&name) {
            app.open(&[path.to_path_buf()])
        } else if wallpaper::is_picture(path) {
            open_program("liten-view", path)
        } else if kind.is_text() {
            open_program("liten-edit", path)
        } else if kinds::extension(&name) == "appimage" {
            self.overlay = Overlay::Dialog(Dialog::new(format!("Run “{name}”?"), "Programs from the internet can harm your computer. Only run it if you trust where it came from.", Ask::Run(path.into()), "Run", Style::Primary));
            return;
        } else if kind == Kind::Other && matches!(preview(path), Content::Text(_)) {
            // No telling extension, but it reads as text.
            open_program("liten-edit", path)
        } else {
            spawn(Command::new("xdg-open").arg(path))
        };
        if let Err(err) = result {
            self.fail(format!("Could not open “{name}”: {err}"));
        }
    }

    fn open_selected(&mut self) {
        let items: Vec<Entry> = self.tab().picked.iter().filter_map(|&i| self.tab().get(i).cloned()).collect();
        if self.in_trash() {
            return self.say("Restore an item to open it");
        }
        match items.as_slice() {
            [one] if one.dir => self.go(one.path.clone()),
            many => {
                // Opening hundreds of windows by accident is no fun.
                for e in many.iter().take(12) {
                    if e.dir { self.new_tab(e.path.clone(), false) } else { self.open_file(&e.path) }
                }
            }
        }
    }

    fn start_rename(&mut self) {
        let picked = self.tab().selected();
        match picked.as_slice() {
            [] => {}
            [one] => {
                let name = name_of(one);
                let mut field = Field::new(&name);
                // Typing replaces the name but keeps the extension.
                field.select(0, ops::stem(&name, one.is_dir()).0.chars().count());
                self.renaming = Some((one.clone(), field, Rect::default()));
                self.reveal();
            }
            many => {
                let body = "Use # for a number. Each file keeps its extension.";
                self.overlay = Overlay::Dialog(Dialog::new(format!("Rename {} items", many.len()), body, Ask::BulkRename(picked.clone()), "Rename", Style::Primary).ask(Field::new("Item #"), "New name"));
            }
        }
    }

    fn finish_rename(&mut self) {
        let Some((from, field, _)) = self.renaming.take() else { return };
        let name = field.text();
        if name == name_of(&from) || name.is_empty() {
            return;
        }
        if name.contains('/') || name == "." || name == ".." {
            return self.fail("A name cannot contain “/”");
        }
        let to = from.with_file_name(&name);
        if exists(&to) {
            return self.fail(format!("There is already something called “{name}”"));
        }
        self.start(Op::Rename(vec![(from, to)]));
    }

    fn bulk_rename(&mut self, items: Vec<PathBuf>, pattern: &str) {
        let pattern = if pattern.contains('#') { pattern.to_string() } else { format!("{pattern} #") };
        if pattern.contains('/') {
            return self.fail("A name cannot contain “/”");
        }
        let digits = items.len().to_string().len();
        let pairs: Vec<(PathBuf, PathBuf)> = items
            .iter()
            .enumerate()
            .map(|(i, from)| {
                let name = name_of(from);
                let end = ops::stem(&name, from.is_dir()).1;
                (from.clone(), from.with_file_name(format!("{}{end}", pattern.replace('#', &format!("{:0digits$}", i + 1)))))
            })
            .filter(|(a, b)| a != b)
            .collect();
        // Check them all first, so that it does not stop half way.
        if let Some((_, taken)) = pairs.iter().find(|(_, to)| exists(to)) {
            return self.fail(format!("There is already something called “{}”", name_of(taken)));
        }
        self.start(Op::Rename(pairs));
    }

    fn put_on_clipboard(&mut self, cut: bool) {
        let paths = self.tab().selected();
        if paths.is_empty() {
            return;
        }
        // The format GNOME, Cinnamon, MATE and XFCE file managers share.
        let list: Vec<String> = paths.iter().map(|p| format!("file://{}", ops::encode(p))).collect();
        liten_win::copy_as("x-special/gnome-copied-files", format!("{}\n{}", if cut { "cut" } else { "copy" }, list.join("\n")).into_bytes());
        let n = paths.len();
        self.say(format!("{} {} item{}", if cut { "Cut" } else { "Copied" }, n, if n == 1 { "" } else { "s" }));
        self.clip = Some((paths, cut));
    }

    fn paste(&mut self) {
        if self.in_trash() {
            return self.fail("Items cannot be pasted into the Trash");
        }
        let dir = self.tab().dir.clone();
        let kinds = liten_win::paste_kinds();
        let has = |k: &str| kinds.iter().any(|x| x == k);
        let text = |k: &str| liten_win::paste_as(k).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
        let (items, cut) = if has("x-special/gnome-copied-files") {
            let list = text("x-special/gnome-copied-files");
            (ops::from_uris(&list), list.starts_with("cut"))
        } else if has("text/uri-list") {
            (ops::from_uris(&text("text/uri-list")), false)
        } else if has("image/png") {
            let to = ops::free_name(&dir, "Pasted picture.png", false);
            let saved = liten_win::paste_as("image/png").ok_or_else(|| "the picture is gone".to_string()).and_then(|b| fs::write(&to, b).map_err(|e| e.to_string()));
            return match saved {
                Ok(()) => self.undo.push(Undo::Created(vec![to])),
                Err(err) => self.fail(format!("Could not paste: {err}")),
            };
        } else if kinds.is_empty() {
            // No wl-clipboard: fall back to what this window copied.
            self.clip.clone().unwrap_or_default()
        } else {
            Default::default()
        };
        let items: Vec<PathBuf> = items.into_iter().filter(|p| exists(p)).collect();
        if items.is_empty() {
            return self.say("There are no files to paste");
        }
        self.launch(if cut { Op::Move(items, dir) } else { Op::Copy(items, dir) }, Because::Asked, cut, false);
    }

    fn create(&mut self, folder: bool) {
        if self.in_trash() {
            return;
        }
        let to = ops::free_name(&self.tab().dir, if folder { "New Folder" } else { "New File.txt" }, folder);
        let made = if folder { fs::create_dir(&to) } else { fs::File::create_new(&to).map(|_| ()) };
        match made {
            Ok(()) => {
                self.undo.push(Undo::Created(vec![to.clone()]));
                let order = self.order;
                self.tab_mut().reload(order);
                self.tab_mut().pick(&[to]);
                self.start_rename();
            }
            Err(err) => self.fail(format!("Could not create it: {err}")),
        }
    }

    fn details(&mut self) {
        let mut paths = self.tab().selected();
        if paths.is_empty() {
            paths.push(self.tab().dir.clone());
        }
        let path = paths[0].clone();
        let mut rows = Vec::new();
        let one = paths.len() == 1;
        if let (true, Ok(meta)) = (one, path.symlink_metadata()) {
            use std::os::unix::fs::PermissionsExt;
            let kind = if meta.is_dir() { Kind::Folder } else { Kind::of(&name_of(&path)) };
            let mime = kinds::mime(&name_of(&path));
            rows.push(("Type", if mime.is_empty() || meta.is_dir() { kind.label().into() } else { format!("{} ({mime})", kind.label()) }));
            rows.push(("Size", "Counting…".into()));
            if meta.is_symlink() {
                rows.push(("Points to", fs::read_link(&path).map(|p| p.display().to_string()).unwrap_or_default()));
            }
            rows.push(("Where", path.parent().unwrap_or(Path::new("/")).display().to_string()));
            if let Some((from, date)) = ops::origin(&path).filter(|_| self.in_trash()) {
                rows.push(("Came from", from.parent().unwrap_or(Path::new("/")).display().to_string()));
                rows.push(("Deleted", date));
            }
            rows.push(("Modified", meta.modified().map(when).unwrap_or_default()));
            rows.push(("Permissions", ops::mode_text(meta.permissions().mode())));
        } else {
            rows.push(("Size", "Counting…".into()));
        }
        let executable = path.metadata().ok().filter(|m| one && m.is_file()).map(|m| {
            use std::os::unix::fs::PermissionsExt;
            m.permissions().mode() & 0o100 != 0
        });
        let (id, stop) = (self.next, Arc::new(AtomicBool::new(false)));
        self.next += 1;
        self.overlay = Overlay::Details(Details { path, many: paths.len(), rows, id, executable, stop: stop.clone(), card: Rect::default() });
        let sender = self.sender.clone();
        std::thread::spawn(move || {
            let mut sum = (0, 0);
            for path in &paths {
                let (size, files) = ops::size_of(path, &stop);
                sum = (sum.0 + size, sum.1 + files);
                let _ = sender.send(Message::Size(id, sum.0, sum.1, false));
            }
            let _ = sender.send(Message::Size(id, sum.0, sum.1, true));
        });
    }

    fn open_preview(&mut self) {
        let Some(path) = self.tab().cursor.and_then(|i| self.tab().get(i)).map(|e| e.path.clone()) else { return };
        let sender = self.sender.clone();
        self.overlay = Overlay::Preview(path.clone(), Content::Loading);
        std::thread::spawn(move || {
            let content = preview(&path);
            sender.send(Message::Preview(path, content))
        });
    }

    fn close_overlay(&mut self) {
        if let Overlay::Details(d) = &self.overlay {
            d.stop.store(true, Relaxed);
        }
        self.overlay = Overlay::None;
    }

    fn zoom(&mut self, by: i32) {
        self.zoom = (self.zoom as i32 + by).clamp(0, view::ZOOMS.len() as i32 - 1) as usize;
        self.save_state();
        self.reveal();
    }

    fn act(&mut self, act: Act) {
        let order = self.order;
        let picked = self.tab().selected();
        match act {
            Act::Open => self.open_selected(),
            Act::OpenTab => picked.into_iter().filter(|p| p.is_dir()).for_each(|p| self.new_tab(p, false)),
            Act::OpenWindow => {
                let dir = picked.into_iter().find(|p| p.is_dir()).unwrap_or_else(|| self.tab().dir.clone());
                if let Err(err) = open_program("liten-files", &dir) {
                    self.fail(err.to_string());
                }
            }
            Act::OpenWith => {
                if let Some(first) = picked.first() {
                    let (apps, fit) = kinds::apps_for(&name_of(first));
                    self.overlay = Overlay::OpenWith(OpenWith { files: picked, field: Field::default(), apps, fit, at: 0, always: false, scroll: Scroll::default(), card: Rect::default(), rows: Vec::new() });
                }
            }
            Act::Run => {
                if let Some(path) = picked.first() {
                    let result = spawn(Command::new(config::sibling("liten-term")).arg("-e").arg(path).current_dir(path.parent().unwrap_or(Path::new("/"))));
                    if let Err(err) = result {
                        self.fail(err.to_string());
                    }
                }
            }
            Act::Edit => {
                if let Some(Err(err)) = picked.first().map(|p| open_program("liten-edit", p)) {
                    self.fail(err.to_string());
                }
            }
            Act::Cut => self.put_on_clipboard(true),
            Act::Copy => self.put_on_clipboard(false),
            Act::Paste => self.paste(),
            Act::CopyPath => {
                let list = if picked.is_empty() { vec![self.tab().dir.clone()] } else { picked };
                liten_win::copy(&list.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join("\n"));
                self.say("Location copied");
            }
            Act::Rename if !self.in_trash() => self.start_rename(),
            Act::Rename => {}
            Act::Duplicate => {
                let dir = self.tab().dir.clone();
                if !picked.is_empty() && !self.in_trash() {
                    self.start(Op::Copy(picked, dir));
                }
            }
            Act::Link => {
                let dir = self.tab().dir.clone();
                let mut made = Vec::new();
                for path in picked {
                    let to = ops::free_name(&dir, &format!("Link to {}", name_of(&path)), true);
                    match std::os::unix::fs::symlink(&path, &to) {
                        Ok(()) => made.push(to),
                        Err(err) => self.fail(format!("Could not make a link: {err}")),
                    }
                }
                if !made.is_empty() {
                    self.tab_mut().reload(order);
                    self.tab_mut().pick(&made);
                    self.undo.push(Undo::Created(made));
                }
            }
            Act::Trash if self.in_trash() => self.act(Act::Delete),
            Act::Trash => {
                if !picked.is_empty() {
                    let n = picked.len();
                    self.start(Op::Trash(picked));
                    self.say(format!("{n} item{} moved to Trash. Ctrl+Z brings {} back", if n == 1 { "" } else { "s" }, if n == 1 { "it" } else { "them" }));
                }
            }
            Act::Delete => {
                if let Some(first) = picked.first() {
                    let what = if picked.len() == 1 { format!("“{}”", name_of(first)) } else { format!("{} items", picked.len()) };
                    self.overlay = Overlay::Dialog(Dialog::new(format!("Delete {what} for good?"), "This cannot be undone.", Ask::Delete(picked), "Delete", Style::Danger));
                }
            }
            Act::Restore => {
                if !picked.is_empty() {
                    self.start(Op::Restore(picked));
                }
            }
            Act::EmptyTrash => {
                let n = fs::read_dir(trash_dir()).map_or(0, |d| d.count());
                if n > 0 {
                    let body = format!("{n} item{} will be deleted for good. This cannot be undone.", if n == 1 { "" } else { "s" });
                    self.overlay = Overlay::Dialog(Dialog::new("Empty the Trash?", body, Ask::EmptyTrash, "Empty Trash", Style::Danger));
                } else {
                    self.say("The Trash is already empty");
                }
            }
            Act::NewFolder => self.create(true),
            Act::NewFile => self.create(false),
            Act::Terminal => {
                let dir = picked.into_iter().find(|p| p.is_dir()).unwrap_or_else(|| self.tab().dir.clone());
                if let Err(err) = open_program("liten-term", &dir) {
                    self.fail(err.to_string());
                }
            }
            Act::Compress => {
                if let Some(first) = picked.first() {
                    let name = if picked.len() == 1 { ops::stem(&name_of(first), first.is_dir()).0.to_string() } else { name_of(&self.tab().dir) };
                    let field = Field::new(&format!("{name}.zip"));
                    self.overlay = Overlay::Dialog(Dialog::new("Compress", "End the name in .zip, .tar.gz, .tar.xz or .tar.zst.", Ask::Compress(picked), "Compress", Style::Primary).ask(field, "Archive name"));
                }
            }
            Act::Extract => {
                let dir = self.tab().dir.clone();
                for path in picked.into_iter().filter(|p| ops::is_archive(&name_of(p))) {
                    self.start(Op::Extract(path, dir.clone()));
                }
            }
            Act::Details => self.details(),
            Act::Preview => self.open_preview(),
            Act::Wallpaper | Act::LockWallpaper => {
                if let Some(path) = picked.first() {
                    let locked = matches!(act, Act::LockWallpaper);
                    let done = match (locked, wallpaper::is_picture(path)) {
                        (true, _) => lock::choose(path).map(|_| ()),
                        (false, true) => wallpaper::choose(path).map(|_| ()),
                        (false, false) => live::apply(path),
                    };
                    match done {
                        Ok(_) => self.say(if locked { "It is on the lock screen now" } else { "Wallpaper changed" }),
                        Err(err) => self.fail(err.to_string()),
                    }
                }
            }
            Act::Bookmark(path) => {
                match places::toggle_bookmark(&path) {
                    Ok(()) => self.say(if places::is_bookmarked(&path) { "Added to the sidebar" } else { "Removed from the sidebar" }),
                    Err(err) => self.fail(err.to_string()),
                }
                self.rows = places::rows(&self.disks);
            }
            Act::SelectAll => {
                let n = self.tab().len();
                self.tab_mut().picked = (0..n).collect();
            }
            Act::Invert => {
                let tab = self.tab_mut();
                tab.picked = (0..tab.len()).filter(|i| !tab.picked.contains(i)).collect();
            }
            Act::Hidden => {
                self.order.hidden = !order.hidden;
                self.rearrange();
                self.say(if self.order.hidden { "Showing hidden files" } else { "Hidden files are not shown" });
            }
            Act::SortBy(by) => {
                // Dates and sizes are most useful with the largest first.
                self.order.reverse = if by == order.by { !order.reverse } else { matches!(by, Sort::Size | Sort::Modified) };
                self.order.by = by;
                self.rearrange();
            }
            Act::ListView(on) => {
                self.list_view = on;
                self.save_state();
                self.tab_mut().scroll.offset = 0.0;
                self.reveal();
            }
            Act::Zoom(by) => self.zoom(by),
            Act::Undo => match self.undo.pop() {
                Some(undo) => {
                    self.launch(undo.op(), Because::Undo, false, false);
                    self.say("Undone");
                }
                None => self.say("Nothing to undo"),
            },
            Act::Redo => match self.redo.pop() {
                Some(redo) => {
                    self.launch(redo.op(), Because::Redo, false, false);
                    self.say("Done again");
                }
                None => self.say("Nothing to redo"),
            },
            Act::Refresh => {
                self.arrive();
                self.look_for_disks();
            }
            Act::Back => self.history(false),
            Act::Forward => self.history(true),
            Act::Up => {
                if let Some(parent) = self.tab().dir.parent().map(PathBuf::from) {
                    self.go(parent);
                }
            }
            Act::Go(dir) => self.go(dir),
            Act::GoTab(dir) => self.new_tab(dir, true),
            Act::NewTab => {
                let dir = self.tab().dir.clone();
                self.new_tab(dir, true);
            }
            Act::CloseTab(i) => {
                if self.tabs.len() > 1 && i < self.tabs.len() {
                    self.stop_search();
                    self.tabs.remove(i);
                    if i < self.tab || self.tab == self.tabs.len() {
                        self.tab -= 1;
                    }
                    self.arrive();
                }
            }
            Act::Search => {
                if self.searching.take().is_some() {
                    self.stop_search();
                } else {
                    self.path_box = None;
                    self.searching = Some(Field::default());
                }
            }
            Act::Mount(device) | Act::Eject(device) if self.jobs.iter().any(|j| j.title.contains(&device)) => {}
            Act::Mount(device) => self.disk(device, true),
            Act::Eject(device) => {
                // A folder that is open on the disk would keep it busy.
                if let Some(mount) = self.rows.iter().find_map(|r| match r {
                    Row::Place(places::Place { target: Target::Dir(dir), device: Some(d), .. }) if *d == device => Some(dir.clone()),
                    _ => None,
                }) {
                    if self.tab().dir.starts_with(&mount) {
                        self.go(home());
                    }
                }
                self.disk(device, false);
            }
        }
    }

    fn disk(&mut self, device: String, on: bool) {
        self.say(if on { "Opening the disk…" } else { "Finishing writes to the disk…" });
        let sender = self.sender.clone();
        std::thread::spawn(move || {
            let result = places::mount(&device, on);
            let _ = sender.send(Message::Disks(places::disks()));
            sender.send(Message::Mounted(result))
        });
    }

    fn rearrange(&mut self) {
        let (order, picked) = (self.order, self.tab().selected());
        self.tab_mut().arrange(order);
        self.tab_mut().pick(&picked);
        self.save_state();
    }

    fn answer(&mut self, ask: Ask, text: String) {
        match ask {
            Ask::Delete(items) => {
                self.start(Op::Delete(items));
            }
            Ask::EmptyTrash => {
                self.start(Op::EmptyTrash);
            }
            Ask::Compress(items) => {
                let name = if ops::is_archive(&text) { text } else { format!("{text}.zip") };
                if name.contains('/') || name.starts_with('.') {
                    return self.fail("That name cannot be used");
                }
                let to = ops::free_name(&self.tab().dir, &name, false);
                self.start(Op::Compress(items, to));
            }
            Ask::BulkRename(items) => self.bulk_rename(items, &text),
            Ask::Run(path) => {
                if let Err(err) = ops::set_executable(&path, true).and_then(|_| spawn(&mut Command::new(&path))) {
                    self.fail(format!("Could not run it: {err}"));
                }
            }
        }
    }

    fn item_menu(&self) -> Vec<Item<Act>> {
        let tab = self.tab();
        let picked: Vec<&Entry> = tab.picked.iter().filter_map(|&i| tab.get(i)).collect();
        if self.in_trash() {
            return vec![
                Item::new(Act::Restore, "undo", "Restore", ""),
                Item::new(Act::Details, "info", "Details", "Alt+Enter"),
                Item::line(),
                Item::new(Act::Delete, "trash", "Delete for good", "Del").danger(),
            ];
        }
        let one = (picked.len() == 1).then(|| picked[0]);
        let mut items = vec![Item::new(Act::Open, "external", "Open", "Enter")];
        if picked.iter().all(|e| e.dir) {
            items.push(Item::new(Act::OpenTab, "tab", "Open in new tab", "Ctrl+Enter"));
        } else {
            items.push(Item::new(Act::OpenWith, "window", "Open with…", ""));
        }
        if let Some(e) = one.filter(|e| !e.dir) {
            use std::os::unix::fs::PermissionsExt;
            if e.path.metadata().is_ok_and(|m| m.permissions().mode() & 0o100 != 0) && !matches!(e.kind, Kind::Image | Kind::Video | Kind::Audio | Kind::Pdf) {
                items.push(Item::new(Act::Run, "run", "Run in terminal", ""));
            }
        }
        if let Some(live) = one.and_then(|e| live::Live::open(&e.path)) {
            // Anything that moves is up to WallpaperEngine-Linux.
            if live.kind == live::Kind::Image || live::app("wpectl").is_some() {
                items.push(Item::new(Act::Wallpaper, "desktop", "Use as wallpaper", ""));
            }
            if live.kind == live::Kind::Image || live.playable() {
                items.push(Item::new(Act::LockWallpaper, "lock", "Use on the lock screen", ""));
            }
        }
        items.extend([
            Item::new(Act::Preview, "eye", "Quick look", "Space").when(one.is_some()),
            Item::line(),
            Item::new(Act::Cut, "cut", "Cut", "Ctrl+X"),
            Item::new(Act::Copy, "copy", "Copy", "Ctrl+C"),
            Item::new(Act::CopyPath, "link", "Copy location", "Ctrl+Shift+C"),
            Item::new(Act::Duplicate, "plus", "Duplicate", "Ctrl+Shift+D"),
            Item::new(Act::Link, "link", "Make link", ""),
            Item::line(),
            Item::new(Act::Rename, "edit", if one.is_some() { "Rename" } else { "Rename all…" }, "F2"),
            Item::new(Act::Compress, "archive", "Compress…", ""),
        ]);
        if picked.iter().any(|e| ops::is_archive(&e.name)) {
            items.push(Item::new(Act::Extract, "archive", "Extract here", ""));
        }
        if let Some(e) = one.filter(|e| e.dir) {
            items.push(Item::new(Act::Terminal, "terminal", "Open terminal here", "F4"));
            let label = if places::is_bookmarked(&e.path) { "Remove from sidebar" } else { "Add to sidebar" };
            items.push(Item::new(Act::Bookmark(e.path.clone()), "star", label, ""));
        }
        items.extend([
            Item::new(Act::Details, "info", "Details", "Alt+Enter"),
            Item::line(),
            Item::new(Act::Trash, "trash", "Move to Trash", "Del").danger(),
        ]);
        items
    }

    fn folder_menu(&self) -> Vec<Item<Act>> {
        if self.in_trash() {
            return vec![Item::new(Act::EmptyTrash, "trash", "Empty Trash", "").danger().when(self.tab().len() > 0), Item::new(Act::Refresh, "restart", "Refresh", "F5")];
        }
        let dir = self.tab().dir.clone();
        let label = if places::is_bookmarked(&dir) { "Remove from sidebar" } else { "Add to sidebar" };
        vec![
            Item::new(Act::NewFolder, "folder-plus", "New folder", "Ctrl+Shift+N"),
            Item::new(Act::NewFile, "file-plus", "New file", ""),
            Item::line(),
            Item::new(Act::Paste, "paste", "Paste", "Ctrl+V"),
            Item::new(Act::Undo, "undo", "Undo", "Ctrl+Z").when(!self.undo.is_empty()),
            Item::new(Act::SelectAll, "check", "Select all", "Ctrl+A"),
            Item::line(),
            Item::new(Act::Terminal, "terminal", "Open terminal here", "F4"),
            Item::new(Act::Bookmark(dir), "star", label, "Ctrl+D"),
            Item::new(Act::Hidden, if self.order.hidden { "eye-off" } else { "eye" }, if self.order.hidden { "Do not show hidden files" } else { "Show hidden files" }, "Ctrl+H"),
            Item::new(Act::Details, "info", "Details", "Alt+Enter"),
        ]
    }

    fn view_menu(&self) -> Vec<Item<Act>> {
        let sort = |by: Sort, label: &str| Item::new(Act::SortBy(by), if self.order.by == by { if self.order.reverse { "down" } else { "up" } } else { "" }, format!("Sort by {label}"), "");
        vec![
            sort(Sort::Name, "name"),
            sort(Sort::Size, "size"),
            sort(Sort::Kind, "type"),
            sort(Sort::Modified, "date"),
            Item::line(),
            Item::new(Act::Zoom(1), "zoom-in", "Larger icons", "Ctrl++").when(!self.list_view),
            Item::new(Act::Zoom(-1), "zoom-out", "Smaller icons", "Ctrl+−").when(!self.list_view),
            Item::line(),
            Item::new(Act::NewTab, "tab", "New tab", "Ctrl+T"),
            Item::new(Act::OpenWindow, "window", "New window", "Ctrl+N"),
            Item::new(Act::Hidden, if self.order.hidden { "eye-off" } else { "eye" }, if self.order.hidden { "Do not show hidden files" } else { "Show hidden files" }, "Ctrl+H"),
        ]
    }

    fn open_menu(&mut self, items: Vec<Item<Act>>, x: f32, y: f32) {
        self.overlay = Overlay::Menu(Menu::new(&self.text, items, x, y, self.size));
    }

    /// Where dropping the selection at the pointer would put it.
    fn drop_target(&self) -> Option<PathBuf> {
        let (x, y) = self.pointer;
        let picked = &self.tab().picked;
        let dir = match self.hot_at(x, y) {
            Some(Hot::Place(i)) => match self.rows.get(i) {
                Some(Row::Place(places::Place { target: Target::Dir(dir), .. })) => Some(dir.clone()),
                _ => None,
            },
            Some(Hot::Tab(i)) => self.tabs.get(i).map(|t| t.dir.clone()),
            Some(Hot::Act(Act::Go(dir))) => Some(dir),
            _ => self.item_at(x, y).filter(|i| !picked.contains(i)).and_then(|i| self.tab().get(i)).filter(|e| e.dir).map(|e| e.path.clone()),
        }?;
        (dir != self.tab().dir && !self.in_trash()).then_some(dir)
    }

    fn drop_here(&mut self, dir: PathBuf, copy: bool) {
        let items = self.tab().selected();
        if dir == trash_dir() {
            self.act(Act::Trash);
        } else if !items.is_empty() {
            self.start(if copy { Op::Copy(items, dir) } else { Op::Move(items, dir) });
        }
    }

    fn search_changed(&mut self) {
        let Some(query) = self.searching.as_ref().map(Field::text) else { return };
        let order = self.order;
        self.tab_mut().search(&query, order);
        let id = self.search_id.fetch_add(1, Relaxed) + 1;
        self.search_busy = query.trim().chars().count() >= 2;
        if self.search_busy {
            let (dir, current, sender) = (self.tab().dir.clone(), self.search_id.clone(), self.sender.clone());
            std::thread::spawn(move || find(dir, query, order.hidden, id, current, sender));
        }
    }

    /// Finishes a typed folder name as far as it is certain.
    fn complete(field: &mut Field) {
        let text = field.text();
        let full = expand(&text);
        let (dir, start) = if text.ends_with('/') { (full, String::new()) } else { (full.parent().map(PathBuf::from).unwrap_or_default(), name_of(&full)) };
        let names: Vec<String> = fs::read_dir(&dir).into_iter().flatten().flatten().filter(|e| e.path().is_dir()).map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.starts_with(&start) && (!start.is_empty() || !n.starts_with('.'))).collect();
        let Some(first) = names.first() else { return };
        let common = names.iter().fold(first.clone(), |a, b| a.chars().zip(b.chars()).take_while(|(x, y)| x == y).map(|(x, _)| x).collect());
        let end = if names.len() == 1 { "/" } else { "" };
        field.set(&format!("{}/{common}{end}", dir.display().to_string().trim_end_matches('/')));
    }

    fn overlay_key(&mut self, key: &KeyEvent, mods: Modifiers) {
        match std::mem::replace(&mut self.overlay, Overlay::None) {
            Overlay::Menu(mut menu) => match menu.key(key) {
                Picked::Open(_) => self.overlay = Overlay::Menu(menu),
                Picked::Closed => {}
                Picked::Action(act) => self.act(act),
            },
            Overlay::Dialog(mut dialog) => match dialog.key(key, mods) {
                Answer::Open(_) => self.overlay = Overlay::Dialog(dialog),
                Answer::Cancelled => {}
                Answer::Given(ask, text) => self.answer(ask, text),
            },
            Overlay::OpenWith(mut o) => {
                let list = o.list();
                match key.keysym {
                    Keysym::Down => o.at = (o.at + 1).min(list.len().saturating_sub(1)),
                    Keysym::Up => o.at = o.at.saturating_sub(1),
                    _ => match o.field.key(key, mods) {
                        Edit::Cancel => return,
                        Edit::Submit => return self.open_with(o),
                        Edit::Changed => o.at = 0,
                        _ => {}
                    },
                }
                o.scroll.show(o.at as f32 * view::APP_ROW, (o.at + 1) as f32 * view::APP_ROW);
                self.overlay = Overlay::OpenWith(o);
            }
            Overlay::Preview(path, content) => match key.keysym {
                Keysym::Escape | Keysym::space => {}
                Keysym::Return => self.open_selected(),
                Keysym::Left | Keysym::Right | Keysym::Up | Keysym::Down => {
                    self.overlay = Overlay::Preview(path, content);
                    self.arrow(key.keysym, Modifiers::default());
                    self.open_preview();
                }
                _ => self.overlay = Overlay::Preview(path, content),
            },
            Overlay::Details(d) => {
                self.overlay = Overlay::Details(d);
                if matches!(key.keysym, Keysym::Escape | Keysym::Return | Keysym::space) {
                    self.close_overlay();
                }
            }
            Overlay::None => {}
        }
    }

    fn open_with(&mut self, o: OpenWith) {
        let Some(app) = o.list().get(o.at).map(|&i| o.apps[i].clone()) else { return };
        let mut result = app.open(&o.files);
        if o.always {
            result = result.and_then(|_| kinds::choose(&name_of(&o.files[0]), &app.id));
        }
        if let Err(err) = result {
            self.fail(format!("Could not start {}: {err}", app.name));
        }
    }

    fn arrow(&mut self, key: Keysym, mods: Modifiers) {
        let (n, columns) = (self.tab().len(), self.columns());
        if n == 0 {
            return;
        }
        let page = ((self.body().h / self.item_rect(0).h).max(1.0) as usize * columns).max(1);
        let to = match (self.tab().cursor, key) {
            (_, Keysym::Home) => 0,
            (_, Keysym::End) => n - 1,
            (None, _) => 0,
            (Some(at), Keysym::Left) => at.saturating_sub(1),
            (Some(at), Keysym::Right) => at + 1,
            (Some(at), Keysym::Up) if at < columns => at,
            (Some(at), Keysym::Up) => at - columns,
            // From the row above a short last row, go to its end.
            (Some(at), Keysym::Down) if at / columns < (n - 1) / columns => at + columns,
            (Some(at), Keysym::Page_Up) => at.saturating_sub(page),
            (Some(at), Keysym::Page_Down) => at + page,
            (Some(at), _) => at,
        };
        self.tab_mut().land(to.min(n - 1), false, mods.shift);
        self.reveal();
    }

    /// Jumps to the first name that starts with what was just typed.
    fn type_ahead(&mut self, text: &str) {
        if self.prefix.1.elapsed() > Duration::from_millis(900) {
            self.prefix.0.clear();
        }
        self.prefix.0 += &text.to_lowercase();
        self.prefix.1 = Instant::now();
        let prefix = self.prefix.0.clone();
        // The same letter again moves on to the next match.
        let same = prefix.chars().count() > 1 && prefix.chars().all(|c| prefix.starts_with(c));
        let (look, skip) = if same { (prefix.chars().take(1).collect(), self.tab().cursor.map_or(0, |c| c + 1)) } else { (prefix, 0) };
        let n = self.tab().len();
        let hit = (0..n).map(|i| (i + skip) % n).find(|&i| self.tab().get(i).is_some_and(|e| e.name.to_lowercase().starts_with(&look)));
        if let Some(i) = hit {
            self.tab_mut().land(i, false, false);
            self.reveal();
        }
    }
}

/// Reads "~" and relative paths the way a shell would.
fn expand(text: &str) -> PathBuf {
    let text = text.trim();
    match text.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => home().join(rest.trim_start_matches('/')),
        _ => PathBuf::from(text.strip_prefix("file://").unwrap_or(text)),
    }
}

impl liten_win::App for Files {
    type Message = Message;

    fn draw(&mut self, p: &mut Sheet) {
        self.paint(p);
    }

    fn key(&mut self, key: &KeyEvent, mods: Modifiers) {
        if !matches!(self.overlay, Overlay::None) {
            return self.overlay_key(key, mods);
        }
        if let Some((_, field, _)) = self.renaming.as_mut() {
            match field.key(key, mods) {
                Edit::Submit => self.finish_rename(),
                Edit::Cancel => self.renaming = None,
                _ => {}
            }
            return;
        }
        if let Some(field) = self.path_box.as_mut() {
            if key.keysym == Keysym::Tab {
                return Self::complete(field);
            }
            match field.key(key, mods) {
                Edit::Submit => {
                    let to = expand(&field.text());
                    if to.is_dir() {
                        self.path_box = None;
                        self.go(to);
                    } else if to.is_file() {
                        self.path_box = None;
                        self.open_file(&to);
                    } else {
                        self.fail("There is nothing at that location");
                    }
                }
                Edit::Cancel => self.path_box = None,
                _ => {}
            }
            return;
        }
        if let Some(field) = self.searching.as_mut() {
            // Arrows and Enter work on the results while the text keeps the focus.
            let list = matches!(key.keysym, Keysym::Up | Keysym::Down | Keysym::Page_Up | Keysym::Page_Down | Keysym::F2 | Keysym::Return) || mods.alt;
            if !list {
                match field.key(key, mods) {
                    Edit::Changed => return self.search_changed(),
                    Edit::Cancel => return self.stop_search(),
                    Edit::Moved => return,
                    _ => {}
                }
            }
            if key.keysym == Keysym::Return && self.tab().picked.is_empty() && self.tab().len() > 0 {
                self.tab_mut().land(0, false, false);
            }
        }
        let tabs = self.tabs.len();
        let act = match key.keysym {
            Keysym::Return | Keysym::KP_Enter if mods.alt => Act::Details,
            Keysym::Return | Keysym::KP_Enter if mods.ctrl => Act::OpenTab,
            Keysym::Return | Keysym::KP_Enter => Act::Open,
            Keysym::Left if mods.alt => Act::Back,
            Keysym::Right if mods.alt => Act::Forward,
            Keysym::Up if mods.alt => Act::Up,
            Keysym::Home if mods.alt => Act::Go(home()),
            Keysym::Down if mods.alt => Act::Open,
            Keysym::Left | Keysym::Right | Keysym::Up | Keysym::Down | Keysym::Home | Keysym::End | Keysym::Page_Up | Keysym::Page_Down => return self.arrow(key.keysym, mods),
            Keysym::BackSpace => Act::Up,
            Keysym::Escape => return self.tab_mut().clear(),
            Keysym::F2 => Act::Rename,
            Keysym::F4 => Act::Terminal,
            Keysym::F5 => Act::Refresh,
            Keysym::F6 => return self.path_box = Some(Field::new(&self.tab().dir.display().to_string())),
            Keysym::Delete if mods.shift => Act::Delete,
            // Plain Delete only ever moves to the trash.
            Keysym::Delete => Act::Trash,
            Keysym::Tab if mods.ctrl => return self.switch((self.tab + 1) % tabs),
            Keysym::ISO_Left_Tab if mods.ctrl => return self.switch((self.tab + tabs - 1) % tabs),
            Keysym::C if mods.ctrl => Act::CopyPath,
            Keysym::N if mods.ctrl => Act::NewFolder,
            Keysym::D if mods.ctrl => Act::Duplicate,
            Keysym::Z if mods.ctrl => Act::Redo,
            Keysym::a if mods.ctrl => Act::SelectAll,
            Keysym::c if mods.ctrl => Act::Copy,
            Keysym::d if mods.ctrl => Act::Bookmark(self.tab().dir.clone()),
            Keysym::f if mods.ctrl => Act::Search,
            Keysym::h if mods.ctrl => Act::Hidden,
            Keysym::i if mods.ctrl => Act::Invert,
            Keysym::l if mods.ctrl => return self.path_box = Some(Field::new(&self.tab().dir.display().to_string())),
            Keysym::n if mods.ctrl => Act::OpenWindow,
            Keysym::r if mods.ctrl => Act::Refresh,
            Keysym::t if mods.ctrl => Act::NewTab,
            Keysym::v if mods.ctrl => Act::Paste,
            Keysym::w if mods.ctrl => Act::CloseTab(self.tab),
            Keysym::x if mods.ctrl => Act::Cut,
            Keysym::y if mods.ctrl => Act::Redo,
            Keysym::z if mods.ctrl => Act::Undo,
            Keysym::_1 if mods.ctrl => Act::ListView(false),
            Keysym::_2 if mods.ctrl => Act::ListView(true),
            Keysym::plus | Keysym::equal if mods.ctrl => Act::Zoom(1),
            Keysym::minus if mods.ctrl => Act::Zoom(-1),
            Keysym::space if self.prefix.0.is_empty() || self.prefix.1.elapsed() > Duration::from_millis(900) => Act::Preview,
            _ => {
                let text = typed(key, mods);
                if !text.is_empty() {
                    self.type_ahead(&text);
                }
                return;
            }
        };
        self.act(act);
    }

    fn pointer(&mut self, event: Pointer, mods: Modifiers) -> bool {
        self.mods = mods;
        self.pointed(event, mods)
    }

    fn message(&mut self, message: Message) {
        let order = self.order;
        match message {
            Message::Thumb(path, time, made) => self.thumbs.finished(path, time, made),
            Message::Changed => {
                self.tab_mut().reload(order);
                // The folder itself was deleted or its disk removed: go to the nearest one left.
                if self.tab().error.is_some() && !self.tab().dir.exists() {
                    let up = self.tab().dir.ancestors().find(|a| a.is_dir()).map_or_else(home, PathBuf::from);
                    self.show(up);
                }
            }
            Message::Found(id, found) if id == self.search_id.load(Relaxed) => self.tab_mut().add_found(found, order),
            Message::SearchOver(id) if id == self.search_id.load(Relaxed) => self.search_busy = false,
            Message::Found(..) | Message::SearchOver(_) | Message::Progress => {}
            Message::Disks(disks) => {
                self.rows = places::rows(&disks);
                self.disks = disks;
            }
            Message::Mounted(Ok(Some(dir))) => {
                self.toast = None;
                self.go(dir);
            }
            Message::Mounted(Ok(None)) => self.say("The disk can be unplugged"),
            Message::Mounted(Err(err)) => self.fail(format!("That did not work: {err}")),
            Message::Done(id, outcome) => self.finished_job(id, *outcome),
            Message::Size(id, size, files, over) => {
                if let Overlay::Details(d) = &mut self.overlay {
                    if let Some(row) = d.rows.iter_mut().find(|r| r.0 == "Size" && d.id == id) {
                        let count = if files == 1 { String::new() } else { format!(", {files} files") };
                        row.1 = format!("{}{count}{}", human(size), if over { "" } else { "…" });
                    }
                }
            }
            Message::Preview(path, content) => {
                if let Overlay::Preview(shown, slot) = &mut self.overlay {
                    if *shown == path {
                        *slot = content;
                    }
                }
            }
        }
    }

    fn tick(&mut self) -> bool {
        self.ticks += 1;
        let mut dirty = false;
        if self.toast.as_ref().is_some_and(Toast::over) {
            self.toast = None;
            dirty = true;
        }
        // Disks come and go; bookmarks may be edited by other programs.
        if self.ticks % 5 == 0 {
            self.look_for_disks();
        }
        dirty
    }

    fn cursor(&self) -> CursorIcon {
        match (&self.drag, &self.hover) {
            (Drag::Carry { .. }, _) if self.drop.is_none() => CursorIcon::NoDrop,
            (Drag::Carry { .. }, _) if self.mods.ctrl => CursorIcon::Copy,
            (Drag::Carry { .. }, _) => CursorIcon::Grabbing,
            (_, Some(Hot::Field)) => CursorIcon::Text,
            (_, Some(_)) if matches!(self.overlay, Overlay::None) => CursorIcon::Pointer,
            _ => CursorIcon::Default,
        }
    }

    fn title(&self) -> String {
        if self.in_trash() { "Trash".into() } else { name_of(&self.tab().dir) }
    }

    fn can_close(&mut self) -> bool {
        if self.jobs.is_empty() {
            return true;
        }
        self.fail("Files are still being copied. Cancel that first, or wait for it to finish");
        false
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    liten_win::settings();
    let target = std::env::args().nth(1).map_or_else(home, |a| expand(&a));
    let target = std::path::absolute(&target).unwrap_or(target);
    if target == trash_dir() {
        fs::create_dir_all(&target)?;
    }
    // Given a file, open its folder with the file selected.
    let (dir, select) = if target.is_dir() { (target, None) } else { (target.parent().map_or_else(home, PathBuf::from), Some(target)) };
    let (sender, messages) = channel();
    let files = Files::new(dir, select, sender)?;
    liten_win::run("liten-files", (940, 600), files, messages)
}

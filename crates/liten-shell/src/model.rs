//! Everything the shell knows and shows, apart from the Wayland side of things.

use std::{
    collections::HashMap,
    path::PathBuf,
    time::{Duration, Instant},
};

use liten_draw::config::{self, Config};
use liten_win::{
    widgets::{Field, Menu, Scroll},
    Rect,
};

use crate::{
    apps::App,
    find::Row,
    media::Track,
    notify::Note,
    sys::{Device, Network, Radios, Sink, Sound, Stats, Status},
    tray,
};

/// One surface of each kind exists at most.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Wallpaper,
    Clock,
    Stats,
    Bar,
    Dock,
    Toasts,
    Osd,
    Launcher,
    Controls,
    Calendar,
    Clipboard,
    Help,
    Power,
    Menu,
}

impl Kind {
    /// Popups take the keyboard, and only one is open at a time.
    pub fn popup(self) -> bool {
        use Kind::*;
        matches!(self, Launcher | Controls | Calendar | Clipboard | Help | Power | Menu)
    }
}

/// Everything a click, a menu or the launcher can do.
#[derive(Clone, PartialEq, Debug)]
pub enum Act {
    /// Takes up space so that a click there is not a click outside.
    Nothing,
    Open(Kind),
    // Windows and workspaces
    Workspace(u8),
    Tiling,
    Overview,
    Desktop,
    Focus(u32),
    CloseWindow(u32),
    CloseAll(String),
    // Programs
    App(String),
    Start(String),
    StartAction(String, usize),
    Pin(String),
    Unpin(String),
    Terminal(String),
    Show(PathBuf),
    Web(String),
    Copy(String),
    Row(usize),
    // Controls
    Page(Page),
    Wifi,
    Bluetooth,
    Dark,
    NightLight,
    Quiet,
    /// Keeps the computer from sleeping.
    Caffeine,
    /// Nobody gets to see the screen any longer.
    StopSharing,
    Profile,
    Slide(Slider),
    Mute,
    MuteMic,
    Media(&'static str),
    Network(usize),
    Join,
    Device(usize),
    /// Look for Bluetooth devices that are not known yet.
    Scan,
    Sink(u32),
    Field,
    Settings(&'static str),
    Set(&'static str, &'static str),
    Screenshot(&'static str),
    Lock,
    /// Does it.
    Power(Power),
    /// Shows the choices with this one picked.
    Ask(Power),
    // Calendar and notifications
    Month(i32),
    Note(u32),
    NoteAction(u32, String),
    Dismiss(u32),
    ClearNotes,
    // Clipboard
    Clip(usize),
    Forget(usize),
    ClearClips,
    // Tray
    Tray(String),
    TrayClick(String, i32),
}

#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum Page {
    #[default]
    Main,
    Wifi,
    Bluetooth,
    Sound,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Slider {
    Volume,
    Mic,
    Brightness,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Power {
    Lock,
    LogOut,
    Sleep,
    Restart,
    Off,
}

pub const POWER: [(Power, &str, &str); 5] = [
    (Power::Lock, "lock", "Lock"),
    (Power::LogOut, "logout", "Log out"),
    (Power::Sleep, "moon", "Sleep"),
    (Power::Restart, "restart", "Restart"),
    (Power::Off, "power", "Power off"),
];

#[derive(Clone, PartialEq, Debug, Default)]
pub struct Window {
    pub id: u32,
    pub workspace: u8,
    pub focused: bool,
    pub minimized: bool,
    pub urgent: bool,
    pub app_id: String,
    pub title: String,
}

/// Reads what the compositor says after "windows": five fields for each, separated by tabs.
pub fn windows(text: &str) -> Vec<Window> {
    let fields: Vec<&str> = text.split('\t').skip(1).collect();
    let window = |f: &[&str]| {
        Some(Window {
            id: f[0].parse().ok()?,
            workspace: f[1].parse().ok()?,
            focused: f[2].contains('f'),
            minimized: f[2].contains('m'),
            urgent: f[2].contains('u'),
            app_id: f[3].into(),
            title: f[4].into(),
        })
    };
    fields.chunks_exact(5).filter_map(window).collect()
}

pub struct Toast {
    pub note: Note,
    pub born: Instant,
    /// Time left, which stands still while the pointer is over it.
    pub left: Option<Duration>,
}

/// The pill that shows a level for a moment.
pub struct Osd {
    pub icon: &'static str,
    /// `None` shows words instead of a bar.
    pub level: Option<f32>,
    pub text: String,
    pub until: Instant,
}

pub struct Drag {
    pub id: String,
    pub start: (f32, f32),
    pub at: (f32, f32),
    pub moving: bool,
}

#[derive(Default)]
pub struct Dock {
    /// The pointer, in surface coordinates.
    pub x: Option<f32>,
    pub last_x: f32,
    /// How far the icons have grown (0 to 1) and how far the dock has come up (0 to 1).
    pub grown: f32,
    pub shown: f32,
    /// When the pointer left, for hiding it.
    pub left: Option<Instant>,
    pub bounce: Option<(String, Instant)>,
    pub drag: Option<Drag>,
}

pub struct Model {
    pub config: Config,
    pub nested: bool,
    /// Sizes of the display in use and of the main one, which has the dock.
    pub screen: (f32, f32),
    pub home: (f32, f32),
    pub apps: Vec<App>,
    pub pinned: Vec<String>,
    /// How often each program was started from here.
    pub uses: HashMap<String, u32>,
    pub windows: Vec<Window>,
    pub active: u8,
    pub occupied: Vec<u8>,
    pub tiling: bool,
    /// The compositor holds the sleep timer back.
    pub caffeine: bool,
    /// Some program is watching the screen or a window.
    pub sharing: bool,
    /// The screen is locked, so what is new goes on the lock screen.
    pub locked: bool,
    pub status: Status,
    pub stats: Stats,
    pub sound: Sound,
    pub brightness: Option<f32>,
    pub radios: Radios,
    pub networks: Option<Vec<Network>>,
    pub devices: Option<Vec<Device>>,
    pub sinks: Vec<Sink>,
    pub track: Option<Track>,
    pub notes: Vec<Note>,
    pub unread: usize,
    pub toasts: Vec<Toast>,
    pub tray: Vec<tray::Icon>,
    pub clips: Vec<String>,
    pub osd: Option<Osd>,
    pub dock: Dock,
    // What the open popup is showing
    pub field: Field,
    pub rows: Vec<Row>,
    pub files: Vec<PathBuf>,
    pub selected: usize,
    pub scroll: Scroll,
    pub page: Page,
    /// The network whose password is being asked for.
    pub joining: Option<String>,
    /// The network or device being connected.
    pub busy: Option<String>,
    pub scanning: bool,
    pub trouble: Option<String>,
    pub month: i32,
    pub menu: Option<Menu<Act>>,
}

impl Model {
    pub fn new(config: Config) -> Self {
        let status = crate::sys::status(config.get("clock"));
        Self {
            nested: std::env::var_os("LITEN_NESTED").is_some(),
            screen: (1280.0, 800.0),
            home: (1280.0, 800.0),
            apps: Vec::new(),
            pinned: crate::apps::pinned(),
            uses: uses(),
            windows: Vec::new(),
            active: 1,
            occupied: Vec::new(),
            tiling: false,
            caffeine: false,
            sharing: false,
            locked: false,
            status,
            stats: Stats::default(),
            sound: Sound::default(),
            brightness: None,
            radios: Radios::default(),
            networks: None,
            devices: None,
            sinks: Vec::new(),
            track: None,
            notes: Vec::new(),
            unread: 0,
            toasts: Vec::new(),
            tray: Vec::new(),
            clips: Vec::new(),
            osd: None,
            dock: Dock { shown: if config.on("dock_autohide") { 0.0 } else { 1.0 }, ..Dock::default() },
            field: Field::default(),
            rows: Vec::new(),
            files: Vec::new(),
            selected: 0,
            scroll: Scroll::default(),
            page: Page::Main,
            joining: None,
            busy: None,
            scanning: false,
            trouble: None,
            month: 0,
            menu: None,
            config,
        }
    }

    /// Without a sleep timer there is nothing for caffeine to hold back.
    pub fn may_sleep(&self) -> bool {
        self.config.idle_minutes("lock_after").or(self.config.idle_minutes("sleep_after")).is_some()
    }

    pub fn app(&self, id: &str) -> Option<&App> {
        self.apps.iter().find(|a| a.id == id)
    }

    /// The entry a window belongs to.
    pub fn app_of(&self, app_id: &str) -> Option<&App> {
        self.apps.iter().find(|a| a.id.eq_ignore_ascii_case(app_id)).or_else(|| self.apps.iter().find(|a| a.matches(app_id)))
    }

    /// Windows of the dock entry `id`, which is a desktop id or, for unknown programs, an app id.
    pub fn windows_of<'a>(&'a self, id: &'a str) -> impl Iterator<Item = &'a Window> {
        self.windows.iter().filter(move |w| match self.app_of(&w.app_id) {
            Some(app) => app.id == id,
            None => w.app_id == id,
        })
    }

    pub fn focused(&self) -> Option<&Window> {
        self.windows.iter().find(|w| w.focused)
    }

    pub fn used(&mut self, id: &str) {
        *self.uses.entry(id.to_string()).or_default() += 1;
        let text: String = self.uses.iter().map(|(id, n)| format!("{n} {id}\n")).collect();
        let _ = config::write_atomic(&config::state_dir().join("launches"), &text);
    }

    /// Clears what belongs to one popup, ready for the next.
    pub fn reset_popup(&mut self) {
        self.field = Field::default();
        self.rows.clear();
        self.selected = 0;
        self.scroll = Scroll::default();
        self.page = Page::Main;
        self.joining = None;
        self.trouble = None;
        self.month = 0;
        self.menu = None;
    }
}

fn uses() -> HashMap<String, u32> {
    let text = std::fs::read_to_string(config::state_dir().join("launches")).unwrap_or_default();
    text.lines().filter_map(|l| l.split_once(' ')).filter_map(|(n, id)| Some((id.to_string(), n.parse().ok()?))).collect()
}

/// Where something can be clicked.
#[derive(Clone, Debug)]
pub struct Area {
    pub rect: Rect,
    pub act: Act,
}

/// The topmost area at a point, which is the last one drawn.
pub fn hit(areas: &[Area], x: f32, y: f32) -> Option<&Area> {
    areas.iter().rev().find(|a| a.rect.has(x, y))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_window_lists() {
        let list = windows("windows\t3\t1\t-f\tfoot\tshell \u{2013} a b\t7\t2\t-mu\torg.x\t");
        assert_eq!(list.len(), 2);
        assert!(list[0].focused && !list[0].minimized);
        assert_eq!((list[1].id, list[1].workspace, list[1].minimized, list[1].urgent), (7, 2, true, true));
        assert!(windows("windows").is_empty());
    }

    #[test]
    fn the_last_area_wins() {
        let area = |x, act| Area { rect: Rect::new(x, 0.0, 20.0, 20.0), act };
        let areas = [area(0.0, Act::Lock), area(10.0, Act::Desktop)];
        assert_eq!(hit(&areas, 12.0, 5.0).unwrap().act, Act::Desktop);
        assert_eq!(hit(&areas, 5.0, 5.0).unwrap().act, Act::Lock);
        assert!(hit(&areas, 30.0, 5.0).is_none());
    }
}

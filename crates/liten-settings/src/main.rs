//! Liten Settings. Rows come from the shared option table; changes apply at once.

mod screens;

use std::{
    path::{Path, PathBuf},
    process::Command,
};

use liten_draw::{
    alpha, apply, border, circle, clear,
    config::{self, Config, OPTIONS},
    icon, image_cover,
    live::{self, Kind, Live},
    lock::{self, User},
    mix, round_rect, shortcuts, theme, wallpaper, Rgba, Text, Theme, Weight,
};
use liten_win::{
    channel,
    widgets::{button, toggle, Answer, Edit, Field, Item, Menu, Picked, Scroll, Style, Toast},
    Button, CursorIcon, KeyEvent, Keysym, Modifiers, Sheet, Pointer, Rect, Sender,
};
use tiny_skia::Pixmap;

use screens::{Change, Hit, Screens};

const SIDE: f32 = 206.0;

struct Page {
    name: &'static str,
    icon: &'static str,
    /// Cards with a title and the settings in them.
    cards: &'static [(&'static str, &'static [&'static str])],
}

const PAGES: &[Page] = &[
    Page { name: "Appearance", icon: "palette", cards: &[("Colours", &["theme", "accent"]), ("Wallpaper", &["wallpaper"]), ("Effects", &["animations", "night_light"])] },
    Page { name: "Displays", icon: "displays", cards: &[] },
    Page { name: "Desktop", icon: "desktop", cards: &[("Top bar", &["bar_style", "bar_displays", "clock"]), ("On the desktop", &["desktop_clock", "desktop_stats"])] },
    Page { name: "Dock", icon: "dock", cards: &[("Look", &["dock_background", "dock_size", "dock_zoom"]), ("Behaviour", &["dock_autohide"])] },
    Page { name: "Windows", icon: "windows", cards: &[("Title bars", &["buttons"]), ("Behaviour", &["snap", "focus_follows_mouse"]), ("Tiling", &["tiling", "gaps"])] },
    Page { name: "Keyboard", icon: "keyboard", cards: &[("Typing", &["layout", "repeat_delay", "repeat_rate"]), ("Shortcuts", &["mod"])] },
    Page { name: "Mouse & touchpad", icon: "mouse", cards: &[("", &["pointer_speed", "natural_scroll", "tap_to_click"])] },
    Page { name: "Lock & sleep", icon: "lock", cards: &[("Sleep timer", &["sleep_timer", "lock_after", "sleep_after"]), ("Lock screen", &["lock_notes", "lock_on_lid"]), ("Lock screen wallpaper", &["lock_wallpaper"])] },
    Page { name: "Privacy", icon: "eye-off", cards: &[("", &["dnd", "clipboard_history"])] },
    Page { name: "Apps", icon: "grid", cards: &[("Terminal", &["term_size", "term_opacity"]), ("Editor", &["edit_size"])] },
    Page { name: "Shortcuts", icon: "bolt", cards: &[] },
    Page { name: "About", icon: "info", cards: &[] },
];

/// A line of explanation where the name alone leaves questions.
fn detail(key: &str) -> &'static str {
    match key {
        // Only for searching: the pictures speak for themselves.
        "wallpaper" => "Background picture, or an animated video or scene from Wallpaper Engine",
        "accent" => "Automatic picks a colour out of the wallpaper",
        "night_light" => "Warmer colours that are easier on the eyes at night",
        "desktop_stats" => "Processor and memory use behind your windows",
        "dock_autohide" => "Slides away until the pointer touches the bottom edge",
        "dock_background" => "Clear leaves only the icons, straight on the wallpaper",
        "bar_displays" => "For when there is more than one",
        "dock_zoom" => "How much icons grow under the pointer",
        "snap" => "Drag a window to an edge to fill half of the screen",
        "focus_follows_mouse" => "Type into whichever window the pointer is over",
        "tiling" => "Arrange windows side by side instead of overlapping",
        "mod" => "Held down for shortcuts. Automatic is Super, or Alt inside a window",
        "natural_scroll" => "Content follows your fingers, as on a phone",
        "clipboard_history" => "Press the shortcut key and V to paste something copied earlier",
        "dnd" => "Notifications wait quietly in the list",
        "sleep_timer" => "When nobody is there. Caffeine, next to the notifications, pauses it",
        "lock_notes" => "Safe leaves out chats, mail, web sites, codes and passwords",
        "term_opacity" => "Lets the wallpaper shine through",
        _ => "",
    }
}

/// What a stored value is called on screen.
fn name(key: &str, value: &str) -> String {
    let fixed = match (key, value) {
        ("dock_size", "36") => "Small",
        ("dock_size", "48") => "Medium",
        ("dock_size", "60") => "Large",
        ("bar_displays", "all") => "All displays",
        ("bar_displays", "main") => "The main one",
        ("dock_zoom", "0") => "Off",
        ("dock_zoom", "0.35") => "A little",
        ("dock_zoom", "0.6") => "Medium",
        ("dock_zoom", "0.9") => "A lot",
        ("pointer_speed", "-0.6") => "Slowest",
        ("pointer_speed", "-0.3") => "Slow",
        ("pointer_speed", "0") => "Normal",
        ("pointer_speed", "0.3") => "Fast",
        ("pointer_speed", "0.6") => "Fastest",
        ("repeat_delay", "200") => "Short",
        ("repeat_delay", "300") => "Normal",
        ("repeat_delay", "450") => "Long",
        ("repeat_delay", "600") => "Longest",
        ("repeat_rate", "15") => "Slow",
        ("repeat_rate", "30") => "Normal",
        ("repeat_rate", "45") => "Fast",
        ("repeat_rate", "60") => "Fastest",
        ("clock", "24h") => "24 hours",
        ("clock", "12h") => "12 hours",
        ("clock", "seconds") => "With seconds",
        ("lock_after" | "sleep_after", "off") => "Never",
        ("lock_wallpaper", "desktop") => "Same as the desktop",
        ("lock_wallpaper", "engine") => "Wallpaper Engine",
        ("lock_notes", "all") => "All",
        ("lock_notes", "safe") => "Safe",
        ("gaps", "0") => "None",
        ("term_opacity", "1") => "Solid",
        (_, "auto") => "Automatic",
        ("layout", code) => liten_draw::config::layout_name(code),
        _ => "",
    };
    match (fixed, key) {
        ("", "lock_after" | "sleep_after") => format!("{value} min"),
        ("", "term_opacity") => value.parse::<f32>().map_or(value.into(), |v| format!("{:.0}%", v * 100.0)),
        ("", _) => {
            let mut letters = value.chars();
            letters.next().map_or(String::new(), |c| c.to_uppercase().collect::<String>() + letters.as_str())
        }
        (fixed, _) => fixed.into(),
    }
}

fn label(key: &str) -> &'static str {
    match key {
        "repeat_rate" => "Repeat speed",
        "repeat_delay" => "Delay before a held key repeats",
        "lock_after" => "Lock the screen after",
        "sleep_after" => "Sleep after",
        _ => OPTIONS.iter().find(|o| o.0 == key).map_or("", |o| o.1),
    }
}

/// What a picture is for.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Purpose {
    Desktop,
    Lock,
    /// The user's own picture.
    Face,
}

#[derive(Clone, PartialEq, Debug)]
enum Hot {
    Page(usize),
    Set(&'static str, String),
    /// Opens a list of choices.
    Choices(&'static str),
    Picture(Purpose, PathBuf),
    Browse(Purpose),
    /// Something for WallpaperEngine-Linux to show on the desktop.
    Live(PathBuf),
    /// Opens that app.
    Engine,
    EditKeys,
    Screen(Hit),
}

/// What is behind an entry of an open menu.
#[derive(Clone)]
enum Choice {
    Option(&'static str, &'static str),
    Display(Change),
}

/// Words that lead to the pages which are not made of settings.
const LEADS: &[(&str, &str)] = &[
    ("Displays", "displays monitors screens resolution refresh rate hz scale size of everything rotation turn hdr brightness adaptive sync vrr freesync main arrange"),
    ("Lock & sleep", "lock screen profile picture avatar photo face user wallpaper engine live caffeine suspend idle"),
    ("Shortcuts", "shortcuts keys keyboard hotkeys bindings"),
    ("About", "about version system computer kernel memory processor"),
];

enum Message {
    /// A small version of one of the user's pictures.
    Thumb(PathBuf, Pixmap),
    /// What the file chooser came back with.
    Chosen(Purpose, PathBuf),
    /// Something from the library of WallpaperEngine-Linux, with a small version of its preview.
    Live(Live, Option<Pixmap>),
}

struct Settings {
    text: Text,
    config: Config,
    page: usize,
    search: Field,
    /// Whether typing goes to the search box.
    searching: bool,
    search_box: Rect,
    scroll: Scroll,
    window: (f32, f32),
    hot: Vec<(Rect, Hot)>,
    hover: Option<Hot>,
    menu: Option<Menu<Choice>>,
    toast: Option<Toast>,
    pictures: Vec<(PathBuf, Pixmap)>,
    presets: Vec<(&'static str, Pixmap)>,
    live: Vec<(Live, Option<Pixmap>)>,
    /// What another program shows on the desktop, as far as we know, and a small version of it.
    playing: Option<(Option<PathBuf>, Option<Pixmap>)>,
    /// Whether WallpaperEngine-Linux is installed, and whether something is there for scenes.
    engine: (bool, bool),
    user: User,
    face: Option<Pixmap>,
    about: Vec<(&'static str, String)>,
    screens: Screens,
    sender: Sender<Message>,
}

impl Settings {
    fn set(&mut self, key: &str, value: &str) {
        // Starts from the file, so that changes made elsewhere are kept.
        match Config::update(key, value) {
            Ok(config) => self.config = config,
            Err(err) => self.toast = Some(Toast::new(format!("Not saved: {err}"), true)),
        }
        apply(&self.config);
    }

    fn choose(&mut self, purpose: Purpose, path: &Path) {
        let done = match purpose {
            Purpose::Desktop => wallpaper::choose(path),
            Purpose::Lock => lock::choose(path),
            Purpose::Face => lock::choose_face(path).map(|()| {
                self.face = lock::face(&self.user.login);
                self.config.clone()
            }),
        };
        match done {
            Ok(config) => {
                self.config = config;
                apply(&self.config);
            }
            Err(err) => self.toast = Some(Toast::new(format!("Could not use it: {err}"), true)),
        }
    }

    fn said(&mut self, done: std::io::Result<()>, good: &str) {
        self.toast = Some(match done {
            Ok(()) => Toast::new(good, false),
            Err(err) => Toast::new(err.to_string(), true),
        });
    }

    /// Looks at what another program shows on the desktop.
    fn look_at_desktop(&mut self) {
        self.playing = live::active().then(|| (live::current(), live::still(None).and_then(|f| wallpaper::load_image(&f, 320))));
        if let Some((Some(path), Some(small))) = &self.playing {
            live::remember(path, small);
            // The next time there is something to see before it is chosen.
            if let Some(known) = self.live.iter_mut().find(|l| l.0.path == *path && l.0.preview.is_none()) {
                known.1 = Some(small.clone());
            }
        }
    }

    fn chosen(&mut self, choice: Choice) {
        self.menu = None;
        match choice {
            Choice::Option(key, value) => self.set(key, value),
            Choice::Display(change) => self.change_display(change),
        }
    }

    /// `r` is where it is, and `at` the pointer.
    fn act(&mut self, hot: Hot, r: Rect, at: (f32, f32)) {
        match hot {
            Hot::Page(i) => {
                self.page = i;
                self.scroll.offset = 0.0;
                self.search.set("");
                self.searching = false;
            }
            Hot::Set(key, value) => {
                if key == "wallpaper" {
                    live::stop();
                    self.playing = None;
                }
                self.set(key, &value);
            }
            Hot::Choices(key) => {
                let Some(option) = OPTIONS.iter().find(|o| o.0 == key) else { return };
                let now = self.config.get(key);
                let items = option.3.iter().map(|v| Item::new(Choice::Option(option.0, *v), if *v == now { "check" } else { "" }, name(key, v), "")).collect();
                self.menu = Some(Menu::new(&self.text, items, r.x, r.bottom() + 4.0, self.window));
            }
            Hot::Picture(purpose, path) => self.choose(purpose, &path),
            Hot::Live(path) => {
                let done = live::apply(&path);
                self.said(done, "It takes a moment to start");
                self.playing = Some((Some(path), None));
            }
            Hot::Engine => {
                let done = live::open_app();
                self.said(done, "Opening Wallpaper Engine");
            }
            Hot::Browse(purpose) => {
                let sender = self.sender.clone();
                std::thread::spawn(move || {
                    if let Some(path) = browse() {
                        let _ = sender.send(Message::Chosen(purpose, path));
                    }
                });
            }
            Hot::Screen(hit) => self.hit_display(hit, r, at),
            Hot::EditKeys => {
                let file = config::dir().join("keys");
                if !file.exists() {
                    let _ = config::write_atomic(&file, KEYS_FILE);
                }
                let _ = liten_win::spawn(Command::new(config::sibling("liten-edit")).arg(file));
            }
        }
    }

    /// Settings that fit the search, with the page they are on.
    fn results(&self) -> Vec<(&'static str, Vec<&'static str>)> {
        let words = self.search.text().to_lowercase();
        let fits = |key: &&str, page: &Page| {
            let choices = OPTIONS.iter().find(|o| o.0 == *key).map_or(String::new(), |o| o.3.iter().map(|v| name(key, v)).collect::<Vec<_>>().join(" "));
            let all = format!("{} {} {} {choices}", label(key), detail(key), page.name).to_lowercase();
            words.split_whitespace().all(|w| all.contains(w))
        };
        PAGES
            .iter()
            .map(|page| (page.name, page.cards.iter().flat_map(|c| c.1).copied().filter(|k| fits(k, page)).collect::<Vec<_>>()))
            .filter(|r| !r.1.is_empty())
            .collect()
    }

    /// How tall a setting's row is within a card this wide.
    fn height(&self, key: &str, w: f32) -> f32 {
        match key {
            "theme" => 156.0,
            "accent" => 92.0,
            "wallpaper" | "lock_wallpaper" => {
                let (columns, _, h) = grid(w);
                let rows = |n: usize| n.div_ceil(columns) as f32 * (h + 10.0);
                let own = if self.pictures.is_empty() { 0.0 } else { 34.0 + rows(self.pictures.len()) };
                // The lock screen has "same as the desktop" where the desktop has "plain".
                let live = 34.0 + rows(self.live.len()) + 24.0;
                26.0 + rows(self.presets.len()) + own + live + 48.0
            }
            _ if detail(key).is_empty() => 50.0,
            _ => 62.0,
        }
    }

    fn put(&mut self, r: Rect, hot: Hot) -> bool {
        let hover = self.hover.as_ref() == Some(&hot);
        self.hot.push((r, hot));
        hover
    }

    fn paint_row(&mut self, p: &mut Sheet, key: &'static str, r: Rect) {
        let c = theme();
        let Some(&(key, _, _, choices)) = OPTIONS.iter().find(|o| o.0 == key) else { return };
        let now = self.config.get(key).to_string();
        match key {
            "theme" => return self.paint_themes(p, r, &now),
            "accent" => return self.paint_accents(p, r, &now, choices),
            "wallpaper" => return self.paint_wallpapers(p, r, &now, Purpose::Desktop),
            "lock_wallpaper" => return self.paint_wallpapers(p, r, &now, Purpose::Lock),
            _ => {}
        }
        // Without the timer its times mean nothing.
        let off = matches!(key, "lock_after" | "sleep_after") && !self.config.on("sleep_timer");
        let c = if off { Theme { text: alpha(c.muted, 120), accent: c.raised, ink: c.muted, ..c } } else { c };
        let mid = r.mid().1;
        let about = detail(key);
        // Leave out what the control needs on the right.
        let widths: Vec<f32> = choices.iter().map(|v| self.text.width(&name(key, v), 12.5) + 22.0).collect();
        let switch = choices == ["off", "on"];
        let wide: f32 = widths.iter().sum();
        let segmented = choices.len() <= 5 && wide < r.w * 0.62;
        let control = if switch { 40.0 } else if segmented { wide + 6.0 } else { 170.0 };
        let room = r.w - control - 52.0;
        let y = if about.is_empty() { mid } else { mid - 10.0 };
        self.text.draw(p, &self.text.fit(label(key), 13.5, room), r.x + 18.0, y, 13.5, c.text);
        self.text.draw(p, &self.text.fit(about, 11.5, room), r.x + 18.0, mid + 10.0, 11.5, c.muted);
        let left = r.right() - 18.0 - control;
        if switch {
            toggle(p, left, mid - 11.0, now == "on");
            // The whole row works, which is easier to hit.
            let next = if now == "on" { "off" } else { "on" };
            self.put(r, Hot::Set(key, next.into()));
        } else if segmented {
            let track = Rect::new(left, mid - 16.0, control, 32.0);
            track.fill(p, 9.0, c.window);
            let mut x = left + 3.0;
            for (value, w) in choices.iter().zip(widths) {
                let seg = Rect::new(x, mid - 13.0, w, 26.0);
                let on = *value == now;
                let hover = !off && self.put(seg, Hot::Set(key, value.to_string()));
                if on || hover {
                    seg.fill(p, 7.0, if on { c.accent } else { c.raised });
                }
                self.text.centre(p, &name(key, value), seg.mid().0, mid, 12.5, if on { c.ink } else { c.text }, Weight::Regular);
                x += w;
            }
        } else {
            let field = Rect::new(left, mid - 16.0, control, 32.0);
            let hover = self.put(field, Hot::Choices(key));
            field.fill(p, 9.0, if hover { c.hover } else { c.window });
            self.text.draw(p, &self.text.fit(&name(key, &now), 13.0, control - 44.0), left + 13.0, mid, 13.0, c.text);
            icon(p, "down", field.right() - 18.0, mid, 14.0, c.muted);
        }
    }

    fn paint_themes(&mut self, p: &mut Sheet, r: Rect, now: &str) {
        let c = theme();
        let each = ((r.w - 36.0 + 12.0) / 3.0).min(200.0);
        for (i, (value, back, bar, line)) in [
            ("dark", [30, 30, 42, 255], [49, 50, 68, 255], [120, 124, 150, 255]),
            ("light", [240, 241, 246, 255], [255, 255, 255, 255], [160, 164, 184, 255]),
            ("black", [0, 0, 0, 255], [26, 26, 30, 255], [110, 110, 120, 255]),
        ]
        .into_iter()
        .enumerate()
        {
            let card = Rect::new(r.x + 18.0 + i as f32 * each, r.y + 18.0, each - 12.0, 90.0);
            let hover = self.put(Rect { h: 122.0, ..card }, Hot::Set("theme", value.into()));
            card.fill(p, 10.0, back);
            // A tiny window.
            round_rect(p, card.x + 14.0, card.y + 16.0, card.w - 28.0, card.h - 16.0, 6.0, bar);
            for (n, dot) in [[255, 189, 46, 255], [39, 201, 63, 255], [255, 95, 86, 255]].into_iter().enumerate() {
                circle(p, card.x + 24.0 + n as f32 * 9.0, card.y + 25.0, 2.6, dot);
            }
            for (n, w) in [0.55, 0.7, 0.4].into_iter().enumerate() {
                round_rect(p, card.x + 22.0, card.y + 38.0 + n as f32 * 13.0, (card.w - 44.0) * w, 5.0, 2.5, if n == 0 { c.accent } else { line });
            }
            let on = now == value;
            card.outline(p, 10.0, if on { 2.5 } else { 1.0 }, if on { c.accent } else if hover { c.muted } else { c.border });
            self.text.centre(p, &name("theme", value), card.mid().0, card.bottom() + 18.0, 13.0, if on { c.text } else { c.muted }, if on { Weight::Bold } else { Weight::Regular });
        }
    }

    fn paint_accents(&mut self, p: &mut Sheet, r: Rect, now: &str, choices: &[&'static str]) {
        let c = theme();
        self.text.draw(p, label("accent"), r.x + 18.0, r.y + 20.0, 13.5, c.text);
        self.text.draw(p, &self.text.fit(detail("accent"), 11.5, r.w - 36.0), r.x + 18.0, r.y + 38.0, 11.5, c.muted);
        for (i, value) in choices.iter().enumerate() {
            let (x, y) = (r.x + 32.0 + i as f32 * 38.0, r.y + 66.0);
            let on = now == *value;
            let hover = self.put(Rect::new(x - 17.0, y - 17.0, 34.0, 34.0), Hot::Set("accent", value.to_string()));
            let color = liten_draw::accent_of(value, &self.config);
            if on || hover {
                liten_draw::arc(p, x, y, 14.5, 2.0, 1.0, if on { c.text } else { c.muted });
            }
            circle(p, x, y, 11.0, color);
            if *value == "auto" {
                self.text.centre(p, "A", x, y, 12.0, [20, 20, 28, 255], Weight::Bold);
            }
        }
    }

    /// The pictures to choose from, for the desktop or for the lock screen.
    fn paint_wallpapers(&mut self, p: &mut Sheet, r: Rect, now: &str, purpose: Purpose) {
        let c = theme();
        let locked = purpose == Purpose::Lock;
        let key = if locked { "lock_wallpaper" } else { "wallpaper" };
        let (columns, w, h) = grid(r.w);
        let cell = |i: usize, top: f32| Rect::new(r.x + 18.0 + (i % columns) as f32 * (w + 10.0), top + (i / columns) as f32 * (h + 10.0), w, h);
        let desktop = wallpaper::custom_file(&self.config).filter(|_| self.config.get("wallpaper") == "custom");
        let playing = self.playing.as_ref().map(|p| p.0.clone().unwrap_or_default());
        // While another program draws the wallpaper none of our own is in use.
        let now = if !locked && playing.is_some() { "" } else { now };
        let own = match (locked, now) {
            (false, _) => playing.clone().or(desktop.clone()),
            (true, "custom" | "engine") => Some(PathBuf::from(self.config.get("lock_wallpaper_file"))),
            _ => None,
        };
        let mut top = r.y + 18.0;
        let mut at = 0;
        if locked {
            let card = cell(0, top);
            let hover = self.put(card, Hot::Set(key, "desktop".into()));
            let preset = self.presets.iter().find(|p| p.0 == self.config.get("wallpaper"));
            let picture = || self.pictures.iter().find(|p| Some(&p.0) == desktop.as_ref());
            card.fill(p, 9.0, c.raised);
            let moving = self.playing.as_ref().and_then(|p| p.1.as_ref());
            if let Some(small) = moving.or(preset.map(|p| &p.1)).or_else(|| picture().map(|p| &p.1)) {
                image_cover(p, small, card.x, card.y, w, h, 9.0);
            }
            caption(p, &self.text, card, "Same as desktop");
            frame(p, card, now == "desktop", hover, c.border);
            at = 1;
        }
        for i in 0..self.presets.len() {
            let value = self.presets[i].0;
            if locked && value == "none" {
                continue;
            }
            let card = cell(at, top);
            at += 1;
            let hover = self.put(card, Hot::Set(key, value.into()));
            image_cover(p, &self.presets[i].1, card.x, card.y, w, h, 9.0);
            if value == "none" {
                self.text.centre(p, "Plain", card.mid().0, card.mid().1, 12.0, c.muted, Weight::Regular);
            }
            frame(p, card, now == value, hover, c.border);
        }
        top += self.presets.len().div_ceil(columns) as f32 * (h + 10.0);
        if !self.pictures.is_empty() {
            self.text.draw(p, "Your pictures", r.x + 18.0, top + 14.0, 12.5, c.muted);
            top += 34.0;
            for i in 0..self.pictures.len() {
                let card = cell(i, top);
                let path = self.pictures[i].0.clone();
                let on = own.as_ref() == Some(&path);
                let hover = self.put(card, Hot::Picture(purpose, path));
                image_cover(p, &self.pictures[i].1, card.x, card.y, w, h, 9.0);
                frame(p, card, on, hover, c.border);
            }
            top += self.pictures.len().div_ceil(columns) as f32 * (h + 10.0);
        }
        self.text.draw(p, "Wallpaper Engine", r.x + 18.0, top + 14.0, 12.5, c.muted);
        top += 34.0;
        let mut scenes = false;
        for i in 0..self.live.len() {
            let card = cell(i, top);
            let live = &self.live[i].0;
            let (path, kind) = (live.path.clone(), live.kind);
            scenes |= kind == Kind::Scene;
            let on = own.as_ref().is_some_and(|o| *o == path || (kind == Kind::Scene && o.starts_with(&path)));
            let hover = self.put(card, if locked { Hot::Picture(purpose, path) } else { Hot::Live(path) });
            card.fill(p, 9.0, c.raised);
            // What it looks like right now is better than nothing.
            let moving = self.playing.as_ref().filter(|p| p.0.as_ref() == Some(&self.live[i].0.path)).and_then(|p| p.1.as_ref());
            match self.live[i].1.as_ref().or(moving) {
                Some(small) => image_cover(p, small, card.x, card.y, w, h, 9.0),
                None => icon(p, "play", card.mid().0, card.mid().1 - 8.0, 22.0, c.muted),
            }
            caption(p, &self.text, card, &self.live[i].0.title);
            frame(p, card, on, hover, c.border);
        }
        top += self.live.len().div_ceil(columns) as f32 * (h + 10.0);
        let note = match (self.live.is_empty(), self.engine) {
            (_, (false, _)) => "Install WallpaperEngine-Linux for wallpapers that move",
            (true, _) => "What is in the library of the Wallpaper Engine app shows up here",
            (false, (_, false)) if scenes => "Scenes and web pages also need linux-wallpaperengine",
            _ => "Videos, scenes and what you made yourself, from the Wallpaper Engine app",
        };
        self.text.draw(p, &self.text.fit(note, 12.0, r.w - 36.0), r.x + 18.0, top + 6.0, 12.0, c.muted);
        top += 24.0;
        let more = Rect::new(r.x + 18.0, top + 4.0, 160.0, 32.0);
        let hover = self.put(more, Hot::Browse(purpose));
        button(p, &self.text, more, "Choose a picture…", Style::Normal, hover);
        let mut right = more.right();
        if self.engine.0 {
            let app = Rect::new(right + 10.0, more.y, 190.0, 32.0);
            let hover = self.put(app, Hot::Engine);
            button(p, &self.text, app, "Open Wallpaper Engine", Style::Normal, hover);
            right = app.right();
        }
        let label = match &own {
            Some(path) if path.as_os_str().is_empty() => "Another program shows this one".into(),
            Some(path) => {
                let live = self.live.iter().find(|l| l.0.path == *path).map(|l| l.0.title.clone());
                format!("Now showing {}", live.unwrap_or_else(|| path.file_name().unwrap_or_default().to_string_lossy().into_owned()))
            }
            None => "Or right-click a picture in Files".into(),
        };
        self.text.draw(p, &self.text.fit(&label, 12.0, r.right() - right - 32.0), right + 14.0, more.mid().1, 12.0, c.muted);
    }

    /// Who is asked for a password on the lock screen.
    fn paint_user(&mut self, p: &mut Sheet, x: f32, y: f32, w: f32) -> f32 {
        let c = theme();
        let r = Rect::new(x, y, w, 88.0);
        r.fill(p, 14.0, mix(c.window, c.raised, 0.6));
        let (cx, cy) = (x + 46.0, r.mid().1);
        match &self.face {
            Some(face) => image_cover(p, face, cx - 28.0, cy - 28.0, 56.0, 56.0, 28.0),
            None => {
                circle(p, cx, cy, 28.0, c.accent);
                let letter: String = self.user.name.chars().next().unwrap_or('?').to_uppercase().collect();
                self.text.centre(p, &letter, cx, cy, 26.0, c.ink, Weight::Bold);
            }
        }
        let change = Rect::new(r.right() - 18.0 - 140.0, cy - 16.0, 140.0, 32.0);
        let hover = self.put(change, Hot::Browse(Purpose::Face));
        button(p, &self.text, change, "Change picture…", Style::Normal, hover);
        let room = change.x - x - 102.0;
        self.text.bold(p, &self.text.fit(&self.user.name, 15.0, room), x + 90.0, cy - 10.0, 15.0, c.text);
        self.text.draw(p, &self.text.fit("Your picture on the lock screen", 11.5, room), x + 90.0, cy + 11.0, 11.5, c.muted);
        r.bottom() + 22.0
    }

    /// Draws a titled card with these settings and returns where the next one goes.
    fn paint_card(&mut self, p: &mut Sheet, title: &str, keys: &[&'static str], x: f32, mut y: f32, w: f32) -> f32 {
        let c = theme();
        if !title.is_empty() {
            self.text.bold(p, title, x + 2.0, y + 10.0, 13.0, c.muted);
            y += 26.0;
        }
        let total: f32 = keys.iter().map(|k| self.height(k, w)).sum();
        Rect::new(x, y, w, total).fill(p, 14.0, mix(c.window, c.raised, 0.6));
        for (i, key) in keys.iter().enumerate() {
            let h = self.height(key, w);
            if i > 0 {
                round_rect(p, x + 18.0, y, w - 36.0, 1.0, 0.0, c.border);
            }
            self.paint_row(p, key, Rect::new(x, y, w, h));
            y += h;
        }
        y + 22.0
    }

    fn paint_shortcuts(&mut self, p: &mut Sheet, x: f32, mut y: f32, w: f32) -> f32 {
        let c = theme();
        let modifier = shortcuts::modifier(&self.config, std::env::var_os("LITEN_NESTED").is_none());
        let rows = shortcuts::list(&shortcuts::custom(), modifier);
        let edit = Rect::new(x, y, 190.0, 32.0);
        let hover = self.put(edit, Hot::EditKeys);
        button(p, &self.text, edit, "Edit your own shortcuts", Style::Normal, hover);
        self.text.draw(p, &self.text.fit("Saved changes work at once", 12.0, w - 210.0), edit.right() + 14.0, edit.mid().1, 12.0, c.muted);
        y += 52.0;
        let mut at = 0;
        while at < rows.len() {
            let group = &rows[at].0;
            let n = rows[at..].iter().take_while(|r| r.0 == *group).count();
            self.text.bold(p, group, x + 2.0, y + 10.0, 13.0, c.muted);
            y += 26.0;
            Rect::new(x, y, w, n as f32 * 36.0 + 8.0).fill(p, 14.0, mix(c.window, c.raised, 0.6));
            y += 4.0;
            for (_, keys, what) in &rows[at..at + n] {
                self.text.draw(p, &self.text.fit(what, 13.0, w * 0.55), x + 18.0, y + 18.0, 13.0, c.text);
                let mut right = x + w - 16.0;
                for key in keys.split(" + ").collect::<Vec<_>>().into_iter().rev() {
                    let kw = self.text.width(key, 11.5).max(12.0) + 14.0;
                    let cap = Rect::new(right - kw, y + 7.0, kw, 22.0);
                    cap.fill(p, 6.0, c.window);
                    cap.outline(p, 6.0, 1.0, c.border);
                    self.text.centre(p, key, cap.mid().0, cap.mid().1, 11.5, c.text, Weight::Regular);
                    right -= kw + 5.0;
                }
                y += 36.0;
            }
            y += 26.0;
            at += n;
        }
        y
    }

    fn paint_about(&mut self, p: &mut Sheet, x: f32, y: f32, w: f32) -> f32 {
        let c = theme();
        let mark = Rect::new(x, y, 64.0, 64.0);
        liten_draw::gradient_rect(p, mark.x, mark.y, 64.0, 64.0, 18.0, mix(c.accent, [255, 255, 255, 255], 0.25), mix(c.accent, [0, 0, 0, 255], 0.25));
        icon(p, "leaf", mark.mid().0, mark.mid().1, 34.0, c.ink);
        self.text.bold(p, "Liten", x + 82.0, y + 20.0, 22.0, c.text);
        self.text.draw(p, concat!("Version ", env!("CARGO_PKG_VERSION"), ". A small desktop written in Rust"), x + 82.0, y + 46.0, 13.0, c.muted);
        let y = y + 88.0;
        Rect::new(x, y, w, self.about.len() as f32 * 38.0 + 8.0).fill(p, 14.0, mix(c.window, c.raised, 0.6));
        for (i, (label, value)) in self.about.iter().enumerate() {
            let mid = y + 23.0 + i as f32 * 38.0;
            self.text.draw(p, label, x + 18.0, mid, 13.0, c.muted);
            self.text.draw(p, &self.text.fit(value, 13.0, w - 170.0), x + 150.0, mid, 13.0, c.text);
        }
        y + self.about.len() as f32 * 38.0 + 30.0
    }
}

/// Columns and size of the pictures in a card this wide.
fn grid(w: f32) -> (usize, f32, f32) {
    let columns = ((w - 26.0) / 138.0).max(2.0) as usize;
    let each = ((w - 36.0 + 10.0) / columns as f32 - 10.0).floor();
    (columns, each, (each * 0.6).floor())
}

/// A name along the bottom of a picture.
fn caption(p: &mut Sheet, text: &Text, r: Rect, name: &str) {
    liten_draw::gradient_rect(p, r.x, r.y, r.w, r.h, 9.0, [0, 0, 0, 0], [0, 0, 0, 210]);
    text.centre(p, &text.fit(name, 11.5, r.w - 16.0), r.mid().0, r.bottom() - 13.0, 11.5, [255, 255, 255, 255], Weight::Regular);
}

fn frame(p: &mut Sheet, r: Rect, on: bool, hover: bool, plain: Rgba) {
    let c = theme();
    if on {
        border(p, r.x - 3.0, r.y - 3.0, r.w + 6.0, r.h + 6.0, 12.0, 2.5, c.accent);
        circle(p, r.right() - 14.0, r.y + 14.0, 9.0, c.accent);
        icon(p, "check", r.right() - 14.0, r.y + 14.0, 12.0, c.ink);
    } else {
        r.outline(p, 9.0, if hover { 2.0 } else { 1.0 }, if hover { alpha(c.text, 170) } else { plain });
    }
}

const KEYS_FILE: &str = "\
# Your own shortcuts, one on each line: keys = action
# Keys are joined with +. Mod is the shortcut key from Settings.
#
# Mod+b = spawn firefox
# Mod+Shift+Return = spawn liten-term -e htop
# Mod+d = none                  (turns a built-in one off)
#
# Actions: launcher terminal files settings clipboard controls notifications help lock quit
#   close minimize maximize fullscreen centre desktop tiling overview switch switch-back
#   snap left|right|up|down, display left|right|up|down (moves the window there), workspace 1-5|next|previous, move 1-5|next|previous
#   screenshot screenshot-area screenshot-window, volume-up volume-down mute play next previous
#   spawn COMMAND

";

/// Asks for a file with whichever file chooser is there.
fn browse() -> Option<PathBuf> {
    let folder = pictures_dir().display().to_string() + "/";
    for (program, args) in [
        ("zenity", vec!["--file-selection".to_string(), format!("--filename={folder}"), "--file-filter=Pictures | *.png *.jpg *.jpeg *.webp *.gif *.bmp".into()]),
        ("kdialog", vec!["--getopenfilename".into(), folder.clone(), "image/png image/jpeg image/webp image/gif image/bmp".into()]),
    ] {
        if let Ok(out) = Command::new(program).args(args).output() {
            let path = String::from_utf8_lossy(&out.stdout).trim_end().to_string();
            return Some(PathBuf::from(path)).filter(|p| p.is_file());
        }
    }
    // Neither is installed; Files can set wallpapers itself.
    let _ = liten_win::spawn(Command::new(config::sibling("liten-files")).arg(folder));
    None
}

fn pictures_dir() -> PathBuf {
    let dirs = std::fs::read_to_string(config::dir().with_file_name("user-dirs.dirs")).unwrap_or_default();
    let named = dirs.lines().find_map(|l| l.strip_prefix("XDG_PICTURES_DIR=")).map(|v| v.trim_matches('"').replace("$HOME", &config::home().display().to_string()));
    named.map(PathBuf::from).filter(|d| d.is_dir()).unwrap_or_else(|| config::home().join("Pictures"))
}

/// Shrinks the newest pictures in the background.
fn find_pictures(sender: Sender<Message>) {
    std::thread::spawn(move || {
        let dir = pictures_dir();
        let mut files: Vec<(std::time::SystemTime, PathBuf)> = [dir.clone(), dir.join("Wallpapers"), dir.join("wallpapers")]
            .iter()
            .filter_map(|d| std::fs::read_dir(d).ok())
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| wallpaper::is_picture(p) && p.file_name().is_some_and(|n| !n.to_string_lossy().starts_with("Screenshot")))
            .filter_map(|p| Some((p.metadata().ok()?.modified().ok()?, p)))
            .collect();
        files.sort_by(|a, b| b.cmp(a));
        for (_, path) in files.into_iter().take(12) {
            let small = std::panic::catch_unwind(|| wallpaper::load_image(&path, 320)).ok().flatten();
            // Icons and tiny pictures make poor wallpapers.
            if let Some(small) = small.filter(|s| s.width().max(s.height()) >= 300) {
                if sender.send(Message::Thumb(path, small)).is_err() {
                    return;
                }
            }
        }
    });
}

/// Goes through the library of WallpaperEngine-Linux, in the background as well.
fn find_live(sender: Sender<Message>) {
    std::thread::spawn(move || {
        for live in live::library().into_iter().take(60) {
            let small = std::panic::catch_unwind(|| live.picture(320)).ok().flatten();
            if sender.send(Message::Live(live, small)).is_err() {
                return;
            }
        }
    });
}

fn about() -> Vec<(&'static str, String)> {
    let read = |p: &str| std::fs::read_to_string(p).unwrap_or_default();
    let field = |text: &str, key: &str, split: char| text.lines().find(|l| l.starts_with(key)).and_then(|l| l.split_once(split)).map(|v| v.1.trim().trim_matches('"').to_string());
    let memory = field(&read("/proc/meminfo"), "MemTotal", ':').and_then(|m| m.split(' ').next()?.parse::<f64>().ok());
    let seconds = read("/proc/uptime").split('.').next().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    let mut rows = vec![
        ("Computer", read("/etc/hostname").trim().to_string()),
        ("System", field(&read("/etc/os-release"), "PRETTY_NAME", '=').unwrap_or_default()),
        ("Kernel", read("/proc/sys/kernel/osrelease").trim().to_string()),
        ("Processor", field(&read("/proc/cpuinfo"), "model name", ':').map(|m| format!("{m}, {cores} threads")).unwrap_or_default()),
        ("Memory", memory.map(|m| format!("{:.1} GB", m / 1048576.0)).unwrap_or_default()),
        ("Running for", format!("{} h {} min", seconds / 3600, seconds / 60 % 60)),
        ("Settings in", config::dir().display().to_string()),
    ];
    rows.retain(|r| !r.1.is_empty());
    rows
}

impl liten_win::App for Settings {
    type Message = Message;

    fn draw(&mut self, p: &mut Sheet) {
        self.window = (p.width(), p.height());
        let ((w, h), c) = (self.window, theme());
        self.hot.clear();
        clear(p, c.window);

        // The page scrolls, and long lines are easier to read when they are not too long.
        let area = Rect::new(SIDE, 0.0, w - SIDE, h);
        let width = (area.w - 56.0).min(760.0);
        let x = area.x + ((area.w - width) / 2.0).round();
        let top = 24.0 - self.scroll.offset.round();
        let results = if self.search.is_empty() { None } else { Some(self.results()) };
        let title = if results.is_some() { "Search" } else { PAGES[self.page].name };
        self.text.bold(p, title, x, top + 14.0, 22.0, c.text);
        let mut y = top + 48.0;
        match results {
            Some(results) => {
                let words = self.search.text().to_lowercase();
                let leads: Vec<&str> = LEADS.iter().filter(|l| words.split_whitespace().all(|w| l.1.contains(w))).map(|l| l.0).collect();
                for (i, page) in PAGES.iter().enumerate().filter(|(_, p)| leads.contains(&p.name)) {
                    let r = Rect::new(x, y, width, 46.0);
                    let hover = self.put(r, Hot::Page(i));
                    r.fill(p, 14.0, if hover { c.hover } else { mix(c.window, c.raised, 0.6) });
                    icon(p, page.icon, r.x + 26.0, r.mid().1, 17.0, c.accent);
                    self.text.draw(p, page.name, r.x + 46.0, r.mid().1, 13.5, c.text);
                    icon(p, "right", r.right() - 24.0, r.mid().1, 14.0, c.muted);
                    y += 58.0;
                }
                if results.is_empty() && leads.is_empty() {
                    self.text.draw(p, "Nothing fits that", x, y + 10.0, 14.0, c.muted);
                }
                for (page, keys) in results {
                    y = self.paint_card(p, page, &keys, x, y, width);
                }
            }
            None => {
                let page = &PAGES[self.page];
                if page.name == "Lock & sleep" {
                    y = self.paint_user(p, x, y, width);
                }
                for (title, keys) in page.cards {
                    y = self.paint_card(p, title, keys, x, y, width);
                }
                match page.name {
                    "Shortcuts" => y = self.paint_shortcuts(p, x, y, width),
                    "Displays" => y = self.paint_displays(p, x, y, width),
                    "About" => y = self.paint_about(p, x, y, width),
                    _ => {}
                }
            }
        }
        self.scroll.fit(area, y - top + 24.0);
        self.scroll.draw(p);

        round_rect(p, 0.0, 0.0, SIDE, h, 0.0, c.sidebar);
        self.search_box = Rect::new(12.0, 14.0, SIDE - 24.0, 34.0);
        self.search.draw_boxed(p, &self.text, self.search_box, 13.0, "Search", self.searching);
        for (i, page) in PAGES.iter().enumerate() {
            let r = Rect::new(10.0, 60.0 + i as f32 * 38.0, SIDE - 20.0, 34.0);
            let on = i == self.page && self.search.is_empty();
            let hover = self.put(r, Hot::Page(i));
            if on || hover {
                r.fill(p, 9.0, if on { mix(c.sidebar, c.accent, if c.light { 0.2 } else { 0.26 }) } else { c.raised });
            }
            icon(p, page.icon, r.x + 20.0, r.mid().1, 17.0, if on { c.accent } else { c.muted });
            self.text.draw(p, page.name, r.x + 40.0, r.mid().1, 13.5, c.text);
        }
        if let Some(menu) = &self.menu {
            menu.draw(p, &self.text);
        }
        if let Some(toast) = &self.toast {
            toast.draw(p, &self.text, area.mid().0, h - 16.0);
        }
        if let Some(dialog) = self.screens.dialog() {
            dialog.draw(p, &self.text);
        }
    }

    fn message(&mut self, message: Message) {
        match message {
            Message::Thumb(path, small) => self.pictures.push((path, small)),
            Message::Chosen(purpose, path) => self.choose(purpose, &path),
            Message::Live(live, small) => self.live.push((live, small)),
        }
    }

    fn key(&mut self, key: &KeyEvent, mods: Modifiers) {
        if let Some(dialog) = self.screens.dialog() {
            match dialog.key(key, mods) {
                Answer::Open(_) => {}
                Answer::Cancelled => self.end_trial(false),
                Answer::Given(..) => self.end_trial(true),
            }
            return;
        }
        if let Some(menu) = &mut self.menu {
            match menu.key(key) {
                Picked::Open(_) => {}
                Picked::Closed => self.menu = None,
                Picked::Action(choice) => self.chosen(choice),
            }
            return;
        }
        let n = PAGES.len();
        match key.keysym {
            Keysym::Down | Keysym::Tab if self.search.is_empty() => self.act(Hot::Page((self.page + 1) % n), Rect::default(), (0.0, 0.0)),
            Keysym::Up | Keysym::ISO_Left_Tab if self.search.is_empty() => self.act(Hot::Page((self.page + n - 1) % n), Rect::default(), (0.0, 0.0)),
            Keysym::Page_Down => {
                self.scroll.by(self.window.1 * 0.8);
            }
            Keysym::Page_Up => {
                self.scroll.by(-self.window.1 * 0.8);
            }
            Keysym::f if mods.ctrl => self.searching = true,
            // Typing anywhere searches.
            _ => match self.search.key(key, mods) {
                Edit::Changed => {
                    self.searching = true;
                    self.scroll.offset = 0.0;
                }
                Edit::Cancel => {
                    self.search.set("");
                    self.searching = false;
                }
                _ => {}
            },
        }
    }

    fn pointer(&mut self, event: Pointer, mods: Modifiers) -> bool {
        if let Some(dialog) = self.screens.dialog() {
            let answer = match event {
                Pointer::Move { x, y, held } => return dialog.moved(&self.text, x, y, held),
                Pointer::Press { x, y, clicks, .. } => dialog.press(&self.text, x, y, clicks),
                _ => return false,
            };
            match answer {
                Answer::Open(_) => {}
                Answer::Cancelled => self.end_trial(false),
                Answer::Given(..) => self.end_trial(true),
            }
            return true;
        }
        if let Some(menu) = &mut self.menu {
            match event {
                Pointer::Move { x, y, .. } => return menu.moved(x, y),
                Pointer::Press { x, y, .. } => match menu.press(x, y) {
                    Picked::Open(dirty) => return dirty,
                    Picked::Closed => self.menu = None,
                    Picked::Action(choice) => self.chosen(choice),
                },
                _ => return false,
            }
            return true;
        }
        // The sidebar covers whatever scrolls under it.
        let find = |s: &Self, x: f32, y: f32| s.hot.iter().rev().find(|(r, h)| r.has(x, y) && (x >= SIDE || matches!(h, Hot::Page(_)))).cloned();
        match event {
            Pointer::Press { x, y, button: Button::Left, clicks } => {
                if self.scroll.press(x, y) {
                    return true;
                }
                self.searching = self.search_box.has(x, y);
                if self.searching {
                    self.search.press(&self.text, self.search_box, 13.0, x, clicks, mods.shift);
                } else if let Some((r, hot)) = find(self, x, y) {
                    self.act(hot, r, (x, y));
                }
                true
            }
            Pointer::Move { x, y, held } => {
                if held && self.scroll.drag(y) {
                    return true;
                }
                if held && self.screens.busy() {
                    return self.drag_display(x, y);
                }
                let hover = find(self, x, y).map(|h| h.1);
                let changed = hover != self.hover;
                self.hover = hover;
                changed
            }
            Pointer::Release { .. } => {
                let busy = self.screens.busy();
                self.drop_display();
                self.scroll.release() || busy
            }
            Pointer::Scroll { dy, .. } => self.scroll.by(dy),
            Pointer::Leave => self.hover.take().is_some(),
            _ => false,
        }
    }

    fn settings(&mut self, config: &Config) {
        self.config = config.clone();
        self.look_at_desktop();
    }

    fn tick(&mut self) -> bool {
        let over = self.toast.as_ref().is_some_and(Toast::over);
        if over {
            self.toast = None;
        }
        self.watch_displays() | over
    }

    fn cursor(&self) -> CursorIcon {
        if self.hover.is_some() { CursorIcon::Pointer } else { CursorIcon::Default }
    }

    fn title(&self) -> String {
        "Settings".into()
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let config = liten_win::settings();
    // A page can be asked for by the start of its name.
    let wanted = std::env::args().nth(1).unwrap_or_default().to_lowercase();
    let page = PAGES.iter().position(|p| !wanted.is_empty() && p.name.to_lowercase().starts_with(&wanted)).unwrap_or(0);
    let (sender, messages) = channel();
    find_pictures(sender.clone());
    find_live(sender.clone());
    let user = lock::user();
    let presets = OPTIONS.iter().find(|o| o.0 == "wallpaper").map_or(&[][..], |o| o.3).iter().filter(|v| **v != "custom").filter_map(|value| {
        let mut small = Pixmap::new(300, 180)?;
        if *value == "none" { small.fill(tiny_skia::Color::from_rgba8(28, 28, 36, 255)) } else { wallpaper::paint_preset(&mut small.as_mut().into(), value) }
        Some((*value, small))
    });
    let mut screens = Screens::default();
    screens.refresh();
    let mut app = Settings {
        text: Text::load()?,
        page,
        search: Field::default(),
        searching: false,
        search_box: Rect::default(),
        scroll: Scroll::default(),
        window: (900.0, 640.0),
        hot: Vec::new(),
        hover: None,
        menu: None,
        toast: None,
        pictures: Vec::new(),
        presets: presets.collect(),
        live: Vec::new(),
        playing: None,
        engine: (live::app("wpectl").is_some(), live::app("linux-wallpaperengine").is_some()),
        face: lock::face(&user.login),
        user,
        about: about(),
        screens,
        config,
        sender,
    };
    app.look_at_desktop();
    liten_win::run("liten-settings", (900, 640), app, messages)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_setting_is_on_exactly_one_page() {
        let shown: Vec<&str> = PAGES.iter().flat_map(|p| p.cards).flat_map(|c| c.1).copied().collect();
        for (key, ..) in OPTIONS {
            assert_eq!(shown.iter().filter(|k| *k == key).count(), 1, "{key}");
        }
        assert_eq!(shown.len(), OPTIONS.len());
        for (key, _, _, choices) in OPTIONS {
            let mut names: Vec<String> = choices.iter().map(|v| name(key, v)).collect();
            assert!(names.iter().all(|n| !n.is_empty()), "{key}");
            names.dedup();
            assert_eq!(names.len(), choices.len(), "{key}");
        }
    }
}

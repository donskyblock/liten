//! What happens: messages from other threads, clicks, keys and everything they lead to.

use std::{
    process::{Command, Stdio},
    time::{Duration, Instant},
};

use liten_draw::{config, lock};
use liten_win::{
    widgets::{Edit, Field, Item, Menu, Picked},
    KeyEvent, Keysym, Rect,
};

use crate::{
    apps::{self, App},
    clip, find, media,
    model::{windows, Act, Area, Kind, Page, Power, Slider, Toast, POWER},
    notify::{self, Note, Reason},
    portal,
    shell::{tell, text_of, Held, Shell, LEFT, MIDDLE, RIGHT},
    sys::{self, Ask, Reply},
    tray,
    ui::{self, Geometry, EDGE},
};

/// Our own notifications are numbered far from those of other programs.
const OURS: u32 = 1 << 30;
const BATTERY: u32 = OURS + 1;
const SHOT: u32 = OURS + 2;
const TROUBLE: u32 = OURS + 3;
const DROWSY: u32 = OURS + 4;

fn start(program: std::path::PathBuf, args: &[&str]) {
    let mut command = Command::new(program);
    command.args(args).current_dir(config::home()).stdout(Stdio::null());
    if let Err(err) = liten_win::spawn(&mut command) {
        eprintln!("liten-shell: {err}");
    }
}

impl Shell {
    // Messages from outside

    /// One line from the compositor.
    pub fn message(&mut self, line: &str) {
        let (word, rest) = line.split_once(' ').unwrap_or((line, ""));
        if line.starts_with("windows") {
            self.m.windows = windows(line);
            if self.m.dock.bounce.as_ref().is_some_and(|(id, _)| self.m.windows_of(id).next().is_some()) {
                self.m.dock.bounce = None;
            }
            self.dirty(Kind::Bar);
            return self.dirty(Kind::Dock);
        }
        match word {
            "state" => {
                let mut parts = rest.split(' ');
                self.m.active = parts.next().and_then(|v| v.parse().ok()).unwrap_or(1);
                self.m.tiling = parts.next() == Some("1");
                self.m.occupied = parts.next().unwrap_or("").split(',').filter_map(|v| v.parse().ok()).collect();
                self.dirty(Kind::Bar);
                self.dirty(Kind::Controls);
            }
            "primary" => self.primary_is(rest),
            "at" => self.look_at(rest),
            "do" => self.order(rest),
            "shot" => {
                let path = rest.to_string();
                let sender = self.links.note_sender.clone();
                // Reading the picture back for its preview may take a moment.
                std::thread::spawn(move || {
                    let name = path.rsplit('/').next().unwrap_or("").to_string();
                    let mut note = Note::new(SHOT, "camera", "Screenshot saved", format!("{name}\nAlso copied, ready to paste"));
                    note.icon = apps::open_icon(path.as_ref());
                    note.actions = vec![("default".into(), String::new()), (format!("open:{path}"), "Open".into()), (format!("show:{path}"), "Show in Files".into())];
                    let _ = sender.send(notify::Event::Show(Box::new(note)));
                });
            }
            "portal-shot" => {
                if let Some(waiting) = self.links.shots.pop_front() {
                    let _ = waiting.send(rest.into());
                }
            }
            "sharing" => {
                self.m.sharing = rest == "1";
                self.dirty(Kind::Bar);
            }
            "shot-failed" => self.show(Note::new(SHOT, "warning", "The screenshot could not be saved", rest)),
            "locked" => {
                self.close_popup();
                self.m.locked = rest == "1";
                self.links.portal.locked(self.m.locked);
                self.share_notes();
            }
            "caffeine" => {
                self.m.caffeine = rest == "1";
                self.dirty(Kind::Bar);
                self.dirty(Kind::Controls);
                self.dirty(Kind::Calendar);
            }
            "drowsy" => {
                let mut note = Note::new(DROWSY, "moon", "Going to sleep in a minute", "Move the pointer or press a key to stay.");
                note.actions = vec![("caffeine".into(), "Stay awake".into())];
                note.lasts = None;
                note.transient = true;
                self.show(note);
            }
            "awake" => self.drop_note(DROWSY, Reason::Asked),
            _ => {}
        }
    }

    /// Another program wants something over D-Bus.
    pub fn asked(&mut self, request: portal::Request) {
        match request {
            portal::Request::Shot(line, waiting) => {
                self.close_popup();
                self.links.shots.push_back(waiting);
                tell(&line);
            }
            portal::Request::Hold(on) => tell(if on { "hold on" } else { "hold off" }),
            portal::Request::Lock => tell("lock"),
        }
    }

    /// A shortcut that the compositor leaves to us.
    fn order(&mut self, name: &str) {
        let system = &self.links.system;
        match name {
            "launcher" => self.toggle(Kind::Launcher),
            "clipboard" => self.toggle(Kind::Clipboard),
            "controls" => self.toggle(Kind::Controls),
            "notifications" => self.toggle(Kind::Calendar),
            "help" => self.toggle(Kind::Help),
            "quit" => self.act(Act::Ask(Power::LogOut)),
            "volume-up" => system.ask(Ask::VolumeBy(5)),
            "volume-down" => system.ask(Ask::VolumeBy(-5)),
            "mute" => system.ask(Ask::MuteKey),
            "mute-mic" => system.ask(Ask::MuteMicKey),
            "brightness-up" => system.ask(Ask::BrightnessBy(5)),
            "brightness-down" => system.ask(Ask::BrightnessBy(-5)),
            "play" => self.ask_media(media::Ask::Do("PlayPause", true)),
            "next" => self.ask_media(media::Ask::Do("Next", true)),
            "previous" => self.ask_media(media::Ask::Do("Previous", true)),
            _ => {}
        }
    }

    pub fn reply(&mut self, reply: Reply) {
        let dragging = matches!(self.held, Some(Held::Slider(..)));
        match reply {
            // While a slider is held, the hand knows better than an answer that is already old.
            Reply::Sound(_) | Reply::Brightness(_) if dragging => return,
            Reply::Sound(sound) => self.m.sound = sound,
            Reply::Brightness(value) => self.m.brightness = value,
            Reply::Level(icon, level, off) => {
                let text = if off { "Off".into() } else { format!("{}%", (level * 100.0).round()) };
                let icon = if icon == "volume" && level < 0.4 { "volume-low" } else { icon };
                self.show_osd(icon, Some(level), text);
            }
            Reply::Radios(radios) => self.m.radios = radios,
            Reply::Networks(list) => {
                if list.iter().any(|n| n.active && self.m.joining.as_ref() == Some(&n.name)) {
                    self.m.joining = None;
                }
                self.m.networks = Some(list);
                self.m.busy = None;
            }
            Reply::Devices(list) => {
                self.m.devices = Some(list);
                self.m.busy = None;
                self.m.scanning = false;
            }
            Reply::Sinks(list) => self.m.sinks = list,
            Reply::Locked(name) => {
                // Asked again after a password was given means that it was wrong.
                if self.m.joining.as_ref() == Some(&name) {
                    self.m.trouble = Some("That password did not work".into());
                }
                self.ask_password(name);
            }
            Reply::Failed(err) => {
                self.m.busy = None;
                self.m.scanning = false;
                if self.is_open(Kind::Controls) {
                    self.m.trouble = Some(err);
                } else {
                    self.show(Note::new(TROUBLE, "warning", "That did not work", err));
                }
            }
        }
        self.dirty(Kind::Bar);
        self.dirty(Kind::Controls);
    }

    fn ask_password(&mut self, name: String) {
        self.m.busy = None;
        self.m.joining = Some(name);
        self.m.field = Field::default();
        self.m.field.secret = true;
    }

    pub fn media(&mut self, reply: media::Reply) {
        let media::Reply(track, shown) = reply;
        if let Some(track) = track.as_ref().filter(|_| shown) {
            self.show_osd(if track.playing { "play" } else { "pause" }, None, track.title.clone());
        }
        self.m.track = track;
        self.dirty(Kind::Controls);
    }

    pub fn apps_loaded(&mut self, list: Vec<App>) {
        self.m.apps = list;
        if self.is_open(Kind::Launcher) {
            self.m.rows = find::search(&self.m, &self.m.field.text());
        }
        self.dirty_all();
    }

    pub fn copied(&mut self, text: String) {
        clip::remember(&mut self.m.clips, text);
        self.dirty(Kind::Clipboard);
    }

    pub fn tray_event(&mut self, event: tray::Event) {
        match event {
            tray::Event::Icons(icons) => {
                self.m.tray = icons;
                self.dirty(Kind::Bar);
            }
            tray::Event::Menu(key, entries) if !entries.is_empty() => {
                let item = |e: tray::Entry| {
                    let label = format!("{}{}", "    ".repeat(e.depth), e.label);
                    Item::new(Act::TrayClick(key.clone(), e.id), "", label, "").when(e.enabled)
                };
                self.menu(entries.into_iter().map(item).collect());
            }
            tray::Event::Menu(..) => {}
        }
    }

    pub fn notice(&mut self, event: notify::Event) {
        match event {
            notify::Event::Show(note) => self.show(*note),
            notify::Event::Close(id) => self.drop_note(id, Reason::Asked),
        }
    }

    fn show(&mut self, note: Note) {
        self.m.notes.retain(|n| n.id != note.id);
        if !note.transient {
            self.m.notes.push(note.clone());
            // Nobody reads further back, and a runaway program should not fill the memory.
            if self.m.notes.len() > 50 {
                self.m.notes.remove(0);
            }
            if !self.is_open(Kind::Calendar) {
                self.m.unread += 1;
            }
        }
        if !self.m.config.on("dnd") || note.critical {
            // An updated note stays where it is, so that progress does not flicker.
            let toast = Toast { left: note.lasts, born: Instant::now(), note };
            match self.m.toasts.iter_mut().find(|t| t.note.id == toast.note.id) {
                Some(old) => *old = Toast { born: old.born, ..toast },
                None => self.m.toasts.push(toast),
            }
            if self.m.toasts.len() > 5 {
                self.m.toasts.remove(0);
            }
            if self.is_open(Kind::Toasts) { self.dirty(Kind::Toasts) } else { self.open(Kind::Toasts) }
        }
        if self.m.locked {
            self.share_notes();
        }
        self.dirty(Kind::Bar);
        self.dirty(Kind::Calendar);
    }

    /// Leaves what may be seen by anybody where the lock screen looks for it.
    pub fn share_notes(&self) {
        let Some(dir) = lock::notices_dir() else { return };
        if !self.m.locked {
            let _ = std::fs::remove_dir_all(dir);
            return;
        }
        let (which, quiet) = (self.m.config.get("lock_notes"), self.m.config.on("dnd"));
        let wanted: Vec<&Note> = self.m.notes.iter().rev().filter(|n| which != "none" && (!quiet || n.critical)).collect();
        let shown: Vec<&Note> = wanted.iter().copied().filter(|n| which == "all" || !n.private).collect();
        let mut pictures = Vec::new();
        let notice = |note: &&Note| {
            // Our own pictures are of the screen, which is what is being locked.
            let png = note.icon.as_ref().filter(|_| note.foreign && pictures.len() < 8).and_then(|i| i.encode_png().ok());
            let picture = png.map(|png| {
                let name = format!("{}-{}.png", note.id, png.len());
                pictures.push((name.clone(), png));
                name
            });
            let app = if note.foreign && note.app != "notify-send" { note.app.clone() } else { String::new() };
            lock::Notice { app, time: note.time.clone(), title: note.summary.clone(), text: note.body.chars().take(240).collect(), symbol: note.symbol.into(), picture }
        };
        let notices = lock::Notices { list: shown.iter().map(notice).collect(), private: wanted.len() - shown.len() };
        if let Err(err) = notices.save(&dir, &pictures) {
            eprintln!("liten-shell: nothing new for the lock screen: {err}");
        }
    }

    fn close_toast(&mut self, id: u32) {
        self.m.toasts.retain(|t| t.note.id != id);
        if self.m.toasts.is_empty() { self.close(Kind::Toasts) } else { self.dirty(Kind::Toasts) }
    }

    /// A toast has been up long enough. The note stays in the list.
    pub fn toast_over(&mut self, id: u32) {
        let note = self.m.toasts.iter().find(|t| t.note.id == id).map(|t| (t.note.foreign, t.note.transient));
        self.close_toast(id);
        // Until it leaves the list its buttons still work, so its sender should keep listening.
        if let (Some((true, true)), Some(service)) = (note, &self.links.notes) {
            service.closed(id, Reason::Expired);
        }
    }

    fn drop_note(&mut self, id: u32, reason: Reason) {
        let foreign = self.m.notes.iter().chain(self.m.toasts.iter().map(|t| &t.note)).any(|n| n.id == id && n.foreign);
        self.m.notes.retain(|n| n.id != id);
        self.m.unread = self.m.unread.min(self.m.notes.len());
        if self.m.toasts.iter().any(|t| t.note.id == id) {
            self.close_toast(id);
        }
        if let Some(service) = self.links.notes.as_ref().filter(|_| foreign) {
            service.closed(id, reason);
        }
        if self.m.locked {
            self.share_notes();
        }
        self.dirty(Kind::Bar);
        self.dirty(Kind::Calendar);
    }

    pub fn warn_battery(&mut self, now: &sys::Status) {
        let Some(new) = now.battery else { return };
        let before = self.m.status.battery.map_or(100, |b| if b.charging { 100 } else { b.percent });
        if new.charging {
            if self.m.notes.iter().any(|n| n.id == BATTERY) {
                self.drop_note(BATTERY, Reason::Asked);
            }
            return;
        }
        for (level, critical) in [(5, true), (15, false)] {
            if new.percent <= level && before > level {
                let left = new.minutes.map_or(String::new(), |m| format!("About {m} minutes left. "));
                let mut note = Note::new(BATTERY, "bolt", format!("Battery at {}%", new.percent), left + "Plug in soon.");
                note.critical = critical;
                if critical {
                    note.lasts = None;
                }
                return self.show(note);
            }
        }
    }

    // Popups

    pub fn toggle(&mut self, kind: Kind) {
        let was = self.popup();
        self.close_popup();
        if was != Some(kind) {
            self.pop(kind);
        }
    }

    fn pop(&mut self, kind: Kind) {
        self.close_popup();
        match kind {
            Kind::Launcher => {
                self.m.files = find::files();
                self.m.rows = find::search(&self.m, "");
            }
            Kind::Controls => {
                self.links.system.ask(Ask::Sound);
                self.links.system.ask(Ask::Brightness(None));
                self.links.system.ask(Ask::Radios);
                self.ask_media(media::Ask::Poll);
                self.m.stats.sample();
            }
            Kind::Calendar => {
                self.m.unread = 0;
                // They are all in the list that is about to open.
                self.m.toasts.clear();
                self.close(Kind::Toasts);
                self.dirty(Kind::Bar);
            }
            _ => {}
        }
        self.open(kind);
    }

    fn menu(&mut self, items: Vec<Item<Act>>) {
        self.close_popup();
        let menu = Menu::new(&self.text, items, EDGE, EDGE, (4000.0, 4000.0));
        let (w, h) = menu.size();
        // Up from the dock, down from the bar, and never off the screen.
        let (x, y) = self.menu_at;
        let y = if y + h > self.m.screen.1 - 8.0 { (y - h).max(8.0) } else { y };
        self.menu_at = (x.min(self.m.screen.0 - w - 8.0).max(8.0), y);
        self.m.menu = Some(menu);
        self.open(Kind::Menu);
    }

    fn dock_menu(&mut self, x: f32) {
        let g = Geometry::of(&self.m);
        let left = (self.m.screen.0 - g.surface().0 as f32) / 2.0;
        let Some(slot) = g.at(x).map(|i| g.slots[i].clone()) else {
            let hides = self.m.config.on("dock_autohide");
            let clear = self.m.config.get("dock_background") == "clear";
            self.menu_at = (left + x, self.m.screen.1 - g.zone() as f32 + 4.0);
            return self.menu(vec![
                Item::new(Act::Set("dock_autohide", if hides { "off" } else { "on" }), if hides { "pin" } else { "eye-off" }, if hides { "Always show the dock" } else { "Hide the dock when not in use" }, ""),
                Item::new(Act::Set("dock_background", if clear { "solid" } else { "clear" }), "palette", if clear { "Show the background" } else { "Hide the background" }, ""),
                Item::new(Act::Settings("Dock"), "gear", "Dock settings", ""),
            ]);
        };
        let id = slot.id.clone();
        let mut items = Vec::new();
        if slot.folder {
            items.push(Item::new(Act::Start(id), "folder", "Open", ""));
        } else {
            let open: Vec<_> = self.m.windows_of(&id).map(|w| (w.id, w.title.clone(), w.focused, w.minimized)).collect();
            for (n, title, focused, minimized) in open.iter().take(8) {
                let name = if title.is_empty() { "Window" } else { title };
                let mark = if *focused { "check" } else if *minimized { "minus" } else { "window" };
                items.push(Item::new(Act::Focus(*n), mark, self.text.fit(name, 13.0, 260.0), ""));
            }
            if !open.is_empty() {
                items.push(Item::line());
            }
            if let Some(app) = self.m.app(&id) {
                items.push(Item::new(Act::Start(id.clone()), "plus", if open.is_empty() { "Open" } else { "New window" }, ""));
                for (n, (label, _)) in app.actions.iter().take(8).enumerate() {
                    items.push(Item::new(Act::StartAction(id.clone(), n), "", label.clone(), ""));
                }
                items.push(Item::line());
                items.push(if slot.pinned { Item::new(Act::Unpin(id.clone()), "close", "Remove from the dock", "") } else { Item::new(Act::Pin(id.clone()), "pin", "Keep in the dock", "") });
            }
            if !open.is_empty() {
                let label = if open.len() == 1 { "Close".into() } else { format!("Close {} windows", open.len()) };
                items.push(Item::new(Act::CloseAll(id), "close", label, "").danger());
            }
        }
        self.menu_at = (left + x - 90.0, self.m.screen.1 - g.zone() as f32 + 4.0);
        self.menu(items);
    }

    fn desktop_menu(&mut self, x: f32, y: f32) {
        self.menu_at = (x, y);
        self.menu(vec![
            Item::new(Act::Terminal(String::new()), "terminal", "Open a terminal", ""),
            Item::new(Act::Show(config::home()), "folder", "Open Files", ""),
            Item::new(Act::Overview, "windows", "Show all windows", ""),
            Item::new(Act::Screenshot("area"), "camera", "Take a picture of an area", ""),
            Item::line(),
            Item::new(Act::Settings("Appearance"), "palette", "Change the wallpaper", ""),
            Item::new(Act::Settings(""), "gear", "Settings", ""),
            Item::new(Act::Open(Kind::Help), "keyboard", "Keyboard shortcuts", ""),
        ]);
    }

    // Pointer

    pub fn pressed(&mut self, kind: Kind, x: f32, y: f32, button: u32, clicks: u8) {
        let area = self.area(kind, x, y);
        if kind == Kind::Menu {
            let picked = self.m.menu.as_ref().map(|m| m.press(x, y));
            return self.picked(picked);
        }
        if kind == Kind::Dock {
            let slot = {
                let g = Geometry::of(&self.m);
                g.at(x).map(|i| g.slots[i].clone())
            };
            match (button, slot) {
                (LEFT, Some(slot)) => {
                    self.m.dock.drag = Some(crate::model::Drag { id: slot.id, start: (x, y), at: (x, y), moving: false });
                    self.dirty(Kind::Dock);
                }
                (MIDDLE, Some(slot)) => self.act(Act::Start(slot.id)),
                (RIGHT, _) => self.dock_menu(x),
                _ => self.close_popup(),
            }
            return;
        }
        // Whatever went wrong before, the user has seen it.
        if self.m.trouble.take().is_some() {
            self.dirty(Kind::Controls);
        }
        match (button, area) {
            (RIGHT, Some(Area { act: Act::Tray(key), rect })) => {
                self.menu_at = (self.global_x(kind, rect.x), ui::BAR_H as f32);
                self.ask_tray(tray::Command::OpenMenu(key));
            }
            (RIGHT, Some(Area { act: Act::Overview, rect })) => {
                if let Some(id) = self.m.focused().map(|w| w.id) {
                    self.menu_at = (rect.x, ui::BAR_H as f32);
                    self.menu(vec![
                        Item::new(Act::Overview, "windows", "Show all windows", ""),
                        Item::new(Act::Desktop, "desktop", "Show the desktop", ""),
                        Item::line(),
                        Item::new(Act::CloseWindow(id), "close", "Close", "").danger(),
                    ]);
                }
            }
            (RIGHT, Some(Area { act: Act::Row(i), .. })) => {
                if let Some(Act::Start(id)) = self.m.rows.get(i).map(|r| r.act.clone()) {
                    self.act(if self.m.pinned.contains(&id) { Act::Unpin(id) } else { Act::Pin(id) });
                }
            }
            (RIGHT, None) if kind == Kind::Wallpaper => self.desktop_menu(x, y),
            (LEFT, Some(area)) => {
                if self.m.scroll.press(x, y) && self.scrolls(kind) {
                    self.held = Some(Held::Bar(kind));
                    return self.dirty(kind);
                }
                match area.act {
                    Act::Nothing => {}
                    Act::Field => {
                        let (r, px) = self.field_place(kind, area.rect);
                        self.m.field.press(&self.text, r, px, x, clicks, self.modifiers.shift);
                        self.held = Some(Held::Text(kind, area.rect));
                        self.dirty(kind);
                    }
                    Act::Slide(_) => {
                        let held = Held::Slider(kind, area.act, area.rect);
                        self.held = Some(held.clone());
                        self.drag(held, x, y);
                    }
                    act => {
                        if let Act::Tray(_) = act {
                            self.menu_at = (self.global_x(kind, area.rect.x), ui::BAR_H as f32);
                        }
                        self.act(act);
                    }
                }
            }
            (LEFT, None) => self.close_popup(),
            _ => {}
        }
    }

    /// The text and size of the field drawn inside a box.
    fn field_place(&self, kind: Kind, r: Rect) -> (Rect, f32) {
        if kind == Kind::Launcher { (Rect::new(r.x + 32.0, r.y, r.w - 40.0, r.h), 16.0) } else { (r, 13.0) }
    }

    /// Only the bar spans the screen; its positions are the screen's.
    fn global_x(&self, kind: Kind, x: f32) -> f32 {
        if kind == Kind::Bar { x } else { 0.0 }
    }

    fn scrolls(&self, kind: Kind) -> bool {
        matches!(kind, Kind::Launcher | Kind::Clipboard | Kind::Help | Kind::Calendar) || kind == Kind::Controls && self.m.page != Page::Main
    }

    pub fn drag(&mut self, held: Held, x: f32, y: f32) {
        match held {
            Held::Bar(kind) => {
                self.m.scroll.drag(y);
                self.dirty(kind);
            }
            Held::Text(kind, r) => {
                let (r, px) = self.field_place(kind, r);
                self.m.field.drag(&self.text, r, px, x);
                self.dirty(kind);
            }
            Held::Slider(kind, Act::Slide(slider), r) => {
                let value = ((x - r.x - 8.0) / (r.w - 16.0)).clamp(0.0, 1.0);
                self.slide(slider, value);
                self.dirty(kind);
            }
            Held::Slider(..) => {}
        }
    }

    fn slide(&mut self, slider: Slider, value: f32) {
        let ask = match slider {
            Slider::Volume => {
                self.m.sound.volume = Some(value);
                self.m.sound.muted &= value == 0.0;
                Ask::Volume(value)
            }
            Slider::Mic => {
                self.m.sound.mic = Some(value);
                Ask::Mic(value)
            }
            Slider::Brightness => {
                self.m.brightness = Some(value.max(0.02));
                Ask::Brightness(Some(value))
            }
        };
        self.links.system.ask(ask);
        self.dirty(Kind::Bar);
    }

    pub fn released(&mut self, x: f32, y: f32) {
        if self.held.take().is_some() {
            self.m.scroll.release();
            self.dirty_popup();
        }
        let Some(drag) = self.m.dock.drag.take() else { return };
        self.dirty(Kind::Dock);
        if !drag.moving {
            return self.act(Act::App(drag.id));
        }
        let g = Geometry::of(&self.m);
        if g.slots.iter().any(|s| s.id == drag.id && (s.folder || s.app.is_none())) {
            return;
        }
        let mut list: Vec<String> = g.slots.iter().filter(|s| s.pinned).map(|s| s.id.clone()).collect();
        let was = list.iter().position(|id| *id == drag.id);
        let mut to = g.drop_at(x);
        if let Some(was) = was {
            list.remove(was);
            to -= usize::from(was < to);
        }
        // Dropped well above the dock, it is no longer pinned.
        if y > -40.0 {
            list.insert(to.min(list.len()), drag.id);
        }
        self.set_pinned(list);
    }

    fn set_pinned(&mut self, list: Vec<String>) {
        // Programs that are not installed right now keep their place in the file.
        let missing: Vec<String> = self.m.pinned.iter().filter(|id| self.m.app(id).is_none()).cloned().collect();
        self.m.pinned = list.into_iter().chain(missing).collect();
        apps::pin(&self.m.pinned);
        self.dirty(Kind::Dock);
    }

    pub fn wheel(&mut self, kind: Kind, x: f32, y: f32, by: f32) {
        if kind == Kind::Calendar && x > EDGE + 372.0 {
            let step = self.notches(by);
            return self.act(Act::Month(step));
        }
        if self.scrolls(kind) {
            if self.m.scroll.by(by) {
                self.dirty(kind);
                self.hover = self.area(kind, x, y).map(|a| a.act).filter(|a| *a != Act::Nothing);
            }
            return;
        }
        match self.area(kind, x, y).map(|a| a.act) {
            Some(Act::Workspace(_)) => match self.notches(by) {
                0 => {}
                step => tell(&format!("workspace {}", (self.m.active as i32 + step).clamp(1, 5))),
            },
            Some(Act::Open(Kind::Controls)) => match self.notches(by) {
                0 => {}
                step => self.links.system.ask(Ask::VolumeBy(-5 * step)),
            },
            Some(Act::Slide(slider)) => {
                let now = match slider {
                    Slider::Volume => self.m.sound.volume,
                    Slider::Mic => self.m.sound.mic,
                    Slider::Brightness => self.m.brightness,
                };
                self.slide(slider, (now.unwrap_or(0.0) - by / 1500.0).clamp(0.0, 1.0));
                self.dirty(kind);
            }
            _ => {}
        }
    }

    /// Turns scrolling into whole steps.
    fn notches(&mut self, by: f32) -> i32 {
        if self.steps * by < 0.0 {
            self.steps = 0.0;
        }
        self.steps += by / 70.0;
        let whole = self.steps.trunc();
        self.steps -= whole;
        whole as i32
    }

    // Keys

    pub fn key(&mut self, key: &KeyEvent) {
        let Some(kind) = self.popup() else { return };
        self.dirty(kind);
        if kind == Kind::Menu {
            let picked = self.m.menu.as_mut().map(|m| m.key(key));
            return self.picked(picked);
        }
        self.m.trouble = None;
        if key.keysym == Keysym::Escape {
            return match (kind, self.m.page) {
                (Kind::Controls, _) if self.m.joining.take().is_some() => {}
                (Kind::Controls, page) if page != Page::Main => self.act(Act::Page(Page::Main)),
                _ => self.close_popup(),
            };
        }
        let enter = matches!(key.keysym, Keysym::Return | Keysym::KP_Enter);
        match kind {
            Kind::Launcher => {
                let list = !self.m.field.is_empty();
                if ui::move_selection(&mut self.m, key.keysym, list) {
                    ui::follow(&mut self.m);
                } else if enter {
                    self.act(Act::Row(self.m.selected));
                } else if self.m.field.key(key, self.modifiers) == Edit::Changed {
                    self.m.rows = find::search(&self.m, &self.m.field.text());
                    self.m.selected = 0;
                    self.m.scroll.offset = 0.0;
                }
            }
            Kind::Clipboard => {
                let shown = ui::matching(&self.m);
                let last = shown.len().saturating_sub(1);
                match key.keysym {
                    Keysym::Down | Keysym::Tab => self.m.selected = (self.m.selected + 1).min(last),
                    Keysym::Up | Keysym::ISO_Left_Tab => self.m.selected = self.m.selected.saturating_sub(1),
                    Keysym::Delete if self.m.field.is_empty() => {
                        if let Some(&i) = shown.get(self.m.selected) {
                            self.act(Act::Forget(i));
                        }
                    }
                    _ if enter => {
                        if let Some(&i) = shown.get(self.m.selected) {
                            self.act(Act::Clip(i));
                        }
                    }
                    _ => {
                        if self.m.field.key(key, self.modifiers) == Edit::Changed {
                            self.m.selected = 0;
                        }
                    }
                }
                let top = self.m.selected as f32 * ui::CLIP;
                self.m.scroll.show(top, top + ui::CLIP);
            }
            Kind::Controls if self.m.joining.is_some() => {
                if self.m.field.key(key, self.modifiers) == Edit::Submit {
                    self.act(Act::Join);
                }
            }
            Kind::Calendar => match key.keysym {
                Keysym::Left | Keysym::Page_Up => self.act(Act::Month(-1)),
                Keysym::Right | Keysym::Page_Down => self.act(Act::Month(1)),
                Keysym::Home => self.act(Act::Month(0)),
                _ => {}
            },
            Kind::Power => {
                let n = POWER.len();
                match key.keysym {
                    Keysym::Right | Keysym::Tab => self.m.selected = (self.m.selected + 1) % n,
                    Keysym::Left | Keysym::ISO_Left_Tab => self.m.selected = (self.m.selected + n - 1) % n,
                    _ if enter => self.act(Act::Power(POWER[self.m.selected.min(n - 1)].0)),
                    _ => {}
                }
            }
            Kind::Help => {
                let by = match key.keysym {
                    Keysym::Down => 60.0,
                    Keysym::Up => -60.0,
                    Keysym::Page_Down | Keysym::space => 400.0,
                    Keysym::Page_Up => -400.0,
                    _ => return,
                };
                self.m.scroll.by(by);
            }
            _ => {}
        }
    }

    fn picked(&mut self, picked: Option<Picked<Act>>) {
        match picked {
            Some(Picked::Open(_)) => self.dirty(Kind::Menu),
            Some(Picked::Action(act)) => {
                self.close_popup();
                self.act(act);
            }
            _ => self.close_popup(),
        }
    }

    // Actions

    fn ask_tray(&mut self, command: tray::Command) {
        if let Some(tray) = &self.links.tray {
            let _ = tray.send(command);
        }
    }

    fn launch(&mut self, id: &str, action: Option<usize>) {
        let Some(app) = self.m.app(id) else { return };
        match action.and_then(|n| app.actions.get(n)) {
            Some((_, command)) => app.start_with(command),
            None => app.start(),
        }
        if !app.folder {
            self.m.used(id);
            self.m.dock.bounce = Some((id.to_string(), Instant::now()));
        }
        self.dirty(Kind::Dock);
    }

    fn switch(&mut self, key: &str, on: &str, off: &str) {
        let next = if self.m.config.get(key) == on { off } else { on };
        self.save(key, next);
    }

    fn settings(&mut self, page: &str) {
        start(config::sibling("liten-settings"), if page.is_empty() { &[] } else { std::slice::from_ref(&page) });
    }

    pub fn act(&mut self, act: Act) {
        // These leave the popup open; everything else is done with it.
        let stays = matches!(
            act,
            Act::Nothing | Act::Open(_) | Act::Ask(_) | Act::Row(_) | Act::Page(_) | Act::Wifi | Act::Bluetooth | Act::Dark | Act::NightLight | Act::Quiet | Act::Caffeine
                | Act::Profile | Act::Slide(_) | Act::Mute | Act::MuteMic | Act::Media(_) | Act::Network(_) | Act::Join | Act::Device(_)
                | Act::Scan | Act::Sink(_) | Act::Field | Act::Month(_) | Act::Dismiss(_) | Act::ClearNotes | Act::Forget(_) | Act::ClearClips
        ) || act == Act::Tiling && self.is_open(Kind::Controls)
            || matches!(act, Act::Pin(_) | Act::Unpin(_)) && self.is_open(Kind::Launcher)
            || matches!(act, Act::Note(_)) && self.is_open(Kind::Calendar);
        if !stays {
            // Clips are looked up before the popup forgets which one it was.
            self.close_popup();
        } else if self.is_open(Kind::Launcher) && matches!(act, Act::Dark | Act::NightLight | Act::Quiet | Act::Caffeine) {
            self.close_popup();
        }
        let system = &self.links.system;
        match act {
            Act::Nothing | Act::Field | Act::Slide(_) => {}
            Act::Open(kind) => self.toggle(kind),
            Act::Ask(power) => {
                self.toggle(Kind::Power);
                self.m.selected = POWER.iter().position(|p| p.0 == power).unwrap_or(0);
            }
            Act::Row(i) => {
                if let Some(row) = self.m.rows.get(i) {
                    self.act(row.act.clone());
                }
            }

            Act::Workspace(n) => tell(&format!("workspace {n}")),
            Act::Tiling => tell("tiling"),
            Act::Overview => tell("overview"),
            Act::Desktop => tell("desktop"),
            Act::Focus(id) => tell(&format!("focus {id}")),
            Act::CloseWindow(id) => tell(&format!("close {id}")),
            Act::CloseAll(id) => self.m.windows_of(&id).for_each(|w| tell(&format!("close {}", w.id))),

            Act::App(id) => {
                // A running program is brought forward, not started again.
                let window = self.m.windows_of(&id).next().map(|w| w.app_id.clone());
                match window {
                    Some(app_id) => tell(&format!("activate {app_id}")),
                    None => self.launch(&id, None),
                }
            }
            Act::Start(id) => self.launch(&id, None),
            Act::StartAction(id, n) => self.launch(&id, Some(n)),
            Act::Pin(id) => {
                let mut list = self.m.pinned.clone();
                list.retain(|p| *p != id);
                list.push(id);
                self.set_pinned(list);
            }
            Act::Unpin(id) => {
                let list = self.m.pinned.iter().filter(|p| **p != id).cloned().collect();
                self.set_pinned(list);
            }
            Act::Terminal(command) if command.is_empty() => start(config::sibling("liten-term"), &[]),
            Act::Terminal(command) => {
                // Keep the window until its output has been read.
                let script = format!("{command}\nprintf '\\n[Done. Press Enter to close]'; read -r _");
                start(config::sibling("liten-term"), &["-e", "sh", "-c", &script]);
            }
            Act::Show(path) if path.is_dir() => start(config::sibling("liten-files"), &[&text_of(&path)]),
            Act::Show(path) => start("xdg-open".into(), &[&text_of(&path)]),
            Act::Web(address) => start("xdg-open".into(), &[&address]),
            Act::Copy(text) => {
                liten_win::copy(&text);
                self.show_osd("copy", None, format!("Copied {text}"));
            }

            Act::Page(page) => {
                self.m.page = page;
                self.m.scroll = Default::default();
                self.m.joining = None;
                match page {
                    Page::Wifi => system.ask(Ask::Networks { scan: true }),
                    Page::Bluetooth => system.ask(Ask::Devices),
                    Page::Sound => system.ask(Ask::Sinks),
                    Page::Main => {}
                }
            }
            // Shown at once; if it fails, the answer puts it back.
            Act::Wifi => {
                let on = self.m.radios.wifi != Some(true);
                self.m.radios.wifi = Some(on);
                self.m.networks = None;
                system.ask(Ask::Wifi(on));
                if on && self.m.page == Page::Wifi {
                    system.ask(Ask::Networks { scan: true });
                }
            }
            Act::Bluetooth => {
                let on = self.m.radios.bluetooth != Some(true);
                self.m.radios.bluetooth = Some(on);
                system.ask(Ask::Bluetooth(on));
            }
            Act::Dark => {
                // Black counts as dark, but coming back from light gives the usual dark.
                let light = self.m.config.get("theme") == "light";
                self.save("theme", if light { "dark" } else { "light" });
            }
            Act::NightLight => self.switch("night_light", "on", "off"),
            Act::Quiet => self.switch("dnd", "on", "off"),
            // Shown once the compositor says that it has done so.
            Act::Caffeine => tell(if self.m.caffeine { "caffeine off" } else { "caffeine on" }),
            Act::StopSharing => tell("stop-sharing"),
            Act::Set(key, value) => self.save(key, value),
            Act::Profile => {
                let next = match self.m.radios.profile.as_deref() {
                    Some("balanced") => "performance",
                    Some("performance") => "power-saver",
                    _ => "balanced",
                };
                self.m.radios.profile = Some(next.into());
                system.ask(Ask::Profile(next.into()));
            }
            Act::Mute => {
                self.m.sound.muted = !self.m.sound.muted;
                system.ask(Ask::Mute);
            }
            Act::MuteMic => {
                self.m.sound.mic_muted = !self.m.sound.mic_muted;
                system.ask(Ask::MuteMic);
            }
            Act::Sink(id) => {
                self.m.sinks.iter_mut().for_each(|s| s.active = s.id == id);
                system.ask(Ask::Use(id));
            }
            Act::Media(what) => {
                if let Some(track) = self.m.track.as_mut().filter(|_| what == "PlayPause") {
                    track.playing = !track.playing;
                }
                self.ask_media(media::Ask::Do(what, false));
            }
            Act::Network(i) => {
                let Some(network) = self.m.networks.as_ref().and_then(|n| n.get(i)).cloned() else { return };
                self.m.joining = None;
                if network.secure && !network.saved && !network.active {
                    self.ask_password(network.name);
                } else {
                    self.m.busy = Some(network.name.clone());
                    system.ask(if network.active { Ask::Leave(network.name) } else { Ask::Join(network.name, None) });
                }
            }
            Act::Join => {
                if let Some(name) = self.m.joining.clone() {
                    self.m.busy = Some(name.clone());
                    system.ask(Ask::Join(name, Some(self.m.field.text())));
                }
            }
            Act::Device(i) => {
                let Some(device) = self.m.devices.as_ref().and_then(|d| d.get(i)).cloned() else { return };
                self.m.busy = Some(device.address.clone());
                system.ask(Ask::Connect(device));
            }
            Act::Scan => {
                self.m.scanning = true;
                system.ask(Ask::Scan);
            }
            Act::Settings(page) => self.settings(page),
            Act::Screenshot(what) => {
                // The popup has to be off the screen first.
                let line = format!("screenshot {what}").trim_end().to_string();
                self.later.push((Instant::now() + Duration::from_millis(250), line));
            }
            Act::Lock | Act::Power(Power::Lock) => tell("lock"),
            Act::Power(Power::LogOut) => tell("quit"),
            Act::Power(_) if self.m.nested => {
                self.show(Note::new(TROUBLE, "info", "That is up to the desktop outside", "Liten is running in a window, so it does not switch the computer off."));
            }
            Act::Power(Power::Sleep) => {
                // Locked before sleeping, so that it wakes up locked.
                tell("lock");
                self.later.push((Instant::now() + Duration::from_secs(2), "!suspend".into()));
            }
            Act::Power(Power::Restart) => system.ask(Ask::Machine("reboot")),
            Act::Power(Power::Off) => system.ask(Ask::Machine("poweroff")),

            Act::Month(0) => self.m.month = 0,
            Act::Month(step) => self.m.month = (self.m.month + step).clamp(-2400, 2400),
            Act::Note(id) => {
                let default = self.find_note(id).and_then(|n| n.actions.iter().find(|a| a.0 == "default").cloned());
                match default {
                    Some(_) => self.note_action(id, "default"),
                    // Nothing to open, so a click on a toast just puts it away.
                    None => self.close_toast(id),
                }
            }
            Act::NoteAction(id, key) => self.note_action(id, &key),
            Act::Dismiss(id) => self.drop_note(id, Reason::Dismissed),
            Act::ClearNotes => {
                let all: Vec<u32> = self.m.notes.iter().map(|n| n.id).collect();
                all.into_iter().for_each(|id| self.drop_note(id, Reason::Dismissed));
            }

            Act::Clip(i) => {
                if let Some(text) = self.m.clips.get(i) {
                    liten_win::copy(text);
                    self.show_osd("copy", None, "Copied. Paste it anywhere".into());
                }
            }
            Act::Forget(i) => {
                if i < self.m.clips.len() {
                    self.m.clips.remove(i);
                }
            }
            Act::ClearClips => self.m.clips.clear(),

            Act::Tray(key) => self.ask_tray(tray::Command::Activate(key)),
            Act::TrayClick(key, id) => self.ask_tray(tray::Command::Click(key, id)),
        }
        self.dirty_popup();
        self.dirty(Kind::Bar);
    }

    fn find_note(&self, id: u32) -> Option<&Note> {
        self.m.notes.iter().chain(self.m.toasts.iter().map(|t| &t.note)).find(|n| n.id == id)
    }

    fn note_action(&mut self, id: u32, key: &str) {
        let Some(note) = self.find_note(id).cloned() else { return };
        // Clicking the card itself does what its first button does.
        let own = if key == "default" { note.actions.get(1).map_or("", |a| a.0.as_str()) } else { key };
        if note.foreign {
            if let Some(service) = &self.links.notes {
                service.invoked(id, key);
            }
        } else if let Some(path) = own.strip_prefix("open:") {
            start(config::sibling("liten-view"), &[path]);
        } else if let Some(path) = own.strip_prefix("show:") {
            start(config::sibling("liten-files"), &[path]);
        } else if own == "caffeine" {
            tell("caffeine on");
        }
        self.drop_note(id, Reason::Dismissed);
    }
}

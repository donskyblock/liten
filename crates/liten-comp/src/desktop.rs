//! Workspaces, tiling, minimised windows and the channel to the shell.

use std::{
    io::{BufRead, BufReader, Write},
    path::PathBuf,
    process::{ChildStdin, Stdio},
    time::{Duration, Instant, SystemTime},
};

use liten_draw::{config::Config, Text};
use smithay::{
    backend::renderer::element::Id,
    desktop::Window,
    output::Output,
    reexports::{
        calloop::{
            channel,
            timer::{TimeoutAction, Timer},
        },
        wayland_protocols::xdg::shell::server::xdg_toplevel::State,
    },
    utils::{IsAlive, Logical, Point, Rectangle},
    wayland::{compositor::with_states, shell::xdg::XdgToplevelSurfaceData},
};

use crate::{
    deco::title_height,
    keys::{Action, Space},
    paint::{Labels, Looks},
    shot::Purpose,
    wm::{info, shown, Place},
    Liten,
};

pub const WORKSPACES: usize = 5;

/// A window that is not on screen.
struct Parked {
    window: Window,
    location: Point<i32, Logical>,
}

#[derive(Default)]
pub struct Desk {
    pub active: usize,
    pub tiling: bool,
    /// Windows of the other workspaces, bottom to top. The active slot stays empty.
    hidden: [Vec<Parked>; WORKSPACES],
    /// With the workspace each came from, oldest first.
    minimized: Vec<(Parked, usize)>,
    /// What "show the desktop" put away, to bring back.
    cleared: Vec<Window>,
    shell: Option<ChildStdin>,
    shell_path: PathBuf,
    shell_started: Option<Instant>,
    /// What the shell was last told, so that it only hears about changes.
    sent: [String; 2],
    pub last_title_click: Option<u32>,
    pub text: Option<Text>,
    pub looks: Looks,
    pub labels: Labels,
    pub keys: Vec<crate::keys::Binding>,
    pub config: Config,
    pub config_time: [Option<SystemTime>; 3],
    /// Wallpapers that other programs draw, one for each display.
    pub live: Vec<crate::live::Shown>,
    pub shot: Option<(Rectangle<i32, Logical>, crate::shot::Purpose)>,
    /// What the area being picked is for.
    pub purpose: crate::shot::Purpose,
    pub selection: crate::shot::Selection,
    /// Where the window being dragged will go when let go.
    pub target: Option<(Place, Output)>,
    /// Names for the plain areas in a frame, by which Smithay tells what has changed.
    pub night: Option<Id>,
    pub backdrop: Option<Id>,
}

impl Desk {
    pub fn new() -> Self {
        let text = Text::load().map_err(|err| tracing::warn!(%err, "window titles disabled")).ok();
        Self { text, night: Some(Id::new()), backdrop: Some(Id::new()), ..Self::default() }
    }

    /// Windows that are not on screen: other workspaces, then minimised ones.
    pub fn parked(&self) -> impl Iterator<Item = &Window> {
        self.hidden.iter().flatten().chain(self.minimized.iter().map(|(p, _)| p)).map(|p| &p.window)
    }

    pub fn parked_location(&self, window: &Window) -> Option<Point<i32, Logical>> {
        self.hidden.iter().flatten().chain(self.minimized.iter().map(|(p, _)| p)).find(|p| p.window == *window).map(|p| p.location)
    }

    pub fn park_at(&mut self, window: &Window, location: Point<i32, Logical>) {
        let mut all = self.hidden.iter_mut().flatten().chain(self.minimized.iter_mut().map(|(p, _)| p));
        if let Some(parked) = all.find(|p| p.window == *window) {
            parked.location = location;
        }
    }

    /// Minimised windows of the active workspace, latest first.
    pub fn minimized_here(&self) -> impl Iterator<Item = &Window> {
        self.minimized.iter().rev().filter(|(p, space)| *space == self.active && p.window.alive()).map(|(p, _)| &p.window)
    }

    pub fn on_workspace(&self, index: usize) -> usize {
        self.hidden[index].iter().filter(|p| p.window.alive()).count()
    }
}

/// One large window on the left and up to three stacked on the right. More than that would leave
/// slivers, so then they all get equal parts of a grid.
pub fn layout(area: Rectangle<i32, Logical>, count: usize, gap: i32) -> Vec<Rectangle<i32, Logical>> {
    let inner = Rectangle::<i32, Logical>::new(
        area.loc + Point::from((gap, gap)),
        (area.size.w - 2 * gap, area.size.h - 2 * gap).into(),
    );
    if count < 2 {
        return vec![inner; count];
    }
    if count > 4 {
        let columns = (count as f32).sqrt().ceil() as usize;
        let rows = count.div_ceil(columns);
        let height = (inner.size.h - gap * (rows as i32 - 1)) / rows as i32;
        let tile = |i: usize| {
            // The last row may have fewer, which are wider for it.
            let row = i / columns;
            let here = columns.min(count - row * columns) as i32;
            let width = (inner.size.w - gap * (here - 1)) / here;
            let at = Point::from(((i % columns) as i32 * (width + gap), row as i32 * (height + gap)));
            Rectangle::new(inner.loc + at, (width, height).into())
        };
        return (0..count).map(tile).collect();
    }
    let master = (inner.size.w - gap) * 55 / 100;
    let stack = (count - 1) as i32;
    let height = (inner.size.h - gap * (stack - 1)) / stack;
    let mut out = vec![Rectangle::new(inner.loc, (master, inner.size.h).into())];
    for i in 0..stack {
        out.push(Rectangle::new(
            inner.loc + Point::from((master + gap, i * (height + gap))),
            (inner.size.w - master - gap, height).into(),
        ));
    }
    out
}

fn role<T>(window: &Window, read: impl FnOnce(&smithay::wayland::shell::xdg::XdgToplevelSurfaceRoleAttributes) -> Option<T>) -> Option<T> {
    with_states(window.toplevel()?.wl_surface(), |states| {
        read(&*states.data_map.get::<XdgToplevelSurfaceData>()?.lock().ok()?)
    })
}

pub fn app_id(window: &Window) -> Option<String> {
    role(window, |r| r.app_id.clone())
}

pub fn title_of(window: &Window) -> String {
    role(window, |r| r.title.clone()).unwrap_or_default()
}

impl Liten {
    pub fn workspace_at(&self, space: Space) -> usize {
        match space {
            Space::At(n) => n,
            Space::Next => (self.desk.active + 1).min(WORKSPACES - 1),
            Space::Previous => self.desk.active.saturating_sub(1),
        }
    }

    pub fn switch_workspace(&mut self, target: usize) {
        if target >= WORKSPACES || target == self.desk.active {
            return;
        }
        let current: Vec<Parked> = self
            .space
            .elements()
            .filter_map(|w| Some(Parked { window: w.clone(), location: self.space.element_location(w)? }))
            .collect();
        for parked in &current {
            self.space.unmap_elem(&parked.window);
        }
        self.desk.hidden[self.desk.active] = current;
        self.desk.active = target;
        self.desk.cleared.clear();
        for Parked { window, location } in std::mem::take(&mut self.desk.hidden[target]) {
            if window.alive() {
                self.space.map_element(window, location, false);
            }
        }
        self.focus_top();
        // The screen may have changed while these were away.
        self.arrange();
    }

    pub fn move_to_workspace(&mut self, window: &Window, target: usize) {
        if target >= WORKSPACES || target == self.desk.active {
            return;
        }
        let Some(location) = self.space.element_location(window) else { return };
        self.space.unmap_elem(window);
        self.desk.hidden[target].push(Parked { window: window.clone(), location });
        self.focus_top();
        self.retile();
    }

    pub fn minimize(&mut self, window: &Window) {
        let Some(location) = self.space.element_location(window) else { return };
        self.space.unmap_elem(window);
        self.desk.minimized.push((Parked { window: window.clone(), location }, self.desk.active));
        self.focus_top();
        self.retile();
    }

    /// Minimises everything, or brings back what that put away.
    pub fn toggle_desktop(&mut self) {
        let open: Vec<Window> = self.space.elements().filter(|w| shown(w)).cloned().collect();
        if open.is_empty() {
            for window in std::mem::take(&mut self.desk.cleared) {
                self.reveal(&window);
            }
            return;
        }
        for window in &open {
            self.minimize(window);
        }
        self.desk.cleared = open;
    }

    /// Brings a window to the front from wherever it is.
    pub fn reveal(&mut self, window: &Window) {
        if let Some(i) = self.desk.minimized.iter().position(|(p, _)| p.window == *window) {
            let (parked, _) = self.desk.minimized.remove(i);
            info(window).opened = Some(Instant::now());
            self.space.map_element(parked.window, parked.location, true);
            let place = info(window).place;
            if place != Place::Free {
                self.set_place(window, place);
            }
        } else if let Some(space) = self.desk.hidden.iter().position(|list| list.iter().any(|p| p.window == *window)) {
            self.switch_workspace(space);
        }
        if self.space.element_location(window).is_some() {
            self.focus_window(Some(window));
            self.retile();
        }
    }

    pub fn forget_dead(&mut self) {
        self.desk.minimized.retain(|(p, _)| p.window.alive());
        self.desk.hidden.iter_mut().for_each(|list| list.retain(|p| p.window.alive()));
        self.desk.cleared.retain(IsAlive::alive);
        self.space.refresh();
    }

    pub fn toggle_tiling(&mut self) {
        if !self.desk.tiling {
            // Tiles stay on the display their window is on now.
            for window in self.space.elements() {
                let port = self.output_of(window).map(|o| o.name());
                info(window).port = port;
            }
        }
        self.desk.tiling = !self.desk.tiling;
        let windows: Vec<Window> = self.space.elements().chain(self.desk.parked()).cloned().collect();
        for window in windows {
            let Some(toplevel) = window.toplevel() else { continue };
            if self.desk.tiling {
                // Remembers where it was, for when tiling is turned off again.
                if info(&window).place == Place::Free && self.space.element_location(&window).is_some() {
                    self.desk.tiling = false;
                    self.set_place(&window, Place::Maximized);
                    self.desk.tiling = true;
                }
                continue;
            }
            toplevel.with_pending_state(|s| {
                for state in [State::TiledLeft, State::TiledRight, State::TiledTop, State::TiledBottom] {
                    s.states.unset(state);
                }
            });
            if info(&window).place != Place::Fullscreen {
                if self.space.element_location(&window).is_some() {
                    self.set_place(&window, Place::Free);
                } else {
                    info(&window).place = Place::Maximized;
                }
            }
        }
        self.retile();
        self.dirty = true;
    }

    pub fn retile(&mut self) {
        if !self.desk.tiling {
            return;
        }
        for output in self.space.outputs().cloned().collect::<Vec<_>>() {
            self.retile_on(&output);
        }
        self.dirty = true;
    }

    fn retile_on(&mut self, output: &Output) {
        let area = self.work_area(output);
        // By age and not by what is in front, so that focusing a window does not shuffle them.
        let here = |w: &&Window| shown(w) && info(w).place != Place::Fullscreen && self.output_of(w).as_ref() == Some(output);
        let mut windows: Vec<Window> = self.space.elements().filter(here).cloned().collect();
        windows.sort_by_key(|w| info(w).order);
        let gap = self.desk.config.number("gaps") as i32;
        for (window, rect) in windows.iter().zip(layout(area, windows.len(), gap)) {
            let title = title_height(window);
            if let Some(toplevel) = window.toplevel() {
                toplevel.with_pending_state(|s| {
                    s.states.unset(State::Maximized);
                    for state in [State::TiledLeft, State::TiledRight, State::TiledTop, State::TiledBottom] {
                        s.states.set(state);
                    }
                    s.size = Some((rect.size.w, rect.size.h - title).into());
                });
                if toplevel.is_initial_configure_sent() {
                    toplevel.send_pending_configure();
                }
            }
            info(window).port = Some(output.name());
            self.space.map_element(window.clone(), rect.loc + Point::from((0, title)), false);
        }
    }

    /// A tile dropped on another one trades places with it. On another display it stays there.
    pub fn swap_tiles(&mut self, window: &Window, pos: Point<f64, Logical>) {
        let under = self.space.elements().filter(|w| *w != window).find(|w| {
            self.frame_of(w).is_some_and(|f| f.to_f64().contains(pos))
        });
        if let Some(other) = under {
            let (mut a, mut b) = (info(window), info(other));
            let (a, b) = (&mut *a, &mut *b);
            std::mem::swap(&mut a.order, &mut b.order);
            std::mem::swap(&mut a.port, &mut b.port);
        } else if let Some(output) = self.output_at(pos) {
            info(window).port = Some(output.name());
        }
        self.retile();
    }

    pub fn has_shell(&self) -> bool {
        self.desk.shell.is_some()
    }

    /// Sends the shell a one-off request.
    pub fn tell_shell(&mut self, message: &str) {
        if let Some(pipe) = self.desk.shell.as_mut() {
            let _ = writeln!(pipe, "{message}");
        }
    }

    /// The same, for something that appears on the display with the pointer.
    pub fn tell_shell_here(&mut self, message: &str) {
        if let Some(output) = self.active_output() {
            self.tell_shell(&format!("at {}", output.name()));
        }
        self.tell_shell(message);
    }

    /// Tells the shell about workspaces and windows, only when something changed.
    pub fn publish_state(&mut self) {
        if self.desk.shell.is_none() {
            return;
        }
        let here = self.desk.active;
        let mut occupied: Vec<String> = Vec::new();
        // Number, workspace, flags, program and title of each window, separated by tabs.
        let mut windows: Vec<(u32, String)> = Vec::new();
        let focused = self.focused_window();
        let mut add = |window: &Window, space: usize, minimized: bool| {
            if !shown(window) {
                return;
            }
            let (id, urgent, full) = {
                let info = info(window);
                (info.id, info.urgent, info.place == Place::Fullscreen)
            };
            let mut flags = String::from("-");
            for (on, flag) in [(focused.as_ref() == Some(window), 'f'), (minimized, 'm'), (urgent, 'u'), (full, 'F')] {
                if on {
                    flags.push(flag);
                }
            }
            let clean = |s: String| s.replace(['\t', '\n', '\r'], " ");
            let (app, title) = (clean(app_id(window).unwrap_or_default()), clean(title_of(window)));
            windows.push((id, format!("\t{id}\t{}\t{flags}\t{app}\t{title}", space + 1)));
        };
        self.space.elements().for_each(|w| add(w, here, false));
        for (i, hidden) in self.desk.hidden.iter().enumerate() {
            hidden.iter().for_each(|p| add(&p.window, i, false));
            if hidden.iter().any(|p| p.window.alive()) || (i == here && self.space.elements().next().is_some()) {
                occupied.push((i + 1).to_string());
            }
        }
        self.desk.minimized.iter().for_each(|(p, space)| add(&p.window, *space, true));
        windows.sort();
        let lines = [
            format!("state {} {} {}\n", here + 1, u8::from(self.desk.tiling), occupied.join(",")),
            format!("windows{}\n", windows.into_iter().map(|(_, line)| line).collect::<String>()),
        ];
        for (line, sent) in lines.into_iter().zip(&mut self.desk.sent) {
            if line == *sent {
                continue;
            }
            if self.desk.shell.as_mut().is_some_and(|pipe| pipe.write_all(line.as_bytes()).is_err()) {
                self.desk.shell = None;
            }
            *sent = line;
        }
    }

    pub fn start_shell(&mut self, path: PathBuf) {
        self.desk.shell_path = path;
        let child = self.command(&self.desk.shell_path).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn();
        let mut child = match child {
            Ok(child) => child,
            Err(err) => return tracing::warn!(%err, "could not start the shell"),
        };
        self.desk.shell = child.stdin.take();
        self.desk.shell_started = Some(Instant::now());
        self.desk.sent = Default::default();
        self.report_displays();
        self.tell_lock_state();
        self.tell_sharing();
        self.dirty = true;
        let Some(stdout) = child.stdout.take() else { return };
        let (sender, receiver) = channel::channel::<String>();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if sender.send(line).is_err() {
                    break;
                }
            }
            let _ = child.wait();
        });
        let inserted = self.handle.insert_source(receiver, |event, _, state| match event {
            channel::Event::Msg(line) => state.shell_says(&line),
            channel::Event::Closed => state.shell_gone(),
        });
        if let Err(err) = inserted {
            tracing::warn!(%err, "shell channel unavailable");
        }
    }

    /// No bar, dock or notifications without the shell, so a crashed one is started again.
    fn shell_gone(&mut self) {
        self.desk.shell = None;
        self.hold_awake(false);
        let lived = self.desk.shell_started.map_or(Duration::ZERO, |t| t.elapsed());
        let wait = Duration::from_secs(if lived > Duration::from_secs(10) { 1 } else { 5 });
        tracing::warn!(?wait, "the shell stopped; starting it again");
        let _ = self.handle.insert_source(Timer::from_duration(wait), |_, _, state| {
            state.start_shell(state.desk.shell_path.clone());
            TimeoutAction::Drop
        });
    }

    fn shell_says(&mut self, line: &str) {
        let (word, rest) = line.split_once(' ').unwrap_or((line, ""));
        let window = || rest.parse().ok().and_then(|id| self.window_by_id(id));
        match word {
            "workspace" => {
                if let Ok(n) = rest.parse::<usize>() {
                    self.switch_workspace(n.saturating_sub(1));
                }
            }
            "activate" => self.activate(rest),
            "focus" => {
                if let Some(window) = window() {
                    self.reveal(&window);
                }
            }
            "close" => {
                if let Some(t) = window().as_ref().and_then(Window::toplevel) {
                    t.send_close();
                }
            }
            "minimize" => {
                if let Some(window) = window() {
                    self.minimize(&window);
                }
            }
            "lock" => self.start_locker(),
            "caffeine" => self.set_caffeine(rest == "on"),
            "hold" => self.hold_awake(rest == "on"),
            // For programs that asked the desktop portal.
            "portal-shot" => match rest.split_once(' ') {
                Some(("area", path)) => self.start_selection(Purpose::Portal(path.into())),
                Some((_, path)) => {
                    let all = self.space.outputs().map(|o| self.area_of(o)).reduce(|a, b| a.merge(b)).unwrap_or_default();
                    self.take_shot(all, Purpose::Portal(path.into()));
                }
                None => self.start_selection(Purpose::Colour),
            },
            "stop-sharing" => self.stop_sharing(),
            "tiling" => self.toggle_tiling(),
            "overview" => self.toggle_overview(),
            "desktop" => self.toggle_desktop(),
            "quit" => self.loop_signal.stop(),
            "screenshot" => self.run_action(match rest {
                "area" => Action::ScreenshotArea,
                "window" => Action::ScreenshotWindow,
                _ => Action::Screenshot,
            }),
            _ => {}
        }
        self.dirty = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiles_stay_inside_the_area() {
        let area = Rectangle::new((0, 40).into(), (1280, 680).into());
        for count in 1..14 {
            let tiles = layout(area, count, 10);
            assert_eq!(tiles.len(), count);
            assert!(tiles.iter().all(|t| area.contains_rect(*t)));
            for (i, a) in tiles.iter().enumerate() {
                assert!(tiles[i + 1..].iter().all(|b| !a.overlaps(*b)));
            }
        }
    }
}

//! Windows: where they go, which one has the keyboard, and what is under the pointer.

use std::{
    cell::{RefCell, RefMut},
    sync::atomic::{AtomicU32, Ordering},
    time::Instant,
};

use smithay::{
    desktop::{layer_map_for_output, Window, WindowSurfaceType},
    input::pointer::{Focus, GrabStartData},
    output::Output,
    reexports::{
        wayland_protocols::xdg::shell::server::xdg_toplevel::State,
        wayland_server::{protocol::wl_surface::WlSurface, Resource},
    },
    utils::{IsAlive, Logical, Point, Rectangle, Serial, Size, SERIAL_COUNTER},
    wayland::shell::{wlr_layer::Layer, xdg::ToplevelSurface},
};

use crate::{
    deco::{decorated, title_height},
    desktop::app_id,
    grabs::{resize_grab::ResizeEdge, MoveSurfaceGrab, ResizeSurfaceGrab},
    keys::{Action, Side, Space},
    shot::{Purpose, Selection},
    Liten,
};

pub const BTN_LEFT: u32 = 0x110;
const BTN_RIGHT: u32 = 0x111;
type Rect = Rectangle<i32, Logical>;

/// Halves and quarters of the screen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Zone {
    Left,
    Right,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Place {
    /// Wherever it was put.
    #[default]
    Free,
    Maximized,
    Zone(Zone),
    Fullscreen,
}

impl Place {
    /// The rectangle this place stands for, title bar included.
    pub fn rect(self, work: Rect, screen: Rect) -> Option<Rect> {
        let (w, h) = (work.size.w / 2, work.size.h / 2);
        let part = |right: bool, y: i32, height: i32| {
            let x = if right { w } else { 0 };
            let width = if right { work.size.w - w } else { w };
            Rectangle::new(work.loc + Point::from((x, y)), (width, height).into())
        };
        Some(match self {
            Self::Free => return None,
            Self::Fullscreen => screen,
            Self::Maximized => work,
            Self::Zone(Zone::Left) => part(false, 0, work.size.h),
            Self::Zone(Zone::Right) => part(true, 0, work.size.h),
            Self::Zone(Zone::TopLeft) => part(false, 0, h),
            Self::Zone(Zone::TopRight) => part(true, 0, h),
            Self::Zone(Zone::BottomLeft) => part(false, h, work.size.h - h),
            Self::Zone(Zone::BottomRight) => part(true, h, work.size.h - h),
        })
    }

    /// Where an arrow key takes a window from here.
    pub fn step(self, side: Side) -> Self {
        use Zone::{BottomLeft, BottomRight, Left, Right, TopLeft, TopRight};
        let zone = match (self, side) {
            (Self::Fullscreen, _) => return self,
            (Self::Zone(TopRight), Side::Left) => TopLeft,
            (Self::Zone(BottomRight), Side::Left) => BottomLeft,
            (Self::Zone(TopLeft), Side::Right) => TopRight,
            (Self::Zone(BottomLeft), Side::Right) => BottomRight,
            (_, Side::Left) => Left,
            (_, Side::Right) => Right,
            (Self::Zone(Left), Side::Up) => TopLeft,
            (Self::Zone(Right), Side::Up) => TopRight,
            (Self::Zone(BottomLeft), Side::Up) | (Self::Zone(TopLeft), Side::Down) => Left,
            (Self::Zone(BottomRight), Side::Up) | (Self::Zone(TopRight), Side::Down) => Right,
            (Self::Zone(Left), Side::Down) => BottomLeft,
            (Self::Zone(Right), Side::Down) => BottomRight,
            (_, Side::Up) => return Self::Maximized,
            (_, Side::Down) => return Self::Free,
        };
        Self::Zone(zone)
    }

    /// Where a window dropped with the pointer at `pos` should go, if near an edge.
    pub fn at_edge(pos: Point<f64, Logical>, screen: Rect) -> Option<Self> {
        let (x, y) = (pos.x - screen.loc.x as f64, pos.y - screen.loc.y as f64);
        let (w, h) = (screen.size.w as f64, screen.size.h as f64);
        let (left, right, near) = (x < 6.0, x > w - 7.0, 90.0);
        Some(match (left || right, y) {
            (true, y) if y < near => Self::Zone(if left { Zone::TopLeft } else { Zone::TopRight }),
            (true, y) if y > h - near => Self::Zone(if left { Zone::BottomLeft } else { Zone::BottomRight }),
            (true, _) => Self::Zone(if left { Zone::Left } else { Zone::Right }),
            (false, y) if y < 4.0 => Self::Maximized,
            _ => return None,
        })
    }
}

/// What the compositor remembers about a window.
#[derive(Default)]
pub struct Info {
    pub id: u32,
    /// Position among the tiles; swapped by dragging one tile onto another.
    pub order: u32,
    pub place: Place,
    /// The place to go back to after full screen.
    under: Place,
    /// Position and size to go back to from any other place.
    pub restore: Option<Rect>,
    /// Where the display it was put on is plugged in. For a window that is free, only its position
    /// counts.
    pub port: Option<String>,
    /// The display it had to leave when that was unplugged, and where on it it was.
    pub away: Option<(String, Point<i32, Logical>)>,
    /// Set once the window has something to show.
    pub opened: Option<Instant>,
    /// Asked for attention while it was not in front.
    pub urgent: bool,
    /// Its entry in the list of windows to share.
    pub listed: Option<smithay::wayland::foreign_toplevel_list::ForeignToplevelHandle>,
}

pub fn info(window: &Window) -> RefMut<'_, Info> {
    static NEXT: AtomicU32 = AtomicU32::new(1);
    let data = window.user_data();
    data.insert_if_missing(|| {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        RefCell::new(Info { id, order: id, ..Info::default() })
    });
    data.get::<RefCell<Info>>().expect("inserted above").borrow_mut()
}

/// Whether the window has been drawn at least once.
pub fn shown(window: &Window) -> bool {
    window.alive() && info(window).opened.is_some()
}

pub fn owns_surface(window: &Window, surface: &WlSurface) -> bool {
    let mut found = false;
    window.with_surfaces(|s, _| found |= s == surface);
    // Popups live outside the toplevel's surface tree but belong to the same client.
    found || window.toplevel().is_some_and(|t| t.wl_surface().id().same_client_as(&surface.id()))
}

/// What part of a window's frame the pointer is on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Hit {
    Minimize,
    Maximize,
    Close,
    Title,
    Edge(ResizeEdge),
}

/// Which edges a point just outside `frame` belongs to.
fn edge_at(frame: Rect, pos: Point<f64, Logical>) -> Option<ResizeEdge> {
    const REACH: f64 = 7.0;
    const CORNER: f64 = 18.0;
    let (left, top) = (frame.loc.x as f64, frame.loc.y as f64);
    let (right, bottom) = (left + frame.size.w as f64, top + frame.size.h as f64);
    let near = pos.x >= left - REACH && pos.x < right + REACH && pos.y >= top - REACH && pos.y < bottom + REACH;
    if !near || frame.to_f64().contains(pos) {
        return None;
    }
    let mut edges = ResizeEdge::empty();
    let sideways = pos.x < left || pos.x >= right;
    let upright = pos.y < top || pos.y >= bottom;
    edges.set(ResizeEdge::LEFT, pos.x < left || (upright && pos.x < left + CORNER));
    edges.set(ResizeEdge::RIGHT, pos.x >= right || (upright && pos.x >= right - CORNER));
    edges.set(ResizeEdge::TOP, pos.y < top || (sideways && pos.y < top + CORNER));
    edges.set(ResizeEdge::BOTTOM, pos.y >= bottom || (sideways && pos.y >= bottom - CORNER));
    Some(edges)
}

impl Liten {
    pub fn run_action(&mut self, action: Action) {
        let sibling = liten_draw::config::sibling;
        match action {
            Action::Terminal => match std::env::var_os("LITEN_TERMINAL") {
                Some(terminal) => self.spawn(terminal),
                None => self.spawn(sibling("liten-term")),
            },
            Action::Files => self.spawn(sibling("liten-files")),
            Action::Settings => self.spawn(sibling("liten-settings")),
            Action::Shell(name) => {
                self.leave_overview();
                self.tell_shell_here(&format!("do {name}"));
            }
            Action::Lock => self.start_locker(),
            Action::Spawn(command) => {
                // Run through the shell so that arguments and quoting work.
                let mut sh = self.command("sh");
                sh.args(["-c", &command]);
                self.spawn_command(sh);
            }
            Action::Close => {
                if let Some(t) = self.focused_window().as_ref().and_then(Window::toplevel) {
                    t.send_close();
                }
            }
            Action::ToggleMaximize => {
                if let Some(window) = self.focused_window() {
                    self.toggle_place(&window, Place::Maximized);
                }
            }
            Action::ToggleFullscreen => {
                if let Some(window) = self.focused_window() {
                    self.toggle_place(&window, Place::Fullscreen);
                }
            }
            Action::Snap(side) => self.snap(side),
            Action::Centre => {
                if let Some(window) = self.focused_window().filter(|_| !self.desk.tiling) {
                    self.set_place(&window, Place::Free);
                    self.centre(&window);
                }
            }
            Action::Display(side) => {
                if let Some(window) = self.focused_window() {
                    let next = self.output_of(&window).and_then(|o| self.neighbour(&o, side));
                    if let Some(next) = next {
                        self.move_to_output(&window, &next);
                    }
                }
            }
            Action::Minimize => {
                if let Some(window) = self.focused_window() {
                    self.minimize(&window);
                }
            }
            Action::Desktop => self.toggle_desktop(),
            Action::Switch(forward) => self.switch(forward),
            Action::Overview => self.toggle_overview(),
            Action::Quit => {
                // The shell asks first; without one there is nobody to ask.
                if self.has_shell() {
                    self.tell_shell_here("do quit");
                } else {
                    self.loop_signal.stop();
                }
            }
            Action::Tiling => self.toggle_tiling(),
            Action::Workspace(space) => self.switch_workspace(self.workspace_at(space)),
            Action::Move(space) => {
                let target = self.workspace_at(space);
                if let Some(window) = self.focused_window() {
                    self.move_to_workspace(&window, target);
                    // A step to the side takes you along, as on other desktops.
                    if !matches!(space, Space::At(_)) {
                        self.switch_workspace(target);
                    }
                }
            }
            Action::Screenshot => {
                if let Some(output) = self.active_output() {
                    self.take_shot(self.area_of(&output), Purpose::Keep);
                }
            }
            Action::ScreenshotArea => self.start_selection(Purpose::Keep),
            Action::ScreenshotWindow => {
                if let Some(area) = self.focused_window().and_then(|w| self.frame_of(&w)) {
                    self.take_shot(area, Purpose::Keep);
                }
            }
        }
        self.dirty = true;
    }

    pub fn focused_window(&self) -> Option<Window> {
        let focus = self.seat.get_keyboard()?.current_focus()?;
        self.space.elements().find(|w| w.toplevel().is_some_and(|t| t.wl_surface() == &focus)).cloned()
    }

    /// The window in front, which is also the one used last.
    pub fn top_window(&self) -> Option<Window> {
        self.space.elements().rev().find(|w| shown(w)).cloned()
    }

    /// The window filling this display, if it is in front there.
    pub fn fullscreen_window(&self, output: &Output) -> Option<Window> {
        let top = self.space.elements().rev().find(|w| shown(w) && self.output_of(w).as_ref() == Some(output));
        top.filter(|w| info(w).place == Place::Fullscreen).cloned()
    }

    /// Called on the first commit that gives a window a size.
    pub fn window_ready(&mut self, window: &Window) {
        if window.geometry().size.is_empty() || info(window).opened.is_some() {
            return;
        }
        info(window).opened = Some(Instant::now());
        if info(window).place == Place::Free {
            self.place_new(window);
        }
        self.focus_window(Some(window));
        self.retile();
    }

    /// New windows go in the middle, each a little further along so that none hides another.
    fn place_new(&mut self, window: &Window) {
        let parent = window.toplevel().and_then(ToplevelSurface::parent).and_then(|p| self.window_for(&p));
        let beside = parent.as_ref().and_then(|p| self.output_of(p));
        let Some(output) = beside.or_else(|| self.active_output()) else { return };
        info(window).port = Some(output.name());
        let area = self.work_area(&output);
        let title = title_height(window);
        let size = window.geometry().size;
        let over = parent.and_then(|p| self.space.element_geometry(&p)).unwrap_or(area);
        let mut loc = over.loc + Point::from(((over.size.w - size.w) / 2, (over.size.h - size.h + title) / 2));
        let taken: Vec<_> = self.space.elements().filter(|w| *w != window && shown(w)).filter_map(|w| self.space.element_location(w)).collect();
        for _ in 0..8 {
            if !taken.iter().any(|t| (t.x - loc.x).abs() < 16 && (t.y - loc.y).abs() < 16) {
                break;
            }
            loc += Point::from((34, 34));
        }
        self.space.map_element(window.clone(), self.reachable(loc, size, title, &output), false);
        // Bigger than the screen: fill it instead of running off the edges.
        if size.w > area.size.w || size.h + title > area.size.h {
            self.set_place_on(window, Place::Maximized, &output);
        }
    }

    pub fn centre(&mut self, window: &Window) {
        let Some(output) = self.output_of(window) else { return };
        let area = self.work_area(&output);
        let size = info(window).restore.map_or(window.geometry().size, |r| r.size);
        let title = title_height(window);
        let loc = area.loc + Point::from(((area.size.w - size.w) / 2, (area.size.h - size.h + title) / 2));
        self.space.map_element(window.clone(), self.reachable(loc, size, title, &output), true);
    }

    /// Moves a position so that the title bar stays on this display, where it can be grabbed.
    pub fn reachable(&self, loc: Point<i32, Logical>, size: Size<i32, Logical>, title: i32, output: &Output) -> Point<i32, Logical> {
        let area = self.work_area(output);
        let keep = 80.min(size.w);
        let x = loc.x.clamp(area.loc.x + keep - size.w, (area.loc.x + area.size.w - keep).max(area.loc.x + keep - size.w));
        let top = area.loc.y + title;
        (x, loc.y.clamp(top, (area.loc.y + area.size.h - 24).max(top))).into()
    }

    pub fn focus_window(&mut self, window: Option<&Window>) {
        if let Some(window) = window.filter(|_| !self.lock.locked) {
            self.space.raise_element(window, true);
        }
        self.give_focus(window);
    }

    /// Hands over the keyboard without changing which window is in front.
    pub fn give_focus(&mut self, window: Option<&Window>) {
        // Nothing may take the keyboard away from the lock screen.
        if self.lock.locked {
            return;
        }
        for other in self.space.elements() {
            other.set_activated(Some(other) == window);
            if let Some(t) = other.toplevel().filter(|t| t.is_initial_configure_sent()) {
                t.send_pending_configure();
            }
        }
        if let Some(window) = window {
            info(window).urgent = false;
        }
        let surface = window.and_then(Window::toplevel).map(|t| t.wl_surface().clone());
        if let Some(keyboard) = self.seat.get_keyboard() {
            keyboard.set_focus(self, surface, SERIAL_COUNTER.next_serial());
        }
        self.dirty = true;
    }

    pub fn focus_top(&mut self) {
        let top = self.top_window();
        self.focus_window(top.as_ref());
    }

    /// A window with its title bar.
    pub fn frame_of(&self, window: &Window) -> Option<Rect> {
        let mut rect = self.space.element_geometry(window)?;
        let title = title_height(window);
        rect.loc.y -= title;
        rect.size.h += title;
        Some(rect)
    }

    pub fn toggle_place(&mut self, window: &Window, place: Place) {
        let (now, under) = { let i = info(window); (i.place, i.under) };
        let next = match (now == place, place) {
            (false, _) => place,
            (true, Place::Fullscreen) => under,
            (true, _) => Place::Free,
        };
        self.set_place(window, next);
    }

    pub fn set_place(&mut self, window: &Window, place: Place) {
        if let Some(output) = self.output_of(window).or_else(|| self.active_output()) {
            self.set_place_on(window, place, &output);
        }
    }

    pub fn set_place_on(&mut self, window: &Window, place: Place, output: &Output) {
        let Some(toplevel) = window.toplevel().cloned() else { return };
        let before = info(window).place;
        info(window).port = Some(output.name());
        // Tiles are placed by the layout; only going to and from full screen makes sense there.
        if self.desk.tiling && place != Place::Fullscreen {
            if before == Place::Fullscreen {
                let mut info = info(window);
                info.place = info.under;
                toplevel.with_pending_state(|s| s.states.unset(State::Fullscreen));
            }
            return self.retile();
        }
        let size = window.geometry().size;
        if before == Place::Free && place != Place::Free && !size.is_empty() {
            info(window).restore = self.space.element_location(window).map(|loc| Rectangle::new(loc, size));
        }
        {
            let mut info = info(window);
            if place == Place::Fullscreen && before != Place::Fullscreen {
                info.under = before;
            }
            info.place = place;
        }
        toplevel.with_pending_state(|s| {
            let zoned = matches!(place, Place::Zone(_));
            for (state, on) in [
                (State::Maximized, place == Place::Maximized),
                (State::Fullscreen, place == Place::Fullscreen),
                (State::TiledLeft, zoned),
                (State::TiledRight, zoned),
                (State::TiledTop, zoned),
                (State::TiledBottom, zoned),
            ] {
                if on {
                    s.states.set(state);
                } else {
                    s.states.unset(state);
                }
            }
        });
        // Asked after the states are set: a full screen window has no title bar.
        let title = title_height(window);
        let target = match place.rect(self.work_area(output), self.area_of(output)) {
            Some(mut rect) => {
                rect.loc.y += title;
                rect.size.h -= title;
                Some(rect)
            }
            None if before == Place::Free => None,
            None => info(window).restore.take().or_else(|| {
                // It opened maximised, so there is nothing to go back to: use most of the screen.
                let area = self.work_area(output);
                let size = Size::<i32, Logical>::from((area.size.w * 7 / 10, area.size.h * 7 / 10));
                let loc = area.loc + Point::from(((area.size.w - size.w) / 2, (area.size.h - size.h) / 2));
                Some(Rectangle::new(loc, size))
            }),
        };
        if let Some(rect) = target {
            toplevel.with_pending_state(|s| s.size = Some(rect.size));
            self.space.map_element(window.clone(), rect.loc, false);
        }
        if toplevel.is_initial_configure_sent() {
            toplevel.send_configure();
        }
        self.retile();
        self.dirty = true;
    }

    /// Puts the window down at a size of its own again, keeping it under the pointer.
    pub fn tear_off(&mut self, window: &Window, pointer: Point<f64, Logical>) {
        let Some(frame) = self.frame_of(window) else { return };
        let along = ((pointer.x - frame.loc.x as f64) / frame.size.w.max(1) as f64).clamp(0.0, 1.0);
        let below = pointer.y - frame.loc.y as f64;
        self.set_place(window, Place::Free);
        let size = window.toplevel().and_then(|t| t.with_pending_state(|s| s.size)).unwrap_or(frame.size);
        let title = title_height(window);
        let loc = Point::from((pointer.x - size.w as f64 * along, pointer.y - below + title as f64));
        self.space.map_element(window.clone(), loc.to_i32_round(), true);
    }

    fn snap(&mut self, side: Side) {
        let Some(window) = self.focused_window().filter(|_| !self.desk.tiling) else { return };
        let place = info(&window).place;
        // Already at the edge: carry on to the other side of the next display.
        let over = match (place, side) {
            (Place::Zone(Zone::Left), Side::Left) => Some(Zone::Right),
            (Place::Zone(Zone::Right), Side::Right) => Some(Zone::Left),
            _ => None,
        };
        let next = over.and_then(|zone| Some((zone, self.neighbour(&self.output_of(&window)?, side)?)));
        if let Some((zone, next)) = next {
            info(&window).away = None;
            self.set_place_on(&window, Place::Zone(zone), &next);
        } else if place == Place::Free && side == Side::Down {
            self.minimize(&window);
        } else {
            self.set_place(&window, place.step(side));
        }
    }

    /// Fits everything again after the screen or the space the bar takes has changed.
    pub fn arrange(&mut self) {
        for output in self.space.outputs() {
            layer_map_for_output(output).arrange();
        }
        let work: Vec<Rect> = self.outputs.heads.iter().map(|h| self.work_area(&h.output)).collect();
        self.outputs.heads.iter_mut().zip(work).for_each(|(h, work)| h.work = work);
        let windows: Vec<Window> = self.space.elements().cloned().collect();
        for window in windows {
            let place = info(&window).place;
            if place != Place::Free {
                self.set_place(&window, place);
            } else if let Some(loc) = self.space.element_location(&window).filter(|_| shown(&window)) {
                let there = self.output_of(&window).map(|o| self.reachable(loc, window.geometry().size, title_height(&window), &o));
                if let Some(there) = there.filter(|t| *t != loc) {
                    self.space.map_element(window, there, false);
                }
            }
        }
        self.retile();
        self.dirty = true;
    }

    /// The title bar, button or edge under `pos`, unless a panel or a higher window covers it.
    pub fn frame_hit(&self, pos: Point<f64, Logical>) -> Option<(Window, Hit)> {
        if self.lock.locked || self.overview.covers() || self.panel_under(pos, true).is_some() {
            return None;
        }
        for window in self.space.elements().rev().filter(|w| shown(w)) {
            let Some(frame) = self.frame_of(window) else { continue };
            let title = title_height(window);
            let y = pos.y - frame.loc.y as f64;
            if title > 0 && frame.to_f64().contains(pos) && y < title as f64 {
                let x = pos.x as i32 - frame.loc.x;
                let left = self.desk.config.get("buttons") == "left";
                let hit = match crate::deco::buttons(frame.size.w, left).iter().position(|b| (x - b).abs() <= 11) {
                    Some(0) => Hit::Minimize,
                    Some(1) => Hit::Maximize,
                    Some(_) => Hit::Close,
                    None => Hit::Title,
                };
                return Some((window.clone(), hit));
            }
            if frame.to_f64().contains(pos) {
                return None;
            }
            let bare = info(window).place == Place::Free && decorated(window) && !self.desk.tiling;
            if let Some(edges) = edge_at(frame, pos).filter(|_| bare) {
                return Some((window.clone(), Hit::Edge(edges)));
            }
        }
        None
    }

    pub fn frame_press(&mut self, window: Window, hit: Hit, button: u32, serial: Serial, time: u32) {
        self.focus_window(Some(&window));
        let Some(toplevel) = window.toplevel().cloned() else { return };
        match hit {
            Hit::Edge(edges) if button == BTN_LEFT => self.start_resize(&window, edges, button, serial),
            _ if button != BTN_LEFT => {}
            Hit::Edge(_) => {}
            Hit::Close => toplevel.send_close(),
            Hit::Minimize => self.minimize(&window),
            Hit::Maximize => self.toggle_place(&window, Place::Maximized),
            Hit::Title => {
                // A second click within 400 ms maximises, as on macOS and Windows.
                if self.desk.last_title_click.replace(time).is_some_and(|t| time.wrapping_sub(t) < 400) {
                    self.desk.last_title_click = None;
                    self.toggle_place(&window, Place::Maximized);
                } else {
                    self.start_move(&window, button, serial);
                }
            }
        }
    }

    fn grab_start(&self, button: u32) -> Option<GrabStartData<Self>> {
        Some(GrabStartData { focus: None, button, location: self.seat.get_pointer()?.current_location() })
    }

    pub fn start_move(&mut self, window: &Window, button: u32, serial: Serial) {
        let (Some(start), Some(location), Some(pointer)) =
            (self.grab_start(button), self.space.element_location(window), self.seat.get_pointer())
        else {
            return;
        };
        if info(window).place != Place::Fullscreen {
            pointer.set_grab(self, MoveSurfaceGrab::new(start, window.clone(), location), serial, Focus::Clear);
        }
    }

    pub fn start_resize(&mut self, window: &Window, edges: ResizeEdge, button: u32, serial: Serial) {
        let (Some(start), Some(location), Some(pointer)) =
            (self.grab_start(button), self.space.element_location(window), self.seat.get_pointer())
        else {
            return;
        };
        if self.desk.tiling || info(window).place == Place::Fullscreen {
            return;
        }
        {
            // It keeps its size but is no longer tied to a place.
            let mut info = info(window);
            info.place = Place::Free;
            info.restore = None;
        }
        if let Some(t) = window.toplevel() {
            t.with_pending_state(|s| {
                for state in [State::Maximized, State::TiledLeft, State::TiledRight, State::TiledTop, State::TiledBottom] {
                    s.states.unset(state);
                }
            });
        }
        let rect = Rectangle::new(location, window.geometry().size);
        let grab = ResizeSurfaceGrab::start(start, window.clone(), edges, rect);
        pointer.set_grab(self, grab, serial, Focus::Clear);
    }

    /// With the shortcut key held, left drag moves a window and right drag resizes it from the
    /// nearest corner.
    pub fn start_modifier_grab(&mut self, window: &Window, button: u32, serial: Serial) -> bool {
        match button {
            BTN_LEFT => self.start_move(window, button, serial),
            BTN_RIGHT => {
                let (Some(frame), Some(pointer)) = (self.frame_of(window), self.seat.get_pointer()) else { return false };
                let pos = pointer.current_location();
                let mut edges = ResizeEdge::empty();
                let left = pos.x < frame.loc.x as f64 + frame.size.w as f64 / 2.0;
                let top = pos.y < frame.loc.y as f64 + frame.size.h as f64 / 2.0;
                edges |= if left { ResizeEdge::LEFT } else { ResizeEdge::RIGHT };
                edges |= if top { ResizeEdge::TOP } else { ResizeEdge::BOTTOM };
                self.start_resize(window, edges, button, serial);
            }
            _ => return false,
        }
        true
    }

    /// The panel under `pos`: the ones above windows, or the ones below.
    pub fn panel_under(&self, pos: Point<f64, Logical>, above: bool) -> Option<(WlSurface, Point<f64, Logical>)> {
        let output = self.output_at(pos)?;
        let origin = self.area_of(&output).loc;
        let layers = layer_map_for_output(&output);
        // A full screen window covers the bar and the dock, though not notifications.
        let covered = above && self.fullscreen_window(&output).is_some();
        let kinds: &[Layer] = match (above, covered) {
            (true, false) => &[Layer::Overlay, Layer::Top],
            (true, true) => &[Layer::Overlay],
            _ => &[Layer::Bottom, Layer::Background],
        };
        kinds.iter().find_map(|kind| {
            crate::live::front_to_back(&layers, *kind).into_iter().filter(|s| !self.lock.is_live(s.wl_surface())).find_map(|surface| {
                let loc = layers.layer_geometry(surface)?.loc + origin;
                surface
                    .surface_under(pos - loc.to_f64(), WindowSurfaceType::ALL)
                    .map(|(s, p)| (s, (p + loc).to_f64()))
            })
        })
    }

    /// What a client should think the pointer is on.
    pub fn surface_under(&self, pos: Point<f64, Logical>) -> Option<(WlSurface, Point<f64, Logical>)> {
        if self.lock.locked {
            let output = self.output_at(pos)?;
            return Some((self.lock.surface_on(&output)?.wl_surface().clone(), self.area_of(&output).loc.to_f64()));
        }
        if self.overview.covers() || !matches!(self.desk.selection, Selection::Off) {
            return None;
        }
        if let Some(found) = self.panel_under(pos, true) {
            return Some(found);
        }
        if self.frame_hit(pos).is_some() {
            return None;
        }
        self.space
            .element_under(pos)
            .and_then(|(window, location)| {
                window
                    .surface_under(pos - location.to_f64(), WindowSurfaceType::ALL)
                    .map(|(s, p)| (s, (p + location).to_f64()))
            })
            .or_else(|| self.panel_under(pos, false))
    }

    /// The window a surface belongs to, wherever that window is.
    pub fn window_for(&self, surface: &WlSurface) -> Option<Window> {
        let is = |w: &&Window| w.toplevel().is_some_and(|t| t.wl_surface() == surface);
        self.space.elements().find(is).or_else(|| self.desk.parked().find(is)).cloned()
    }

    pub fn window_by_id(&self, id: u32) -> Option<Window> {
        self.space.elements().chain(self.desk.parked()).find(|w| info(w).id == id).cloned()
    }

    /// A click on a running program in the dock: brings it forward, goes through its windows, or
    /// puts away its only one.
    pub fn activate(&mut self, id: &str) {
        let is = |w: &Window| shown(w) && app_id(w).as_deref() == Some(id);
        let here: Vec<Window> = self.space.elements().filter(|w| is(w)).cloned().collect();
        let focused = self.focused_window().filter(|w| is(w));
        let next = match (&here[..], focused) {
            ([only], Some(_)) => return self.minimize(&only.clone()),
            // The one at the back, so that repeated clicks show them all.
            ([first, ..], Some(_)) => Some(first.clone()),
            ([.., last], None) => Some(last.clone()),
            _ => self.desk.parked().filter(|w| is(w)).last().cloned(),
        };
        if let Some(window) = next {
            self.reveal(&window);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: (i32, i32) = (1281, 801);

    fn rect(place: Place) -> Rect {
        let screen = Rectangle::from_size(SCREEN.into());
        let work = Rectangle::new((0, 40).into(), (1281, 681).into());
        place.rect(work, screen).unwrap()
    }

    #[test]
    fn halves_and_quarters_fill_the_work_area() {
        use Zone::*;
        let area = |zones: &[Zone]| zones.iter().map(|z| rect(Place::Zone(*z))).map(|r| r.size.w * r.size.h).sum::<i32>();
        assert_eq!(area(&[Left, Right]), 1281 * 681);
        assert_eq!(area(&[TopLeft, TopRight, BottomLeft, BottomRight]), 1281 * 681);
        assert!(!rect(Place::Zone(Left)).overlaps(rect(Place::Zone(Right))));
        assert!(!rect(Place::Zone(TopRight)).overlaps(rect(Place::Zone(BottomRight))));
    }

    #[test]
    fn arrows_walk_around_the_screen() {
        let walk = |sides: &[Side]| sides.iter().fold(Place::Free, |p, s| p.step(*s));
        assert_eq!(walk(&[Side::Left]), Place::Zone(Zone::Left));
        assert_eq!(walk(&[Side::Left, Side::Up, Side::Right]), Place::Zone(Zone::TopRight));
        assert_eq!(walk(&[Side::Up, Side::Down]), Place::Free);
        assert_eq!(walk(&[Side::Right, Side::Down, Side::Up]), Place::Zone(Zone::Right));
    }

    #[test]
    fn edges_are_outside_the_window() {
        let frame = Rectangle::new((100, 100).into(), (400, 300).into());
        let at = |x: f64, y: f64| edge_at(frame, (x, y).into());
        assert_eq!(at(300.0, 200.0), None);
        assert_eq!(at(97.0, 250.0), Some(ResizeEdge::LEFT));
        assert_eq!(at(502.0, 402.0), Some(ResizeEdge::BOTTOM_RIGHT));
        assert_eq!(at(490.0, 402.0), Some(ResizeEdge::BOTTOM_RIGHT));
        assert_eq!(at(300.0, 96.0), Some(ResizeEdge::TOP));
        assert_eq!(at(80.0, 250.0), None);
    }
}

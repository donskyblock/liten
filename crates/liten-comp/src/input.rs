//! Keyboard, mouse and touchpad.

use smithay::{
    backend::input::{
        AbsolutePositionEvent, Axis, AxisSource, ButtonState, Event, GestureBeginEvent, GestureEndEvent,
        GesturePinchUpdateEvent as _, GestureSwipeUpdateEvent as _, InputBackend, InputEvent, KeyState, KeyboardKeyEvent,
        PointerAxisEvent, PointerButtonEvent, PointerMotionEvent, Switch, SwitchState, SwitchToggleEvent,
    },
    desktop::{layer_map_for_output, WindowSurfaceType},
    input::{
        keyboard::{keysyms, FilterResult, Keysym, ModifiersState},
        pointer::{
            AxisFrame, ButtonEvent, CursorIcon, CursorImageStatus, GestureHoldBeginEvent, GestureHoldEndEvent,
            GesturePinchBeginEvent, GesturePinchEndEvent, GesturePinchUpdateEvent, GestureSwipeBeginEvent,
            GestureSwipeEndEvent, GestureSwipeUpdateEvent, MotionEvent, RelativeMotionEvent,
        },
    },
    reexports::{
        calloop::timer::{TimeoutAction, Timer},
        wayland_server::protocol::wl_surface::WlSurface,
    },
    utils::{Logical, Point, SERIAL_COUNTER},
    wayland::{
        pointer_constraints::{with_pointer_constraint, PointerConstraint},
        shell::wlr_layer::KeyboardInteractivity,
    },
};

use crate::{
    grabs::resize_grab::ResizeEdge,
    keys::{self, Action, Space},
    shot::Selection,
    wm::{owns_surface, Hit},
    Liten,
};

/// What a key press is for.
enum Press {
    Run(Action),
    /// A key for the overview or the window switcher.
    Choose(Keysym),
    CancelSelection,
    SwitchVt(i32),
}

impl Liten {
    pub fn process_input_event<I: InputBackend>(&mut self, event: InputEvent<I>) {
        if !matches!(event, InputEvent::DeviceAdded { .. } | InputEvent::DeviceRemoved { .. }) {
            self.input_seen();
        }
        match event {
            InputEvent::Keyboard { event } => self.key::<I>(&event),
            // Mice report movement, not position.
            InputEvent::PointerMotion { event } => {
                let Some(pointer) = self.seat.get_pointer() else { return };
                let from = pointer.current_location();
                let relative = RelativeMotionEvent { delta: event.delta(), delta_unaccel: event.delta_unaccel(), utime: event.time() };
                self.pointer_to(from + event.delta(), relative, event.time_msec());
            }
            InputEvent::PointerMotionAbsolute { event } => {
                // Virtual machines and drawing tablets, which mean one display.
                let Some(screen) = self.primary_output().map(|o| self.area_of(&o)) else { return };
                let pos = event.position_transformed(screen.size) + screen.loc.to_f64();
                self.pointer_at(pos, event.time_msec());
            }
            InputEvent::PointerButton { event } => {
                self.button(event.button_code(), event.state(), event.time_msec());
            }
            InputEvent::PointerAxis { event } => self.axis::<I>(&event),
            InputEvent::SwitchToggle { event } => {
                if event.switch() != Some(Switch::Lid) {
                    return;
                }
                let closed = event.state() == SwitchState::On;
                self.outputs.lid_closed = closed;
                self.set_up_displays();
                // With another display on, a closed lid does not mean that nobody is there.
                if closed && self.outputs.heads.len() < 2 && self.desk.config.on("lock_on_lid") {
                    self.start_locker();
                }
            }
            InputEvent::GestureSwipeBegin { event } => {
                // Three fingers are for the desktop, any other number for the program.
                if event.fingers() == 3 && !self.lock.locked {
                    self.swipe = Some((0.0, 0.0));
                } else if let Some(pointer) = self.seat.get_pointer() {
                    let serial = SERIAL_COUNTER.next_serial();
                    pointer.gesture_swipe_begin(self, &GestureSwipeBeginEvent { serial, time: event.time_msec(), fingers: event.fingers() });
                }
            }
            InputEvent::GestureSwipeUpdate { event } => {
                if let Some((x, y)) = &mut self.swipe {
                    *x += event.delta_x();
                    *y += event.delta_y();
                } else if let Some(pointer) = self.seat.get_pointer() {
                    pointer.gesture_swipe_update(self, &GestureSwipeUpdateEvent { time: event.time_msec(), delta: event.delta() });
                }
            }
            InputEvent::GestureSwipeEnd { event } => {
                if let Some((x, y)) = self.swipe.take() {
                    if !event.cancelled() {
                        self.swiped(x, y);
                    }
                } else if let Some(pointer) = self.seat.get_pointer() {
                    let serial = SERIAL_COUNTER.next_serial();
                    pointer.gesture_swipe_end(self, &GestureSwipeEndEvent { serial, time: event.time_msec(), cancelled: event.cancelled() });
                }
            }
            InputEvent::GesturePinchBegin { event } => {
                let Some(pointer) = self.seat.get_pointer() else { return };
                let serial = SERIAL_COUNTER.next_serial();
                pointer.gesture_pinch_begin(self, &GesturePinchBeginEvent { serial, time: event.time_msec(), fingers: event.fingers() });
            }
            InputEvent::GesturePinchUpdate { event } => {
                let Some(pointer) = self.seat.get_pointer() else { return };
                let update = GesturePinchUpdateEvent {
                    time: event.time_msec(),
                    delta: event.delta(),
                    scale: event.scale(),
                    rotation: event.rotation(),
                };
                pointer.gesture_pinch_update(self, &update);
            }
            InputEvent::GesturePinchEnd { event } => {
                let Some(pointer) = self.seat.get_pointer() else { return };
                let serial = SERIAL_COUNTER.next_serial();
                pointer.gesture_pinch_end(self, &GesturePinchEndEvent { serial, time: event.time_msec(), cancelled: event.cancelled() });
            }
            InputEvent::GestureHoldBegin { event } => {
                let Some(pointer) = self.seat.get_pointer() else { return };
                let serial = SERIAL_COUNTER.next_serial();
                pointer.gesture_hold_begin(self, &GestureHoldBeginEvent { serial, time: event.time_msec(), fingers: event.fingers() });
            }
            InputEvent::GestureHoldEnd { event } => {
                let Some(pointer) = self.seat.get_pointer() else { return };
                let serial = SERIAL_COUNTER.next_serial();
                pointer.gesture_hold_end(self, &GestureHoldEndEvent { serial, time: event.time_msec(), cancelled: event.cancelled() });
            }
            _ => {}
        }
    }

    /// Sideways changes workspace, up shows all windows and down goes back.
    fn swiped(&mut self, x: f64, y: f64) {
        const FAR: f64 = 70.0;
        if x.abs() > y.abs() {
            if x.abs() > FAR {
                self.run_action(Action::Workspace(if x < 0.0 { Space::Next } else { Space::Previous }));
            }
        } else if (y < -FAR && !self.overview.active()) || (y > FAR && self.overview.active()) {
            self.toggle_overview();
        }
    }

    fn key<I: InputBackend>(&mut self, event: &I::KeyboardKeyEvent) {
        let Some(keyboard) = self.seat.get_keyboard() else { return };
        let code: u32 = event.key_code().raw();
        let pressed = event.state() == KeyState::Pressed;
        if self.repeating.as_ref().is_some_and(|(held, _)| pressed || *held == code) {
            if let Some((_, timer)) = self.repeating.take() {
                self.handle.remove(timer);
            }
        }
        let filter = |state: &mut Self, mods: &ModifiersState, handle: smithay::input::keyboard::KeysymHandle<'_>| {
            let raw = handle.modified_sym().raw();
            let is_super = matches!(raw, keysyms::KEY_Super_L | keysyms::KEY_Super_R);
            if !pressed {
                // Super on its own opens the launcher.
                if std::mem::take(&mut state.tapped) && is_super && state.super_is_mod() && !state.lock.locked {
                    return FilterResult::Intercept(Press::Run(Action::Shell("launcher")));
                }
                return FilterResult::Forward;
            }
            state.tapped = is_super;
            // Ctrl+Alt+F1..F12 arrive as these symbols and must always work.
            let vt = raw.wrapping_sub(keysyms::KEY_XF86Switch_VT_1 - 1);
            if (1..=12).contains(&vt) {
                return FilterResult::Intercept(Press::SwitchVt(vt as i32));
            }
            let Some(sym) = handle.raw_latin_sym_or_raw_current_sym() else { return FilterResult::Forward };
            let action = keys::lookup(&state.desk.keys, mods, sym);
            // While locked every other key goes to the lock screen.
            if state.lock.locked {
                return match action.filter(Action::while_locked) {
                    Some(action) => FilterResult::Intercept(Press::Run(action)),
                    None => FilterResult::Forward,
                };
            }
            if raw == keysyms::KEY_Escape && !matches!(state.desk.selection, Selection::Off) {
                return FilterResult::Intercept(Press::CancelSelection);
            }
            if let Some(action) = action {
                return FilterResult::Intercept(Press::Run(action));
            }
            if state.overview.active() && !matches!(raw, keysyms::KEY_Shift_L..=keysyms::KEY_Hyper_R) {
                return FilterResult::Intercept(Press::Choose(sym));
            }
            FilterResult::Forward
        };
        let result = keyboard.input(self, event.key_code(), event.state(), SERIAL_COUNTER.next_serial(), event.time_msec(), filter);
        match result {
            Some(Press::Run(action)) => {
                if pressed && action.repeats() {
                    self.repeat(code, action.clone());
                }
                self.run_action(action);
            }
            Some(Press::Choose(key)) => self.overview_key(key),
            Some(Press::CancelSelection) => self.cancel_selection(),
            Some(Press::SwitchVt(vt)) => {
                use smithay::backend::session::Session;
                if let Some(Err(err)) = self.session.as_mut().map(|s| s.change_vt(vt)) {
                    tracing::warn!(%err, "could not switch VT");
                }
            }
            None => {}
        }
        let mods = keyboard.modifier_state();
        if self.overview.switching() && !(mods.alt || mods.logo || mods.ctrl) {
            self.finish_switch();
        }
    }

    /// Runs a shortcut again and again while its key is held.
    fn repeat(&mut self, code: u32, action: Action) {
        let delay = std::time::Duration::from_millis(self.desk.config.number("repeat_delay") as u64);
        let step = std::time::Duration::from_millis(70);
        let timer = self.handle.insert_source(Timer::from_duration(delay), move |_, _, state| {
            state.run_action(action.clone());
            TimeoutAction::ToDuration(step)
        });
        self.repeating = timer.ok().map(|token| (code, token));
    }

    /// For devices that know where they are and not how far they went.
    pub fn pointer_at(&mut self, pos: Point<f64, Logical>, time: u32) {
        let Some(pointer) = self.seat.get_pointer() else { return };
        let delta = pos - pointer.current_location();
        self.pointer_to(pos, RelativeMotionEvent { delta, delta_unaccel: delta, utime: time as u64 * 1000 }, time);
    }

    fn pointer_to(&mut self, wanted: Point<f64, Logical>, relative: RelativeMotionEvent, time: u32) {
        let Some(pointer) = self.seat.get_pointer() else { return };
        let pos = self.on_screen(wanted);
        let left = self.active_output();
        self.capture.pointer_moved();

        // Games lock the pointer in place, or keep it inside their window.
        let before = self.surface_under(pointer.current_location());
        let mut locked = false;
        let mut confined = None;
        if let Some((surface, origin)) = before.as_ref().filter(|(s, _)| pointer.current_focus().as_ref() == Some(s)) {
            with_pointer_constraint(surface, &pointer, |constraint| match constraint.as_deref() {
                Some(c) if !c.is_active() => {}
                Some(PointerConstraint::Locked(_)) => locked = true,
                Some(PointerConstraint::Confined(c)) => confined = Some((surface.clone(), *origin, c.region().cloned())),
                None => {}
            });
        }
        pointer.relative_motion(self, before, &relative);
        if locked {
            pointer.frame(self);
            return;
        }
        let under = self.surface_under(pos);
        if let Some((surface, origin, region)) = confined {
            let inside = under.as_ref().is_some_and(|(s, _)| *s == surface)
                && region.is_none_or(|r| r.contains((pos - origin).to_i32_round()));
            if !inside {
                pointer.frame(self);
                return;
            }
        }
        pointer.motion(self, under.clone(), &MotionEvent { location: pos, serial: SERIAL_COUNTER.next_serial(), time });
        pointer.frame(self);
        if let Some((surface, origin)) = &under {
            self.start_constraint(surface, pos - *origin);
        }

        if self.overview.active() {
            self.overview_motion(pos);
        }
        self.update_hover(pos);
        if self.desk.config.on("focus_follows_mouse") && !pointer.is_grabbed() {
            let window = under.and_then(|(s, _)| self.space.elements().rev().find(|w| owns_surface(w, &s)).cloned());
            if let Some(window) = window.filter(|w| self.focused_window().as_ref() != Some(w) && !self.panel_has_keyboard()) {
                self.give_focus(Some(&window));
            }
        }
        // Someone else draws the pointer when nested, so its movement alone changes nothing.
        let ours = self.draw_cursor || matches!(self.cursor_status, CursorImageStatus::Surface(_));
        if pointer.is_grabbed() || !matches!(self.desk.selection, Selection::Off) {
            self.dirty = true;
        } else if ours {
            // The display it is on, and the one it came from.
            let now = self.active_output();
            self.redraw(left.as_ref());
            if now != left {
                self.redraw(now.as_ref());
            }
        }
    }

    /// Lets a waiting pointer lock begin once the pointer is where it applies.
    pub fn start_constraint(&self, surface: &WlSurface, at: Point<f64, Logical>) {
        let Some(pointer) = self.seat.get_pointer() else { return };
        with_pointer_constraint(surface, &pointer, |constraint| {
            if let Some(c) = constraint.filter(|c| !c.is_active()) {
                if c.region().is_none_or(|r| r.contains(at.to_i32_round())) {
                    c.activate();
                }
            }
        });
    }

    fn panel_has_keyboard(&self) -> bool {
        let focus = self.seat.get_keyboard().and_then(|k| k.current_focus());
        focus.is_some_and(|f| {
            self.space.outputs().any(|o| layer_map_for_output(o).layer_for_surface(&f, WindowSurfaceType::ALL).is_some())
        })
    }

    /// Lights up title bar buttons and shows resize arrows at the edges.
    pub fn update_hover(&mut self, pos: Point<f64, Logical>) {
        let hit = if self.seat.get_pointer().is_some_and(|p| p.is_grabbed()) { return } else { self.frame_hit(pos) };
        if hit == self.hover {
            return;
        }
        let icon = |hit: &Option<(_, Hit)>| match hit {
            Some((_, Hit::Edge(edges))) => match *edges {
                ResizeEdge::LEFT | ResizeEdge::RIGHT => CursorIcon::EwResize,
                ResizeEdge::TOP | ResizeEdge::BOTTOM => CursorIcon::NsResize,
                ResizeEdge::TOP_LEFT | ResizeEdge::BOTTOM_RIGHT => CursorIcon::NwseResize,
                _ => CursorIcon::NeswResize,
            },
            _ => CursorIcon::Default,
        };
        // Clients choose the pointer everywhere else.
        if hit.is_some() || (self.hover.is_some() && self.surface_under(pos).is_none()) {
            self.cursor_status = CursorImageStatus::Named(icon(&hit));
        }
        self.hover = hit;
        self.dirty = true;
    }

    fn button(&mut self, button: u32, state: ButtonState, time: u32) {
        let (Some(pointer), Some(keyboard)) = (self.seat.get_pointer(), self.seat.get_keyboard()) else { return };
        let pressed = state == ButtonState::Pressed;
        let serial = SERIAL_COUNTER.next_serial();
        let location = pointer.current_location();
        self.tapped = false;
        self.dirty = true;
        if self.select_click(pressed) {
            return;
        }
        if pressed && self.overview.active() {
            self.overview_click(location, button);
            return;
        }
        if pressed && !pointer.is_grabbed() && !self.lock.locked {
            let mods = keyboard.modifier_state();
            let with_mod = if self.super_is_mod() { mods.logo } else { mods.alt };
            let window = self.space.element_under(location).map(|(w, _)| w.clone());
            if let Some((window, hit)) = self.frame_hit(location) {
                if !with_mod || !self.start_modifier_grab(&window, button, serial) {
                    self.frame_press(window, hit, button, serial, time);
                }
                return;
            }
            let mut under = self.surface_under(location);
            if under.as_ref().is_some_and(|(s, _)| self.is_live_wallpaper(s)) {
                if button != crate::wm::BTN_LEFT {
                    self.click_through(location, time);
                }
                // Not a panel that keeps the keyboard where it is: this is the empty desktop.
                under = None;
            }
            // Only focus a window if the click really landed on it, not on the bar or dock.
            let on_window = window.filter(|w| under.as_ref().is_some_and(|(s, _)| owns_surface(w, s)));
            if let Some(window) = on_window {
                self.focus_window(Some(&window));
                if with_mod && self.start_modifier_grab(&window, button, serial) {
                    return;
                }
            } else {
                match under.and_then(|(s, _)| self.panel_wants_keys(&s)) {
                    // Panels that can use the keyboard get it when clicked.
                    Some((panel, true)) => keyboard.set_focus(self, Some(panel), serial),
                    Some((_, false)) => {}
                    None => self.focus_window(None),
                }
            }
        }
        pointer.button(self, &ButtonEvent { button, state, serial, time });
        pointer.frame(self);
    }

    /// The panel `surface` is part of, and whether it takes the keyboard on a click.
    fn panel_wants_keys(&self, surface: &WlSurface) -> Option<(WlSurface, bool)> {
        self.space.outputs().find_map(|output| {
            let layers = layer_map_for_output(output);
            let layer = layers.layer_for_surface(surface, WindowSurfaceType::ALL)?;
            let wants = layer.cached_state().keyboard_interactivity != KeyboardInteractivity::None;
            Some((layer.wl_surface().clone(), wants))
        })
    }

    fn axis<I: InputBackend>(&mut self, event: &I::PointerAxisEvent) {
        let (Some(pointer), Some(keyboard)) = (self.seat.get_pointer(), self.seat.get_keyboard()) else { return };
        let source = event.source();
        let amount = |axis| event.amount(axis).unwrap_or_else(|| event.amount_v120(axis).unwrap_or(0.0) * 15.0 / 120.0);

        // The wheel with the shortcut key held goes through the workspaces.
        let mods = keyboard.modifier_state();
        let with_mod = if self.super_is_mod() { mods.logo } else { mods.alt };
        if (with_mod || self.overview.active()) && !self.lock.locked {
            self.tapped = false;
            self.wheel += amount(Axis::Vertical);
            if self.wheel.abs() >= 15.0 {
                let to = if self.wheel > 0.0 { Space::Next } else { Space::Previous };
                self.wheel = 0.0;
                self.run_action(Action::Workspace(to));
            }
            return;
        }

        let mut frame = AxisFrame::new(event.time_msec()).source(source);
        for axis in [Axis::Horizontal, Axis::Vertical] {
            let amount = amount(axis);
            if amount != 0.0 {
                frame = frame.relative_direction(axis, event.relative_direction(axis)).value(axis, amount);
                if let Some(steps) = event.amount_v120(axis) {
                    frame = frame.v120(axis, steps as i32);
                }
            }
            if source == AxisSource::Finger && event.amount(axis) == Some(0.0) {
                frame = frame.stop(axis);
            }
        }
        pointer.axis(self, frame);
        pointer.frame(self);
    }
}

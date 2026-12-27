use smithay::{
    delegate_xdg_shell,
    desktop::{
        find_popup_root_surface, get_popup_toplevel_coords, layer_map_for_output, PopupKeyboardGrab, PopupKind,
        PopupPointerGrab, PopupUngrabStrategy, Window, WindowSurfaceType,
    },
    input::{
        pointer::{Focus, GrabStartData as PointerGrabStartData},
        Seat,
    },
    output::Output,
    reexports::{
        wayland_protocols::xdg::shell::server::xdg_toplevel,
        wayland_server::{
            protocol::{wl_output::WlOutput, wl_seat, wl_surface::WlSurface},
            Resource,
        },
    },
    utils::Serial,
    wayland::shell::xdg::{PopupSurface, PositionerState, ToplevelSurface, XdgShellHandler, XdgShellState},
};

use crate::{
    wm::{info, Place},
    Liten,
};

impl XdgShellHandler for Liten {
    fn xdg_shell_state(&mut self) -> &mut XdgShellState {
        &mut self.xdg_shell_state
    }

    fn new_toplevel(&mut self, surface: ToplevelSurface) {
        // Focus and a position wait for the first buffer, when the size is known.
        let output = self.active_output();
        let area = output.as_ref().map(|o| self.work_area(o)).unwrap_or_default();
        surface.with_pending_state(|s| s.bounds = (!area.is_empty()).then_some(area.size));
        if let Some(output) = &output {
            Self::tell_scale(surface.wl_surface(), output);
        }
        self.space.map_element(Window::new_wayland_window(surface), area.loc, false);
    }

    fn toplevel_destroyed(&mut self, surface: ToplevelSurface) {
        let gone = |w: &Window| w.toplevel() == Some(&surface);
        if let Some(window) = self.window_for(surface.wl_surface()) {
            self.unlist_window(&window);
        }
        if self.hover.as_ref().is_some_and(|(w, _)| gone(w)) {
            self.hover = None;
        }
        // Before it is forgotten: only the window that had the keyboard hands it on.
        let focus = self.seat.get_keyboard().and_then(|k| k.current_focus());
        let had_focus = focus.is_none_or(|f| f == *surface.wl_surface() || !f.is_alive());
        self.forget_dead();
        if had_focus {
            let parent = surface.parent().and_then(|p| self.window_for(&p)).filter(|w| self.space.element_location(w).is_some());
            match parent {
                Some(parent) => self.focus_window(Some(&parent)),
                None => self.focus_top(),
            }
        }
        self.retile();
        self.dirty = true;
    }

    fn title_changed(&mut self, _surface: ToplevelSurface) {
        self.dirty = true;
    }

    fn app_id_changed(&mut self, _surface: ToplevelSurface) {
        self.dirty = true;
    }

    fn minimize_request(&mut self, surface: ToplevelSurface) {
        if let Some(window) = self.window_for(surface.wl_surface()) {
            self.minimize(&window);
        }
    }

    fn maximize_request(&mut self, surface: ToplevelSurface) {
        self.request_place(&surface, Place::Maximized);
    }

    fn unmaximize_request(&mut self, surface: ToplevelSurface) {
        self.request_place(&surface, Place::Free);
    }

    fn fullscreen_request(&mut self, surface: ToplevelSurface, output: Option<WlOutput>) {
        // Players and games may ask for a certain display.
        let output = output.as_ref().and_then(Output::from_resource).filter(|o| self.space.outputs().any(|other| other == o));
        if let (Some(output), Some(window)) = (output, self.window_for(surface.wl_surface())) {
            if self.output_of(&window).as_ref() != Some(&output) || info(&window).place != Place::Fullscreen {
                return self.set_place_on(&window, Place::Fullscreen, &output);
            }
        }
        self.request_place(&surface, Place::Fullscreen);
    }

    fn unfullscreen_request(&mut self, surface: ToplevelSurface) {
        if let Some(window) = self.window_for(surface.wl_surface()) {
            if info(&window).place == Place::Fullscreen {
                self.toggle_place(&window, Place::Fullscreen);
            }
        }
    }

    fn new_popup(&mut self, surface: PopupSurface, _positioner: PositionerState) {
        self.unconstrain_popup(&surface);
        let _ = self.popups.track_popup(PopupKind::Xdg(surface));
    }

    fn reposition_request(&mut self, surface: PopupSurface, positioner: PositionerState, token: u32) {
        surface.with_pending_state(|state| {
            let geometry = positioner.get_geometry();
            state.geometry = geometry;
            state.positioner = positioner;
        });
        self.unconstrain_popup(&surface);
        surface.send_repositioned(token);
    }

    fn move_request(&mut self, surface: ToplevelSurface, seat: wl_seat::WlSeat, serial: Serial) {
        if let (Some(start), Some(window)) = (check_grab(&seat, surface.wl_surface(), serial), self.window_for(surface.wl_surface())) {
            self.start_move(&window, start.button, serial);
        }
    }

    fn resize_request(&mut self, surface: ToplevelSurface, seat: wl_seat::WlSeat, serial: Serial, edges: xdg_toplevel::ResizeEdge) {
        if let (Some(start), Some(window)) = (check_grab(&seat, surface.wl_surface(), serial), self.window_for(surface.wl_surface())) {
            self.start_resize(&window, edges.into(), start.button, serial);
        }
    }

    /// Menus take the keyboard and pointer, so that clicking elsewhere closes them.
    fn grab(&mut self, surface: PopupSurface, seat: wl_seat::WlSeat, serial: Serial) {
        let Some(seat) = Seat::<Liten>::from_resource(&seat) else { return };
        let kind = PopupKind::Xdg(surface);
        let Ok(root) = find_popup_root_surface(&kind) else { return };
        let Ok(mut grab) = self.popups.grab_popup(root, kind, &seat, serial) else { return };
        if let Some(keyboard) = seat.get_keyboard() {
            let previous = grab.previous_serial().unwrap_or(serial);
            if keyboard.is_grabbed() && !(keyboard.has_grab(serial) || keyboard.has_grab(previous)) {
                grab.ungrab(PopupUngrabStrategy::All);
                return;
            }
            keyboard.set_focus(self, grab.current_grab(), serial);
            keyboard.set_grab(self, PopupKeyboardGrab::new(&grab), serial);
        }
        if let Some(pointer) = seat.get_pointer() {
            let previous = grab.previous_serial().unwrap_or_else(|| grab.serial());
            if pointer.is_grabbed() && !(pointer.has_grab(serial) || pointer.has_grab(previous)) {
                grab.ungrab(PopupUngrabStrategy::All);
                return;
            }
            pointer.set_grab(self, PopupPointerGrab::new(&grab), serial, Focus::Keep);
        }
    }
}

// Xdg Shell
delegate_xdg_shell!(Liten);

/// The press that a request to move or resize refers to, if it was one on that window.
fn check_grab(seat: &wl_seat::WlSeat, surface: &WlSurface, serial: Serial) -> Option<PointerGrabStartData<Liten>> {
    let pointer = Seat::<Liten>::from_resource(seat)?.get_pointer()?;
    if !pointer.has_grab(serial) {
        return None;
    }
    let start = pointer.grab_start_data()?;
    let (focus, _) = start.focus.as_ref()?;
    focus.id().same_client_as(&surface.id()).then_some(start)
}

impl Liten {
    fn request_place(&mut self, surface: &ToplevelSurface, place: Place) {
        let Some(window) = self.window_for(surface.wl_surface()) else { return };
        let now = info(&window).place;
        if place == Place::Free && now != Place::Maximized {
            return;
        }
        if now != place {
            self.set_place(&window, place);
        } else if surface.is_initial_configure_sent() {
            // The protocol promises an answer even when nothing changes.
            surface.send_configure();
        }
    }

    /// First answers to new windows and menus. Called on every commit.
    pub fn handle_shell_commit(&mut self, surface: &WlSurface) {
        if let Some(toplevel) = self.window_for(surface).as_ref().and_then(Window::toplevel) {
            if !toplevel.is_initial_configure_sent() {
                toplevel.send_configure();
            }
        }
        self.popups.commit(surface);
        if let Some(PopupKind::Xdg(popup)) = self.popups.find_popup(surface) {
            if !popup.is_initial_configure_sent() {
                if let Err(err) = popup.send_configure() {
                    tracing::warn!(%err, "menu refused");
                }
            }
        }
    }

    /// Keeps menus on the screen, whether they belong to a window or a panel.
    fn unconstrain_popup(&self, popup: &PopupSurface) {
        let kind = PopupKind::Xdg(popup.clone());
        let Ok(root) = find_popup_root_surface(&kind) else { return };
        let Some(output) = self.output_showing(&root) else { return };
        let window = self.window_for(&root).and_then(|w| self.space.element_location(&w));
        let panel = || {
            let layers = layer_map_for_output(&output);
            let layer = layers.layer_for_surface(&root, WindowSurfaceType::TOPLEVEL)?;
            Some(self.area_of(&output).loc + layers.layer_geometry(layer)?.loc)
        };
        let Some(parent) = window.or_else(panel) else { return };
        // Relative to the parent, as the positioner is.
        let mut target = self.area_of(&output);
        target.loc -= parent + get_popup_toplevel_coords(&kind);
        popup.with_pending_state(|state| {
            state.geometry = state.positioner.get_unconstrained_geometry(target);
        });
    }
}

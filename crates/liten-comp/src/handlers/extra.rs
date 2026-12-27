//! Smaller protocols that programs expect a desktop to have.

use std::time::Duration;

use smithay::{
    backend::{allocator::dmabuf::Dmabuf, input::TabletToolDescriptor},
    input::pointer::{CursorImageStatus, PointerHandle},
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::{Logical, Point},
    wayland::{
        dmabuf::{DmabufGlobal, DmabufHandler, DmabufState, ImportNotifier},
        idle_notify::{IdleNotifierHandler, IdleNotifierState},
        pointer_constraints::{with_pointer_constraint, PointerConstraintsHandler},
        tablet_manager::TabletSeatHandler,
        xdg_activation::{XdgActivationHandler, XdgActivationState, XdgActivationToken, XdgActivationTokenData},
        xdg_foreign::{XdgForeignHandler, XdgForeignState},
    },
};

use crate::{wm::info, Liten};

smithay::delegate_viewporter!(Liten);
smithay::delegate_single_pixel_buffer!(Liten);
smithay::delegate_relative_pointer!(Liten);
smithay::delegate_pointer_gestures!(Liten);

impl DmabufHandler for Liten {
    fn dmabuf_state(&mut self) -> &mut DmabufState {
        &mut self.dmabuf_state
    }

    fn dmabuf_imported(&mut self, _global: &DmabufGlobal, buffer: Dmabuf, notifier: ImportNotifier) {
        if self.backend.as_ref().is_some_and(|b| b.import(&buffer)) {
            let _ = notifier.successful::<Self>();
        } else {
            notifier.failed();
        }
    }
}
smithay::delegate_dmabuf!(Liten);

// Programs that name a pointer shape instead of drawing it. Pens share the protocol.
impl TabletSeatHandler for Liten {
    fn tablet_tool_image(&mut self, _tool: &TabletToolDescriptor, image: CursorImageStatus) {
        self.cursor_status = image;
    }
}
smithay::delegate_cursor_shape!(Liten);

impl PointerConstraintsHandler for Liten {
    fn new_constraint(&mut self, surface: &WlSurface, pointer: &PointerHandle<Self>) {
        // Only at once if the pointer is already there; otherwise when it arrives.
        let location = pointer.current_location();
        if pointer.current_focus().as_ref() == Some(surface) {
            if let Some((_, origin)) = self.surface_under(location).filter(|(s, _)| s == surface) {
                self.start_constraint(surface, location - origin);
            }
        }
    }

    /// Where a program would like the pointer to be once it is let go, such as where a drag began.
    fn cursor_position_hint(&mut self, surface: &WlSurface, pointer: &PointerHandle<Self>, hint: Point<f64, Logical>) {
        let active = with_pointer_constraint(surface, pointer, |c| c.is_some_and(|c| c.is_active()));
        let origin = self.surface_under(pointer.current_location()).filter(|(s, _)| s == surface).map(|(_, o)| o);
        if let Some(origin) = origin.filter(|_| active) {
            pointer.set_location(origin + hint);
        }
    }
}
smithay::delegate_pointer_constraints!(Liten);

impl XdgActivationHandler for Liten {
    fn activation_state(&mut self) -> &mut XdgActivationState {
        &mut self.activation_state
    }

    /// Following a link brings the browser forward. A program that asks out of the blue only gets
    /// marked in the dock.
    fn request_activation(&mut self, token: XdgActivationToken, data: XdgActivationTokenData, surface: WlSurface) {
        self.activation_state.remove_token(&token);
        let Some(window) = self.window_for(&surface) else { return };
        let recent = data.timestamp.elapsed() < Duration::from_secs(10);
        // Tokens made in response to a click or a key carry its number.
        if recent && data.serial.is_some() {
            self.reveal(&window);
        } else if self.focused_window().as_ref() != Some(&window) {
            info(&window).urgent = true;
            self.dirty = true;
        }
    }
}
smithay::delegate_xdg_activation!(Liten);

impl XdgForeignHandler for Liten {
    fn xdg_foreign_state(&mut self) -> &mut XdgForeignState {
        &mut self.foreign_state
    }
}
smithay::delegate_xdg_foreign!(Liten);

impl IdleNotifierHandler for Liten {
    fn idle_notifier_state(&mut self) -> &mut IdleNotifierState<Self> {
        &mut self.idle_state
    }
}
smithay::delegate_idle_notify!(Liten);

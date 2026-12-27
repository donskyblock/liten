pub mod capture;
pub mod colour;
mod compositor;
mod decoration;
mod extra;
mod layer_shell;
pub mod lock;
mod xdg_shell;

use crate::Liten;

//
// Wl Seat
//

use smithay::input::{Seat, SeatHandler, SeatState};
use smithay::reexports::wayland_server::protocol::{wl_data_source::WlDataSource, wl_surface::WlSurface};
use smithay::reexports::wayland_server::Resource;
use smithay::wayland::output::OutputHandler;
use smithay::wayland::selection::data_device::{
    set_data_device_focus, ClientDndGrabHandler, DataDeviceHandler, DataDeviceState, ServerDndGrabHandler,
};
use smithay::wayland::selection::primary_selection::{
    set_primary_focus, PrimarySelectionHandler, PrimarySelectionState,
};
use smithay::wayland::selection::SelectionHandler;
use smithay::{delegate_data_device, delegate_output, delegate_primary_selection, delegate_seat};

impl SeatHandler for Liten {
    type KeyboardFocus = WlSurface;
    type PointerFocus = WlSurface;
    type TouchFocus = WlSurface;

    fn seat_state(&mut self) -> &mut SeatState<Liten> {
        &mut self.seat_state
    }

    fn cursor_image(&mut self, _seat: &Seat<Self>, image: smithay::input::pointer::CursorImageStatus) {
        // While picking an area the crosshair stays, whatever is underneath.
        if matches!(self.desk.selection, crate::shot::Selection::Off) {
            self.cursor_status = image;
            self.dirty = true;
        }
    }

    fn focus_changed(&mut self, seat: &Seat<Self>, focused: Option<&WlSurface>) {
        let dh = &self.display_handle;
        let client = focused.and_then(|s| dh.get_client(s.id()).ok());
        set_data_device_focus(dh, seat, client.clone());
        set_primary_focus(dh, seat, client);
    }
}

delegate_seat!(Liten);

//
// Wl Data Device
//

impl SelectionHandler for Liten {
    type SelectionUserData = ();
}

impl DataDeviceHandler for Liten {
    fn data_device_state(&self) -> &DataDeviceState {
        &self.data_device_state
    }
}

impl ClientDndGrabHandler for Liten {
    fn started(&mut self, _source: Option<WlDataSource>, icon: Option<WlSurface>, _seat: Seat<Self>) {
        self.cursors.dragged = icon;
        self.dirty = true;
    }

    fn dropped(&mut self, _target: Option<WlSurface>, _validated: bool, _seat: Seat<Self>) {
        self.cursors.dragged = None;
        self.dirty = true;
    }
}
impl ServerDndGrabHandler for Liten {}

delegate_data_device!(Liten);

//
// Wl Output & Xdg Output
//

impl OutputHandler for Liten {}
delegate_output!(Liten);

impl PrimarySelectionHandler for Liten {
    fn primary_selection_state(&self) -> &PrimarySelectionState {
        &self.primary_selection_state
    }
}
delegate_primary_selection!(Liten);

impl smithay::wayland::selection::wlr_data_control::DataControlHandler for Liten {
    fn data_control_state(&self) -> &smithay::wayland::selection::wlr_data_control::DataControlState {
        &self.data_control_state
    }
}
smithay::delegate_data_control!(Liten);

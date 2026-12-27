use smithay::{
    delegate_xdg_decoration,
    reexports::wayland_protocols::xdg::decoration::zv1::server::zxdg_toplevel_decoration_v1::Mode,
    wayland::shell::xdg::{decoration::XdgDecorationHandler, ToplevelSurface},
};

use crate::Liten;

impl Liten {
    /// The title bar is ours, unless a program insists on its own. Browsers put their tabs there, and
    /// would otherwise end up with two.
    fn choose_decoration(&mut self, toplevel: &ToplevelSurface, mode: Mode) {
        let before = toplevel.with_pending_state(|s| s.decoration_mode.replace(mode));
        if toplevel.is_initial_configure_sent() {
            toplevel.send_pending_configure();
        }
        // A title bar comes or goes, so a window that already has its place has to fit anew.
        if before.unwrap_or(Mode::ClientSide) != mode {
            self.arrange();
        }
    }
}

impl XdgDecorationHandler for Liten {
    fn new_decoration(&mut self, toplevel: ToplevelSurface) {
        self.choose_decoration(&toplevel, Mode::ServerSide);
    }
    fn request_mode(&mut self, toplevel: ToplevelSurface, mode: Mode) {
        self.choose_decoration(&toplevel, mode);
    }
    fn unset_mode(&mut self, toplevel: ToplevelSurface) {
        self.choose_decoration(&toplevel, Mode::ServerSide);
    }
}

delegate_xdg_decoration!(Liten);

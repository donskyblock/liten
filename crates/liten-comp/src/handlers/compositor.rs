use crate::{state::ClientState, wm::shown, Liten};
use smithay::{
    backend::renderer::utils::on_commit_buffer_handler,
    delegate_compositor, delegate_shm,
    reexports::wayland_server::{
        protocol::{wl_buffer, wl_surface::WlSurface},
        Client,
    },
    wayland::{
        buffer::BufferHandler,
        compositor::{
            get_parent, is_sync_subsurface, CompositorClientState, CompositorHandler, CompositorState,
        },
        shm::{ShmHandler, ShmState},
    },
};

impl CompositorHandler for Liten {
    fn compositor_state(&mut self) -> &mut CompositorState {
        &mut self.compositor_state
    }

    fn client_compositor_state<'a>(&self, client: &'a Client) -> &'a CompositorClientState {
        &client.get_data::<ClientState>().unwrap().compositor_state
    }

    fn commit(&mut self, surface: &WlSurface) {
        on_commit_buffer_handler::<Self>(surface);
        let mut root = surface.clone();
        while let Some(parent) = get_parent(&root) {
            root = parent;
        }
        if !is_sync_subsurface(surface) {
            if let Some(window) = self.window_for(&root) {
                window.on_commit();
                self.window_ready(&window);
            }
        }
        self.shared_window_changed(surface);
        self.handle_shell_commit(surface);
        self.handle_resize_commit(surface);
        self.handle_layer_commit(surface);
        // Only the displays that show it have something new to draw.
        let window = self.window_for(&root).filter(|w| shown(w)).and_then(|w| self.space.element_bbox(&w));
        match (window, self.output_showing(&root)) {
            (Some(area), Some(output)) => {
                self.redraw_area(area);
                self.redraw(Some(&output));
            }
            (None, output @ Some(_)) => self.redraw(output.as_ref()),
            _ => self.dirty = true,
        }
    }
}

impl BufferHandler for Liten {
    fn buffer_destroyed(&mut self, _buffer: &wl_buffer::WlBuffer) {}
}

impl ShmHandler for Liten {
    fn shm_state(&self) -> &ShmState {
        &self.shm_state
    }
}

delegate_compositor!(Liten);
delegate_shm!(Liten);

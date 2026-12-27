use smithay::{
    delegate_layer_shell,
    utils::SERIAL_COUNTER,
    desktop::{layer_map_for_output, LayerSurface, WindowSurfaceType},
    output::Output,
    reexports::wayland_server::protocol::{wl_output::WlOutput, wl_surface::WlSurface},
    wayland::{
        compositor::with_states,
        shell::wlr_layer::{
            KeyboardInteractivity, Layer, LayerSurface as WlrLayerSurface, LayerSurfaceData, WlrLayerShellHandler,
            WlrLayerShellState,
        },
    },
};

use crate::Liten;

impl WlrLayerShellHandler for Liten {
    fn shell_state(&mut self) -> &mut WlrLayerShellState {
        &mut self.layer_shell_state
    }

    fn new_layer_surface(
        &mut self,
        surface: WlrLayerSurface,
        output: Option<WlOutput>,
        _layer: Layer,
        namespace: String,
    ) {
        let Some(output) = output
            .as_ref()
            .and_then(Output::from_resource)
            .or_else(|| self.active_output())
        else {
            return;
        };
        Self::tell_scale(surface.wl_surface(), &output);
        self.note_live(surface.wl_surface(), &output);
        let mut map = layer_map_for_output(&output);
        if let Err(err) = map.map_layer(&LayerSurface::new(surface, namespace)) {
            tracing::warn!(%err, "could not map layer surface");
        }
    }

    fn layer_destroyed(&mut self, surface: WlrLayerSurface) {
        self.lock.forget_live(surface.wl_surface());
        for output in self.space.outputs() {
            let mut map = layer_map_for_output(output);
            let layer = map.layers().find(|l| l.layer_surface() == &surface).cloned();
            if let Some(layer) = layer {
                map.unmap_layer(&layer);
            }
        }
        // If it held the keyboard, give it back to the front window.
        let lost = self.seat.get_keyboard().and_then(|k| k.current_focus()).as_ref() == Some(surface.wl_surface());
        if lost {
            self.focus_top();
        }
        self.arrange();
    }
}

delegate_layer_shell!(Liten);

impl Liten {
    /// Re-arranges panels when one commits, and sends its first configure.
    pub fn handle_layer_commit(&mut self, surface: &WlSurface) {
        let is = |o: &&Output| layer_map_for_output(o).layer_for_surface(surface, WindowSurfaceType::TOPLEVEL).is_some();
        let Some(output) = self.space.outputs().find(is).cloned() else { return };
        let wants = {
            let mut map = layer_map_for_output(&output);
            let Some(layer) = map.layer_for_surface(surface, WindowSurfaceType::TOPLEVEL).cloned() else { return };
            map.arrange();
            let sent = with_states(surface, |states| {
                let data = states.data_map.get::<LayerSurfaceData>()?.lock().ok()?;
                Some(data.initial_configure_sent)
            });
            if sent != Some(true) {
                layer.layer_surface().send_configure();
            }
            layer.cached_state().keyboard_interactivity
        };
        // Everything keeps out of the way of the bar and the dock.
        let area = self.work_area(&output);
        if self.outputs.heads.iter().any(|h| h.output == output && h.work != area) {
            self.arrange();
        }
        // A search box takes the keyboard while it is open, and gives it back.
        if self.lock.locked {
            return;
        }
        let Some(keyboard) = self.seat.get_keyboard() else { return };
        let has = keyboard.current_focus().as_ref() == Some(surface);
        match wants {
            KeyboardInteractivity::Exclusive if !has => {
                keyboard.set_focus(self, Some(surface.clone()), SERIAL_COUNTER.next_serial());
            }
            KeyboardInteractivity::None if has => self.focus_top(),
            _ => {}
        }
    }
}

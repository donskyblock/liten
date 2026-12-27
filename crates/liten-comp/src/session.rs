//! Things both backends need: per-frame upkeep, starting programs, XWayland and live settings.

use std::time::Duration;

use liten_draw::{config, shortcuts};
use smithay::{
    backend::renderer::{gles::GlesRenderer, ImportDma},
    desktop::layer_map_for_output,
    input::{keyboard::XkbConfig, pointer::MotionEvent},
    output::Output,
    reexports::input as libinput,
    utils::SERIAL_COUNTER,
    wayland::dmabuf::DmabufFeedbackBuilder,
};

use crate::{live, Liten};

/// Settings for one mouse or touchpad. Each is refused by devices that do not have it.
fn configure(device: &mut libinput::Device, config: &config::Config) {
    let speed = config.number("pointer_speed").clamp(-1.0, 1.0);
    let _ = device.config_accel_set_speed(speed.into());
    if device.config_scroll_has_natural_scroll() {
        let _ = device.config_scroll_set_natural_scroll_enabled(config.on("natural_scroll"));
    }
    // Laptop touchpads ship with tap-to-click off.
    if device.config_tap_finger_count() > 0 {
        let _ = device.config_tap_set_enabled(config.on("tap_to_click"));
        let _ = device.config_tap_set_drag_enabled(true);
        let _ = device.config_dwt_set_enabled(true);
    }
}

impl Liten {
    /// Lets programs hand over pictures that are already in graphics memory. Without this they
    /// all draw in software.
    pub fn offer_dmabuf(&mut self, renderer: &GlesRenderer) {
        let formats = renderer.dmabuf_formats();
        let node = smithay::backend::egl::EGLDevice::device_for_display(renderer.egl_context().display())
            .ok()
            .and_then(|device| device.try_get_render_node().ok().flatten());
        let Some(node) = node else {
            return tracing::info!("no graphics card to share: programs draw in software");
        };
        self.capture.use_card(node.dev_id(), renderer);
        match DmabufFeedbackBuilder::new(node.dev_id(), formats).build() {
            Ok(feedback) => {
                self.dmabuf_state.create_global_with_default_feedback::<Self>(&self.display_handle, &feedback);
            }
            Err(err) => tracing::warn!(%err, "programs can not use the graphics card"),
        }
    }

    /// Tells clients about what moved under a pointer that did not, such as a window that opened.
    pub fn settle_pointer(&mut self) {
        let Some(pointer) = self.seat.get_pointer().filter(|p| !p.is_grabbed()) else { return };
        let location = pointer.current_location();
        let under = self.surface_under(location);
        if pointer.current_focus() != under.as_ref().map(|(s, _)| s.clone()) {
            let event = MotionEvent { location, serial: SERIAL_COUNTER.next_serial(), time: self.now() };
            pointer.motion(self, under, &event);
            pointer.frame(self);
        }
        self.update_hover(location);
    }

    pub fn after_frame(&mut self, output: &Output) {
        let time = self.start_time.elapsed();
        // Collected first: telling them something needs the lock that is held while walking through.
        let mut scales = Vec::new();
        let on_output = |_: &_, _: &_| Some(output.clone());
        if let Some(surface) = self.lock.surface_on(output) {
            smithay::desktop::utils::send_frames_surface_tree(surface.wl_surface(), output, time, Some(Duration::ZERO), on_output);
        }
        // Tell the locker that everything is hidden only once every display has drawn that.
        if self.lock.locked {
            self.report_backdrop(output);
            self.outputs.heads.iter_mut().filter(|h| h.output == *output).for_each(|h| h.covered = true);
            if self.outputs.heads.iter().all(|h| h.covered) {
                if let Some(confirmation) = self.lock.pending.take() {
                    confirmation.lock();
                }
            }
        }
        // A window between two displays goes at the pace of the one that shows most of it.
        let minimized = self.desk.minimized_here().filter(|_| self.overview.active());
        for window in self.space.elements().chain(minimized).filter(|w| self.output_of(w).as_ref() == Some(output)) {
            window.with_surfaces(|surface, _| scales.push(surface.clone()));
            window.send_frame(output, time, Some(Duration::ZERO), on_output);
        }
        {
            let mut layers = layer_map_for_output(output);
            layers.cleanup();
            // Nobody sees a wallpaper behind a game or a film, which can use the time better.
            let hidden = !self.overview.active() && !self.lock.locked && self.fullscreen_window(output).is_some();
            for layer in layers.layers() {
                layer.with_surfaces(|surface, _| scales.push(surface.clone()));
                if hidden && live::is_wallpaper(layer) {
                    layer.send_frame(output, time, Some(Duration::from_secs(1)), |_, _| None);
                } else {
                    layer.send_frame(output, time, Some(Duration::ZERO), on_output);
                }
            }
        }
        for surface in scales {
            Self::tell_scale(&surface, output);
        }
        if self.active_output().as_ref() == Some(output) {
            self.cursor_frames(output, time);
        }
        self.space.refresh();
        self.popups.cleanup();
        self.desk.labels.sweep();
        self.refresh_colours();
        self.list_windows();
        self.publish_state();
        if self.moving {
            self.redraw(Some(output));
        }
    }

    /// Uses xwayland-satellite, if installed, so that X11 programs work.
    pub fn start_xwayland(&mut self) {
        let Some(number) = (1..32).find(|n| !std::path::Path::new(&format!("/tmp/.X11-unix/X{n}")).exists()) else {
            return;
        };
        let display = format!(":{number}");
        let mut command = std::process::Command::new("xwayland-satellite");
        command.arg(&display).env("WAYLAND_DISPLAY", &self.socket_name).stdin(std::process::Stdio::null());
        if std::env::var_os("RUST_LOG").is_none() {
            command.env("RUST_LOG", "warn");
        }
        match command.spawn() {
            Ok(mut child) => {
                self.x_display = Some(display);
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
            }
            Err(_) => tracing::info!("xwayland-satellite not installed; X11 apps will not run"),
        }
    }

    /// A command that will connect to this compositor and not the host's.
    pub fn command(&self, program: impl AsRef<std::ffi::OsStr>) -> std::process::Command {
        let mut command = std::process::Command::new(program);
        command
            .env("WAYLAND_DISPLAY", &self.socket_name)
            .env("XDG_CURRENT_DESKTOP", "Liten")
            .env("XDG_SESSION_TYPE", "wayland")
            // Some look at this one first, and it may still name the desktop around us.
            .env("DESKTOP_SESSION", "liten")
            .current_dir(config::home())
            // Not for children: our own channel to the shell and the like.
            .stdin(std::process::Stdio::null());
        // Shortcuts and power controls differ inside another desktop's window.
        if self.session.is_none() {
            command.env("LITEN_NESTED", "1");
        } else {
            command.env_remove("LITEN_NESTED");
        }
        match &self.x_display {
            Some(display) => command.env("DISPLAY", display),
            None => command.env_remove("DISPLAY"),
        };
        command
    }

    pub fn device_added(&mut self, mut device: libinput::Device) {
        configure(&mut device, &self.desk.config);
        self.devices.push(device);
    }

    /// Reads the settings and the shortcuts again when either file changes.
    pub fn reload_settings(&mut self, force: bool) {
        let keys = std::fs::metadata(config::dir().join("keys")).and_then(|m| m.modified()).ok();
        let [settings, stills] = config::modified();
        let times = [settings, stills, keys];
        if !force && times == self.desk.config_time {
            return;
        }
        let new_still = self.desk.config_time[1] != stills;
        self.desk.config_time = times;
        let old = std::mem::replace(&mut self.desk.config, config::Config::load());
        let changed = |names: &[&str]| force || names.iter().any(|n| self.desk.config.get(n) != old.get(n));

        let new_look = new_still || changed(&["theme", "accent", "wallpaper"]);
        let new_layout = changed(&["layout"]);
        let new_repeat = changed(&["repeat_rate", "repeat_delay"]);
        let new_tiling = force || changed(&["tiling"]);
        self.desk.keys = crate::keys::load(&self.desk.config, self.session.is_some());
        if new_look {
            liten_draw::apply(&self.desk.config);
            self.desk.looks.clear();
            self.desk.labels.clear();
        }
        if !force && (new_look || changed(&["buttons"])) {
            self.look_changed();
        } else if !force {
            self.share_look();
        }
        for device in &mut self.devices {
            configure(device, &self.desk.config);
        }
        if let Some(keyboard) = self.seat.get_keyboard() {
            if new_repeat {
                let (rate, delay) = (self.desk.config.number("repeat_rate"), self.desk.config.number("repeat_delay"));
                keyboard.change_repeat_info(rate as i32, delay as i32);
            }
            if new_layout {
                let layout = self.desk.config.get("layout").to_string();
                let xkb = XkbConfig { layout: &layout, ..Default::default() };
                if let Err(err) = keyboard.set_xkb_config(self, xkb) {
                    tracing::warn!(%err, "keyboard layout not available");
                }
            }
        }
        if new_tiling && self.desk.config.on("tiling") != self.desk.tiling {
            self.toggle_tiling();
        }
        self.retile();
        self.dirty = true;
    }

    /// Whether `Mod` is the Super key, which then also opens the launcher when tapped.
    pub fn super_is_mod(&self) -> bool {
        shortcuts::modifier(&self.desk.config, self.session.is_some()) == "Super"
    }
}

//! Screen locking (ext-session-lock), the sleep timer and what pauses it.
//!
//! While locked only the locker's surface receives input, and nothing else is drawn except a
//! wallpaper behind it. If the locker dies the screen stays locked until another takes over.

use std::{
    io::Write,
    os::unix::process::CommandExt,
    process::{Child, ChildStdin, Stdio},
    time::{Duration, Instant},
};

use liten_draw::lock::Behind;
use smithay::{
    delegate_idle_inhibit, delegate_session_lock,
    desktop::{layer_map_for_output, LayerSurface},
    input::pointer::MotionEvent,
    output::Output,
    reexports::wayland_server::{
        protocol::{wl_output::WlOutput, wl_surface::WlSurface},
        DisplayHandle, Resource,
    },
    utils::SERIAL_COUNTER,
    wayland::{
        idle_inhibit::IdleInhibitHandler,
        session_lock::{LockSurface, SessionLockHandler, SessionLockManagerState, SessionLocker},
    },
};

use crate::{keys::Action, Liten};

/// Give up on a locker that will not start after this many times.
const TRIES: u32 = 4;

pub struct Lock {
    pub manager: SessionLockManagerState,
    pub locked: bool,
    /// One for each display.
    pub surfaces: Vec<(Output, LockSurface)>,
    pub pending: Option<SessionLocker>,
    pub inhibitors: Vec<WlSurface>,
    /// A program asked for the same through D-Bus, which the shell looks after.
    held: bool,
    pub last_input: Instant,
    /// Set once the idle locker has been started, until there is input again.
    pub started: bool,
    /// The same for sleeping.
    slept: bool,
    /// The shell was told that sleep is near.
    warned: bool,
    /// Somebody asked to stay awake for now.
    caffeine: bool,
    /// How long a minute of the sleep timer takes. `None` leaves idling to another desktop.
    minute: Option<Duration>,
    /// Seconds spent locked with no locker on screen.
    pub stranded: u32,
    child: Option<Child>,
    /// Lines for the locker.
    talk: Option<ChildStdin>,
    /// The login screen kept going wrong.
    pub gave_up: bool,
    /// How often the locker went wrong since the screen was last open.
    failures: u32,
    /// Displays that the locker knows to have a live wallpaper.
    told: Vec<String>,
    /// The programs that show a live wallpaper on the lock screen, one for each display, and
    /// their surfaces.
    engine: Vec<Child>,
    live: Vec<(Output, WlSurface)>,
}

impl Lock {
    pub fn new(display: &DisplayHandle) -> Self {
        Self {
            manager: SessionLockManagerState::new::<Liten, _>(display, |_| true),
            locked: false,
            surfaces: Vec::new(),
            pending: None,
            inhibitors: Vec::new(),
            held: false,
            last_input: Instant::now(),
            started: false,
            slept: false,
            warned: false,
            caffeine: false,
            minute: None,
            stranded: 0,
            child: None,
            talk: None,
            gave_up: false,
            failures: 0,
            told: Vec::new(),
            engine: Vec::new(),
            live: Vec::new(),
        }
    }

    /// Belongs to the lock screen, so it is not for the desktop.
    pub fn is_live(&self, surface: &WlSurface) -> bool {
        self.live.iter().any(|(_, s)| s == surface)
    }

    pub fn forget_live(&mut self, surface: &WlSurface) {
        self.live.retain(|(_, s)| s != surface);
    }

    fn tell(&mut self, line: &str) {
        if self.talk.as_mut().is_some_and(|pipe| writeln!(pipe, "{line}").is_err()) {
            self.talk = None;
        }
    }

    pub fn surface_on(&self, output: &Output) -> Option<&LockSurface> {
        self.surfaces.iter().find(|(o, s)| o == output && s.alive()).map(|(_, s)| s)
    }

    /// Whether somebody could type a password.
    pub fn answered(&self) -> bool {
        self.surfaces.iter().any(|(_, s)| s.alive())
    }
}

impl SessionLockHandler for Liten {
    fn lock_state(&mut self) -> &mut SessionLockManagerState {
        &mut self.lock.manager
    }

    fn lock(&mut self, confirmation: SessionLocker) {
        // A second locker is refused (dropping the request tells it so) unless the first died.
        if self.lock.locked && self.lock.answered() {
            return;
        }
        self.lock.locked = true;
        self.lock.surfaces.clear();
        self.outputs.heads.iter_mut().for_each(|h| h.covered = false);
        self.lock.pending = Some(confirmation);
        // Menus and drags must not keep receiving input behind the lock.
        let serial = SERIAL_COUNTER.next_serial();
        if let Some(pointer) = self.seat.get_pointer() {
            pointer.unset_grab(self, serial, 0);
        }
        if let Some(keyboard) = self.seat.get_keyboard() {
            keyboard.unset_grab(self);
            keyboard.set_focus(self, None, serial);
        }
        if !matches!(self.desk.selection, crate::shot::Selection::Off) {
            self.cancel_selection();
        }
        if let Some((_, purpose)) = self.desk.shot.take() {
            self.no_shot(&purpose);
        }
        self.desk.target = None;
        self.leave_overview();
        self.tell_shell("locked 1");
        self.start_engine();
        self.dirty = true;
    }

    fn unlock(&mut self) {
        // Somebody has logged in, and their session needs the screen.
        if self.greeter {
            return self.loop_signal.stop();
        }
        self.lock.locked = false;
        self.lock.surfaces.clear();
        self.lock.last_input = Instant::now();
        self.lock.failures = 0;
        self.stop_engine();
        self.focus_top();
        self.tell_shell("locked 0");
    }

    fn new_surface(&mut self, surface: LockSurface, output: WlOutput) {
        let Some(output) = Output::from_resource(&output).filter(|_| self.lock.locked) else { return };
        Self::tell_scale(surface.wl_surface(), &output);
        self.lock.surfaces.retain(|(o, s)| *o != output && s.alive());
        self.lock.surfaces.push((output, surface));
        self.resize_lock_surfaces();
        self.focus_lock();
        if let Some(pointer) = self.seat.get_pointer() {
            let location = pointer.current_location();
            let under = self.surface_under(location);
            pointer.motion(self, under, &MotionEvent { location, serial: SERIAL_COUNTER.next_serial(), time: 0 });
            pointer.frame(self);
        }
    }
}
delegate_session_lock!(Liten);

impl IdleInhibitHandler for Liten {
    fn inhibit(&mut self, surface: WlSurface) {
        self.lock.inhibitors.push(surface);
        self.pass_on_idling();
    }
    fn uninhibit(&mut self, surface: WlSurface) {
        self.lock.inhibitors.retain(|s| s != &surface && s.is_alive());
        self.pass_on_idling();
    }
}
delegate_idle_inhibit!(Liten);

impl Liten {
    /// Any one of them will do for typing; they all belong to the same program.
    fn focus_lock(&mut self) {
        let Some(keyboard) = self.seat.get_keyboard() else { return };
        let target = self.lock.surfaces.iter().find(|(_, s)| s.alive()).map(|(_, s)| s.wl_surface().clone());
        if keyboard.current_focus().is_none_or(|f| !f.is_alive()) {
            keyboard.set_focus(self, target, SERIAL_COUNTER.next_serial());
        }
    }

    /// Called when a display is gone.
    pub fn forget_lock_surfaces(&mut self, output: &Output) {
        if self.lock.locked {
            self.lock.surfaces.retain(|(o, _)| o != output);
            if let Some(keyboard) = self.seat.get_keyboard() {
                keyboard.set_focus(self, None, SERIAL_COUNTER.next_serial());
            }
            self.focus_lock();
        }
    }

    pub fn resize_lock_surfaces(&mut self) {
        for (output, surface) in self.lock.surfaces.iter().filter(|(_, s)| s.alive()) {
            let size = self.area_of(output).size;
            let size = Some((size.w.max(1) as u32, size.h.max(1) as u32).into());
            if surface.with_pending_state(|state| std::mem::replace(&mut state.size, size) != size) {
                surface.send_configure();
            }
        }
    }

    pub fn input_seen(&mut self) {
        self.lock.last_input = Instant::now();
        self.lock.started = false;
        self.lock.slept = false;
        if std::mem::take(&mut self.lock.warned) {
            self.tell_shell("awake");
        }
        let seat = self.seat.clone();
        self.idle_state.notify_activity(&seat);
    }

    /// The sleep timer runs in a session of our own. In a window the desktop around it knows
    /// better whether anybody is there. `LITEN_IDLE`, for tests, is the length of a minute.
    pub fn start_timer(&mut self) {
        let test = std::env::var("LITEN_IDLE").ok().and_then(|s| s.parse().ok()).map(Duration::from_secs_f64);
        self.lock.minute = test.or(self.session.is_some().then_some(Duration::from_secs(60)));
    }

    /// Tells programs that watch for idling whether that counts at the moment.
    fn pass_on_idling(&mut self) {
        self.idle_state.set_is_inhibited(self.lock.caffeine || self.lock.held || !self.lock.inhibitors.is_empty());
    }

    /// Keeps the computer awake until it is switched off again.
    pub fn set_caffeine(&mut self, on: bool) {
        self.lock.caffeine = on;
        self.lock.last_input = Instant::now();
        self.pass_on_idling();
        self.tell_shell(&format!("caffeine {}", u8::from(on)));
    }

    pub fn hold_awake(&mut self, on: bool) {
        self.lock.held = on;
        self.pass_on_idling();
    }

    /// For a shell that has just started.
    pub fn tell_lock_state(&mut self) {
        let (caffeine, locked) = (u8::from(self.lock.caffeine), u8::from(self.lock.locked));
        self.tell_shell(&format!("caffeine {caffeine}\nlocked {locked}"));
    }

    pub fn start_locker(&mut self) {
        if !self.lock.locked {
            self.lock.failures = 0;
            self.run_locker();
        }
    }

    /// The login screen is a lock screen that comes before the desktop.
    pub fn start_greeter(&mut self) {
        self.lock.locked = true;
        self.run_locker();
    }

    // The wallpaper behind the lock screen

    /// Starts the live wallpaper that was chosen for the lock screen, if there is one.
    fn start_engine(&mut self) {
        self.stop_engine();
        if self.greeter {
            return;
        }
        let Behind::Live(path) = Behind::of(&self.desk.config) else { return };
        let Some(live) = liten_draw::live::Live::open(&path) else { return };
        for head in &self.outputs.heads {
            let Some(player) = live.player(&head.output.name()) else {
                return tracing::info!(kind = live.kind.name(), "nothing is installed that shows this: the lock screen has a still picture");
            };
            // The same command, but for this desktop.
            let mut command = self.command(player.get_program());
            command.args(player.get_args());
            for (name, value) in player.get_envs() {
                if let Some(value) = value {
                    command.env(name, value);
                }
            }
            match command.stdout(Stdio::null()).stderr(Stdio::null()).process_group(0).spawn() {
                Ok(child) => self.lock.engine.push(child),
                Err(err) => tracing::warn!(%err, "could not start the live wallpaper"),
            }
        }
    }

    fn stop_engine(&mut self) {
        for mut child in self.lock.engine.drain(..) {
            // With everything it started: it is often wrapped in a script.
            let group = rustix::process::Pid::from_child(&child);
            let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
            std::thread::spawn(move || child.wait());
        }
    }

    /// Remembers a new surface if it comes from the live wallpaper of the lock screen.
    pub fn note_live(&mut self, surface: &WlSurface, output: &Output) {
        if self.lock.engine.is_empty() {
            return;
        }
        let pid = surface.client().and_then(|c| c.get_credentials(&self.display_handle).ok()).map(|c| c.pid);
        if pid.is_some_and(|p| self.lock.engine.iter().any(|c| comes_from(p, c.id() as i32))) {
            self.lock.live.push((output.clone(), surface.clone()));
        }
    }

    /// What to draw behind the locker: its own live wallpaper, or one that runs on the desktop
    /// anyway. Never anything else, since other surfaces may say things that are private.
    pub fn lock_backdrop(&self, output: &Output) -> Option<LayerSurface> {
        if self.lock.engine.is_empty() {
            return self.live_wallpaper(output).filter(|_| self.desk.config.get("lock_wallpaper") == "desktop");
        }
        let found = layer_map_for_output(output).layers().rev().find(|l| self.lock.is_live(l.wl_surface()) && crate::live::drawn(l)).cloned();
        found
    }

    /// Lets the locker know whether something moves behind it on this display.
    pub fn report_backdrop(&mut self, output: &Output) {
        let port = output.name();
        let (is, was) = (self.lock_backdrop(output).is_some(), self.lock.told.contains(&port));
        if is && !was {
            self.lock.tell(&format!("live {port}"));
            self.lock.told.push(port);
        } else if was && !is {
            self.lock.tell(&format!("still {port}"));
            self.lock.told.retain(|p| *p != port);
        }
    }

    /// swaylock in the colours of the theme, for when our own lock screen will not start.
    fn swaylock(&self) -> String {
        let t = liten_draw::theme();
        let hex = |c: liten_draw::Rgba| format!("{:02x}{:02x}{:02x}", c[0], c[1], c[2]);
        let (back, accent, text, wrong) = (hex(t.window), hex(t.accent), hex(t.text), hex(t.danger));
        let picture = liten_draw::wallpaper::custom_file(&self.desk.config).map_or(String::new(), |file| {
            format!(" --scaling fill -i '{}'", file.to_string_lossy().replace('\'', "'\\''"))
        });
        format!(
            "swaylock -c {back}{picture} --indicator-radius 80 --indicator-thickness 8 --inside-color {back}e0 \
             --ring-color {back} --line-color 00000000 --separator-color 00000000 --text-color {text} --key-hl-color {accent} \
             --bs-hl-color {wrong} --inside-ver-color {back}e0 --ring-ver-color {accent} --text-ver-color {text} \
             --inside-wrong-color {back}e0 --ring-wrong-color {wrong} --text-wrong-color {wrong} \
             --inside-clear-color {back}e0 --ring-clear-color {accent} --text-clear-color {text}"
        )
    }

    fn run_locker(&mut self) {
        // Never pile up lockers: one that is still starting gets to finish.
        if self.lock.child.as_mut().is_some_and(|c| matches!(c.try_wait(), Ok(None))) {
            return;
        }
        let own = liten_draw::config::sibling(if self.greeter { "liten-greet" } else { "liten-lock" });
        let command = match std::env::var("LITEN_LOCKER") {
            Ok(command) => command,
            Err(_) if self.greeter || own.exists() && self.lock.failures < 2 => format!("'{}'", own.display().to_string().replace('\'', "'\\''")),
            Err(_) => self.swaylock(),
        };
        let mut start = self.command("sh");
        start.args(["-c", &format!("exec {command}")]).stdin(Stdio::piped());
        if let Some(main) = self.primary_output() {
            start.env("LITEN_PRIMARY", main.name());
        }
        self.lock.told.clear();
        match start.spawn() {
            Ok(mut child) => {
                self.lock.talk = child.stdin.take();
                self.lock.child = Some(child);
            }
            Err(err) => tracing::warn!(%err, "could not lock the screen"),
        }
    }

    /// Called once a second.
    pub fn check_idle(&mut self) {
        // A host that is hidden or dimmed stops asking for frames. Nothing is on show then,
        // so do not leave the locker waiting for one.
        if let Some(confirmation) = self.lock.pending.take() {
            confirmation.lock();
        }
        // A locker that goes wrong gets another chance, or makes room for a simpler one.
        if let Some(Ok(Some(status))) = self.lock.child.as_mut().map(Child::try_wait) {
            self.lock.child = None;
            self.lock.talk = None;
            if !status.success() {
                self.lock.failures += 1;
                tracing::warn!(%status, "the lock screen went wrong");
                if self.lock.failures < TRIES {
                    self.run_locker();
                } else if self.greeter {
                    // Something simpler can take over then.
                    self.lock.gave_up = true;
                    self.loop_signal.stop();
                }
            }
        }
        let running = self.lock.engine.len();
        self.lock.engine.retain_mut(|c| matches!(c.try_wait(), Ok(None)));
        if running != self.lock.engine.len() {
            tracing::warn!("the live wallpaper stopped");
            self.dirty = true;
        }
        // A locker that died leaves a blank, locked screen. Start another so it can be unlocked.
        if self.lock.locked && !self.lock.answered() && !self.lock.gave_up {
            self.lock.stranded += 1;
            if self.lock.stranded % 4 == 3 {
                self.run_locker();
            }
            return;
        }
        self.lock.stranded = 0;
        let before = self.lock.inhibitors.len();
        self.lock.inhibitors.retain(Resource::is_alive);
        if before != self.lock.inhibitors.len() {
            self.pass_on_idling();
        }
        if self.lock.caffeine && !self.desk.config.on("sleep_timer") {
            self.set_caffeine(false);
        }
        let Some(minute) = self.lock.minute else { return };
        // A film or a game counts as being there, also one played with a controller, whose
        // buttons we do not hear about. The time starts when it ends, or when the screen is locked.
        let busy = !self.lock.locked && (self.lock.held || !self.lock.inhibitors.is_empty() || self.capture.sharing() || self.outputs.heads.iter().any(|h| self.fullscreen_window(&h.output).is_some()));
        if busy || self.lock.caffeine {
            self.lock.last_input = Instant::now();
            return;
        }
        let idle = self.lock.last_input.elapsed();
        let after = |key: &str| self.desk.config.idle_minutes(key).map(|m| minute * m as u32);
        let (lock, sleep) = (after("lock_after"), after("sleep_after"));
        if !self.lock.started && lock.is_some_and(|l| idle >= l) {
            self.lock.started = true;
            self.start_locker();
        }
        let Some(sleep) = sleep.filter(|_| !self.lock.slept) else { return };
        if idle >= sleep {
            self.lock.slept = true;
            self.start_locker();
            if self.session.is_some() {
                // Once the screen is locked, or the desktop would show for a moment afterwards.
                self.run_action(Action::Spawn("sleep 2; systemctl suspend".into()));
            } else {
                tracing::info!("this is when the computer would go to sleep");
            }
        } else if idle + minute >= sleep && !self.lock.locked && !self.lock.warned {
            self.lock.warned = true;
            self.tell_shell("drowsy");
        }
    }
}

/// Whether a process is `ancestor` or was started by it, directly or not.
fn comes_from(pid: i32, ancestor: i32) -> bool {
    let parent = |pid: i32| {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        // The name, in brackets, may have spaces in it.
        stat.rsplit_once(')')?.1.split_whitespace().nth(1)?.parse::<i32>().ok()
    };
    std::iter::successors(Some(pid), |p| parent(*p)).take(12).take_while(|p| *p > 1).any(|p| p == ancestor)
}

#[cfg(test)]
mod tests {
    #[test]
    fn finds_ancestors() {
        let mut child = std::process::Command::new("sleep").arg("5").spawn().unwrap();
        let (own, kid) = (std::process::id() as i32, child.id() as i32);
        assert!(super::comes_from(kid, own) && super::comes_from(own, own));
        assert!(!super::comes_from(own, kid));
        child.kill().unwrap();
        child.wait().unwrap();
    }
}

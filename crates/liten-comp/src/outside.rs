//! The desktop around the windows: tells D-Bus, systemd and the programs that are not ours about
//! this session and about how it looks, so that a browser is dark when everything else is.

use std::{
    path::PathBuf,
    process::{Command, Stdio},
    sync::Mutex,
};

use liten_draw::{
    accent_of,
    config::{self, Config},
    Rgba,
};
use smithay::reexports::calloop::channel;

use crate::{keys::Action, Liten};

/// What programs started by D-Bus or systemd need to know. Some of it comes from liten-session.
const PASSED_ON: [&str; 11] = [
    "WAYLAND_DISPLAY", "DISPLAY", "XDG_CURRENT_DESKTOP", "XDG_SESSION_TYPE", "XDG_SESSION_DESKTOP", "DESKTOP_SESSION", "MOZ_ENABLE_WAYLAND",
    "ELECTRON_OZONE_PLATFORM_HINT", "QT_QPA_PLATFORM", "QT_QPA_PLATFORMTHEME", "XDPW_PERSIST_MODE",
];

/// Brings up everything that belongs to a graphical session, such as the desktop portal and the
/// keyring. See session/systemd.
const TARGET: &str = "liten-session.target";

/// Where most programs look for the colours of the desktop, whichever toolkit they use.
const KEYS: [(&str, &str); 4] = [
    ("color-scheme", "org.gnome.desktop.interface"),
    ("gtk-theme", "org.gnome.desktop.interface"),
    ("accent-color", "org.gnome.desktop.interface"),
    // For windows with a title bar of their own.
    ("button-layout", "org.gnome.desktop.wm.preferences"),
];

/// What these colours are called elsewhere.
const ACCENTS: [(&str, [u8; 3]); 8] = [
    ("blue", [53, 132, 228]), ("teal", [33, 144, 164]), ("green", [58, 148, 74]), ("yellow", [200, 136, 0]),
    ("orange", [237, 91, 0]), ("red", [230, 45, 66]), ("pink", [213, 97, 153]), ("purple", [145, 65, 172]),
];

/// From 0 to 6, or nothing for a grey.
fn hue([r, g, b]: [u8; 3]) -> Option<f32> {
    let [r, g, b] = [r, g, b].map(f32::from);
    let (top, spread) = (r.max(g).max(b), r.max(g).max(b) - r.min(g).min(b));
    if spread <= top * 0.12 {
        return None;
    }
    Some(match top {
        t if t == r => ((g - b) / spread).rem_euclid(6.0),
        t if t == g => (b - r) / spread + 2.0,
        _ => (r - g) / spread + 4.0,
    })
}

fn nearest_accent(colour: Rgba) -> &'static str {
    let Some(wanted) = hue([colour[0], colour[1], colour[2]]) else { return "slate" };
    let apart = |c: [u8; 3]| {
        let d = (hue(c).unwrap_or(0.0) - wanted).abs();
        d.min(6.0 - d)
    };
    ACCENTS.iter().min_by(|a, b| apart(a.1).total_cmp(&apart(b.1))).map_or("blue", |(name, _)| name)
}

fn themes() -> Vec<PathBuf> {
    let shared = std::env::var("XDG_DATA_DIRS").ok().filter(|d| !d.is_empty()).unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    let own = [config::home().join(".themes"), config::data_home().join("themes")];
    own.into_iter().chain(shared.split(':').map(|d| PathBuf::from(d).join("themes"))).collect()
}

/// The dark or light sibling of a theme for older GTK programs, if there is one.
fn sibling_theme(now: &str, dark: bool, exists: impl Fn(&str) -> bool) -> String {
    let plain = now.strip_suffix("-dark").or_else(|| now.strip_suffix("-Dark")).unwrap_or(now);
    if !dark {
        return plain.into();
    }
    let found = [format!("{plain}-dark"), format!("{plain}-Dark")].into_iter().find(|name| exists(name));
    found.unwrap_or_else(|| now.into())
}

fn gsettings(args: &[&str]) -> Option<String> {
    let out = Command::new("gsettings").args(args).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().trim_matches('\'').to_string())
}

fn read(key: &str) -> Option<String> {
    let (_, schema) = KEYS.iter().find(|(k, _)| *k == key)?;
    gsettings(&["get", schema, key])
}

fn write(key: &str, value: &str) {
    // Some keys are missing in older versions.
    let Some((_, schema)) = KEYS.iter().find(|(k, _)| *k == key) else { return };
    if read(key).is_some_and(|now| now != value) {
        gsettings(&["set", schema, key, value]);
    }
}

/// How it all looked before, for the other desktops of this user.
fn kept_file() -> PathBuf {
    config::state_dir().join("look-before")
}

/// One at a time, so that the last change wins.
static BUSY: Mutex<()> = Mutex::new(());

fn dress() {
    let _one = BUSY.lock();
    let config = Config::load();
    // Still there if the last session ended badly, and then it is the older one that counts.
    if !kept_file().exists() {
        let now: String = KEYS.iter().filter_map(|(key, _)| Some(format!("{key} = {}\n", read(key)?))).collect();
        if now.is_empty() {
            return tracing::info!("no gsettings: other programs do not follow the theme");
        }
        let _ = config::write_atomic(&kept_file(), &now);
    }
    let dark = config.get("theme") != "light";
    write("color-scheme", if dark { "prefer-dark" } else { "default" });
    if let Some(now) = read("gtk-theme") {
        let folders = themes();
        write("gtk-theme", &sibling_theme(&now, dark, |name| folders.iter().any(|f| f.join(name).join("gtk-3.0").exists())));
    }
    write("accent-color", nearest_accent(accent_of(config.get("accent"), &config)));
    let left = config.get("buttons") == "left";
    write("button-layout", if left { "close,minimize,maximize:appmenu" } else { "appmenu:minimize,maximize,close" });
}

fn undress() {
    let _one = BUSY.lock();
    let Ok(before) = std::fs::read_to_string(kept_file()) else { return };
    for (key, value) in before.lines().filter_map(|l| l.split_once(" = ")) {
        write(key, value);
    }
    let _ = std::fs::remove_file(kept_file());
}

fn quietly(command: &mut Command) -> bool {
    command.stdin(Stdio::null()).stdout(Stdio::null()).status().is_ok_and(|s| s.success())
}

impl Liten {
    /// Whether this session has the user to itself. In a window it is only a guest on another
    /// desktop, whose settings are none of our business. `LITEN_AUTOSTART` is for tests.
    fn at_home(&self) -> bool {
        !self.greeter && (self.session.is_some() || std::env::var_os("LITEN_AUTOSTART").is_some_and(|v| !v.is_empty()))
    }

    pub fn begin_session(&mut self) {
        if !self.at_home() {
            return;
        }
        self.look_changed();
        let mut tell = self.command("dbus-update-activation-environment");
        let real = self.session.is_some();
        if real {
            tell.arg("--systemd");
        }
        tell.args(PASSED_ON.iter().filter(|name| **name == "WAYLAND_DISPLAY" || **name == "DISPLAY" || std::env::var_os(name).is_some()));
        let (sender, receiver) = channel::channel();
        // Programs wait until the portal can be reached, or they would go on without it.
        std::thread::spawn(move || {
            if !quietly(&mut tell) {
                tracing::warn!("could not tell D-Bus about this session");
            }
            if real && !quietly(Command::new("timeout").args(["5", "systemctl", "--user", "start", TARGET])) {
                tracing::warn!("{TARGET} did not start: no screen sharing, keyring or dark mode for other programs");
            }
            let _ = sender.send(());
        });
        let waiting = self.handle.insert_source(receiver, |event, _, state| {
            if let channel::Event::Msg(()) = event {
                state.run_autostart();
            }
        });
        if waiting.is_err() {
            self.run_autostart();
        }
    }

    /// One command per line: chat programs and the like.
    fn run_autostart(&mut self) {
        let list = std::fs::read_to_string(config::dir().join("autostart")).unwrap_or_default();
        for line in list.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
            self.run_action(Action::Spawn(line.into()));
        }
    }

    /// Other programs follow the theme as well.
    pub fn look_changed(&self) {
        if self.at_home() {
            std::thread::spawn(dress);
            self.share_look();
        }
    }

    /// Lets the login screen look the same.
    pub fn share_look(&self) {
        if !self.at_home() {
            return;
        }
        let config = self.desk.config.clone();
        std::thread::spawn(move || {
            if let Err(err) = liten_draw::greeter::share(&config) {
                tracing::warn!(%err, "the login screen will not look like this session");
            }
        });
    }

    /// What liten-session does not know about. It does the rest, as it is still there after a crash.
    pub fn end_session(&self) {
        if self.at_home() {
            undress();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn older_programs_get_the_sibling_of_their_theme() {
        let has = |name: &str| ["Adwaita-dark", "adw-gtk3-dark", "Orchis-Dark"].contains(&name);
        assert_eq!(sibling_theme("Adwaita", true, has), "Adwaita-dark");
        assert_eq!(sibling_theme("Adwaita-dark", true, has), "Adwaita-dark");
        assert_eq!(sibling_theme("Adwaita-dark", false, has), "Adwaita");
        assert_eq!(sibling_theme("Orchis", true, has), "Orchis-Dark");
        assert_eq!(sibling_theme("Orchis-Dark", false, has), "Orchis");
        // Without a dark one it is better to leave it.
        assert_eq!(sibling_theme("Raleigh", true, has), "Raleigh");
    }

    #[test]
    fn our_accents_have_the_same_names_elsewhere() {
        let config = Config::parse("");
        for (name, _) in ACCENTS {
            assert_eq!(nearest_accent(accent_of(name, &config)), name);
        }
        assert_eq!(nearest_accent([128, 128, 130, 255]), "slate");
        assert_eq!(nearest_accent([0, 0, 0, 255]), "slate");
    }
}

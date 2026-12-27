//! Settings shared by every Liten program: `~/.config/liten/config`, one `key = value` per line.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    time::SystemTime,
};

/// (key, label, default, choices). The settings app is generated from this table.
pub const OPTIONS: &[(&str, &str, &str, &[&str])] = &[
    ("theme", "Theme", "dark", &["dark", "light", "black"]),
    ("accent", "Accent colour", "auto", &["auto", "blue", "teal", "green", "yellow", "orange", "red", "pink", "purple"]),
    ("wallpaper", "Wallpaper", "dusk", &["dusk", "ocean", "forest", "ember", "aurora", "rose", "sand", "mono", "custom", "none"]),
    ("bar_style", "Top bar", "islands", &["islands", "solid"]),
    ("bar_displays", "Show the top bar on", "all", &["all", "main"]),
    ("clock", "Clock", "24h", &["24h", "12h", "seconds"]),
    ("animations", "Animations", "on", &["off", "on"]),
    ("dock_size", "Icon size", "48", &["36", "48", "60"]),
    ("dock_zoom", "Magnification", "0.35", &["0", "0.35", "0.6", "0.9"]),
    ("dock_background", "Background", "solid", &["solid", "clear"]),
    ("dock_autohide", "Hide automatically", "off", &["off", "on"]),
    ("buttons", "Window buttons", "right", &["left", "right"]),
    ("gaps", "Tiling gaps", "10", &["0", "6", "10", "20"]),
    ("tiling", "Start tiled", "off", &["off", "on"]),
    ("snap", "Snap windows to screen edges", "on", &["off", "on"]),
    ("focus_follows_mouse", "Focus follows the pointer", "off", &["off", "on"]),
    ("mod", "Shortcut key", "auto", &["auto", "alt", "super"]),
    ("layout", "Keyboard layout", "gb", &["gb", "us", "de", "fr", "es", "it", "pt", "br", "pl", "se", "no", "dk", "ch"]),
    ("repeat_delay", "Delay before a held key repeats (ms)", "300", &["200", "300", "450", "600"]),
    ("repeat_rate", "Repeats per second", "30", &["15", "30", "45", "60"]),
    ("pointer_speed", "Pointer speed", "0", &["-0.6", "-0.3", "0", "0.3", "0.6"]),
    ("natural_scroll", "Natural scrolling", "off", &["off", "on"]),
    ("tap_to_click", "Tap to click", "on", &["off", "on"]),
    ("term_size", "Text size", "14", &["12", "13", "14", "16", "18"]),
    ("term_opacity", "Background opacity", "1", &["0.8", "0.9", "1"]),
    ("edit_size", "Text size", "14", &["12", "13", "14", "16", "18"]),
    ("dnd", "Do not disturb", "off", &["off", "on"]),
    ("night_light", "Night light", "off", &["off", "on"]),
    ("sleep_timer", "Sleep timer", "on", &["off", "on"]),
    ("lock_after", "Lock when idle (minutes)", "10", &["off", "5", "10", "30"]),
    ("sleep_after", "Sleep when idle (minutes)", "30", &["off", "15", "30", "60"]),
    ("lock_on_lid", "Lock when the lid closes", "on", &["off", "on"]),
    ("lock_wallpaper", "Lock screen wallpaper", "desktop", &["desktop", "dusk", "ocean", "forest", "ember", "aurora", "rose", "sand", "mono", "custom", "engine"]),
    ("lock_notes", "Notifications on the lock screen", "safe", &["all", "safe", "none"]),
    ("clipboard_history", "Remember copied text", "on", &["off", "on"]),
    ("desktop_clock", "Desktop clock", "off", &["off", "on"]),
    ("desktop_stats", "Desktop system monitor", "off", &["off", "on"]),
];

#[derive(Clone, Default, PartialEq)]
pub struct Config(BTreeMap<String, String>);

/// A keyboard layout as people call it.
pub fn layout_name(code: &str) -> &'static str {
    match code {
        "gb" => "English (UK)",
        "us" => "English (US)",
        "de" => "German",
        "fr" => "French",
        "es" => "Spanish",
        "it" => "Italian",
        "pt" => "Portuguese",
        "br" => "Portuguese (Brazil)",
        "pl" => "Polish",
        "se" => "Swedish",
        "no" => "Norwegian",
        "dk" => "Danish",
        "ch" => "Swiss",
        _ => "",
    }
}

pub fn home() -> PathBuf {
    std::env::var_os("HOME").map_or_else(|| "/".into(), PathBuf::from)
}

fn base(variable: &str, fallback: &str) -> PathBuf {
    std::env::var_os(variable).filter(|v| !v.is_empty()).map_or_else(|| home().join(fallback), PathBuf::from)
}

pub fn dir() -> PathBuf {
    base("XDG_CONFIG_HOME", ".config").join("liten")
}

pub fn cache_dir() -> PathBuf {
    base("XDG_CACHE_HOME", ".cache").join("liten")
}

/// Things programs remember that are not settings, such as how often an app is started.
pub fn state_dir() -> PathBuf {
    base("XDG_STATE_HOME", ".local/state").join("liten")
}

pub fn data_home() -> PathBuf {
    base("XDG_DATA_HOME", ".local/share")
}

/// Another Liten program, which is installed next to this one.
pub fn sibling(name: &str) -> PathBuf {
    std::env::current_exe().map_or_else(|_| name.into(), |p| p.with_file_name(name))
}

/// When the settings last changed, and the wallpaper that another program draws. Everything that
/// depends on them does so again when this is different.
pub fn modified() -> [Option<SystemTime>; 2] {
    [std::fs::metadata(dir().join("config")).and_then(|m| m.modified()).ok(), crate::live::stamp()]
}

/// Writes a whole file or nothing, so a reader never sees half of it.
pub fn write_atomic(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    // Settings are often links into a folder of dotfiles, which should stay links.
    let path = &std::fs::canonicalize(path).unwrap_or(path.into());
    let mut temp = path.as_os_str().to_owned();
    temp.push(format!(".{}.tmp", std::process::id()));
    std::fs::write(&temp, text)?;
    std::fs::rename(&temp, path)
}

/// The project used to be spelt "Liton". Brings settings from the old folder across once.
pub fn migrate() {
    let (new, old) = (dir(), dir().with_file_name("liton"));
    if new.exists() || !old.is_dir() {
        return;
    }
    let copied = copy_settings(&old, &new);
    if let Err(err) = copied {
        eprintln!("liten: could not copy settings from {}: {err}", old.display());
    }
}

fn copy_settings(old: &Path, new: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(new)?;
    for entry in std::fs::read_dir(old)?.flatten().filter(|e| e.path().is_file()) {
        let to = new.join(entry.file_name());
        match std::fs::read_to_string(entry.path()) {
            Ok(text) => std::fs::write(to, text.replace("liton", "liten").replace("LITON", "LITEN"))?,
            // Pictures are not text; copy them as they are.
            Err(_) => std::fs::copy(entry.path(), to).map(|_| ())?,
        }
    }
    Ok(())
}

impl Config {
    pub fn parse(text: &str) -> Self {
        Config(
            text.lines()
                .filter(|l| !l.trim_start().starts_with('#'))
                .filter_map(|l| l.split_once('='))
                .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
                .collect(),
        )
    }

    pub fn load() -> Self {
        Self::parse(&std::fs::read_to_string(dir().join("config")).unwrap_or_default())
    }

    /// The user's value, or the default from the table.
    pub fn get(&self, key: &str) -> &str {
        match self.0.get(key) {
            Some(v) => v,
            None => OPTIONS.iter().find(|o| o.0 == key).map_or("", |o| o.2),
        }
    }

    pub fn on(&self, key: &str) -> bool {
        self.get(key) == "on"
    }

    /// Minutes without input before something happens, or never.
    pub fn idle_minutes(&self, key: &str) -> Option<u64> {
        self.get(key).parse().ok().filter(|m| *m > 0 && self.on("sleep_timer"))
    }

    pub fn number(&self, key: &str) -> f32 {
        let default = || OPTIONS.iter().find(|o| o.0 == key).and_then(|o| o.2.parse().ok()).unwrap_or(0.0);
        self.get(key).parse().ok().filter(|n: &f32| n.is_finite()).unwrap_or_else(default)
    }

    pub fn set(&mut self, key: &str, value: &str) -> std::io::Result<()> {
        self.0.insert(key.into(), value.replace('\n', " "));
        let text: String = self.0.iter().map(|(k, v)| format!("{k} = {v}\n")).collect();
        write_atomic(&dir().join("config"), &text)
    }

    /// Changes one setting, keeping anything another program saved in the meantime.
    pub fn update(key: &str, value: &str) -> std::io::Result<Self> {
        let mut config = Self::load();
        config.set(key, value)?;
        Ok(config)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_overrides() {
        let c = Config::parse("# x\ntheme = light\ndock_size = junk");
        assert_eq!(c.get("theme"), "light");
        assert_eq!(c.get("clock"), "24h");
        assert_eq!(c.number("dock_size"), 48.0);
        for (key, _, default, choices) in OPTIONS {
            assert!(choices.contains(default), "{key}");
        }
        assert_eq!(c.idle_minutes("lock_after"), Some(10));
        let idle = |text: &str| Config::parse(text).idle_minutes("sleep_after");
        assert_eq!((idle("sleep_after = off"), idle("sleep_timer = off"), idle("")), (None, None, Some(30)));
    }

    #[test]
    fn old_settings_come_across_with_the_new_spelling() {
        let root = std::env::temp_dir().join(format!("liten-migrate-{}", std::process::id()));
        let (old, new) = (root.join("liton"), root.join("liten"));
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(old.join("dock"), "liton-term\nfirefox\n").unwrap();
        std::fs::write(old.join("wallpaper.png"), [0xff, 0xd8, 0x00, 0xfe]).unwrap();
        copy_settings(&old, &new).unwrap();
        assert_eq!(std::fs::read_to_string(new.join("dock")).unwrap(), "liten-term\nfirefox\n");
        assert_eq!(std::fs::read(new.join("wallpaper.png")).unwrap(), [0xff, 0xd8, 0x00, 0xfe]);
        std::fs::remove_dir_all(root).unwrap();
    }
}

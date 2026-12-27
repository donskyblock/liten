//! The keyboard shortcuts, in one place for the compositor that obeys them and the programs that
//! list them. `~/.config/liten/keys` adds to them or replaces them.

use crate::config::{self, Config};

/// Group, keys, action and what it does. An empty description hides a line from lists.
pub const DEFAULTS: &[(&str, &str, &str, &str)] = &[
    ("Programs", "Mod+space", "launcher", "Search and start programs"),
    ("Programs", "Mod+Return", "terminal", "Terminal"),
    ("Programs", "Mod+e", "files", "Files"),
    ("Programs", "Mod+comma", "settings", "Settings"),
    ("Programs", "Mod+v", "clipboard", "Things you copied earlier"),
    ("Programs", "Mod+a", "controls", "Volume, network and other controls"),
    ("Programs", "Mod+n", "notifications", "Notifications and calendar"),
    ("Programs", "Mod+slash", "help", "This list"),
    ("Programs", "Mod+l", "lock", "Lock the screen"),
    ("Programs", "Mod+Shift+e", "quit", "Log out"),
    ("Windows", "Mod+Tab", "switch", "Switch windows"),
    ("Windows", "Alt+Tab", "switch", ""),
    ("Windows", "Mod+Shift+Tab", "switch-back", ""),
    ("Windows", "Alt+Shift+Tab", "switch-back", ""),
    ("Windows", "Mod+w", "overview", "See all windows"),
    ("Windows", "Mod+q", "close", "Close"),
    ("Windows", "Alt+F4", "close", ""),
    ("Windows", "Mod+m", "minimize", "Minimise"),
    ("Windows", "Mod+f", "maximize", "Maximise or restore"),
    ("Windows", "Mod+Shift+f", "fullscreen", "Fill the whole screen"),
    ("Windows", "Mod+Left", "snap left", "Fill the left half"),
    ("Windows", "Mod+Right", "snap right", "Fill the right half"),
    ("Windows", "Mod+Up", "snap up", "Maximise, or the upper quarter"),
    ("Windows", "Mod+Down", "snap down", "Restore, or the lower quarter"),
    ("Windows", "Mod+c", "centre", "Move to the middle"),
    ("Windows", "Mod+Shift+Left", "display left", "Take the window to the display on the left"),
    ("Windows", "Mod+Shift+Right", "display right", "Take the window to the display on the right"),
    ("Windows", "Mod+Shift+Up", "display up", ""),
    ("Windows", "Mod+Shift+Down", "display down", ""),
    ("Windows", "Mod+d", "desktop", "Show the desktop"),
    ("Windows", "Mod+t", "tiling", "Turn tiling on or off"),
    ("Workspaces", "Mod+1", "workspace 1", "Go to workspace 1, and so on to 5"),
    ("Workspaces", "Mod+2", "workspace 2", ""),
    ("Workspaces", "Mod+3", "workspace 3", ""),
    ("Workspaces", "Mod+4", "workspace 4", ""),
    ("Workspaces", "Mod+5", "workspace 5", ""),
    ("Workspaces", "Mod+Shift+1", "move 1", "Take the window to workspace 1, and so on"),
    ("Workspaces", "Mod+Shift+2", "move 2", ""),
    ("Workspaces", "Mod+Shift+3", "move 3", ""),
    ("Workspaces", "Mod+Shift+4", "move 4", ""),
    ("Workspaces", "Mod+Shift+5", "move 5", ""),
    ("Workspaces", "Mod+Ctrl+Left", "workspace previous", "Previous workspace"),
    ("Workspaces", "Mod+Ctrl+Right", "workspace next", "Next workspace"),
    ("Workspaces", "Mod+Page_Up", "workspace previous", ""),
    ("Workspaces", "Mod+Page_Down", "workspace next", ""),
    ("Workspaces", "Mod+Ctrl+Shift+Left", "move previous", "Take the window to the previous one"),
    ("Workspaces", "Mod+Ctrl+Shift+Right", "move next", "Take the window to the next one"),
    ("Screenshots", "Print", "screenshot", "Whole screen"),
    ("Screenshots", "Mod+p", "screenshot", ""),
    ("Screenshots", "Mod+Shift+p", "screenshot-area", "Part of the screen"),
    ("Screenshots", "Shift+Print", "screenshot-area", ""),
    ("Screenshots", "Mod+Ctrl+p", "screenshot-window", "This window"),
    ("Screenshots", "Alt+Print", "screenshot-window", ""),
    ("Media", "XF86AudioRaiseVolume", "volume-up", ""),
    ("Media", "XF86AudioLowerVolume", "volume-down", ""),
    ("Media", "XF86AudioMute", "mute", ""),
    ("Media", "XF86AudioMicMute", "mute-mic", ""),
    ("Media", "XF86MonBrightnessUp", "brightness-up", ""),
    ("Media", "XF86MonBrightnessDown", "brightness-down", ""),
    ("Media", "XF86AudioPlay", "play", ""),
    ("Media", "XF86AudioPause", "play", ""),
    ("Media", "XF86AudioNext", "next", ""),
    ("Media", "XF86AudioPrev", "previous", ""),
];

/// Which key `Mod` means: the setting, or Super on a real session and Alt inside a window,
/// where the desktop around it keeps Super for itself.
pub fn modifier(config: &Config, real_session: bool) -> &'static str {
    match config.get("mod") {
        "alt" => "Alt",
        "super" => "Super",
        _ if real_session => "Super",
        _ => "Alt",
    }
}

/// The defaults in the format of the `keys` file.
pub fn defaults() -> String {
    DEFAULTS.iter().map(|(_, combo, action, _)| format!("{combo} = {action}\n")).collect()
}

/// The user's own lines.
pub fn custom() -> String {
    std::fs::read_to_string(config::dir().join("keys")).unwrap_or_default()
}

/// The usual order and spelling, so that two ways to write a combination compare equal.
fn tidy(combo: &str) -> String {
    let mut parts: Vec<&str> = combo.split('+').map(str::trim).collect();
    let key = parts.pop().unwrap_or("").to_lowercase();
    let mut out = String::new();
    for name in ["mod", "super", "ctrl", "alt", "shift"] {
        if parts.iter().any(|p| p.eq_ignore_ascii_case(name)) {
            out += name;
            out.push('+');
        }
    }
    out + &key
}

/// A combination the way people write it: "Super + Shift + Left".
pub fn pretty(combo: &str, modifier: &str) -> String {
    let word = |part: &str| match part.trim() {
        "Mod" | "mod" => modifier.to_string(),
        "Return" => "Enter".into(),
        "space" => "Space".into(),
        "comma" => ",".into(),
        "slash" => "/".into(),
        "period" => ".".into(),
        "Page_Up" => "Page Up".into(),
        "Page_Down" => "Page Down".into(),
        "Print" => "Print Screen".into(),
        one if one.chars().count() == 1 => one.to_uppercase(),
        other => other.strip_prefix("XF86").unwrap_or(other).to_string(),
    };
    combo.split('+').map(word).collect::<Vec<_>>().join(" + ")
}

/// Group, keys and description of everything worth listing, with the user's changes applied.
pub fn list(custom: &str, modifier: &str) -> Vec<(String, String, String)> {
    let mut rows: Vec<(String, String, String, String)> =
        DEFAULTS.iter().map(|(g, k, a, d)| (g.to_string(), k.to_string(), a.to_string(), d.to_string())).collect();
    for line in custom.lines().map(str::trim).filter(|l| !l.starts_with('#')) {
        let Some((combo, action)) = line.split_once('=').map(|(c, a)| (c.trim(), a.trim())) else { continue };
        rows.retain(|r| tidy(&r.1) != tidy(combo));
        if action == "none" {
            continue;
        }
        let known = DEFAULTS.iter().find(|d| d.2 == action && !d.3.is_empty()).map(|d| d.3.to_string());
        let what = known.unwrap_or_else(|| action.strip_prefix("spawn ").map_or(action.to_string(), |c| format!("Run {c}")));
        rows.push(("Your own".into(), combo.into(), action.into(), what));
    }
    rows.into_iter().filter(|r| !r.3.is_empty()).map(|(g, k, _, d)| (g, pretty(&k, modifier), d)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_follow_the_users_changes() {
        let rows = list("# hi\nshift+MOD+E = none\nMod+b = spawn firefox --new-window\nMod+q=lock", "Super");
        let find = |keys: &str| rows.iter().find(|r| r.1 == keys).map(|r| r.2.as_str());
        assert_eq!(find("Super + Shift + E"), None);
        assert_eq!(find("Super + B"), Some("Run firefox --new-window"));
        assert_eq!(find("Super + Q"), Some("Lock the screen"));
        assert_eq!(find("Super + Enter"), Some("Terminal"));
    }

    #[test]
    fn no_default_is_given_twice() {
        let mut combos: Vec<String> = DEFAULTS.iter().map(|d| tidy(d.1)).collect();
        combos.sort();
        let before = combos.len();
        combos.dedup();
        assert_eq!(combos.len(), before);
    }
}

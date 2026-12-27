//! Keyboard shortcuts: the defaults, changed by `~/.config/liten/keys`.

use liten_draw::{config::Config, shortcuts};
use smithay::input::keyboard::{xkb, Keysym, ModifiersState};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Side {
    Left,
    Right,
    Up,
    Down,
}

/// A workspace by number, or relative to this one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Space {
    At(usize),
    Next,
    Previous,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Terminal,
    Files,
    Settings,
    Lock,
    Close,
    Minimize,
    ToggleMaximize,
    ToggleFullscreen,
    Snap(Side),
    Centre,
    /// Take the window to the next display that way.
    Display(Side),
    Desktop,
    Tiling,
    Switch(bool),
    Overview,
    Quit,
    Screenshot,
    ScreenshotWindow,
    ScreenshotArea,
    Workspace(Space),
    Move(Space),
    Spawn(String),
    /// Things the shell does: open a panel, change the volume and so on.
    Shell(&'static str),
}

/// Shell actions that repeat while the key is held, and that work on the lock screen.
const KNOBS: &[&str] = &["volume-up", "volume-down", "brightness-up", "brightness-down"];
const MEDIA: &[&str] = &["mute", "mute-mic", "play", "next", "previous"];
const PANELS: &[&str] = &["launcher", "clipboard", "controls", "notifications", "help"];

impl Action {
    pub fn repeats(&self) -> bool {
        matches!(self, Self::Shell(name) if KNOBS.contains(name))
    }

    pub fn while_locked(&self) -> bool {
        matches!(self, Self::Shell(name) if KNOBS.contains(name) || MEDIA.contains(name))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Binding {
    ctrl: bool,
    alt: bool,
    shift: bool,
    logo: bool,
    key: Keysym,
    pub action: Action,
}

fn action(text: &str) -> Option<Action> {
    let (name, arg) = text.split_once(' ').unwrap_or((text, ""));
    let arg = arg.trim();
    let space = || match arg {
        "next" => Some(Space::Next),
        "previous" => Some(Space::Previous),
        n => n.parse::<usize>().ok().filter(|n| (1..=crate::desktop::WORKSPACES).contains(n)).map(|n| Space::At(n - 1)),
    };
    let side = || match arg {
        "left" => Some(Side::Left),
        "right" => Some(Side::Right),
        "up" => Some(Side::Up),
        "down" => Some(Side::Down),
        _ => None,
    };
    let shell = || KNOBS.iter().chain(MEDIA).chain(PANELS).find(|k| **k == name).map(|k| Action::Shell(k));
    Some(match name {
        "terminal" => Action::Terminal,
        "files" => Action::Files,
        "settings" => Action::Settings,
        "lock" => Action::Lock,
        "close" => Action::Close,
        "minimize" => Action::Minimize,
        "maximize" => Action::ToggleMaximize,
        "fullscreen" => Action::ToggleFullscreen,
        "snap" => Action::Snap(side()?),
        "display" => Action::Display(side()?),
        "centre" | "center" => Action::Centre,
        "desktop" => Action::Desktop,
        "tiling" => Action::Tiling,
        // "cycle" is what older keys files call it.
        "switch" | "cycle" => Action::Switch(true),
        "switch-back" => Action::Switch(false),
        "overview" => Action::Overview,
        "quit" => Action::Quit,
        "screenshot" => Action::Screenshot,
        "screenshot-window" => Action::ScreenshotWindow,
        "screenshot-area" => Action::ScreenshotArea,
        "workspace" => Action::Workspace(space()?),
        "move" => Action::Move(space()?),
        "spawn" if !arg.is_empty() => Action::Spawn(arg.into()),
        _ => return shell(),
    })
}

/// Applies each line on top of `bindings`. Bad lines are reported and skipped.
pub fn apply(bindings: &mut Vec<Binding>, text: &str, modifier: &str) {
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        let Some((combo, what)) = line.split_once('=') else {
            tracing::warn!(line, "ignored keybinding");
            continue;
        };
        let mut parts: Vec<&str> = combo.trim().split('+').map(str::trim).collect();
        let key = xkb::keysym_from_name(parts.pop().unwrap_or(""), xkb::KEYSYM_CASE_INSENSITIVE);
        for part in &mut parts {
            if part.eq_ignore_ascii_case("mod") {
                *part = modifier;
            }
        }
        let has = |name: &str| parts.iter().any(|p| p.eq_ignore_ascii_case(name));
        let (ctrl, alt, shift, logo) = (has("ctrl"), has("alt"), has("shift"), has("super"));
        let what = what.trim();
        let parsed = action(what);
        if key.raw() == 0 || (parsed.is_none() && what != "none") {
            tracing::warn!(line, "ignored keybinding");
            continue;
        }
        bindings.retain(|b| (b.ctrl, b.alt, b.shift, b.logo, b.key) != (ctrl, alt, shift, logo, key));
        if let Some(action) = parsed {
            bindings.push(Binding { ctrl, alt, shift, logo, key, action });
        }
    }
}

pub fn load(config: &Config, real_session: bool) -> Vec<Binding> {
    let modifier = shortcuts::modifier(config, real_session);
    let mut bindings = Vec::new();
    apply(&mut bindings, &shortcuts::defaults(), modifier);
    apply(&mut bindings, &shortcuts::custom(), modifier);
    bindings
}

pub fn lookup(bindings: &[Binding], mods: &ModifiersState, key: Keysym) -> Option<Action> {
    bindings
        .iter()
        .find(|b| (b.ctrl, b.alt, b.shift, b.logo, b.key) == (mods.ctrl, mods.alt, mods.shift, mods.logo, key))
        .map(|b| b.action.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sym(name: &str) -> Keysym {
        xkb::keysym_from_name(name, xkb::KEYSYM_NO_FLAGS)
    }

    #[test]
    fn user_lines_override_and_unbind() {
        let mut b = Vec::new();
        apply(&mut b, &shortcuts::defaults(), "Alt");
        let count = b.len();
        apply(&mut b, "Mod+q = spawn foo --bar\nalt+m = none\nnonsense", "Alt");
        assert_eq!(b.len(), count - 1);
        let mods = ModifiersState { alt: true, ..Default::default() };
        assert_eq!(lookup(&b, &mods, sym("q")), Some(Action::Spawn("foo --bar".into())));
        assert_eq!(lookup(&b, &mods, sym("m")), None);
    }

    #[test]
    fn every_default_is_understood() {
        for (_, combo, what, _) in shortcuts::DEFAULTS {
            assert!(action(what).is_some(), "{what}");
            assert_ne!(sym(combo.rsplit('+').next().unwrap()).raw(), 0, "{combo}");
        }
    }
}

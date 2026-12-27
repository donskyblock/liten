//! What the launcher finds: programs, windows, files, settings, commands and sums.

use std::path::PathBuf;

use liten_draw::{calc, config};

use crate::{
    apps,
    model::{Act, Kind, Model, Power, POWER},
};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Pic {
    /// Index into the list of programs.
    App(usize),
    Icon(&'static str),
}

#[derive(Clone, Debug)]
pub struct Row {
    pub label: String,
    pub detail: String,
    pub pic: Pic,
    pub act: Act,
}

pub const COLUMNS: usize = 6;

const SETTINGS: &[(&str, &str, &str)] = &[
    ("Appearance", "palette", "theme dark light colour accent wallpaper background night animations"),
    ("Displays", "displays", "monitor screen resolution refresh rate scale rotation hdr brightness adaptive sync"),
    ("Desktop", "desktop", "top bar clock 12h 24h seconds widgets monitor"),
    ("Dock", "dock", "icon size magnification hide background transparent clear"),
    ("Windows", "windows", "title bar buttons snap tiling gaps focus"),
    ("Keyboard", "keyboard", "layout language repeat"),
    ("Mouse & touchpad", "mouse", "pointer speed natural scroll tap click"),
    ("Lock & sleep", "lock", "lock screen sleep timer idle lid caffeine profile picture avatar face wallpaper engine password"),
    ("Privacy", "eye-off", "clipboard history do not disturb quiet notifications"),
    ("Apps", "grid", "terminal editor text size"),
    ("Shortcuts", "bolt", "keys keyboard hotkeys"),
    ("About", "info", "version system computer"),
];

/// How well `name` answers `query`, both lower case. Higher is better.
pub fn score(name: &str, query: &str) -> Option<u32> {
    let starts = |c: char| c == ' ' || c == '-' || c == '_' || c == '.' || c == '/' || c == '(';
    if name == query {
        return Some(100);
    }
    if name.starts_with(query) {
        return Some(90);
    }
    if name.match_indices(query).any(|(i, _)| name[..i].ends_with(starts)) {
        return Some(75);
    }
    let words = || name.split(starts).filter(|w| !w.is_empty());
    let initials: String = words().filter_map(|w| w.chars().next()).collect();
    if query.chars().count() > 1 && initials.starts_with(query) {
        return Some(65);
    }
    // "visual code" finds "Visual Studio Code".
    if query.contains(' ') && query.split_whitespace().all(|q| words().any(|w| w.starts_with(q))) {
        return Some(60);
    }
    if name.contains(query) {
        return Some(50);
    }
    // Letters in order, starting with the first, for hurried typing.
    let mut rest = name.chars();
    let close = query.chars().count() > 2 && name.chars().next() == query.chars().next() && name.len() < query.len() * 4;
    (close && query.chars().all(|q| rest.any(|c| c == q))).then_some(20)
}

/// Files and folders a level or two down, which is where people keep what they look for.
pub fn files() -> Vec<PathBuf> {
    let home = config::home();
    let list = |dir: &PathBuf| -> Vec<PathBuf> {
        let entries = std::fs::read_dir(dir).into_iter().flatten().flatten();
        entries.filter(|e| !e.file_name().to_string_lossy().starts_with('.')).map(|e| e.path()).take(400).collect()
    };
    let mut out = list(&home);
    for name in ["Desktop", "Documents", "Downloads", "Pictures", "Music", "Videos"] {
        out.extend(list(&home.join(name)));
    }
    out
}

/// Every program, for when nothing has been typed. The first line is what is used most, once
/// there is enough to fill it.
fn everything(m: &Model) -> Vec<Row> {
    let row = |i: usize| Row { label: m.apps[i].name.clone(), detail: String::new(), pic: Pic::App(i), act: Act::Start(m.apps[i].id.clone()) };
    let all: Vec<usize> = (0..m.apps.len()).filter(|&i| !m.apps[i].folder && !m.apps[i].hidden).collect();
    let mut often: Vec<(u32, usize)> = all.iter().filter_map(|&i| Some((*m.uses.get(&m.apps[i].id)?, i))).collect();
    often.sort_by_key(|&(n, i)| (std::cmp::Reverse(n), i));
    let often = often.into_iter().map(|(_, i)| i).take(COLUMNS);
    let often: Vec<usize> = if often.len() == COLUMNS { often.collect() } else { Vec::new() };
    often.into_iter().chain(all).map(row).collect()
}

/// Whether the grid starts with a line of often used programs.
pub fn has_often(rows: &[Row]) -> bool {
    rows.len() > COLUMNS && rows[COLUMNS..].iter().any(|r| r.act == rows[0].act)
}

fn quote(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            b' ' => "+".into(),
            b => format!("%{b:02X}"),
        })
        .collect()
}

pub fn search(m: &Model, typed: &str) -> Vec<Row> {
    let typed = typed.trim();
    if typed.is_empty() {
        return everything(m);
    }
    let query = typed.to_lowercase();
    let mut found: Vec<(u32, Row)> = Vec::new();
    let icon = |name, label: String, detail: String, act| Row { label, detail, pic: Pic::Icon(name), act };

    for (i, app) in m.apps.iter().enumerate().filter(|(_, a)| !a.hidden) {
        let name = score(&app.name.to_lowercase(), &query);
        let kind = || score(&app.kind.to_lowercase(), &query).filter(|s| *s >= 60).map(|s| s / 2);
        let words = || app.words.to_lowercase().split_whitespace().any(|w| w.starts_with(&query)).then_some(30);
        if let Some(best) = name.or_else(kind).or_else(words) {
            let often = m.uses.get(&app.id).copied().unwrap_or(0).min(12);
            // Between two programs that fit equally well, ours comes first.
            let ours = if app.id.starts_with("liten-") { 4 } else { 0 };
            let detail = if app.folder { "Folder".into() } else { app.kind.clone() };
            found.push((best + 5 + often + ours, Row { label: app.name.clone(), detail, pic: Pic::App(i), act: Act::Start(app.id.clone()) }));
        }
        for (n, (label, _)) in app.actions.iter().enumerate() {
            if score(&label.to_lowercase(), &query).is_some_and(|s| s >= 60) {
                found.push((45, Row { label: label.clone(), detail: app.name.clone(), pic: Pic::App(i), act: Act::StartAction(app.id.clone(), n) }));
            }
        }
    }
    for w in &m.windows {
        if let Some(s) = score(&w.title.to_lowercase(), &query).filter(|s| *s >= 50) {
            let pic = m.apps.iter().position(|a| a.matches(&w.app_id)).map_or(Pic::Icon("window"), Pic::App);
            found.push((s.min(80), Row { label: w.title.clone(), detail: format!("Open on workspace {}", w.workspace), pic, act: Act::Focus(w.id) }));
        }
    }
    for (name, picture, words) in SETTINGS {
        let best = score(&name.to_lowercase(), &query).filter(|s| *s >= 60).map(|s| s - 20);
        let other = || (query.len() > 2 && words.split(' ').any(|w| w.starts_with(&query))).then_some(40);
        if let Some(s) = best.or_else(other) {
            found.push((s, icon(picture, (*name).into(), "Settings".into(), Act::Settings(name))));
        }
    }
    let power = POWER.iter().map(|(p, picture, name)| {
        let act = if matches!(p, Power::Lock) { Act::Lock } else { Act::Ask(*p) };
        (*picture, *name, match p {
            Power::Off => "shutdown shut down",
            Power::Restart => "reboot",
            Power::Sleep => "suspend",
            Power::LogOut => "exit quit",
            Power::Lock => "",
        }, act)
    });
    let others = [
        ("camera", "Take a screenshot", "capture print screen", Act::Screenshot("")),
        ("camera", "Take a picture of part of the screen", "screenshot area region", Act::Screenshot("area")),
        ("paste", "Clipboard history", "copied paste", Act::Open(Kind::Clipboard)),
        ("keyboard", "Keyboard shortcuts", "keys help", Act::Open(Kind::Help)),
        ("moon", "Dark mode", "light theme", Act::Dark),
        ("sun", "Night light", "warm blue", Act::NightLight),
        ("bell-off", "Do not disturb", "quiet notifications", Act::Quiet),
        ("tiling", "Tiling", "tile windows", Act::Tiling),
    ];
    let caffeine = m.may_sleep().then_some(("cup", "Caffeine", "stay awake sleep timer idle coffee", Act::Caffeine));
    for (picture, name, words, act) in power.chain(others).chain(caffeine) {
        let best = score(&name.to_lowercase(), &query).filter(|s| *s >= 60).map(|s| s - 25);
        let other = || (query.len() > 2 && words.split(' ').any(|w| w.starts_with(&query))).then_some(25);
        if let Some(s) = best.or_else(other) {
            let detail = match act {
                Act::Dark | Act::NightLight | Act::Quiet | Act::Tiling | Act::Caffeine => "Turn on or off",
                _ => "Command",
            };
            found.push((s, icon(picture, name.into(), detail.into(), act)));
        }
    }
    if query.chars().count() > 1 {
        for path in &m.files {
            let Some(name) = path.file_name().map(|n| n.to_string_lossy()) else { continue };
            if let Some(s) = score(&name.to_lowercase(), &query).filter(|s| *s >= 50) {
                let place = path.parent().and_then(|p| p.strip_prefix(config::home()).ok()).map_or(String::new(), |p| p.display().to_string());
                let place = if place.is_empty() { "Home".into() } else { place };
                let picture = if path.is_dir() { "folder" } else { "file" };
                found.push((s / 2 + 5, icon(picture, name.into_owned(), place, Act::Show(path.clone()))));
            }
        }
    }
    found.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.label.len().cmp(&b.1.label.len())));
    found.truncate(24);
    let mut rows: Vec<Row> = found.into_iter().map(|f| f.1).collect();

    // A lone number is not a sum.
    let sum = typed.trim_start_matches('=');
    if typed.starts_with('=') || sum.parse::<f64>().is_err() && sum.contains(|c: char| c.is_ascii_digit()) {
        if let Some(value) = calc::evaluate(sum, 0.0, true).filter(|v| v.is_finite()) {
            let text = calc::format(value);
            rows.insert(0, icon("calculator", format!("= {}", calc::grouped(value)), "Enter copies the result".into(), Act::Copy(text)));
        }
    }
    let command = typed.strip_prefix('>').map(str::trim);
    let program = command.unwrap_or(typed).split_whitespace().next().unwrap_or("");
    if !program.is_empty() && (command.is_some() || apps::on_path(program)) {
        let text = command.unwrap_or(typed).to_string();
        let row = icon("terminal", format!("Run {text}"), "In a terminal".into(), Act::Terminal(text));
        rows.insert(if command.is_some() { 0 } else { rows.len() }, row);
    }
    if command.is_none() {
        rows.push(icon("globe", format!("Search the web for {typed}"), "Opens your browser".into(), Act::Web(format!("https://duckduckgo.com/?q={}", quote(typed)))));
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn better_matches_come_first() {
        let order = ["code", "code writer", "visual studio code", "decoder"];
        let scores: Vec<u32> = order.iter().map(|n| score(n, "code").unwrap()).collect();
        assert!(scores.windows(2).all(|w| w[0] > w[1]), "{scores:?}");
        assert_eq!(score("visual studio code", "vsc"), Some(65));
        assert_eq!(score("visual studio code", "visual code"), Some(60));
        assert!(score("firefox", "ffx").is_some());
        assert_eq!(score("files", "zzz"), None);
    }

    #[test]
    fn sums_and_commands_are_offered() {
        let mut m = Model::new(config::Config::default());
        m.files = vec!["/home/x/Documents/budget 2024.ods".into()];
        let rows = search(&m, "12*(3+4)");
        assert_eq!(rows[0].act, Act::Copy("84".into()));
        assert!(!matches!(search(&m, "42")[0].act, Act::Copy(_)));
        assert_eq!(search(&m, "budg")[0].act, Act::Show(m.files[0].clone()));
        assert_eq!(search(&m, ">ls -l")[0].act, Act::Terminal("ls -l".into()));
        assert_eq!(search(&m, "shut")[0].act, Act::Ask(Power::Off));
        assert!(matches!(search(&m, "a&b c").last().unwrap().act, Act::Web(ref u) if u.ends_with("a%26b+c")));
    }
}

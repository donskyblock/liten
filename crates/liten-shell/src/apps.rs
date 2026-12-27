//! Installed programs and their icons, from .desktop files.

use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::SystemTime,
};

use liten_draw::config;
use resvg::{tiny_skia::Pixmap, usvg};

#[derive(Clone, Default)]
pub struct App {
    pub id: String,
    pub name: String,
    /// What it is, such as "Web Browser".
    pub kind: String,
    /// Other words to find it by.
    pub words: String,
    pub command: Vec<String>,
    /// Extra things it can start with, such as a private window.
    pub actions: Vec<(String, Vec<String>)>,
    pub icon: Option<Pixmap>,
    /// What its windows call themselves, when that is not the file name.
    class: String,
    dir: String,
    terminal: bool,
    /// Folder shortcuts live in the dock only and always open a new window.
    pub folder: bool,
    /// Has a name and an icon but is nothing to start by hand.
    pub hidden: bool,
}

fn svg(bytes: &[u8]) -> Option<Pixmap> {
    let tree = usvg::Tree::from_data(bytes, &usvg::Options::default()).ok()?;
    let mut out = Pixmap::new(128, 128)?;
    let scale = 128.0 / tree.size().width().max(tree.size().height());
    resvg::render(&tree, resvg::tiny_skia::Transform::from_scale(scale, scale), &mut out.as_mut());
    Some(out)
}

/// Liten's own programs and folder shortcuts, which need no installation.
fn built_in() -> Vec<App> {
    let beside = |name: &str| config::sibling(name).display().to_string();
    let app = |id: &str, name: &str, kind: &str, words: &str, command: Vec<String>, icon: &[u8], folder| App {
        id: id.into(),
        name: name.into(),
        kind: kind.into(),
        words: words.into(),
        command,
        icon: svg(icon),
        folder,
        ..App::default()
    };
    macro_rules! art {
        ($name:literal) => {
            include_bytes!(concat!("../../../assets/", $name, ".svg"))
        };
    }
    let own = |id: &str, name: &str, kind: &str, words: &str, icon: &[u8]| app(id, name, kind, words, vec![beside(id)], icon, false);
    let files = |path: PathBuf| vec![beside("liten-files"), path.display().to_string()];
    vec![
        own("liten-files", "Files", "File manager", "folders documents explorer finder", art!("files")),
        own("liten-term", "Terminal", "Terminal", "shell console command prompt", art!("terminal")),
        own("liten-settings", "Settings", "Preferences", "options control panel wallpaper theme", art!("settings")),
        own("liten-edit", "Editor", "Text editor", "notepad code write", art!("editor")),
        own("liten-view", "Image Viewer", "Pictures", "photos gallery", art!("viewer")),
        own("liten-calc", "Calculator", "Calculator", "maths sums", art!("calc")),
        App { hidden: true, ..own("liten-share", "Share your screen", "", "", art!("share")) },
        app("liten-downloads", "Downloads", "", "", files(config::home().join("Downloads")), art!("downloads"), true),
        app("liten-trash", "Trash", "", "", files(config::data_home().join("Trash/files")), art!("trash"), true),
    ]
}

impl App {
    /// Whether a window's app id belongs to this entry. Some programs use their binary name.
    pub fn matches(&self, app_id: &str) -> bool {
        let binary = self.command.first().and_then(|c| c.rsplit('/').next()).unwrap_or_default();
        !self.folder && !app_id.is_empty() && [self.id.as_str(), self.class.as_str(), binary].iter().any(|n| n.eq_ignore_ascii_case(app_id))
    }

    pub fn start(&self) {
        self.start_with(&self.command);
    }

    pub fn start_with(&self, command: &[String]) {
        let Some(program) = command.first() else { return };
        let mut run = if self.terminal {
            let mut term = Command::new(config::sibling("liten-term"));
            term.arg("-e").arg(program);
            term
        } else {
            Command::new(program)
        };
        // Our stdout is the channel to the compositor, so programs must not inherit it.
        run.args(&command[1..]).stdout(Stdio::null());
        let dir = if self.dir.is_empty() { config::home() } else { PathBuf::from(&self.dir) };
        if dir.is_dir() {
            run.current_dir(dir);
        }
        if let Err(err) = liten_win::spawn(&mut run) {
            eprintln!("liten-shell: cannot start {}: {err}", self.name);
        }
    }
}

fn data_dirs() -> Vec<PathBuf> {
    let user = config::data_home();
    let mut dirs = vec![user.clone(), user.join("flatpak/exports/share"), "/var/lib/flatpak/exports/share".into()];
    let system = std::env::var("XDG_DATA_DIRS").ok().filter(|v| !v.is_empty()).unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    for dir in system.split(':').map(PathBuf::from) {
        if !dirs.contains(&dir) {
            dirs.push(dir);
        }
    }
    dirs
}

/// Splits a command the way the desktop entry format asks: quotes group, backslashes escape.
/// Field codes such as %U are placeholders for files, and we start programs without any.
fn split_command(text: &str) -> Vec<String> {
    let (mut out, mut word, mut quoted, mut any) = (Vec::new(), String::new(), false, false);
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                quoted = !quoted;
                any = true;
            }
            '\\' => word.extend(chars.next()),
            '%' => {
                if chars.next() == Some('%') {
                    word.push('%');
                }
            }
            c if c.is_whitespace() && !quoted => {
                if any || !word.is_empty() {
                    out.push(std::mem::take(&mut word));
                }
                any = false;
            }
            c => word.push(c),
        }
    }
    if any || !word.is_empty() {
        out.push(word);
    }
    out
}

/// The spellings of a translated key to try, best first: "Name[pt_BR]", "Name[pt]", "Name".
fn languages() -> Vec<String> {
    let set = ["LC_ALL", "LC_MESSAGES", "LANG"].iter().filter_map(|v| std::env::var(v).ok()).find(|v| !v.is_empty()).unwrap_or_default();
    let full = set.split(['.', '@']).next().unwrap_or("").to_string();
    let short = full.split('_').next().unwrap_or("").to_string();
    [full, short].into_iter().filter(|l| !l.is_empty() && l != "C" && l != "POSIX").collect()
}

struct Entry {
    app: App,
    icon: String,
}

/// `None` for entries that should not be listed.
fn parse(text: &str, languages: &[String]) -> Option<Entry> {
    let mut groups: HashMap<&str, HashMap<&str, &str>> = HashMap::new();
    let mut group = "";
    for line in text.lines().map(str::trim) {
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            group = name;
        } else if let Some((k, v)) = line.split_once('=').filter(|_| !line.starts_with('#')) {
            groups.entry(group).or_default().insert(k.trim(), v.trim());
        }
    }
    let main = groups.get("Desktop Entry")?;
    let get = |group: &HashMap<&str, &str>, key: &str| {
        let translated = languages.iter().find_map(|l| group.get(format!("{key}[{l}]").as_str()));
        translated.or_else(|| group.get(key)).unwrap_or(&"").to_string()
    };
    let yes = |key: &str| main.get(key) == Some(&"true");
    let lists_us = |key: &str| main.get(key).map(|v| v.split(';').any(|d| d == "Liten"));
    if yes("NoDisplay") || yes("Hidden") || main.get("Type") != Some(&"Application") || lists_us("OnlyShowIn") == Some(false) || lists_us("NotShowIn") == Some(true) {
        return None;
    }
    if main.get("TryExec").is_some_and(|p| !p.is_empty() && !on_path(p)) {
        return None;
    }
    let command = split_command(main.get("Exec")?);
    let name = get(main, "Name");
    if command.is_empty() || name.is_empty() {
        return None;
    }
    let actions = main.get("Actions").unwrap_or(&"").split(';').filter(|a| !a.is_empty()).filter_map(|a| {
        let group = groups.get(format!("Desktop Action {a}").as_str())?;
        let command = split_command(group.get("Exec")?);
        (!command.is_empty()).then(|| (get(group, "Name"), command))
    });
    let app = App {
        kind: get(main, "GenericName"),
        words: format!("{} {}", get(main, "Keywords").replace(';', " "), get(main, "Comment")),
        actions: actions.collect(),
        class: get(main, "StartupWMClass"),
        dir: get(main, "Path"),
        terminal: yes("Terminal"),
        name,
        command,
        ..App::default()
    };
    Some(Entry { app, icon: get(main, "Icon") })
}

/// Whether a program can be run by this name.
pub fn on_path(program: &str) -> bool {
    use std::os::unix::fs::PermissionsExt;
    let runs = |p: &Path| p.metadata().is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0);
    if program.contains('/') {
        return runs(Path::new(program));
    }
    std::env::var_os("PATH").is_some_and(|path| std::env::split_paths(&path).any(|dir| runs(&dir.join(program))))
}

/// Icon files by name, the best one for each. Listing the folders once is much faster than
/// trying every possible path for every program.
struct Icons(HashMap<String, (u32, PathBuf)>);

impl Icons {
    fn find() -> Self {
        let mut found: HashMap<String, (u32, PathBuf)> = HashMap::new();
        let mut add = |dir: PathBuf, worth: u32| {
            for path in fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()) {
                let (Some(name), Some(kind)) = (path.file_stem().and_then(|n| n.to_str()), path.extension().and_then(|e| e.to_str())) else {
                    continue;
                };
                let worth = worth + u32::from(kind == "svg") * 10;
                if matches!(kind, "svg" | "png") && found.get(name).is_none_or(|(w, _)| *w < worth) {
                    found.insert(name.to_string(), (worth, path));
                }
            }
        };
        let sizes = [("48x48", 1), ("64x64", 2), ("96x96", 3), ("512x512", 4), ("128x128", 5), ("256x256", 6), ("scalable", 7)];
        for (d, dir) in data_dirs().into_iter().enumerate() {
            for (t, theme) in ["breeze", "Adwaita", "hicolor"].iter().enumerate() {
                for (size, worth) in sizes {
                    let base = 1000 * t as u32 + 100 * (9 - d.min(9)) as u32 / 10 + worth * 20;
                    add(dir.join(format!("icons/{theme}/{size}/apps")), base);
                    add(dir.join(format!("icons/{theme}/{size}/status")), base);
                }
            }
            add(dir.join("pixmaps"), 0);
        }
        Self(found)
    }

    fn load(&self, name: &str) -> Option<Pixmap> {
        let path = if name.starts_with('/') { PathBuf::from(name) } else { self.0.get(name.trim_end_matches(".png").trim_end_matches(".svg"))?.1.clone() };
        open_icon(&path)
    }
}

pub fn open_icon(path: &Path) -> Option<Pixmap> {
    if path.extension().is_some_and(|e| e == "svg") {
        return svg(&fs::read(path).ok()?);
    }
    liten_draw::wallpaper::load_image(path, 128)
}

/// One icon by name, for notifications and the tray.
pub fn load_icon(name: &str) -> Option<Pixmap> {
    if name.is_empty() {
        return None;
    }
    let name = name.strip_prefix("file://").unwrap_or(name);
    thread_local!(static ICONS: std::cell::OnceCell<Icons> = const { std::cell::OnceCell::new() });
    ICONS.with(|icons| icons.get_or_init(Icons::find).load(name))
}

/// What kind of program a desktop entry says it is, such as "Network;InstantMessaging;".
pub fn categories(id: &str) -> String {
    let text = data_dirs().iter().find_map(|d| fs::read_to_string(d.join("applications").join(format!("{id}.desktop"))).ok()).unwrap_or_default();
    text.lines().find_map(|l| l.strip_prefix("Categories=")).unwrap_or("").to_string()
}

/// Changes when programs are installed or removed.
pub fn stamp() -> Vec<Option<SystemTime>> {
    data_dirs().iter().map(|d| fs::metadata(d.join("applications")).and_then(|m| m.modified()).ok()).collect()
}

pub fn load() -> Vec<App> {
    let (icons, languages) = (Icons::find(), languages());
    let mut found: HashMap<String, Option<App>> = HashMap::new();
    for dir in data_dirs() {
        let mut pending = vec![dir.join("applications")];
        let root = pending[0].clone();
        while let Some(dir) = pending.pop() {
            for path in fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()) {
                if path.is_dir() {
                    pending.push(path);
                    continue;
                }
                // Folders become part of the name: kde/foo.desktop is "kde-foo".
                let Some(id) = path.strip_prefix(&root).ok().and_then(|p| p.to_str()?.strip_suffix(".desktop")).map(|n| n.replace('/', "-")) else {
                    continue;
                };
                // Earlier directories win, so the user's own entries beat the system's.
                if found.contains_key(&id) || id.starts_with("liten-") {
                    continue;
                }
                let entry = fs::read_to_string(&path).ok().and_then(|t| parse(&t, &languages));
                let app = entry.map(|e| App { id: id.clone(), icon: icons.load(&e.icon), ..e.app });
                found.insert(id, app);
            }
        }
    }
    let mut apps: Vec<App> = found.into_values().flatten().chain(built_in()).collect();
    apps.sort_by_key(|a| a.name.to_lowercase());
    apps
}

fn dock_file() -> PathBuf {
    config::dir().join("dock")
}

/// What is pinned to the dock, one desktop id per line in `~/.config/liten/dock`.
pub fn pinned() -> Vec<String> {
    let custom = fs::read_to_string(dock_file());
    let defaults = "liten-files\nliten-term\norg.mozilla.firefox\nfirefox\nliten-edit\nliten-calc\nliten-settings\ncode\ndiscord\nsteam";
    custom.as_deref().unwrap_or(defaults).lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).map(String::from).collect()
}

pub fn pin(ids: &[String]) {
    if let Err(err) = config::write_atomic(&dock_file(), &(ids.join("\n") + "\n")) {
        eprintln!("liten-shell: cannot save the dock: {err}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_desktop_entries() {
        let text = "[Desktop Entry]\nType=Application\nName=Foot\nName[de]=Fuß\nExec=foot --title \"a b\" %U\nIcon=foot\nActions=x;\n[Desktop Action x]\nName=Other\nExec=foot -x\n";
        let entry = parse(text, &[]).unwrap();
        assert_eq!((entry.app.name.as_str(), entry.icon.as_str()), ("Foot", "foot"));
        assert_eq!(entry.app.command, ["foot", "--title", "a b"]);
        assert_eq!(entry.app.actions, [("Other".to_string(), vec!["foot".to_string(), "-x".to_string()])]);
        assert_eq!(parse(text, &["de".into()]).unwrap().app.name, "Fuß");
        let hidden = |extra: &str| parse(&format!("[Desktop Entry]\nType=Application\nName=X\nExec=x\n{extra}"), &[]).is_none();
        assert!(!hidden(""));
        assert!(hidden("NoDisplay=true") && hidden("OnlyShowIn=GNOME;") && hidden("TryExec=/no/such/file"));
    }

    #[test]
    fn splits_commands() {
        assert_eq!(split_command(r#"env A=1 "/opt/My App/run" --rate=100%% %f"#), ["env", "A=1", "/opt/My App/run", "--rate=100%"]);
    }
}

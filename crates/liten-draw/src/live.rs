//! Wallpapers that move. Another program draws them, usually WallpaperEngine-Linux
//! (<https://github.com/donskyblock/WallpaperEngine-Linux>), and the compositor puts them where
//! our own would be. It also leaves a still of each in a folder that only this user can read, so
//! that everything else can treat them like any other picture.

use std::{
    ffi::{OsStr, OsString},
    os::unix::fs::{DirBuilderExt, PermissionsExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::OnceLock,
    time::SystemTime,
};

use serde_json::Value;
use tiny_skia::Pixmap;

use crate::config;

/// What it takes to show one.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Image,
    Video,
    /// Made in WallpaperEngine-Linux itself.
    Native,
    /// A scene or a web page from the Steam Workshop, which needs linux-wallpaperengine.
    Scene,
}

impl Kind {
    /// What the program that shows them calls it.
    pub fn name(self) -> &'static str {
        match self {
            Self::Image => "image",
            Self::Video => "video",
            Self::Native => "native",
            Self::Scene => "scene",
        }
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct Live {
    /// A file, or the folder of a scene.
    pub path: PathBuf,
    pub kind: Kind,
    pub title: String,
    pub preview: Option<PathBuf>,
}

const VIDEOS: [&str; 6] = ["mp4", "webm", "mkv", "avi", "mov", "m4v"];

fn has_ending(path: &Path, endings: &[&str]) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| endings.iter().any(|x| e.eq_ignore_ascii_case(x)))
}

pub fn is_video(path: &Path) -> bool {
    has_ending(path, &VIDEOS)
}

fn is_image(path: &Path) -> bool {
    crate::wallpaper::is_picture(path) || has_ending(path, &["avif"])
}

fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

/// The first file of a kind in a folder, by name.
fn first(folder: &Path, fits: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(folder).ok()?.flatten().map(|e| e.path()).filter(|p| p.is_file() && fits(p)).collect();
    files.sort();
    files.into_iter().next()
}

impl Live {
    /// Looks at a file or at the folder of a project, by the same rules as WallpaperEngine-Linux.
    pub fn open(path: &Path) -> Option<Self> {
        let name = |p: &Path| p.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        if path.is_file() {
            if path.file_name()? == "wallpaper.json" {
                return Self::open(path.parent()?);
            }
            let kind = if is_video(path) { Kind::Video } else if is_image(path) { Kind::Image } else { return None };
            let preview = Some(path.to_path_buf()).filter(|_| kind == Kind::Image);
            return Some(Self { path: path.into(), kind, title: name(path), preview });
        }
        let titled = |json: &Value| json["title"].as_str().map(str::trim).filter(|t| !t.is_empty()).map(String::from);
        let own = path.join("wallpaper.json");
        if own.is_file() {
            let json = read_json(&own).filter(|j| j["format"] == "wpe-native")?;
            let picture = first(path, is_image);
            return Some(Self { path: own, kind: Kind::Native, title: titled(&json).unwrap_or_else(|| "Untitled".into()), preview: picture });
        }
        let project = read_json(&path.join("project.json"))?;
        let file = |key: &str| project[key].as_str().filter(|f| !f.is_empty()).map(|f| path.join(f)).filter(|p| p.is_file());
        let declared = project["type"].as_str().unwrap_or("").to_lowercase();
        let main = file("file");
        let video = || main.clone().filter(|p| is_video(p)).or_else(|| first(path, is_video));
        let (kind, shown) = match declared.as_str() {
            _ if path.join("scene.pkg").is_file() => (Kind::Scene, path.to_path_buf()),
            "web" => (Kind::Scene, path.to_path_buf()),
            // Some that call themselves scenes hold nothing but a video.
            _ => match video() {
                Some(video) => (Kind::Video, video),
                None if declared == "scene" || path.join("index.html").is_file() => (Kind::Scene, path.to_path_buf()),
                None => (Kind::Image, main.filter(|p| is_image(p))?),
            },
        };
        let usual = ["preview.jpg", "preview.png", "preview.gif", "preview.webp"].map(|f| path.join(f));
        let preview = file("preview").into_iter().chain(usual).find(|p| p.is_file()).or_else(|| (kind == Kind::Image).then(|| shown.clone()));
        Some(Self { path: shown, kind, title: titled(&project).unwrap_or_else(|| name(path)), preview })
    }

    /// The program that can show it, with everything it needs to know. Nothing if it is missing.
    pub fn player(&self, port: &str) -> Option<Command> {
        if self.kind != Kind::Scene {
            let mut command = Command::new(host()?);
            command.args(["--output", port, "--kind", self.kind.name(), "--path"]).arg(&self.path);
            command.args(["--placement", "layer-shell", "--volume", "0"]);
            return Some(command);
        }
        let mut command = Command::new(scene_player()?);
        if let Some(assets) = assets() {
            command.arg("--assets-dir").arg(assets);
        }
        command.args(["--silent", "--fps", "30", "--no-fullscreen-pause", "--disable-mouse", "--screen-root", port, "--scaling", "fill", "--bg"]).arg(&self.path);
        // It reads numbers the way the language settings write them.
        command.env("LC_ALL", "C");
        Some(command)
    }

    pub fn playable(&self) -> bool {
        self.player("").is_some()
    }
}

// Programs

fn find(name: &str, more: &[PathBuf]) -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let usual = [config::home().join(".local/bin"), "/usr/local/bin".into(), "/usr/bin".into()];
    std::env::split_paths(&path).chain(usual).chain(more.iter().cloned()).map(|d| d.join(name)).find(|p| p.is_file())
}

/// WallpaperEngine-Linux: the app itself, or the part of it that is asked to do things.
pub fn app(name: &str) -> Option<PathBuf> {
    find(name, &[])
}

/// The part of WallpaperEngine-Linux that shows one wallpaper on one display.
fn host() -> Option<PathBuf> {
    find("wpe-wallpaper-host", &["/usr/local/libexec".into(), "/usr/libexec".into(), "/usr/lib/wpe-linux".into(), config::home().join(".local/libexec")])
}

/// For scenes and web pages. `LITEN_ENGINE` is for tests.
fn scene_player() -> Option<PathBuf> {
    const NAME: &str = "linux-wallpaperengine";
    match std::env::var_os("LITEN_ENGINE").map(PathBuf::from) {
        Some(own) => Some(own).filter(|p| p.is_file()),
        None => find(NAME, &[Path::new("/opt").join(NAME)]),
    }
}

/// What scenes share, which comes with Wallpaper Engine itself.
fn assets() -> Option<PathBuf> {
    let own = config::data_home().join("wpe-linux/wallpaper_engine/assets");
    let steam = steam_folders().into_iter().map(|l| l.join("steamapps/common/wallpaper_engine/assets"));
    std::iter::once(own).chain(steam).find(|d| d.is_dir())
}

// Which ones there are

fn steam_folders() -> Vec<PathBuf> {
    let home = config::home();
    let roots = [config::data_home().join("Steam"), home.join(".local/share/Steam"), home.join(".steam/steam"), home.join(".var/app/com.valvesoftware.Steam/.local/share/Steam")];
    let mut folders: Vec<PathBuf> = Vec::new();
    for root in roots {
        let list = std::fs::read_to_string(root.join("steamapps/libraryfolders.vdf")).unwrap_or_default();
        for library in std::iter::once(root).chain(steam_libraries(&list)) {
            // The same one is often reachable in several ways.
            if let Some(library) = library.canonicalize().ok().filter(|l| !folders.contains(l)) {
                folders.push(library);
            }
        }
    }
    folders
}

/// The folders in Steam's list of libraries: lines such as `"path"  "/mnt/games"`.
fn steam_libraries(list: &str) -> Vec<PathBuf> {
    let line = |l: &str| {
        let mut parts = l.split('"').skip(1).step_by(2);
        (parts.next()? == "path").then(|| parts.next())?.map(|p| PathBuf::from(p.replace("\\\\", "\\")))
    };
    list.lines().filter_map(line).collect()
}

/// Where WallpaperEngine-Linux keeps what it has, if it has been used at all.
fn downloads() -> Option<PathBuf> {
    let settings = read_json(&config::dir().with_file_name("wpe-linux").join("settings.json"));
    let chosen = settings.as_ref().and_then(|s| s["download_dir"].as_str()).filter(|d| !d.is_empty()).map(PathBuf::from);
    chosen.or_else(|| Some(config::data_home().join("wpe-linux/wallpapers"))).filter(|d| d.is_dir())
}

/// Everything in the library of WallpaperEngine-Linux and in Steam's, by title.
pub fn library() -> Vec<Live> {
    const WORKSHOP: &str = "steamapps/workshop/content/431960";
    let own = downloads();
    let mut folders = Vec::new();
    if let Some(own) = &own {
        folders.extend([own.join(WORKSHOP), own.join("local"), own.clone()]);
    }
    folders.extend(steam_folders().iter().flat_map(|l| [WORKSHOP, "steamapps/common/wallpaper_engine/projects/myprojects"].map(|w| l.join(w))));
    let entries = folders.into_iter().filter_map(|d| std::fs::read_dir(d).ok()).flatten().flatten();
    let mut found: Vec<Live> = Vec::new();
    // Subscribed to in Steam and downloaded by the app comes down to the same thing.
    let mut seen: Vec<OsString> = Vec::new();
    for path in entries.map(|e| e.path()) {
        let name = path.file_name().unwrap_or_default().to_os_string();
        if seen.contains(&name) {
            continue;
        }
        if let Some(live) = Live::open(&path) {
            seen.push(name);
            found.push(live);
        }
    }
    found.sort_by_key(|l| l.title.to_lowercase());
    found
}

// Putting one on the desktop, which is up to WallpaperEngine-Linux

/// Has it show a wallpaper on every display.
pub fn apply(path: &Path) -> std::io::Result<()> {
    let control = app("wpectl").ok_or_else(|| std::io::Error::other("WallpaperEngine-Linux is not installed"))?;
    run(Command::new(control).arg("set").arg(path).args(["--output", "*"]))
}

/// Opens its window, or brings it to the front.
pub fn open_app() -> std::io::Result<()> {
    let program = app("wpe-linux").ok_or_else(|| std::io::Error::other("WallpaperEngine-Linux is not installed"))?;
    run(&mut Command::new(program))
}

fn run(command: &mut Command) -> std::io::Result<()> {
    let mut child = command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

fn running(name: &str) -> bool {
    let all = std::fs::read_dir("/proc").into_iter().flatten().flatten();
    all.filter_map(|e| std::fs::read_to_string(e.path().join("comm")).ok()).any(|c| c.trim() == name)
}

/// Makes room for a wallpaper of our own: the one chosen last is the one to show.
pub fn stop() {
    if !active() {
        return;
    }
    clear();
    // Asking a program that is not there would only start it.
    if let Some(control) = app("wpectl").filter(|_| running("wpe-linux")) {
        let _ = run(Command::new(control).arg("stop"));
    }
}

/// What is on the desktop according to WallpaperEngine-Linux.
pub fn current() -> Option<PathBuf> {
    if !active() {
        return None;
    }
    let state = std::env::var_os("XDG_STATE_HOME").filter(|d| !d.is_empty()).map_or_else(|| config::home().join(".local/state"), PathBuf::from);
    let shown = read_json(&state.join("wpe-linux/state.json"))?;
    let first = shown.as_object()?.values().next()?;
    first["path"].as_str().map(PathBuf::from)
}

// Stills

static DISPLAY: OnceLock<OsString> = OnceLock::new();

/// For the compositor, which is on another display than the programs it starts.
pub fn on_display(name: &OsStr) {
    let _ = DISPLAY.set(name.into());
}

fn dir() -> Option<PathBuf> {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").filter(|d| !d.is_empty())?;
    let display = DISPLAY.get().cloned().or_else(|| std::env::var_os("WAYLAND_DISPLAY"))?;
    Some(PathBuf::from(runtime).join(format!("liten-live-{}", display.to_string_lossy().replace('/', "-"))))
}

/// Of the main display, whose wallpaper sets the tone.
const MAIN: &str = "main";

/// Whether something else draws the wallpaper right now.
pub fn active() -> bool {
    dir().is_some_and(|d| d.is_dir())
}

/// Changes whenever a still comes or goes.
pub fn stamp() -> Option<SystemTime> {
    dir()?.metadata().ok()?.modified().ok()
}

/// What the wallpaper on a display looks like if something else draws it. Without a port, the one
/// on the main display.
pub fn still(port: Option<&str>) -> Option<PathBuf> {
    let name = port.unwrap_or(MAIN);
    dir().map(|d| d.join(format!("{name}.png"))).filter(|f| f.is_file())
}

/// Says that something else draws a wallpaper, before there is a still of it.
pub fn begin() -> std::io::Result<()> {
    let dir = dir().ok_or_else(|| std::io::Error::other("there is no runtime folder"))?;
    if !dir.is_dir() {
        std::fs::DirBuilder::new().mode(0o700).create(&dir)?;
    }
    Ok(())
}

pub fn save(port: &str, main: bool, picture: &Pixmap) -> std::io::Result<()> {
    begin()?;
    let dir = dir().unwrap_or_default();
    let png = picture.encode_png().map_err(std::io::Error::other)?;
    for name in std::iter::once(port).chain(main.then_some(MAIN)) {
        let half = dir.join(format!("{name}.part"));
        std::fs::write(&half, &png)?;
        std::fs::set_permissions(&half, std::fs::Permissions::from_mode(0o600))?;
        std::fs::rename(&half, dir.join(format!("{name}.png")))?;
    }
    Ok(())
}

pub fn forget(port: &str, main: bool) {
    let Some(dir) = dir() else { return };
    for name in std::iter::once(port).chain(main.then_some(MAIN)) {
        let _ = std::fs::remove_file(dir.join(format!("{name}.png")));
    }
}

/// A small picture of something without a preview, kept from when it was on the desktop.
fn memory(path: &Path) -> PathBuf {
    let sum = path.as_os_str().as_encoded_bytes().iter().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3));
    config::cache_dir().join("live").join(format!("{sum:016x}.png"))
}

impl Live {
    /// What it looks like, no larger than `max` pixels.
    pub fn picture(&self, max: u32) -> Option<Pixmap> {
        let load = |p: &Path| crate::wallpaper::load_image(p, max);
        self.preview.as_deref().and_then(load).or_else(|| load(&memory(&self.path)))
    }
}

/// Remembers what `path` looks like.
pub fn remember(path: &Path, picture: &Pixmap) {
    let file = memory(path);
    if let (Some(dir), Ok(png)) = (file.parent(), picture.encode_png()) {
        let _ = std::fs::create_dir_all(dir).and_then(|()| std::fs::write(&file, png));
    }
}

pub fn clear() {
    if let Some(dir) = dir() {
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_steam_libraries() {
        let list = "\"libraryfolders\"\n{\n\t\"0\"\n\t{\n\t\t\"path\"\t\t\"/home/x/Steam\"\n\t\t\"label\"\t\t\"path\"\n\t}\n\t\"1\"\n\t{\n\t\t\"path\"\t\t\"/mnt/a b\"\n\t}\n}";
        assert_eq!(steam_libraries(list), [PathBuf::from("/home/x/Steam"), PathBuf::from("/mnt/a b")]);
    }

    #[test]
    fn tells_wallpapers_apart() {
        let root = std::env::temp_dir().join(format!("liten-live-test-{}", std::process::id()));
        let make = |folder: &str, files: &[(&str, &str)]| {
            let dir = root.join(folder);
            std::fs::create_dir_all(&dir).unwrap();
            files.iter().for_each(|(name, text)| std::fs::write(dir.join(name), text).unwrap());
            Live::open(&dir)
        };
        let native = make("a", &[("wallpaper.json", r#"{"format": "wpe-native", "title": "Mine"}"#), ("asset-0.mp4", "")]).unwrap();
        assert_eq!((native.kind, native.title.as_str(), native.path.ends_with("wallpaper.json")), (Kind::Native, "Mine", true));
        assert_eq!(Live::open(&native.path), Some(native));
        let scene = make("b", &[("project.json", r#"{"type": "scene", "title": "Rain \"in\" \u004bobe", "preview": "p.gif"}"#), ("scene.pkg", ""), ("p.gif", "")]).unwrap();
        assert_eq!((scene.kind, scene.title.as_str(), scene.path.clone()), (Kind::Scene, "Rain \"in\" Kobe", root.join("b")));
        assert!(scene.preview.unwrap().ends_with("p.gif"));
        let video = make("c", &[("project.json", r#"{"type": "Video", "file": "x.mp4", "title": " "}"#), ("x.mp4", ""), ("preview.jpg", "")]).unwrap();
        assert_eq!((video.kind, video.title.as_str(), video.path), (Kind::Video, "c", root.join("c/x.mp4")));
        assert_eq!(make("d", &[("project.json", r#"{"type": "scene"}"#), ("only.webm", "")]).unwrap().kind, Kind::Video);
        assert_eq!(make("e", &[("project.json", r#"{"type": "web", "file": "index.html"}"#)]).unwrap().kind, Kind::Scene);
        assert_eq!(make("f", &[("project.json", "{\"title\": \"cut o")]), None);
        assert_eq!(make("g", &[("notes.txt", "")]), None);
        std::fs::remove_dir_all(root).unwrap();
    }
}

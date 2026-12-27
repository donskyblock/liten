//! What the login screen knows about the look of each user. It runs as a user of its own that can
//! not see into anybody's home folder, so every session leaves what is needed in a folder that
//! install.sh makes: a few settings, the wallpaper and the picture of the user. Nothing in there
//! is a secret, as every user of the computer can look at it.

use std::{
    hash::{Hash, Hasher},
    os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::Mutex,
};

use tiny_skia::Pixmap;

use crate::{
    config::{self, Config, OPTIONS},
    displays, live,
    lock::{self, Behind},
    wallpaper::{self, load_image},
};

/// Settings that matter before anybody has logged in.
const KEYS: [&str; 12] = [
    "theme", "accent", "clock", "animations", "layout", "repeat_delay", "repeat_rate", "pointer_speed", "natural_scroll", "tap_to_click", "wallpaper", "night_light",
];

/// Large enough to look sharp, and quick to read.
const ROOM: u32 = 2560;
/// More than any of this can be.
const LARGEST: u64 = 64 << 20;

/// `LITEN_GREETER_DIR` is for tests.
pub fn folder() -> PathBuf {
    std::env::var_os("LITEN_GREETER_DIR").map_or_else(|| "/var/lib/liten/greeter".into(), PathBuf::from)
}

/// Tells whether a picture is still the same one. What the file is called is nobody's business.
fn stamp_of(file: &Path) -> String {
    let mut hash = std::hash::DefaultHasher::new();
    (file, file.metadata().and_then(|m| m.modified()).ok()).hash(&mut hash);
    format!("{:x}", hash.finish())
}

/// Writes a file that others may read.
fn put(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let half = path.with_extension("part");
    std::fs::write(&half, data)?;
    std::fs::set_permissions(&half, std::fs::Permissions::from_mode(0o644))?;
    std::fs::rename(half, path)
}

/// Keeps a copy of a picture, unless it is there already.
fn copy(dir: &Path, name: &str, stamp: &str, picture: impl FnOnce() -> Option<Pixmap>) -> std::io::Result<()> {
    let (file, note) = (dir.join(format!("{name}.png")), dir.join(format!("{name}.from")));
    if file.is_file() && std::fs::read_to_string(&note).is_ok_and(|was| was == stamp) {
        return Ok(());
    }
    match picture().and_then(|p| p.encode_png().ok()) {
        Some(png) => {
            put(&file, &png)?;
            put(&note, stamp.as_bytes())
        }
        None => {
            let _ = std::fs::remove_file(note);
            std::fs::remove_file(file).or(Ok(()))
        }
    }
}

static BUSY: Mutex<()> = Mutex::new(());

/// Has the login screen look like this session. Does nothing where that is not installed.
pub fn share(config: &Config) -> std::io::Result<()> {
    let folder = folder();
    if !folder.is_dir() {
        return Ok(());
    }
    let _one = BUSY.lock();
    let user = lock::user();
    let dir = folder.join(&user.login);
    if !dir.is_dir() {
        std::fs::DirBuilder::new().mode(0o755).create(&dir)?;
    }
    // Somebody else may have been first. Then it is not ours to fill.
    if dir.symlink_metadata()?.uid() != std::fs::metadata("/proc/self")?.uid() {
        return Err(std::io::Error::other(format!("{} belongs to somebody else", dir.display())));
    }
    // The same picture as on the lock screen, standing still.
    let still = live::still(None).filter(|_| config.get("lock_wallpaper") == "desktop");
    let behind = still.map_or_else(|| Behind::of(config), Behind::Picture);
    let look = match behind {
        Behind::Plain => "none".to_string(),
        Behind::Preset(name) => name,
        Behind::Picture(file) => {
            copy(&dir, "wallpaper", &stamp_of(&file), || load_image(&file, ROOM))?;
            "custom".into()
        }
        Behind::Live(path) => {
            copy(&dir, "wallpaper", &stamp_of(&path), || live::Live::open(&path)?.picture(ROOM))?;
            "custom".into()
        }
    };
    let faces = lock::faces(&user.login);
    copy(&dir, "face", &faces.first().map(|f| stamp_of(f)).unwrap_or_default(), || lock::face(&user.login))?;
    let value = |key: &str| if key == "wallpaper" { look.clone() } else { config.get(key).to_string() };
    let text: String = KEYS.iter().map(|k| format!("{k} = {}\n", value(k))).collect();
    put(&dir.join("look"), text.as_bytes())?;
    put(&dir.join("displays"), &std::fs::read(displays::saved_file()).unwrap_or_default())
}

/// How things look for one user.
#[derive(Clone)]
pub struct Look {
    pub config: Config,
    pub wallpaper: Option<PathBuf>,
    pub face: Option<PathBuf>,
    pub displays: Option<String>,
}

/// What this user has left for the login screen. Only what is really theirs counts: anybody could
/// have put something there.
pub fn look_of(login: &str, uid: u32) -> Look {
    let dir = folder().join(login);
    let ours = !login.is_empty() && !login.contains('/') && !login.starts_with('.') && dir.symlink_metadata().is_ok_and(|m| m.is_dir() && m.uid() == uid);
    let file = |name: &str| {
        let path = dir.join(name);
        let good = ours && path.symlink_metadata().is_ok_and(|m| m.is_file() && m.uid() == uid && m.len() < LARGEST);
        good.then_some(path)
    };
    let read = |name: &str| file(name).and_then(|f| std::fs::read_to_string(f).ok());
    let theirs = Config::parse(&read("look").unwrap_or_default());
    let mut config: String = KEYS
        .iter()
        .filter_map(|key| {
            let value = theirs.get(key);
            let option = OPTIONS.iter().find(|o| o.0 == *key)?;
            (option.3.contains(&value) && value != option.2).then(|| format!("{key} = {value}\n"))
        })
        .collect();
    let wallpaper = file("wallpaper.png").filter(|_| theirs.get("wallpaper") == "custom");
    if let Some(picture) = &wallpaper {
        config += &format!("wallpaper_file = {}\n", picture.display());
    }
    if read("look").is_none() {
        config += &system_layout().map_or(String::new(), |l| format!("layout = {l}\n"));
    }
    let face = file("face.png").or_else(|| Some(Path::new("/var/lib/AccountsService/icons").join(login)).filter(|f| !login.contains('/') && f.is_file()));
    Look { config: Config::parse(&config), wallpaper, face, displays: read("displays") }
}

/// The keyboard that was chosen when the system was installed.
fn system_layout() -> Option<&'static str> {
    let text = std::fs::read_to_string("/etc/vconsole.conf").ok()?;
    layout_in(&text)
}

fn layout_in(text: &str) -> Option<&'static str> {
    let value = |key: &str| text.lines().find_map(|l| l.trim().strip_prefix(key)?.strip_prefix('=')).map(|v| v.trim_matches('"'));
    let name = value("XKBLAYOUT").or_else(|| value("KEYMAP"))?;
    let name = name.split([',', '-', '_']).next()?;
    let name = if name == "uk" { "gb" } else { name };
    OPTIONS.iter().find(|o| o.0 == "layout")?.3.iter().find(|l| **l == name).copied()
}

/// Makes it the look of the login screen itself, which the compositor around it follows.
pub fn wear(look: &Look, layout: &str) -> std::io::Result<()> {
    let mut text: String = KEYS.iter().filter(|k| **k != "layout").map(|k| format!("{k} = {}\n", look.config.get(k))).collect();
    text += &format!("layout = {layout}\nwallpaper_file = {}\n", look.config.get("wallpaper_file"));
    save(&config::dir().join("config"), &text)
}

/// Has the displays as they are for this user from the next time on, as they go dark for a moment
/// when they change.
pub fn wear_displays(look: &Look) -> std::io::Result<()> {
    look.displays.as_ref().map_or(Ok(()), |text| save(&displays::saved_file(), text))
}

fn save(file: &Path, text: &str) -> std::io::Result<()> {
    if std::fs::read_to_string(file).is_ok_and(|was| was == text) {
        return Ok(());
    }
    config::write_atomic(file, text)
}

/// The picture behind everything.
pub fn behind(look: &Look) -> Behind {
    match (&look.wallpaper, look.config.get("wallpaper")) {
        (Some(file), _) => Behind::Picture(file.clone()),
        (None, "none") => Behind::Plain,
        (None, "custom") => Behind::Preset("dusk".into()),
        (None, name) => Behind::Preset(name.into()),
    }
}

/// Reads a face that was left by somebody else.
pub fn face(look: &Look) -> Option<Pixmap> {
    look.face.as_deref().and_then(|f| std::panic::catch_unwind(|| wallpaper::load_image(f, 512)).ok().flatten())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_look_makes_the_trip_and_nothing_else_does() {
        let root = std::env::temp_dir().join(format!("liten-greeter-test-{}", std::process::id()));
        let uid = std::fs::metadata("/proc/self").unwrap().uid();
        let dir = root.join("anna");
        std::fs::create_dir_all(&dir).unwrap();
        // The only test that sets this.
        std::env::set_var("LITEN_GREETER_DIR", &root);
        std::fs::write(dir.join("look"), "theme = light\nlayout = de\nclock = nonsense\nlock_wallpaper = custom\nwallpaper = custom\n").unwrap();
        std::fs::write(dir.join("wallpaper.png"), "x").unwrap();
        let look = look_of("anna", uid);
        assert_eq!((look.config.get("theme"), look.config.get("layout"), look.config.get("clock")), ("light", "de", "24h"));
        assert_eq!(look.config.get("lock_wallpaper"), "desktop");
        assert_eq!(behind(&look), Behind::Picture(dir.join("wallpaper.png")));
        // Not theirs, a link to something else, or a strange name.
        assert!(look_of("anna", uid + 1).wallpaper.is_none());
        std::fs::remove_file(dir.join("wallpaper.png")).unwrap();
        std::os::unix::fs::symlink("/etc/passwd", dir.join("wallpaper.png")).unwrap();
        assert_eq!(behind(&look_of("anna", uid)), Behind::Preset("dusk".into()));
        assert!(look_of("../anna", uid).wallpaper.is_none());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn finds_the_keyboard_of_the_system() {
        assert_eq!(layout_in("KEYMAP=\"uk\"\nFONT=\"eurlatgr\""), Some("gb"));
        assert_eq!(layout_in("KEYMAP=us\nXKBLAYOUT=de,us\n"), Some("de"));
        assert_eq!(layout_in("KEYMAP=\"fr-latin9\""), Some("fr"));
        assert_eq!(layout_in("KEYMAP=xx"), None);
    }
}

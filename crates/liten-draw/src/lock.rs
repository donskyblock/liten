//! What the lock screen shows. Shared by the program that shows it, the compositor, the shell
//! and Settings.

use std::{
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::{Path, PathBuf},
    process::Command,
};

use tiny_skia::Pixmap;

use crate::{
    config::{self, Config},
    live::{self, Live},
    wallpaper,
};

/// What is behind the lock screen.
#[derive(Clone, PartialEq, Debug)]
pub enum Behind {
    Plain,
    Preset(String),
    Picture(PathBuf),
    /// A wallpaper that moves. See `live`.
    Live(PathBuf),
}

impl Behind {
    pub fn of(config: &Config) -> Self {
        let file = PathBuf::from(config.get("lock_wallpaper_file"));
        match config.get("lock_wallpaper") {
            "custom" if file.is_file() => return Self::Picture(file),
            "engine" if file.exists() => {
                return match Live::open(&file) {
                    Some(live) if live.kind == live::Kind::Image => Self::Picture(live.path),
                    _ => Self::Live(file),
                }
            }
            "desktop" | "custom" | "engine" => {}
            name => return Self::Preset(name.into()),
        }
        match (config.get("wallpaper"), wallpaper::custom_file(config)) {
            ("none", _) => Self::Plain,
            ("custom", Some(file)) => Self::Picture(file),
            (name, _) => Self::Preset(name.into()),
        }
    }
}

/// Puts a picture, or a wallpaper that moves, on the lock screen.
pub fn choose(path: &Path) -> std::io::Result<Config> {
    let path = std::fs::canonicalize(path)?;
    let mut config = Config::load();
    config.set("lock_wallpaper_file", &path.display().to_string())?;
    config.set("lock_wallpaper", if wallpaper::is_picture(&path) { "custom" } else { "engine" })?;
    Ok(config)
}

// Who is logged in

#[derive(Clone, PartialEq, Debug)]
pub struct User {
    pub login: String,
    pub name: String,
}

pub fn user() -> User {
    let uid = std::fs::metadata("/proc/self").map(|m| m.uid()).unwrap_or(0);
    // Not every account is in /etc/passwd.
    let line = Command::new("getent").args(["passwd", &uid.to_string()]).output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
    User::parse(&line).unwrap_or_else(|| {
        let login = std::env::var("USER").unwrap_or_default();
        User { name: login.clone(), login }
    })
}

impl User {
    /// A line of the list of accounts.
    pub fn parse(line: &str) -> Option<Self> {
        let mut fields = line.trim_end().split(':');
        let login = fields.next().filter(|l| !l.is_empty())?.to_string();
        let full = fields.nth(3).and_then(|g| g.split(',').next()).unwrap_or("").trim();
        Some(User { name: if full.is_empty() { login.clone() } else { full.into() }, login })
    }
}

/// Where the picture of the user can be: their own file, or what was chosen in another desktop.
pub fn faces(login: &str) -> Vec<PathBuf> {
    let home = config::home();
    let files = [home.join(".face"), home.join(".face.icon"), Path::new("/var/lib/AccountsService/icons").join(login)];
    files.into_iter().filter(|f| f.is_file()).collect()
}

pub fn face(login: &str) -> Option<Pixmap> {
    faces(login).iter().find_map(|f| wallpaper::load_image(f, 512))
}

/// Makes a picture the user's own, where other desktops look for it as well.
pub fn choose_face(path: &Path) -> std::io::Result<()> {
    let wrong = |what: &str| std::io::Error::other(what.to_string());
    let picture = wallpaper::load_image(path, 2048).ok_or_else(|| wrong("not a picture"))?;
    let side = picture.width().min(picture.height()).min(512);
    let mut square = Pixmap::new(side, side).ok_or_else(|| wrong("the picture is empty"))?;
    // Averaged first: a straight copy of a large photo at this size would be grainy.
    let longest = side * picture.width().max(picture.height()) / picture.width().min(picture.height());
    let small = crate::shrink(&picture, longest).ok_or_else(|| wrong("the picture is empty"))?;
    crate::image_cover(&mut square.as_mut().into(), &small, 0.0, 0.0, side as f32, side as f32, 0.0);
    let png = square.encode_png().map_err(std::io::Error::other)?;
    let (face, half) = (config::home().join(".face"), config::home().join(".face.part"));
    std::fs::write(&half, png)?;
    std::fs::rename(half, face)
}

// Notifications, which the shell leaves in a folder that only this user can read

#[derive(Clone, PartialEq, Debug, Default)]
pub struct Notice {
    pub app: String,
    pub time: String,
    pub title: String,
    pub text: String,
    /// The name of an icon, for when there is no picture.
    pub symbol: String,
    pub picture: Option<String>,
}

/// What the lock screen may show, newest first.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Notices {
    pub list: Vec<Notice>,
    /// How many more there are that are nobody else's business.
    pub private: usize,
}

/// `None` without a runtime folder: nowhere else is private enough.
pub fn notices_dir() -> Option<PathBuf> {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").filter(|d| !d.is_empty())?;
    let socket = std::env::var("WAYLAND_DISPLAY").ok()?;
    Some(PathBuf::from(runtime).join(format!("liten-lock-{}", socket.replace('/', "-"))))
}

const LIST: &str = "list";

impl Notices {
    pub fn to_text(&self) -> String {
        let clean = |s: &str| s.replace('\\', "\\\\").replace('\t', " ").replace('\r', "").replace('\n', "\\n");
        let line = |n: &Notice| [&n.app, &n.time, &n.title, &n.text, &n.symbol, n.picture.as_deref().unwrap_or("")].map(clean).join("\t") + "\n";
        format!("{}\n{}", self.private, self.list.iter().map(line).collect::<String>())
    }

    pub fn parse(text: &str) -> Self {
        let plain = |s: &str| {
            let mut out = String::new();
            let mut chars = s.chars();
            while let Some(c) = chars.next() {
                match c {
                    '\\' => out.push(if chars.next() == Some('n') { '\n' } else { '\\' }),
                    c => out.push(c),
                }
            }
            out
        };
        let mut lines = text.lines();
        let private = lines.next().and_then(|n| n.parse().ok()).unwrap_or(0);
        let list = lines.filter_map(|l| {
            let [app, time, title, text, symbol, picture] = <[String; 6]>::try_from(l.split('\t').map(plain).collect::<Vec<_>>()).ok()?;
            Some(Notice { app, time, title, text, symbol, picture: Some(picture).filter(|p| !p.is_empty()) })
        });
        Self { list: list.collect(), private }
    }

    /// `pictures` go by the names that the notices have for them.
    pub fn save(&self, dir: &Path, pictures: &[(String, Vec<u8>)]) -> std::io::Result<()> {
        if !dir.is_dir() {
            std::fs::DirBuilder::new().mode(0o700).create(dir)?;
        }
        for (name, png) in pictures {
            std::fs::write(dir.join(name), png)?;
        }
        config::write_atomic(&dir.join(LIST), &self.to_text())
    }

    pub fn load(dir: &Path) -> Self {
        Self::parse(&std::fs::read_to_string(dir.join(LIST)).unwrap_or_default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notices_survive_the_trip() {
        let note = Notice { app: "a\\n".into(), time: "12:00".into(), title: "One\ttwo".into(), text: "x\ny".into(), symbol: "bell".into(), picture: Some("1.png".into()) };
        let sent = Notices { list: vec![note.clone(), Notice { picture: None, ..note.clone() }], private: 3 };
        let back = Notices::parse(&sent.to_text());
        assert_eq!(back.private, 3);
        assert_eq!(back.list[0], Notice { title: "One two".into(), ..note });
        assert_eq!(back.list[1].picture, None);
        assert_eq!(Notices::parse(""), Notices::default());
    }

    #[test]
    fn the_background_falls_back_to_the_desktop() {
        let of = |text: &str| Behind::of(&Config::parse(text));
        assert_eq!(of("wallpaper = ocean"), Behind::Preset("ocean".into()));
        assert_eq!(of("wallpaper = none"), Behind::Plain);
        assert_eq!(of("lock_wallpaper = rose"), Behind::Preset("rose".into()));
        assert_eq!(of("wallpaper = sand\nlock_wallpaper = custom\nlock_wallpaper_file = /not/there"), Behind::Preset("sand".into()));
        assert_eq!(of("lock_wallpaper = engine\nlock_wallpaper_file = /"), Behind::Live("/".into()));
    }
}

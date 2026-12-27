//! What a file is, which icon it gets and what can open it.

use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::OnceLock,
};

use liten_draw::{alpha, config, gradient_rect, icon, mix, round_rect, theme, Rgba, Sheet, Text, Weight};
use tiny_skia::{Paint, PathBuilder};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Folder,
    Image,
    Video,
    Audio,
    Archive,
    Code,
    Text,
    Pdf,
    Document,
    Sheet,
    Slides,
    Font,
    Program,
    Disk,
    Other,
}

pub fn extension(name: &str) -> String {
    match name.rfind('.') {
        Some(i) if i > 0 => name[i + 1..].to_lowercase(),
        _ => String::new(),
    }
}

impl Kind {
    pub fn of(name: &str) -> Kind {
        match extension(name).as_str() {
            "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "svg" | "avif" | "heic" | "tif" | "tiff" | "ico" | "psd" | "xcf" | "kra" | "raw" | "cr2" | "nef" => Kind::Image,
            "mp4" | "mkv" | "webm" | "mov" | "avi" | "m4v" | "mpg" | "mpeg" | "wmv" | "flv" | "ogv" => Kind::Video,
            "mp3" | "flac" | "ogg" | "opus" | "wav" | "m4a" | "aac" | "wma" | "mid" | "m3u" => Kind::Audio,
            "zip" | "tar" | "gz" | "xz" | "bz2" | "zst" | "7z" | "rar" | "tgz" | "txz" | "jar" | "rpm" | "deb" => Kind::Archive,
            "rs" | "py" | "js" | "ts" | "tsx" | "jsx" | "c" | "h" | "cpp" | "hpp" | "cc" | "cs" | "go" | "java" | "kt" | "rb" | "php" | "lua" | "sh" | "bash" | "zsh" | "fish" | "html" | "css" | "scss"
            | "json" | "toml" | "yaml" | "yml" | "xml" | "sql" | "swift" | "zig" | "vue" | "svelte" | "nix" | "cmake" | "gradle" | "diff" | "patch" => Kind::Code,
            "txt" | "md" | "log" | "conf" | "ini" | "cfg" | "csv" | "rst" | "org" | "tex" | "lock" | "env" | "desktop" | "service" | "srt" | "trashinfo" | "gitignore" => Kind::Text,
            "pdf" | "djvu" | "ps" => Kind::Pdf,
            "doc" | "docx" | "odt" | "rtf" | "epub" | "mobi" => Kind::Document,
            "xls" | "xlsx" | "ods" => Kind::Sheet,
            "ppt" | "pptx" | "odp" => Kind::Slides,
            "ttf" | "otf" | "woff" | "woff2" | "ttc" => Kind::Font,
            "appimage" | "exe" | "msi" | "apk" | "run" | "flatpakref" => Kind::Program,
            "iso" | "img" | "qcow2" | "vdi" | "vmdk" | "dmg" => Kind::Disk,
            _ => Kind::Other,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Kind::Folder => "Folder",
            Kind::Image => "Picture",
            Kind::Video => "Video",
            Kind::Audio => "Audio",
            Kind::Archive => "Archive",
            Kind::Code => "Code",
            Kind::Text => "Text",
            Kind::Pdf => "PDF",
            Kind::Document => "Document",
            Kind::Sheet => "Spreadsheet",
            Kind::Slides => "Presentation",
            Kind::Font => "Font",
            Kind::Program => "Program",
            Kind::Disk => "Disk image",
            Kind::Other => "File",
        }
    }

    fn look(self) -> (&'static str, Rgba) {
        match self {
            Kind::Folder => ("folder", [106, 170, 244, 255]),
            Kind::Image => ("image", [52, 168, 130, 255]),
            Kind::Video => ("video", [226, 92, 108, 255]),
            Kind::Audio => ("music", [214, 98, 176, 255]),
            Kind::Archive => ("archive", [200, 144, 60, 255]),
            Kind::Code => ("code", [98, 114, 214, 255]),
            Kind::Text | Kind::Other => ("document", [120, 128, 156, 255]),
            Kind::Pdf => ("document", [214, 72, 72, 255]),
            Kind::Document => ("document", [66, 124, 214, 255]),
            Kind::Sheet => ("grid", [46, 152, 90, 255]),
            Kind::Slides => ("desktop", [224, 122, 60, 255]),
            Kind::Font => ("edit", [136, 104, 200, 255]),
            Kind::Program => ("window", [80, 88, 116, 255]),
            Kind::Disk => ("drive", [96, 104, 130, 255]),
        }
    }

    /// Whether our own editor should open it.
    pub fn is_text(self) -> bool {
        matches!(self, Kind::Text | Kind::Code)
    }
}

/// The symbol on a well-known folder.
fn emblem(path: &Path) -> &'static str {
    static PLACES: OnceLock<Vec<(PathBuf, &str)>> = OnceLock::new();
    let places = PLACES.get_or_init(|| crate::places::user_dirs().into_iter().map(|(_, icon, path)| (path, icon)).collect());
    places.iter().find(|p| p.0 == path).map_or("", |p| p.1)
}

/// Draws the picture for an item in a square of size `s`. `fade` is for cut and hidden items.
#[allow(clippy::too_many_arguments)]
pub fn draw_icon(p: &mut Sheet, t: &Text, path: &Path, name: &str, kind: Kind, x: f32, y: f32, s: f32, fade: bool) {
    let a = if fade { 110 } else { 255 };
    let (symbol, tint) = kind.look();
    if kind == Kind::Folder {
        let (dark, mid, light) = ([70, 134, 214, a], [98, 166, 244, a], [134, 192, 252, a]);
        round_rect(p, x + s * 0.06, y + s * 0.13, s * 0.42, s * 0.3, s * 0.07, dark);
        round_rect(p, x + s * 0.06, y + s * 0.21, s * 0.88, s * 0.5, s * 0.07, dark);
        gradient_rect(p, x + s * 0.06, y + s * 0.3, s * 0.88, s * 0.56, s * 0.08, light, mid);
        let mark = emblem(path);
        if s > 30.0 {
            icon(p, mark, x + s * 0.5, y + s * 0.585, s * 0.32, [28, 84, 160, (a as u16 * 3 / 4) as u8]);
        }
        return;
    }
    if s < 30.0 {
        // Too small for a sheet of paper: just the symbol, in its colour.
        icon(p, symbol, x + s / 2.0, y + s / 2.0, s * 0.88, alpha(mix(tint, theme().text, if theme().light { 0.0 } else { 0.25 }), a));
        return;
    }
    let (left, top, w, h, fold) = (x + s * 0.16, y + s * 0.05, s * 0.68, s * 0.88, s * 0.2);
    let paper = |p: &mut Sheet, grow: f32, color: Rgba| {
        let (l, t, r, b) = (left - grow, top - grow, left + w + grow, top + h + grow);
        let c = s * 0.06;
        let mut path = PathBuilder::new();
        path.move_to(l + c, t);
        path.line_to(r - fold, t);
        path.line_to(r, t + fold);
        path.line_to(r, b - c);
        path.quad_to(r, b, r - c, b);
        path.line_to(l + c, b);
        path.quad_to(l, b, l, b - c);
        path.line_to(l, t + c);
        path.quad_to(l, t, l + c, t);
        path.close();
        if let Some(path) = path.finish() {
            let mut paint = Paint::default();
            paint.set_color_rgba8(color[0], color[1], color[2], color[3]);
            paint.anti_alias = true;
            p.fill(&path, &paint);
        }
    };
    paper(p, 1.0, [90, 96, 124, a / 4]);
    paper(p, 0.0, [246, 247, 251, a]);
    round_rect(p, left + w - fold, top, fold, fold, s * 0.03, [208, 212, 226, a]);
    icon(p, symbol, x + s * 0.5, y + s * 0.44, s * 0.36, alpha(tint, a));
    let ext = extension(name);
    if !ext.is_empty() && ext.len() <= 5 && s >= 44.0 {
        round_rect(p, left, top + h * 0.72, w, h * 0.19, 0.0, alpha(tint, a));
        t.centre(p, &ext.to_uppercase(), x + s * 0.5, top + h * 0.815, s * 0.13, [255, 255, 255, a], Weight::Bold);
    }
}

/// MIME type by extension, from the shared database.
pub fn mime(name: &str) -> String {
    static TYPES: OnceLock<HashMap<String, String>> = OnceLock::new();
    let types = TYPES.get_or_init(|| {
        let mut map = HashMap::new();
        // Highest priority first, so the first entry for an extension wins.
        for line in fs::read_to_string("/usr/share/mime/globs2").unwrap_or_default().lines() {
            let mut parts = line.split(':').skip(1);
            if let (Some(kind), Some(ext)) = (parts.next(), parts.next().and_then(|g| g.strip_prefix("*."))) {
                map.entry(ext.to_string()).or_insert_with(|| kind.to_string());
            }
        }
        map
    });
    types.get(&extension(name)).cloned().unwrap_or_default()
}

#[derive(Clone)]
pub struct App {
    pub id: String,
    pub name: String,
    exec: String,
    terminal: bool,
    types: String,
}

impl App {
    fn handles(&self, mime: &str) -> bool {
        let wide = mime.starts_with("text/") && self.types.contains("text/plain");
        !mime.is_empty() && (wide || self.types.split(';').any(|t| t == mime))
    }

    pub fn open(&self, files: &[PathBuf]) -> std::io::Result<()> {
        let mut args = command(&self.exec, files);
        if self.terminal {
            let term = config::sibling("liten-term").display().to_string();
            args.splice(0..0, [term.into(), "-e".into()]);
        }
        let mut args = args.into_iter();
        let program = args.next().ok_or(std::io::ErrorKind::NotFound)?;
        liten_win::spawn(std::process::Command::new(program).args(args))
    }
}

/// Splits an Exec line the way the desktop entry specification says and fills in the files.
fn command(exec: &str, files: &[PathBuf]) -> Vec<std::ffi::OsString> {
    let mut words: Vec<String> = Vec::new();
    let (mut word, mut quoted, mut any) = (String::new(), false, false);
    let mut chars = exec.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => (quoted, any) = (!quoted, true),
            '\\' if quoted => word.extend(chars.next()),
            ' ' if !quoted => {
                if any || !word.is_empty() {
                    words.push(std::mem::take(&mut word));
                }
                any = false;
            }
            c => word.push(c),
        }
    }
    if any || !word.is_empty() {
        words.push(word);
    }
    let mut out = Vec::new();
    let mut placed = false;
    for word in words {
        match word.as_str() {
            "%f" | "%u" => {
                out.extend(files.first().map(|f| f.clone().into_os_string()));
                placed = true;
            }
            "%F" | "%U" => {
                out.extend(files.iter().map(|f| f.clone().into_os_string()));
                placed = true;
            }
            w if w.len() == 2 && w.starts_with('%') && w != "%%" => {}
            w => out.push(w.replace("%%", "%").into()),
        }
    }
    if !placed {
        out.extend(files.iter().map(|f| f.clone().into_os_string()));
    }
    out
}

fn app_dirs() -> Vec<PathBuf> {
    [config::data_home(), config::data_home().join("flatpak/exports/share"), "/var/lib/flatpak/exports/share".into(), "/usr/local/share".into(), "/usr/share".into()]
        .map(|d| d.join("applications"))
        .to_vec()
}

fn read_app(path: &Path, id: &str) -> Option<App> {
    let text = fs::read_to_string(path).ok()?;
    let mut keys = HashMap::new();
    for line in text.lines().skip_while(|l| *l != "[Desktop Entry]").skip(1).take_while(|l| !l.starts_with('[')) {
        if let Some((k, v)) = line.split_once('=') {
            keys.insert(k.trim(), v.trim());
        }
    }
    if keys.get("Type") != Some(&"Application") || keys.get("Hidden") == Some(&"true") {
        return None;
    }
    let hidden = keys.get("NoDisplay") == Some(&"true");
    let types = keys.get("MimeType").unwrap_or(&"").to_string();
    if hidden && types.is_empty() {
        return None;
    }
    Some(App {
        id: id.into(),
        name: keys.get("Name")?.to_string(),
        exec: keys.get("Exec")?.to_string(),
        terminal: keys.get("Terminal") == Some(&"true"),
        types,
    })
}

/// Installed programs, the ones that claim to open `name` first. Returns how many those are.
pub fn apps_for(name: &str) -> (Vec<App>, usize) {
    let own = |id: &str, title: &str, types: &str| App { id: id.into(), name: title.into(), exec: format!("\"{}\"", config::sibling(id).display()), terminal: false, types: types.into() };
    let mut apps = vec![
        own("liten-edit", "Editor", "text/plain;application/json;application/toml;application/x-shellscript;application/xml;application/yaml;application/javascript"),
        own("liten-view", "Image Viewer", "image/png;image/jpeg;image/gif;image/webp;image/bmp"),
    ];
    let mut seen = std::collections::HashSet::new();
    for dir in app_dirs() {
        for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
            let file = entry.file_name().to_string_lossy().into_owned();
            let Some(id) = file.strip_suffix(".desktop") else { continue };
            if !id.starts_with("liten-") && seen.insert(id.to_string()) {
                apps.extend(read_app(&entry.path(), id));
            }
        }
    }
    let mime = mime(name);
    apps.sort_by_key(|a| (!a.handles(&mime), a.name.to_lowercase()));
    let fit = apps.iter().filter(|a| a.handles(&mime)).count();
    (apps, fit)
}

fn choices_file() -> PathBuf {
    config::dir().join("open-with")
}

/// The program the user asked us to always use for files like this one.
pub fn chosen(name: &str) -> Option<App> {
    let ext = extension(name);
    let text = fs::read_to_string(choices_file()).ok()?;
    let id = text.lines().filter_map(|l| l.split_once('=')).find(|(k, _)| !ext.is_empty() && k.trim() == ext)?.1.trim().to_string();
    apps_for(name).0.into_iter().find(|a| a.id == id)
}

pub fn choose(name: &str, id: &str) -> std::io::Result<()> {
    let ext = extension(name);
    let old = fs::read_to_string(choices_file()).unwrap_or_default();
    let keep = old.lines().filter(|l| l.split_once('=').is_none_or(|(k, _)| k.trim() != ext));
    let text: String = keep.map(|l| format!("{l}\n")).collect();
    config::write_atomic(&choices_file(), &format!("{text}{ext} = {id}\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exec_lines_get_the_files() {
        let files = [PathBuf::from("/a b"), PathBuf::from("/c")];
        assert_eq!(command("foo --x %U", &files), ["foo", "--x", "/a b", "/c"]);
        assert_eq!(command("\"/opt/my app\" %f %i", &files), ["/opt/my app", "/a b"]);
        assert_eq!(command("foo", &files[1..]), ["foo", "/c"]);
        assert_eq!(command("sh -c \"echo \\\"hi\\\"\" %f", &files[1..]), ["sh", "-c", "echo \"hi\"", "/c"]);
        assert_eq!(Kind::of("Photo.JPG"), Kind::Image);
        assert_eq!(extension(".bashrc"), "");
    }
}

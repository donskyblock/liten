//! Built-in layered-wave wallpapers and user images.

use std::path::{Path, PathBuf};

use tiny_skia::{PathBuilder, Pixmap};

use crate::{config, config::Config, gradient, gradient_rect, image_cover, live, mix, Rgba, Sheet};

/// From the sky down to the nearest wave.
fn preset(name: &str) -> [[u8; 3]; 6] {
    match name {
        "ocean" => [[10, 26, 48], [14, 46, 78], [18, 72, 108], [26, 104, 136], [46, 140, 156], [90, 180, 176]],
        "forest" => [[14, 30, 26], [22, 48, 38], [32, 70, 50], [50, 96, 62], [82, 124, 76], [128, 154, 96]],
        "ember" => [[36, 16, 28], [72, 22, 40], [118, 30, 44], [164, 52, 40], [206, 90, 40], [238, 142, 60]],
        "aurora" => [[10, 14, 34], [18, 34, 66], [20, 66, 92], [28, 110, 112], [62, 156, 120], [128, 200, 130]],
        "rose" => [[44, 22, 44], [82, 36, 70], [128, 54, 92], [176, 82, 112], [214, 122, 134], [240, 172, 162]],
        "sand" => [[206, 214, 226], [222, 212, 206], [226, 200, 178], [214, 178, 148], [192, 150, 122], [160, 120, 100]],
        "mono" => [[18, 18, 22], [28, 28, 34], [40, 40, 48], [56, 56, 66], [76, 76, 88], [102, 102, 116]],
        _ => [[24, 22, 48], [38, 34, 74], [56, 46, 100], [82, 62, 128], [122, 82, 148], [176, 108, 150]],
    }
}

/// Loads a picture as a premultiplied pixmap, shrunk to fit within `max` pixels.
pub fn load_image(path: &Path, max: u32) -> Option<Pixmap> {
    // Trust the contents over the extension: mislabelled pictures are common.
    let reader = image::ImageReader::open(path).ok()?.with_guessed_format().ok()?;
    let mut decoder = reader.into_decoder().ok()?;
    let turn = image::ImageDecoder::orientation(&mut decoder).ok();
    let mut img = image::DynamicImage::from_decoder(decoder).ok()?;
    if img.width() > max || img.height() > max {
        img = img.thumbnail(max, max);
    }
    // Phones store photos sideways with a note saying which way is up.
    if let Some(turn) = turn {
        img.apply_orientation(turn);
    }
    let mut rgba = img.into_rgba8();
    for p in rgba.pixels_mut().filter(|p| p[3] != 255) {
        let a = p[3] as u16;
        for c in 0..3 {
            p[c] = (p[c] as u16 * a / 255) as u8;
        }
    }
    let size = tiny_skia::IntSize::from_wh(rgba.width(), rgba.height())?;
    Pixmap::from_vec(rgba.into_raw(), size)
}

/// Whether `load_image` can be expected to open this, going by its name.
pub fn is_picture(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| ["png", "jpg", "jpeg", "gif", "webp", "bmp"].iter().any(|x| e.eq_ignore_ascii_case(x)))
}

/// The user's own picture: the one chosen in Settings, or a file dropped in the settings folder.
pub fn custom_file(config: &Config) -> Option<PathBuf> {
    let chosen = config.get("wallpaper_file");
    let dropped = ["wallpaper.png", "wallpaper.jpg"].map(|f| config::dir().join(f));
    std::iter::once(PathBuf::from(chosen)).filter(|_| !chosen.is_empty()).chain(dropped).find(|p| p.is_file())
}

/// Makes `path` the wallpaper, instead of whatever another program may be showing.
pub fn choose(path: &Path) -> std::io::Result<Config> {
    let path = std::fs::canonicalize(path)?;
    let mut config = Config::load();
    config.set("wallpaper_file", &path.display().to_string())?;
    config.set("wallpaper", "custom")?;
    live::stop();
    Ok(config)
}

fn liveliest(colors: impl Iterator<Item = [u8; 3]>) -> [u8; 3] {
    let spread = |c: &[u8; 3]| (c.iter().max().unwrap_or(&0) - c.iter().min().unwrap_or(&0)) as u32;
    colors.max_by_key(spread).unwrap_or([137, 180, 250])
}

/// The most colourful tone of a picture. Every program needs this at start-up and decoding a
/// photo is slow, so the answer is remembered until the file changes.
fn tone(path: &Path) -> Option<[u8; 3]> {
    let time = path.metadata().and_then(|m| m.modified()).ok()?;
    let stamp = format!("{} {time:?}", path.display());
    let cache = config::cache_dir().join("accent");
    if let Some((color, _)) = std::fs::read_to_string(&cache).ok().as_deref().and_then(|t| t.split_once('\n')).filter(|(_, s)| *s == stamp) {
        let parts: Vec<u8> = color.split(' ').filter_map(|v| v.parse().ok()).collect();
        if let [r, g, b] = parts[..] {
            return Some([r, g, b]);
        }
    }
    let small = load_image(path, 64)?;
    let best = liveliest(small.pixels().iter().map(|p| [p.red(), p.green(), p.blue()]));
    let _ = config::write_atomic(&cache, &format!("{} {} {}\n{stamp}", best[0], best[1], best[2]));
    Some(best)
}

/// An accent colour that suits the wallpaper: its most colourful tone, lifted to read on dark.
pub fn accent(config: &Config) -> Rgba {
    let best = match (live::still(None), config.get("wallpaper")) {
        (Some(still), _) => tone(&still).unwrap_or([137, 180, 250]),
        (None, "custom") => custom_file(config).and_then(|f| tone(&f)).unwrap_or([137, 180, 250]),
        (None, name) => liveliest(preset(name).into_iter()),
    };
    let peak = (*best.iter().max().unwrap_or(&1)).max(1) as u32;
    let lifted = best.map(|c| {
        let bright = c as u32 * 250 / peak;
        ((bright * 7 + 250 * 3) / 10) as u8
    });
    [lifted[0], lifted[1], lifted[2], 255]
}

/// The wallpaper of the display with this name. Behind one that another program draws goes a still
/// of it, for when that program starts over or shows something else.
pub fn paint(p: &mut Sheet, config: &Config, port: &str) {
    let (w, h) = (p.width(), p.height());
    let name = config.get("wallpaper");
    let picture = live::still(Some(port)).or_else(|| custom_file(config).filter(|_| name == "custom"));
    // Decode no larger than the screen needs.
    let room = (w.max(h) * p.scale() * 1.5) as u32;
    match picture.and_then(|f| load_image(&f, room.max(1920))) {
        Some(img) => image_cover(p, &img, 0.0, 0.0, w, h, 0.0),
        None => paint_preset(p, name),
    }
}

/// Draws one of the built-in pictures at any size. Settings uses this for its previews.
pub fn paint_preset(p: &mut Sheet, name: &str) {
    let (w, h) = (p.width(), p.height());
    let colors = preset(name).map(|c| [c[0], c[1], c[2], 255]);
    gradient_rect(p, 0.0, 0.0, w, h, 0.0, mix(colors[0], [0, 0, 0, 255], 0.25), mix(colors[0], colors[1], 0.8));
    for (i, c) in colors[1..].iter().enumerate() {
        let base = h * (0.38 + 0.13 * i as f32);
        let mut path = PathBuilder::new();
        path.move_to(0.0, h);
        for step in 0..=96 {
            let f = step as f32 / 96.0;
            let wave = (f * 6.3 * (1.0 + i as f32 * 0.17) + i as f32 * 1.9).sin();
            path.line_to(w * f, base + wave * h * 0.055);
        }
        path.line_to(w, h);
        path.close();
        if let Some(path) = path.finish() {
            let paint = gradient(base - h * 0.055, base + h * 0.24, mix(*c, [255, 255, 255, 255], 0.06), mix(*c, [0, 0, 0, 255], 0.16));
            p.fill(&path, &paint);
        }
    }
}

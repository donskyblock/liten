//! Text: memory-mapped fonts, real bold weights, a glyph cache and fallback for missing characters.

use std::{
    cell::RefCell,
    collections::HashMap,
    hash::{BuildHasherDefault, Hasher},
    process::Command,
    rc::Rc,
};

use ab_glyph::{Font, FontRef, VariableFont};
use tiny_skia::{PixmapMut, PremultipliedColorU8};

use crate::{Rgba, Sheet};

/// Keys here are small and trusted, so a multiply beats the default hasher by a wide margin.
#[derive(Default)]
pub struct Quick(u64);

impl Hasher for Quick {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        for b in bytes {
            self.write_u64(*b as u64);
        }
    }
    fn write_u8(&mut self, v: u8) {
        self.write_u64(v as u64);
    }
    fn write_u32(&mut self, v: u32) {
        self.write_u64(v as u64);
    }
    fn write_u64(&mut self, v: u64) {
        self.0 = (self.0.rotate_left(5) ^ v).wrapping_mul(0x517c_c1b7_2722_0a95);
    }
}

type Map<K, V> = HashMap<K, V, BuildHasherDefault<Quick>>;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Weight {
    Regular,
    Bold,
}

struct Glyph {
    left: i32,
    top: i32,
    width: usize,
    coverage: Box<[u8]>,
}

struct Fallback {
    faces: Vec<FontRef<'static>>,
    /// Which face has a character; `None` once we know that nothing does.
    known: Map<char, Option<usize>>,
}

pub struct Text {
    regular: FontRef<'static>,
    bold: Option<FontRef<'static>>,
    fallback: RefCell<Fallback>,
    /// Advance widths for a 1 px font, multiplied up when used.
    advances: RefCell<Map<(char, bool), f32>>,
    glyphs: RefCell<Map<(char, bool, u32, u8), Option<Rc<Glyph>>>>,
}

/// Maps a font file. Fonts live as long as the program, so the mapping is never released, and
/// the pages are shared between all of Liten's programs.
fn open(path: &str, index: u32) -> Option<FontRef<'static>> {
    let file = std::fs::File::open(path).ok()?;
    // SAFETY: font files are replaced, not rewritten in place, by package managers.
    let map: &'static memmap2::Mmap = Box::leak(Box::new(unsafe { memmap2::Mmap::map(&file) }.ok()?));
    FontRef::try_from_slice_and_index(map, index).ok()
}

fn fc_match(pattern: &str) -> Option<FontRef<'static>> {
    let out = Command::new("fc-match").args(["-f", "%{file}\t%{index}", pattern]).output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let (file, index) = text.split_once('\t')?;
    // The high bits name a variable-font instance, which we choose ourselves.
    let mut font = open(file, index.trim().parse::<u32>().unwrap_or(0) & 0xffff)?;
    if !pattern.ends_with(":bold") {
        font.set_variation(b"wght", 400.0);
    }
    Some(font)
}

impl Text {
    pub fn load() -> Result<Self, String> {
        Self::family(
            "sans-serif",
            "LITEN_FONT",
            &[
                ("/usr/share/fonts/adwaita-sans-fonts/AdwaitaSans-Regular.ttf", ""),
                ("/usr/share/fonts/Adwaita/AdwaitaSans-Regular.ttf", ""),
                ("/usr/share/fonts/dejavu-sans-fonts/DejaVuSans.ttf", "/usr/share/fonts/dejavu-sans-fonts/DejaVuSans-Bold.ttf"),
                ("/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf", "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf"),
                ("/usr/share/fonts/TTF/DejaVuSans.ttf", "/usr/share/fonts/TTF/DejaVuSans-Bold.ttf"),
            ],
        )
    }

    pub fn mono() -> Result<Self, String> {
        Self::family(
            "monospace",
            "LITEN_MONO_FONT",
            &[
                ("/usr/share/fonts/adwaita-mono-fonts/AdwaitaMono-Regular.ttf", "/usr/share/fonts/adwaita-mono-fonts/AdwaitaMono-Bold.ttf"),
                ("/usr/share/fonts/Adwaita/AdwaitaMono-Regular.ttf", "/usr/share/fonts/Adwaita/AdwaitaMono-Bold.ttf"),
                ("/usr/share/fonts/dejavu-sans-mono-fonts/DejaVuSansMono.ttf", "/usr/share/fonts/dejavu-sans-mono-fonts/DejaVuSansMono-Bold.ttf"),
                ("/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf", "/usr/share/fonts/truetype/dejavu/DejaVuSansMono-Bold.ttf"),
                ("/usr/share/fonts/TTF/DejaVuSansMono.ttf", "/usr/share/fonts/TTF/DejaVuSansMono-Bold.ttf"),
            ],
        )
    }

    /// An override from the environment, then well-known files, then whatever fontconfig suggests.
    fn family(generic: &str, variable: &str, files: &[(&str, &str)]) -> Result<Self, String> {
        let custom = std::env::var(variable).ok().and_then(|p| open(&p, 0)).map(|f| (f, ""));
        let regular = custom
            .or_else(|| files.iter().find_map(|(r, b)| Some((open(r, 0)?, *b))))
            .or_else(|| fc_match(generic).map(|f| (f, "")));
        let Some((regular, bold_file)) = regular else {
            return Err(format!("no usable {generic} font; set {variable} to a .ttf file"));
        };
        let mut bold = regular.clone();
        let bold = if bold.set_variation(b"wght", 620.0) {
            Some(bold)
        } else if !bold_file.is_empty() {
            open(bold_file, 0)
        } else {
            fc_match(&format!("{generic}:bold"))
        };
        Ok(Text {
            regular,
            bold,
            fallback: RefCell::new(Fallback { faces: Vec::new(), known: Map::default() }),
            advances: RefCell::default(),
            glyphs: RefCell::default(),
        })
    }

    /// Runs `f` with the face that can draw `c`.
    fn with_face<R>(&self, c: char, bold: bool, f: impl FnOnce(&FontRef<'static>) -> R) -> R {
        let face = if bold { self.bold.as_ref().unwrap_or(&self.regular) } else { &self.regular };
        if c.is_ascii() || face.glyph_id(c).0 != 0 {
            return f(face);
        }
        let mut fallback = self.fallback.borrow_mut();
        let found = match fallback.known.get(&c) {
            Some(found) => *found,
            None => {
                let mut found = fallback.faces.iter().position(|f| f.glyph_id(c).0 != 0);
                if found.is_none() {
                    let font = fc_match(&format!(":charset={:x}:color=false:scalable=true", c as u32));
                    if let Some(font) = font.filter(|f| f.glyph_id(c).0 != 0) {
                        fallback.faces.push(font);
                        found = Some(fallback.faces.len() - 1);
                    }
                }
                fallback.known.insert(c, found);
                found
            }
        };
        match found {
            Some(i) => f(&fallback.faces[i]),
            None => f(face),
        }
    }

    fn advance(&self, c: char, bold: bool) -> f32 {
        if let Some(a) = self.advances.borrow().get(&(c, bold)) {
            return *a;
        }
        let a = if c.is_control() || matches!(c, '\u{200b}'..='\u{200f}' | '\u{fe00}'..='\u{fe0f}') {
            0.0
        } else {
            self.with_face(c, bold, |f| {
                f.h_advance_unscaled(f.glyph_id(c)) / f.units_per_em().unwrap_or(1000.0)
            })
        };
        self.advances.borrow_mut().insert((c, bold), a);
        a
    }

    pub fn width(&self, s: &str, px: f32) -> f32 {
        self.measure(s, px, Weight::Regular)
    }

    pub fn measure(&self, s: &str, px: f32, weight: Weight) -> f32 {
        s.chars().map(|c| self.advance(c, weight == Weight::Bold)).sum::<f32>() * px
    }

    /// The width of one character, for monospaced layouts.
    pub fn char_width(&self, c: char, px: f32) -> f32 {
        self.advance(c, false) * px
    }

    fn glyph(&self, c: char, bold: bool, px: f32, step: u8) -> Option<Rc<Glyph>> {
        let key = (c, bold, px.to_bits(), step);
        if let Some(g) = self.glyphs.borrow().get(&key) {
            return g.clone();
        }
        let made = self.with_face(c, bold, |f| {
            let scale = px * f.height_unscaled() / f.units_per_em().unwrap_or(1000.0);
            let glyph = f.glyph_id(c).with_scale_and_position(scale, ab_glyph::point(step as f32 / 4.0, 0.0));
            let outline = f.outline_glyph(glyph)?;
            let bounds = outline.px_bounds();
            let (width, height) = (bounds.width() as usize, bounds.height() as usize);
            let mut coverage = vec![0u8; width * height].into_boxed_slice();
            outline.draw(|x, y, v| {
                if let Some(slot) = coverage.get_mut(y as usize * width + x as usize) {
                    *slot = (v * 255.0 + 0.5) as u8;
                }
            });
            Some(Rc::new(Glyph { left: bounds.min.x as i32, top: bounds.min.y as i32, width, coverage }))
        });
        let mut glyphs = self.glyphs.borrow_mut();
        // Zooming through many sizes must not grow the cache for ever.
        if glyphs.len() > 6000 {
            glyphs.clear();
        }
        glyphs.insert(key, made.clone());
        made
    }

    /// Draws `s` with its left edge at `x`, vertically centred on `mid`.
    pub fn draw(&self, p: &mut Sheet, s: &str, x: f32, mid: f32, px: f32, color: Rgba) {
        self.paint(p, s, x, mid, px, color, Weight::Regular, (0.0, f32::MAX));
    }

    pub fn bold(&self, p: &mut Sheet, s: &str, x: f32, mid: f32, px: f32, color: Rgba) {
        self.paint(p, s, x, mid, px, color, Weight::Bold, (0.0, f32::MAX));
    }

    /// Centres `s` on `x`.
    pub fn centre(&self, p: &mut Sheet, s: &str, x: f32, mid: f32, px: f32, color: Rgba, weight: Weight) {
        self.paint(p, s, x - self.measure(s, px, weight) / 2.0, mid, px, color, weight, (0.0, f32::MAX));
    }

    /// Ends `s` at `x`.
    pub fn right(&self, p: &mut Sheet, s: &str, x: f32, mid: f32, px: f32, color: Rgba) {
        self.draw(p, s, x - self.width(s, px), mid, px, color);
    }

    /// The full version: `clip` limits drawing to a horizontal range.
    #[allow(clippy::too_many_arguments)]
    pub fn paint(&self, p: &mut Sheet, s: &str, x: f32, mid: f32, px: f32, color: Rgba, weight: Weight, clip: (f32, f32)) {
        let bold = weight == Weight::Bold;
        // From here on in real pixels, so that letters are made at the size they are shown.
        let scale = p.scale();
        let (x, mid, px, clip) = (x * scale, mid * scale, px * scale, (clip.0 * scale, clip.1 * scale));
        let p = p.pixels();
        let (w, h) = (p.width() as i32, p.height() as i32);
        let (from, to) = (clip.0.max(0.0) as i32, clip.1.min(w as f32) as i32);
        let baseline = (mid + px * 0.36).round() as i32;
        if baseline < -(px as i32) || baseline > h + px as i32 * 2 {
            return;
        }
        let mut pen = x;
        for c in s.chars() {
            let advance = self.advance(c, bold) * px;
            if pen > to as f32 {
                break;
            }
            if c != ' ' && pen + advance >= from as f32 {
                // Quarter-pixel steps keep the spacing even at small sizes.
                let steps = (pen * 4.0).round() as i32;
                if let Some(g) = self.glyph(c, bold, px, steps.rem_euclid(4) as u8) {
                    blit(p, &g, steps.div_euclid(4) + g.left, baseline + g.top, (from, to), color);
                }
            }
            pen += advance;
        }
    }

    /// `s` cut to `width` with an ellipsis if it does not fit. Control characters are dropped.
    pub fn fit(&self, s: &str, px: f32, width: f32) -> String {
        let room = width - self.advance('…', false) * px;
        let (mut used, mut cut) = (0.0, None);
        let mut out = String::with_capacity(s.len());
        for c in s.chars().filter(|c| !c.is_control()) {
            if used <= room {
                cut = Some(out.len());
            }
            used += self.advance(c, false) * px;
            if used > width {
                out.truncate(cut.unwrap_or(0));
                return out + "…";
            }
            out.push(c);
        }
        out
    }

    /// Breaks `s` into at most `max` lines, on spaces where possible. The last line gets an ellipsis.
    pub fn wrap(&self, s: &str, px: f32, width: f32, max: usize) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        let mut rest: &str = s.trim();
        while !rest.is_empty() {
            if out.len() + 1 == max {
                let last = rest.split('\n').next().unwrap_or("");
                let more = rest.len() > last.len();
                out.push(self.fit(&if more { format!("{last} …") } else { last.to_string() }, px, width));
                break;
            }
            let (mut used, mut space, mut end) = (0.0, None, rest.len());
            for (i, c) in rest.char_indices() {
                if c == '\n' {
                    end = i;
                    break;
                }
                used += self.advance(c, false) * px;
                if used > width && i > 0 {
                    end = space.unwrap_or(i);
                    break;
                }
                // File names have few spaces, so allow a break after these too.
                if c == ' ' {
                    space = Some(i);
                } else if matches!(c, '-' | '_' | '.' | '/') && i > 0 {
                    space = Some(i + 1);
                }
            }
            out.push(rest[..end].trim_end().to_string());
            rest = rest[end..].trim_start_matches(' ');
            rest = rest.strip_prefix('\n').unwrap_or(rest);
        }
        out
    }
}

fn blit(p: &mut PixmapMut, g: &Glyph, left: i32, top: i32, clip: (i32, i32), color: Rgba) {
    let (w, h) = (p.width() as i32, p.height() as i32);
    let pixels = p.pixels_mut();
    for (row, line) in g.coverage.chunks_exact(g.width.max(1)).enumerate() {
        let y = top + row as i32;
        if y < 0 || y >= h {
            continue;
        }
        for (column, &cov) in line.iter().enumerate() {
            let x = left + column as i32;
            if cov == 0 || x < clip.0 || x >= clip.1 {
                continue;
            }
            let slot = &mut pixels[(y * w + x) as usize];
            *slot = over(*slot, color, cov as u32 * color[3] as u32 / 255);
        }
    }
}

/// `color` over `under` with alpha `a`, all premultiplied as needed.
pub(crate) fn over(under: PremultipliedColorU8, color: Rgba, a: u32) -> PremultipliedColorU8 {
    let mix = |src: u8, dst: u8| ((src as u32 * a + dst as u32 * (255 - a) + 127) / 255) as u8;
    let alpha = (a + (under.alpha() as u32 * (255 - a) + 127) / 255).min(255) as u8;
    PremultipliedColorU8::from_rgba(
        mix(color[0], under.red()).min(alpha),
        mix(color[1], under.green()).min(alpha),
        mix(color[2], under.blue()).min(alpha),
        alpha,
    )
    .unwrap_or(under)
}

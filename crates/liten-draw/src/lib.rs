//! Tiny software painter: shapes, text and icons, plus the settings and colours everything shares.

pub mod calc;
pub mod config;
pub mod shortcuts;
pub mod displays;
pub mod greeter;
mod icons;
pub mod live;
pub mod lock;
mod sheet;
mod text;
mod theme;
pub mod wallpaper;

pub use icons::{icon, icon_names};
pub use sheet::Sheet;
pub use text::{Text, Weight};
pub use theme::{accent_of, apply, theme, Theme};

use tiny_skia::{
    Color, FilterQuality, GradientStop, LinearGradient, Paint, Path, PathBuilder, Pixmap, PixmapPaint, Point,
    PremultipliedColorU8, SpreadMode, Stroke, Transform,
};

pub type Rgba = [u8; 4];

pub fn alpha(c: Rgba, a: u8) -> Rgba {
    [c[0], c[1], c[2], a]
}

/// `t` of the way from `a` to `b`.
pub fn mix(a: Rgba, b: Rgba, t: f32) -> Rgba {
    std::array::from_fn(|i| (a[i] as f32 + (b[i] as f32 - a[i] as f32) * t.clamp(0.0, 1.0)).round() as u8)
}

fn color(c: Rgba) -> Color {
    Color::from_rgba8(c[0], c[1], c[2], c[3])
}

fn paint_of(c: Rgba) -> Paint<'static> {
    let mut paint = Paint::default();
    paint.set_color(color(c));
    paint.anti_alias = true;
    paint
}

/// Replaces every pixel.
pub fn clear(p: &mut Sheet, c: Rgba) {
    p.pixels().fill(color(c));
}

fn rounded(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<Path> {
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    let r = r.min(w / 2.0).min(h / 2.0).max(0.0);
    // How far the control points sit from the corner for a circular arc.
    let k = r * 0.4477;
    let mut p = PathBuilder::new();
    p.move_to(x + r, y);
    p.line_to(x + w - r, y);
    p.cubic_to(x + w - k, y, x + w, y + k, x + w, y + r);
    p.line_to(x + w, y + h - r);
    p.cubic_to(x + w, y + h - k, x + w - k, y + h, x + w - r, y + h);
    p.line_to(x + r, y + h);
    p.cubic_to(x + k, y + h, x, y + h - k, x, y + h - r);
    p.line_to(x, y + r);
    p.cubic_to(x, y + k, x + k, y, x + r, y);
    p.close();
    p.finish()
}

pub fn round_rect(p: &mut Sheet, x: f32, y: f32, w: f32, h: f32, r: f32, c: Rgba) {
    if r <= 0.0 && x.fract() == 0.0 && y.fract() == 0.0 && w.fract() == 0.0 && h.fract() == 0.0 {
        return flat_rect(p, x, y, w, h, c);
    }
    if let Some(path) = rounded(x, y, w, h, r) {
        p.fill(&path, &paint_of(c));
    }
}

/// Whole-pixel rectangles need no path rasteriser. Terminals draw thousands of them. At other
/// scales their edges go to the nearest pixel, so that neighbours still meet and lines stay sharp.
fn flat_rect(p: &mut Sheet, x: f32, y: f32, w: f32, h: f32, c: Rgba) {
    let scale = p.scale();
    let p = p.pixels();
    let (pw, ph) = (p.width() as i32, p.height() as i32);
    let ends = |from: f32, size: f32, limit: i32| {
        let start = (from * scale).round() as i32;
        let end = ((from + size) * scale).round() as i32;
        // However small the scale, a line is never lost.
        let end = if size > 0.0 { end.max(start + 1) } else { end };
        (start.clamp(0, limit) as usize, end.clamp(0, limit) as usize)
    };
    let ((x0, x1), (y0, y1)) = (ends(x, w, pw), ends(y, h, ph));
    if x0 >= x1 || c[3] == 0 {
        return;
    }
    let solid = PremultipliedColorU8::from_rgba(c[0], c[1], c[2], 255).filter(|_| c[3] == 255);
    let pixels = p.pixels_mut();
    for row in y0..y1 {
        let line = &mut pixels[row * pw as usize + x0..row * pw as usize + x1];
        match solid {
            Some(solid) => line.fill(solid),
            None => line.iter_mut().for_each(|px| *px = text::over(*px, c, c[3] as u32)),
        }
    }
}

/// An outline drawn just inside the rectangle.
#[allow(clippy::too_many_arguments)]
pub fn border(p: &mut Sheet, x: f32, y: f32, w: f32, h: f32, r: f32, width: f32, c: Rgba) {
    let half = width / 2.0;
    if let Some(path) = rounded(x + half, y + half, w - width, h - width, (r - half).max(0.0)) {
        let stroke = Stroke { width, ..Stroke::default() };
        p.stroke(&path, &paint_of(c), &stroke);
    }
}

/// A rounded rectangle shaded from `top` to `bottom`.
#[allow(clippy::too_many_arguments)]
pub fn gradient_rect(p: &mut Sheet, x: f32, y: f32, w: f32, h: f32, r: f32, top: Rgba, bottom: Rgba) {
    let Some(path) = rounded(x, y, w, h, r) else { return };
    p.fill(&path, &gradient(y, y + h, top, bottom));
}

pub(crate) fn gradient(y0: f32, y1: f32, top: Rgba, bottom: Rgba) -> Paint<'static> {
    let mut paint = paint_of(top);
    let stops = vec![GradientStop::new(0.0, color(top)), GradientStop::new(1.0, color(bottom))];
    if let Some(shader) = LinearGradient::new(Point::from_xy(0.0, y0), Point::from_xy(0.0, y1), stops, SpreadMode::Pad, Transform::identity()) {
        paint.shader = shader;
    }
    paint
}

/// A soft shadow around a rectangle, `size` pixels wide. Draw it before the rectangle.
pub fn shadow(p: &mut Sheet, x: f32, y: f32, w: f32, h: f32, r: f32, size: f32) {
    let steps = (size / 2.0).clamp(4.0, 12.0) as i32;
    for i in 0..steps {
        let grow = size * (1.0 - i as f32 / steps as f32);
        let a = 5.0 + 9.0 * i as f32 / steps as f32;
        round_rect(p, x - grow, y - grow + size * 0.25, w + grow * 2.0, h + grow * 2.0, r + grow, [0, 0, 0, a as u8]);
    }
}

pub fn circle(p: &mut Sheet, x: f32, y: f32, r: f32, c: Rgba) {
    round_rect(p, x - r, y - r, r * 2.0, r * 2.0, r, c);
}

/// A ring from the top clockwise, `value` (0 to 1) of the way round.
pub fn arc(p: &mut Sheet, x: f32, y: f32, r: f32, width: f32, value: f32, c: Rgba) {
    let steps = (48.0 * value.clamp(0.0, 1.0)).ceil().max(1.0) as i32;
    let mut path = PathBuilder::new();
    for i in 0..=steps {
        let a = std::f32::consts::TAU * value.clamp(0.0, 1.0) * i as f32 / steps as f32;
        let (px, py) = (x + r * a.sin(), y - r * a.cos());
        if i == 0 { path.move_to(px, py) } else { path.line_to(px, py) }
    }
    if let Some(path) = path.finish() {
        let stroke = Stroke { width, line_cap: tiny_skia::LineCap::Round, ..Stroke::default() };
        p.stroke(&path, &paint_of(c), &stroke);
    }
}

pub fn battery_icon(p: &mut Sheet, x: f32, y: f32, level: u8, charging: bool, c: Rgba) {
    let line = theme().text;
    border(p, x - 11.0, y - 6.0, 20.0, 12.0, 3.5, 1.4, line);
    round_rect(p, x + 10.0, y - 2.0, 1.8, 4.0, 0.9, line);
    round_rect(p, x - 9.0, y - 4.0, 16.0 * level.min(100) as f32 / 100.0, 8.0, 1.8, c);
    if charging {
        icon(p, "bolt", x - 1.0, y, 13.0, line);
    }
}

/// Scales `image` to fit a square of `size` at (x, y), keeping its shape.
pub fn image(p: &mut Sheet, image: &Pixmap, x: f32, y: f32, size: f32) {
    image_in(p, image, x, y, size, size, 1.0);
}

/// Scales `image` to fit inside a box, centred.
pub fn image_in(p: &mut Sheet, image: &Pixmap, x: f32, y: f32, w: f32, h: f32, opacity: f32) {
    let (iw, ih) = (image.width() as f32, image.height() as f32);
    let scale = (w / iw).min(h / ih);
    let t = Transform::from_scale(scale, scale).post_translate(x + (w - iw * scale) / 2.0, y + (h - ih * scale) / 2.0);
    let quality = if (scale * p.scale() - 1.0).abs() < 0.001 { FilterQuality::Nearest } else { FilterQuality::Bilinear };
    p.image(image, &PixmapPaint { quality, opacity, ..PixmapPaint::default() }, t);
}

/// Fills a rounded box with `image`, cropping what does not fit.
pub fn image_cover(p: &mut Sheet, image: &Pixmap, x: f32, y: f32, w: f32, h: f32, r: f32) {
    let (iw, ih) = (image.width() as f32, image.height() as f32);
    let scale = (w / iw).max(h / ih);
    let t = Transform::from_scale(scale, scale).post_translate(x + (w - iw * scale) / 2.0, y + (h - ih * scale) / 2.0);
    let Some(path) = rounded(x, y, w, h, r) else { return };
    let paint = Paint {
        shader: tiny_skia::Pattern::new(image.as_ref(), SpreadMode::Pad, FilterQuality::Bilinear, 1.0, t),
        anti_alias: true,
        ..Paint::default()
    };
    p.fill(&path, &paint);
}

/// Fills a rounded box with the part of `behind` that belongs there, as if `behind` were spread
/// over the whole sheet. With a blurred picture this looks like frosted glass.
#[allow(clippy::too_many_arguments)]
pub fn glass(p: &mut Sheet, behind: &Pixmap, x: f32, y: f32, w: f32, h: f32, r: f32, opacity: f32) {
    let Some(path) = rounded(x, y, w, h, r) else { return };
    let t = Transform::from_scale(p.width() / behind.width() as f32, p.height() / behind.height() as f32);
    let paint = Paint {
        shader: tiny_skia::Pattern::new(behind.as_ref(), SpreadMode::Pad, FilterQuality::Bilinear, opacity.clamp(0.0, 1.0), t),
        anti_alias: true,
        ..Paint::default()
    };
    p.fill(&path, &paint);
}

/// Averages a picture down to about `max` pixels on its longest side. Unlike a single bilinear
/// draw this does not shimmer or drop detail.
pub fn shrink(image: &Pixmap, max: u32) -> Option<Pixmap> {
    let longest = image.width().max(image.height());
    if longest <= max {
        return Some(image.clone());
    }
    let (w, h) = ((image.width() * max / longest).max(1), (image.height() * max / longest).max(1));
    let mut out = Pixmap::new(w, h)?;
    let (iw, ih) = (image.width() as usize, image.height() as usize);
    let source = image.pixels();
    for (i, slot) in out.pixels_mut().iter_mut().enumerate() {
        let (x, y) = (i % w as usize, i / w as usize);
        let (x0, x1) = (x * iw / w as usize, ((x + 1) * iw / w as usize).max(x * iw / w as usize + 1));
        let (y0, y1) = (y * ih / h as usize, ((y + 1) * ih / h as usize).max(y * ih / h as usize + 1));
        let mut sum = [0u32; 4];
        for line in y0..y1.min(ih) {
            for px in &source[line * iw + x0..line * iw + x1.min(iw)] {
                sum[0] += px.red() as u32;
                sum[1] += px.green() as u32;
                sum[2] += px.blue() as u32;
                sum[3] += px.alpha() as u32;
            }
        }
        let n = ((x1.min(iw) - x0) * (y1.min(ih) - y0)) as u32;
        let c = sum.map(|v| (v / n.max(1)) as u8);
        if let Some(px) = PremultipliedColorU8::from_rgba(c[0].min(c[3]), c[1].min(c[3]), c[2].min(c[3]), c[3]) {
            *slot = px;
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fitted_text_is_never_too_wide() {
        let Ok(t) = Text::load() else { return };
        for width in [10.0, 40.0, 90.0, 400.0] {
            let s = t.fit("A fairly long file name.tar.gz", 13.0, width);
            assert!(t.width(&s, 13.0) <= width.max(t.width("…", 13.0)), "{s}");
        }
        let lines = t.wrap("one two three four five six seven", 13.0, 60.0, 3);
        assert_eq!(lines.len(), 3);
        assert!(lines.iter().all(|l| t.width(l, 13.0) <= 60.0));
    }

    #[test]
    fn shapes_stay_inside_the_picture() {
        let mut pixmap = Pixmap::new(20, 20).unwrap();
        let mut p = Sheet::from(pixmap.as_mut());
        round_rect(&mut p, -5.0, -5.0, 60.0, 8.0, 0.0, [255, 0, 0, 128]);
        round_rect(&mut p, 15.0, 15.0, 60.0, 60.0, 4.0, [0, 255, 0, 255]);
        assert!(pixmap.pixel(0, 0).unwrap().red() > 120);
        assert_eq!(pixmap.pixel(0, 10).unwrap().alpha(), 0);
        assert_eq!(shrink(&pixmap, 5).unwrap().width(), 5);
    }

    #[test]
    fn scaled_shapes_land_where_they_should() {
        let mut pixmap = Pixmap::new(30, 30).unwrap();
        let mut p = Sheet::new(pixmap.as_mut(), (20.0, 20.0), 1.5);
        assert_eq!((p.width(), p.height()), (20.0, 20.0));
        // Two neighbours and a hairline.
        round_rect(&mut p, 0.0, 0.0, 5.0, 10.0, 0.0, [255, 0, 0, 255]);
        round_rect(&mut p, 5.0, 0.0, 5.0, 10.0, 0.0, [0, 255, 0, 255]);
        round_rect(&mut p, 0.0, 15.0, 20.0, 1.0, 0.0, [0, 0, 255, 255]);
        assert!((0..15).all(|x| pixmap.pixel(x, 3).unwrap().alpha() == 255));
        assert_eq!(pixmap.pixel(15, 3).unwrap().alpha(), 0);
        assert_eq!(pixmap.pixel(29, 23).unwrap().blue(), 255);
    }
}

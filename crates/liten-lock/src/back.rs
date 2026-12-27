//! The two pictures behind everything: the wallpaper, and a soft, darker copy for the password.

use liten_draw::{
    gradient_rect, image_cover,
    live::Live,
    lock::Behind,
    round_rect, shrink, theme,
    wallpaper::{load_image, paint_preset},
    Sheet,
};
use tiny_skia::Pixmap;

/// How much a live wallpaper is darkened: at rest, and behind the password.
pub const DIM: (f32, f32) = (0.2, 0.45);

/// Where the picture comes from, with files already read.
pub enum Source {
    Plain,
    Preset(String),
    Picture(Pixmap),
    /// Something to look at until the live wallpaper has started: a small preview.
    Preview(Pixmap),
}

impl Source {
    /// Reads what it needs, no larger than `room` pixels.
    pub fn open(behind: &Behind, room: u32) -> Self {
        match behind {
            Behind::Plain => Self::Plain,
            Behind::Preset(name) => Self::Preset(name.clone()),
            // A picture that can not be read should not keep anybody from unlocking.
            Behind::Picture(file) => load_image(file, room.max(1920)).map_or(Self::Preset("dusk".into()), Self::Picture),
            Behind::Live(path) => Live::open(path).and_then(|l| l.picture(1024)).map_or(Self::Plain, Self::Preview),
        }
    }

    fn paint(&self, p: &mut Sheet) {
        let (w, h) = (p.width(), p.height());
        match self {
            Self::Preset(name) => paint_preset(p, name),
            Self::Picture(image) | Self::Preview(image) => image_cover(p, image, 0.0, 0.0, w, h, 0.0),
            Self::Plain => gradient_rect(p, 0.0, 0.0, w, h, 0.0, theme().raised, theme().window),
        }
    }
}

/// Both pictures at the size of one display.
pub struct Back {
    pub sharp: Pixmap,
    pub soft: Pixmap,
}

impl Back {
    /// `pixels` is the real size.
    pub fn new(source: &Source, pixels: (u32, u32)) -> Option<Self> {
        let mut sharp = Pixmap::new(pixels.0.max(1), pixels.1.max(1))?;
        let (w, h) = (sharp.width() as f32, sharp.height() as f32);
        // Nothing may show through, whatever the picture is made of.
        sharp.fill(tiny_skia::Color::BLACK);
        source.paint(&mut sharp.as_mut().into());
        let soft = soften(&sharp)?;
        if matches!(source, Source::Preview(_)) {
            // Far too small to be seen at this size as it is.
            sharp = soft.clone();
        }
        let shade = |p: &mut Sheet, a: f32| round_rect(p, 0.0, 0.0, w, h, 0.0, [0, 0, 0, (a * 255.0) as u8]);
        let mut p = Sheet::from(sharp.as_mut());
        shade(&mut p, DIM.0 * 0.5);
        // White text has to be readable on snow as well.
        gradient_rect(&mut p, 0.0, 0.0, w, h * 0.6, 0.0, [0, 0, 0, 90], [0, 0, 0, 0]);
        gradient_rect(&mut p, 0.0, h * 0.75, w, h * 0.25, 0.0, [0, 0, 0, 0], [0, 0, 0, 100]);
        Some(Self { sharp, soft })
    }

    /// Fills `out` with what is `t` of the way from sharp to soft. Where a live wallpaper shows
    /// (`live`, 0 to 1), only its shade is left.
    pub fn fill(&self, out: &mut [u8], t: f32, live: f32) {
        let (sharp, soft) = (self.sharp.data(), self.soft.data());
        if out.len() != sharp.len() {
            return out.fill(0);
        }
        if live <= 0.0 && (t <= 0.0 || t >= 1.0) {
            return out.copy_from_slice(if t <= 0.0 { sharp } else { soft });
        }
        let part = |v: f32| (v.clamp(0.0, 1.0) * 256.0) as u32;
        let (t256, still) = (part(t), part(1.0 - live));
        let shade = [0, 0, 0, ((DIM.0 + (DIM.1 - DIM.0) * t.clamp(0.0, 1.0)) * 255.0) as u32 * (256 - still) / 256];
        if still == 0 {
            let shade = shade.map(|v| v as u8);
            return out.chunks_exact_mut(4).for_each(|px| px.copy_from_slice(&shade));
        }
        for ((out, a), b) in out.chunks_exact_mut(4).zip(sharp.chunks_exact(4)).zip(soft.chunks_exact(4)) {
            for i in 0..4 {
                let mixed = (a[i] as u32 * (256 - t256) + b[i] as u32 * t256) / 256;
                out[i] = (mixed * still / 256 + shade[i]).min(255) as u8;
            }
        }
    }
}

/// A blurred copy, darkened for the password. Worked out in fractions and with a little noise, as
/// dark and smooth is where steps between colours show most.
fn soften(sharp: &Pixmap) -> Option<Pixmap> {
    let small = shrink(sharp, 200)?;
    let (sw, sh) = (small.width() as usize, small.height() as usize);
    let mut colors: Vec<[f32; 3]> = small.pixels().iter().map(|p| [p.red(), p.green(), p.blue()].map(f32::from)).collect();
    // Three rounds of averaging neighbours look like a real lens blur.
    for _ in 0..3 {
        (0..sh).for_each(|y| smear(&mut colors, y * sw, 1, sw, 4));
        (0..sw).for_each(|x| smear(&mut colors, x, sw, sh, 4));
    }
    let mut out = Pixmap::new(sharp.width(), sharp.height())?;
    let (w, h) = (out.width() as usize, out.height() as usize);
    // Which two small pixels each pixel is between, and how far along.
    let between = |i: usize, large: usize, small: usize| {
        let at = ((i as f32 + 0.5) * small as f32 / large as f32 - 0.5).clamp(0.0, small as f32 - 1.0);
        (at as usize, (at as usize + 1).min(small - 1), at.fract())
    };
    let columns: Vec<_> = (0..w).map(|x| between(x, w, sw)).collect();
    let mut noise = 0x9e37_79b9u32;
    for (y, row) in out.data_mut().chunks_exact_mut(w * 4).enumerate() {
        let (y0, y1, v) = between(y, h, sh);
        let line: Vec<[f32; 3]> = (0..sw).map(|x| std::array::from_fn(|c| colors[y0 * sw + x][c] * (1.0 - v) + colors[y1 * sw + x][c] * v)).collect();
        for (px, (x0, x1, u)) in row.chunks_exact_mut(4).zip(&columns) {
            noise ^= noise << 13;
            noise ^= noise >> 17;
            noise ^= noise << 5;
            let grain = (noise >> 24) as f32 / 256.0;
            for c in 0..3 {
                px[c] = ((line[*x0][c] * (1.0 - u) + line[*x1][c] * u) * (1.0 - DIM.1) + grain) as u8;
            }
            px[3] = 255;
        }
    }
    Some(out)
}

/// Averages one row or column: `count` colours from `start`, each `step` further.
fn smear(data: &mut [[f32; 3]], start: usize, step: usize, count: usize, radius: isize) {
    let line: Vec<[f32; 3]> = (0..count).map(|i| data[start + i * step]).collect();
    for i in 0..count as isize {
        let mut sum = [0.0; 3];
        for n in i - radius..=i + radius {
            let near = line[n.clamp(0, count as isize - 1) as usize];
            (0..3).for_each(|c| sum[c] += near[c]);
        }
        data[start + i as usize * step] = sum.map(|s| s / (radius * 2 + 1) as f32);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_shows_through_unless_a_live_wallpaper_does() {
        // Half of this picture is transparent.
        let mut holes = Pixmap::new(40, 40).unwrap();
        holes.data_mut()[..3200].fill(255);
        for source in [Source::Plain, Source::Preset("sand".into()), Source::Picture(holes)] {
            let back = Back::new(&source, (64, 48)).unwrap();
            let mut out = vec![0; 64 * 48 * 4];
            for t in [0.0, 0.3, 1.0] {
                back.fill(&mut out, t, 0.0);
                assert!(out.chunks(4).all(|px| px[3] >= 253), "{t}");
            }
            back.fill(&mut out, 0.0, 1.0);
            assert!(out.chunks(4).all(|px| px[..3] == [0, 0, 0] && px[3] < 80));
        }
    }

    #[test]
    fn blurring_keeps_the_brightness() {
        let mut p = Pixmap::new(60, 40).unwrap();
        p.fill(tiny_skia::Color::from_rgba8(100, 150, 200, 255));
        let soft = soften(&p).unwrap();
        for (px, was) in [0, 1, 2].map(|c| soft.data()[c] as f32).into_iter().zip([100.0, 150.0, 200.0]) {
            assert!((px - was * (1.0 - DIM.1)).abs() <= 1.0);
        }
    }
}

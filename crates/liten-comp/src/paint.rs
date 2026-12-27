//! Things the compositor paints itself: shadows, outlines and labels, kept as textures.

use std::collections::HashMap;

use liten_draw::{alpha, border, mix, round_rect, shadow, theme, Rgba, Sheet, Text, Weight};
use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            element::{
                memory::{MemoryRenderBuffer, MemoryRenderBufferRenderElement},
                Element, Id, Kind, RenderElement, UnderlyingStorage,
            },
            gles::{GlesError, GlesFrame, GlesRenderer},
            utils::{CommitCounter, DamageSet, OpaqueRegions},
        },
    },
    utils::{Buffer, Logical, Physical, Point, Rectangle, Scale, Size, Transform},
};
use tiny_skia::{BlendMode, Paint, Pixmap};

/// A rectangle in the pixels of one display.
pub type Pixels = Rectangle<i32, Physical>;

/// The part of the desktop that a display shows, and how densely.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    pub area: Rectangle<i32, Logical>,
    pub scale: f64,
    pub light: Light,
}

/// How bright a display can go, for programs that show more than the ordinary range.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Light {
    /// Plain white, in candela per square metre.
    pub white: f32,
    /// The brightest possible, as a multiple of plain white.
    pub peak: f32,
}

impl Light {
    /// A display that stops at white.
    pub const PLAIN: Self = Self { white: liten_draw::displays::WHITE as f32, peak: 1.0 };
}

impl View {
    pub fn point(&self, at: Point<f64, Logical>) -> Point<i32, Physical> {
        (at - self.area.loc.to_f64()).to_physical(self.scale).to_i32_round()
    }

    /// Both corners are rounded on their own, so that what touches on the desktop touches here.
    pub fn rect(&self, rect: Rectangle<i32, Logical>) -> Pixels {
        let (from, to) = (self.point(rect.loc.to_f64()), self.point((rect.loc + rect.size.to_point()).to_f64()));
        Rectangle::new(from, (to - from).to_size())
    }

    /// The display itself, from corner to corner.
    pub fn whole(&self) -> Pixels {
        Rectangle::from_size(self.area.size.to_f64().to_physical(self.scale).to_i32_ceil())
    }

    pub fn length(&self, length: i32) -> i32 {
        pixels(length, self.scale)
    }
}

/// How many pixels a length takes up.
pub fn pixels(length: i32, scale: f64) -> i32 {
    (length as f64 * scale).round() as i32
}

/// Something painted, ready to be used by the graphics card.
#[derive(Clone)]
pub struct Image {
    buffer: MemoryRenderBuffer,
    pub size: Size<i32, Physical>,
}

impl Image {
    pub fn new(rgba: &[u8], size: (i32, i32)) -> Self {
        let buffer = MemoryRenderBuffer::from_slice(rgba, Fourcc::Abgr8888, size, 1, Transform::Normal, None);
        Self { buffer, size: size.into() }
    }

    /// Paints one of this size in logical units.
    pub fn paint(size: (i32, i32), scale: f64, paint: impl FnOnce(&mut Sheet)) -> Option<Self> {
        let (w, h) = (size.0.max(1) as u32, size.1.max(1) as u32);
        let real = Sheet::pixels_for((w, h), scale as f32);
        let mut pixels = Pixmap::new(real.0, real.1)?;
        paint(&mut Sheet::new(pixels.as_mut(), (w as f32, h as f32), scale as f32));
        Some(Self::from(&pixels))
    }

    pub fn at(&self, renderer: &mut GlesRenderer, at: Point<i32, Physical>, opacity: f32) -> Option<Picture> {
        self.part(renderer, Rectangle::from_size(self.size), Rectangle::new(at, self.size), opacity)
    }

    /// Stretches a part of it over `to`.
    fn part(&self, renderer: &mut GlesRenderer, from: Pixels, to: Pixels, opacity: f32) -> Option<Picture> {
        // One logical unit is one pixel as far as Smithay knows; see `Picture`.
        let from = from.to_f64().to_logical(1.0);
        let size = to.size.to_logical(1);
        MemoryRenderBufferRenderElement::from_buffer(
            renderer, to.loc.to_f64(), &self.buffer, Some(opacity), Some(from), Some(size), Kind::Unspecified,
        )
        .ok()
        .map(Picture)
    }
}

impl From<&Pixmap> for Image {
    fn from(pixels: &Pixmap) -> Self {
        Self::new(pixels.data(), (pixels.width() as i32, pixels.height() as i32))
    }
}

/// An image at a fixed place in pixels. The scale of the display went into it when it was painted,
/// so it is not applied again.
#[derive(Debug)]
pub struct Picture(MemoryRenderBufferRenderElement<GlesRenderer>);

const REAL: Scale<f64> = Scale { x: 1.0, y: 1.0 };

impl Element for Picture {
    fn id(&self) -> &Id {
        self.0.id()
    }
    fn current_commit(&self) -> CommitCounter {
        self.0.current_commit()
    }
    fn src(&self) -> Rectangle<f64, Buffer> {
        self.0.src()
    }
    fn transform(&self) -> Transform {
        self.0.transform()
    }
    fn geometry(&self, _scale: Scale<f64>) -> Pixels {
        self.0.geometry(REAL)
    }
    fn damage_since(&self, _scale: Scale<f64>, commit: Option<CommitCounter>) -> DamageSet<i32, Physical> {
        self.0.damage_since(REAL, commit)
    }
    fn opaque_regions(&self, _scale: Scale<f64>) -> OpaqueRegions<i32, Physical> {
        self.0.opaque_regions(REAL)
    }
    fn alpha(&self) -> f32 {
        self.0.alpha()
    }
    fn kind(&self) -> Kind {
        self.0.kind()
    }
}

impl RenderElement<GlesRenderer> for Picture {
    fn draw(
        &self,
        frame: &mut GlesFrame<'_, '_>,
        src: Rectangle<f64, Buffer>,
        dst: Pixels,
        damage: &[Pixels],
        opaque_regions: &[Pixels],
    ) -> Result<(), GlesError> {
        self.0.draw(frame, src, dst, damage, opaque_regions)
    }
    fn underlying_storage(&self, renderer: &mut GlesRenderer) -> Option<UnderlyingStorage<'_>> {
        self.0.underlying_storage(renderer)
    }
}

/// A small picture whose corners keep their size while its edges stretch, so that one texture
/// serves rectangles of every size.
pub struct Patch {
    image: Image,
    /// Both in pixels: a corner of the picture, and how far it reaches beyond the rectangle it
    /// goes around.
    corner: i32,
    margin: i32,
}

/// The stretched strip between two corners.
const MIDDLE: i32 = 8;

impl Patch {
    /// `paint` gets the picture, where the square in it starts and how long its sides are.
    fn new(scale: f64, margin: i32, radius: i32, paint: impl FnOnce(&mut Sheet, f32, f32)) -> Option<Self> {
        // The square starts and ends on whole pixels, or its edges would be blurred.
        let margin = pixels(margin, scale);
        let corner = margin + (radius as f64 * scale).ceil() as i32;
        let side = corner * 2 + MIDDLE;
        let mut picture = Pixmap::new(side as u32, side as u32)?;
        let s = scale as f32;
        paint(&mut Sheet::new(picture.as_mut(), (side as f32 / s, side as f32 / s), s), margin as f32 / s, (side - margin * 2) as f32 / s);
        Some(Self { image: Image::from(&picture), corner, margin })
    }

    /// Draws it around `rect`. The centre is only worth drawing if something is painted there.
    pub fn draw(&self, renderer: &mut GlesRenderer, rect: Pixels, opacity: f32, centre: bool, mut out: impl FnMut(Picture)) {
        let c = self.corner;
        let at = rect.loc - Point::from((self.margin, self.margin));
        let size: Size<i32, Physical> = (rect.size.w + self.margin * 2, rect.size.h + self.margin * 2).into();
        if size.w < c * 2 || size.h < c * 2 {
            return;
        }
        let columns = [(0, c, 0, c), (c, size.w - c * 2, c + 2, MIDDLE - 4), (size.w - c, c, c + MIDDLE, c)];
        let rows = [(0, c, 0, c), (c, size.h - c * 2, c + 2, MIDDLE - 4), (size.h - c, c, c + MIDDLE, c)];
        for (j, (y, h, sy, sh)) in rows.into_iter().enumerate() {
            for (i, (x, w, sx, sw)) in columns.into_iter().enumerate() {
                if w == 0 || h == 0 || (i == 1 && j == 1 && !centre) {
                    continue;
                }
                let from = Rectangle::new((sx, sy).into(), (sw, sh).into());
                let to = Rectangle::new(at + Point::from((x, y)), (w, h).into());
                if let Some(picture) = self.image.part(renderer, from, to, opacity) {
                    out(picture);
                }
            }
        }
    }
}

/// Everything that depends on the theme, made again when the settings change.
pub struct Look {
    pub shadow: Patch,
    pub shadow_weak: Patch,
    /// Around the focused window while tiling.
    pub frame: Patch,
    /// Where a dragged window will go, and the area being picked for a screenshot.
    pub target: Patch,
    pub panel: Patch,
    pub highlight: Patch,
}

/// How far window shadows reach.
pub const SHADOW: i32 = 26;
pub const RADIUS: i32 = 11;

fn hollow(p: &mut Sheet, at: f32, side: f32, radius: f32) {
    let mut paint = Paint { blend_mode: BlendMode::Clear, anti_alias: true, ..Paint::default() };
    paint.set_color_rgba8(0, 0, 0, 255);
    let mut cut = |path: Option<tiny_skia::Path>| {
        if let Some(path) = path {
            p.fill(&path, &paint);
        }
    };
    let bar = |x, y, w, h| tiny_skia::Rect::from_xywh(x, y, w, h).map(tiny_skia::PathBuilder::from_rect);
    cut(bar(at + radius, at, side - radius * 2.0, side));
    cut(bar(at, at + radius, side, side - radius * 2.0));
    for (x, y) in [(radius, radius), (side - radius, radius), (radius, side - radius), (side - radius, side - radius)] {
        cut(tiny_skia::PathBuilder::from_circle(at + x, at + y, radius));
    }
}

impl Look {
    pub fn new(scale: f64) -> Option<Self> {
        let t = theme();
        let edge: Rgba = if t.light { [20, 24, 50, 46] } else { [255, 255, 255, 34] };
        let around = |strength: f32, edge: Rgba| {
            Patch::new(scale, SHADOW, RADIUS, |p, m, side| {
                let r = RADIUS as f32;
                shadow(p, m, m, side, side, r, m * strength);
                hollow(p, m, side, r);
                border(p, m - 1.0, m - 1.0, side + 2.0, side + 2.0, r + 1.0, 1.0, edge);
            })
        };
        Some(Self {
            shadow: around(0.78, edge)?,
            shadow_weak: around(0.42, edge)?,
            frame: Patch::new(scale, 2, RADIUS, |p, m, side| {
                border(p, 0.0, 0.0, side + m * 2.0, side + m * 2.0, RADIUS as f32 + m, m, t.accent);
            })?,
            target: Patch::new(scale, 0, 12, |p, _, side| {
                round_rect(p, 0.0, 0.0, side, side, 12.0, alpha(t.accent, 56));
                border(p, 0.0, 0.0, side, side, 12.0, 2.0, alpha(t.accent, 220));
            })?,
            panel: Patch::new(scale, 20, 18, |p, m, side| {
                shadow(p, m, m, side, side, 18.0, 16.0);
                round_rect(p, m, m, side, side, 18.0, t.solid);
                border(p, m, m, side, side, 18.0, 1.0, t.border);
            })?,
            highlight: Patch::new(scale, 0, 12, |p, _, side| {
                round_rect(p, 0.0, 0.0, side, side, 12.0, alpha(mix(t.solid, t.accent, 0.35), 150));
                border(p, 0.0, 0.0, side, side, 12.0, 2.0, t.accent);
            })?,
        })
    }
}

/// One look for each density in use.
#[derive(Default)]
pub struct Looks(HashMap<u64, Option<Look>>);

impl Looks {
    /// Paints what is missing for this density.
    pub fn prepare(&mut self, scale: f64) {
        self.0.entry(scale.to_bits()).or_insert_with(|| Look::new(scale));
    }

    pub fn get(&self, scale: f64) -> Option<&Look> {
        self.0.get(&scale.to_bits())?.as_ref()
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }
}

/// Labels and the like, by what is on them.
#[derive(Default)]
pub struct Labels {
    /// With the number of frames since each was used.
    made: HashMap<String, (Image, u32)>,
}

impl Labels {
    pub fn get(&mut self, key: &str, size: (i32, i32), scale: f64, paint: impl FnOnce(&mut Sheet)) -> Option<Image> {
        let key = format!("{key}\0{scale}");
        if let Some((image, age)) = self.made.get_mut(&key) {
            *age = 0;
            return Some(image.clone());
        }
        let made = Image::paint(size, scale, paint)?;
        self.made.insert(key, (made.clone(), 0));
        Some(made)
    }

    /// One centred line of text.
    #[allow(clippy::too_many_arguments)]
    pub fn text(&mut self, text: &Text, line: &str, px: f32, width: i32, color: Rgba, weight: Weight, scale: f64) -> Option<Image> {
        let key = format!("{line}\0{px}\0{width}\0{color:?}");
        let height = (px * 1.7) as i32;
        self.get(&key, (width, height), scale, |p| {
            let line = text.fit(line, px, width as f32 - 4.0);
            text.centre(p, &line, width as f32 / 2.0, height as f32 / 2.0, px, color, weight);
        })
    }

    /// Called after each frame: forgets what has not been used for a while. Not at once, as
    /// displays take turns and each uses its own.
    pub fn sweep(&mut self) {
        self.made.retain(|_, (_, age)| {
            *age += 1;
            *age < 20
        });
    }

    pub fn clear(&mut self) {
        self.made.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn neighbours_touch_at_every_scale() {
        for scale in [1.0, 1.25, 1.5, 1.75, 2.0] {
            let view = View { area: Rectangle::new((1920, 37).into(), (1537, 865).into()), scale, light: Light::PLAIN };
            for x in 1920..2100 {
                let left = view.rect(Rectangle::new((x, 40).into(), (33, 35).into()));
                let right = view.rect(Rectangle::new((x + 33, 40).into(), (51, 35).into()));
                assert_eq!(left.loc.x + left.size.w, right.loc.x);
            }
            assert_eq!(view.point((1920.0, 37.0).into()), (0, 0).into());
        }
    }
}

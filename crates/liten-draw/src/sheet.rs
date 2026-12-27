//! What everything is drawn on: pixels, and how many of them make up one unit of length.

use tiny_skia::{FillRule, Paint, Path, Pixmap, PixmapMut, PixmapPaint, Stroke, Transform};

/// Positions and sizes are the same on every display. On a dense one `scale` real pixels go into
/// each, so text and lines come out sharper and not smaller.
pub struct Sheet<'a> {
    pixels: PixmapMut<'a>,
    size: (f32, f32),
    scale: f32,
}

impl<'a> From<PixmapMut<'a>> for Sheet<'a> {
    fn from(pixels: PixmapMut<'a>) -> Self {
        let size = (pixels.width() as f32, pixels.height() as f32);
        Self { pixels, size, scale: 1.0 }
    }
}

/// How many real pixels a length takes up.
fn real(length: u32, scale: f32) -> u32 {
    ((length as f32 * scale).round() as u32).max(1)
}

impl<'a> Sheet<'a> {
    /// `size` is the size before scaling, which rounding may have lost.
    pub fn new(pixels: PixmapMut<'a>, size: (f32, f32), scale: f32) -> Self {
        Self { pixels, size, scale }
    }

    /// The number of real pixels in a surface of this size.
    pub fn pixels_for(size: (u32, u32), scale: f32) -> (u32, u32) {
        (real(size.0, scale), real(size.1, scale))
    }

    /// Draws into memory laid out as `pixels_for` says, four bytes for each pixel.
    pub fn over(data: &'a mut [u8], size: (u32, u32), scale: f32) -> Option<Self> {
        let (w, h) = Self::pixels_for(size, scale);
        Some(Self { pixels: PixmapMut::from_bytes(data, w, h)?, size: (size.0 as f32, size.1 as f32), scale })
    }

    pub fn width(&self) -> f32 {
        self.size.0
    }

    pub fn height(&self) -> f32 {
        self.size.1
    }

    pub fn scale(&self) -> f32 {
        self.scale
    }

    /// The real pixels, for what has to work on those.
    pub fn pixels(&mut self) -> &mut PixmapMut<'a> {
        &mut self.pixels
    }

    fn transform(&self) -> Transform {
        Transform::from_scale(self.scale, self.scale)
    }

    pub fn fill(&mut self, path: &Path, paint: &Paint) {
        self.fill_at(path, paint, Transform::identity());
    }

    pub fn fill_at(&mut self, path: &Path, paint: &Paint, at: Transform) {
        let t = at.post_concat(self.transform());
        self.pixels.fill_path(path, paint, FillRule::Winding, t, None);
    }

    pub fn stroke(&mut self, path: &Path, paint: &Paint, stroke: &Stroke) {
        self.stroke_at(path, paint, stroke, Transform::identity());
    }

    pub fn stroke_at(&mut self, path: &Path, paint: &Paint, stroke: &Stroke, at: Transform) {
        let t = at.post_concat(self.transform());
        self.pixels.stroke_path(path, paint, stroke, t, None);
    }

    pub fn image(&mut self, image: &Pixmap, paint: &PixmapPaint, at: Transform) {
        let t = at.post_concat(self.transform());
        self.pixels.draw_pixmap(0, 0, image.as_ref(), paint, t, None);
    }
}

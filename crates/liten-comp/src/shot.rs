//! Screenshots: the compositor copies its own frame, so no client can capture the screen.

use std::{path::PathBuf, process::Stdio};

use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            damage::OutputDamageTracker,
            gles::{GlesRenderer, GlesTexture},
            Bind, ExportMem, Offscreen,
        },
    },
    input::pointer::{CursorIcon, CursorImageStatus},
    reexports::calloop::channel,
    utils::{Buffer, Logical, Physical, Point, Rectangle, Size, Transform},
};

use crate::{deco::Element, paint::View, Liten};

/// Who a screenshot is for.
#[derive(Clone, Default, Debug, PartialEq)]
pub enum Purpose {
    /// The user: kept with the pictures and ready to paste.
    #[default]
    Keep,
    /// A program that asked the desktop portal. It gets a file, which the shell passes on.
    Portal(PathBuf),
    /// The same, for a program that wants to know the colour of one spot.
    Colour,
}

#[derive(Default)]
pub enum Selection {
    #[default]
    Off,
    Waiting,
    Dragging(Point<f64, Logical>),
}

/// The rectangle spanned by two corners, in whole pixels.
pub fn span(a: Point<f64, Logical>, b: Point<f64, Logical>) -> Rectangle<i32, Logical> {
    let (x, y) = (a.x.min(b.x) as i32, a.y.min(b.y) as i32);
    Rectangle::new((x, y).into(), ((a.x - b.x).abs() as i32, (a.y - b.y).abs() as i32).into())
}

/// Where the user keeps pictures.
fn pictures() -> PathBuf {
    let home = liten_draw::config::home();
    let config = std::env::var_os("XDG_CONFIG_HOME").map_or_else(|| home.join(".config"), PathBuf::from);
    let dirs = std::fs::read_to_string(config.join("user-dirs.dirs")).unwrap_or_default();
    let line = dirs.lines().find_map(|l| l.trim().strip_prefix("XDG_PICTURES_DIR="));
    let named = line.map(|v| v.trim_matches('"').replace("$HOME", &home.to_string_lossy())).filter(|v| !v.is_empty());
    named.map_or_else(|| home.join("Pictures"), PathBuf::from).join("Screenshots")
}

/// What one display showed.
struct Seen {
    pixels: Vec<u8>,
    size: Size<i32, Physical>,
    view: View,
}

/// Cuts `area` out of what the displays showed. The result is as sharp as the densest of them.
fn cut(seen: Vec<Seen>, area: Rectangle<i32, Logical>) -> Option<tiny_skia::Pixmap> {
    let scale = seen.iter().map(|s| s.view.scale).fold(0.0, f64::max);
    // Not beyond the displays, unless there is a corner between them.
    let shown = seen.iter().filter_map(|s| s.view.area.intersection(area)).filter(|a| !a.is_empty()).reduce(|a, b| a.merge(b))?;
    let whole = View { area: shown, scale, light: crate::paint::Light::PLAIN };
    // The last row or column of a display may be only partly there, on the desktop.
    let corner = |s: &Seen| {
        let (at, zoom) = (whole.point(s.view.area.loc.to_f64()), scale / s.view.scale);
        (at.x + (s.size.w as f64 * zoom).round() as i32, at.y + (s.size.h as f64 * zoom).round() as i32)
    };
    let far = seen.iter().map(corner).fold((1, 1), |a, b| (a.0.max(b.0), a.1.max(b.1)));
    let size = whole.whole().size;
    let size = Size::<i32, Physical>::from((size.w.min(far.0), size.h.min(far.1)));
    let mut out = tiny_skia::Pixmap::new(size.w as u32, size.h as u32)?;
    for Seen { pixels, size: from, view } in seen {
        let picture = tiny_skia::PixmapRef::from_bytes(&pixels, from.w as u32, from.h as u32)?;
        let at = whole.point(view.area.loc.to_f64());
        let zoom = (scale / view.scale) as f32;
        let quality = if zoom == 1.0 { tiny_skia::FilterQuality::Nearest } else { tiny_skia::FilterQuality::Bilinear };
        let paint = tiny_skia::PixmapPaint { quality, ..Default::default() };
        let place = tiny_skia::Transform::from_scale(zoom, zoom).post_translate(at.x as f32, at.y as f32);
        out.draw_pixmap(0, 0, picture, &paint, place, None);
    }
    Some(out)
}

fn save(picture: &tiny_skia::Pixmap) -> Result<PathBuf, String> {
    let dir = pictures();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = dir.join(chrono::Local::now().format("Screenshot %Y-%m-%d %H-%M-%S%.3f.png").to_string());
    picture.save_png(&path).map_err(|e| e.to_string())?;
    Ok(path)
}

/// The answer to a program: where the picture is, which colour it was, or nothing.
fn for_program(picture: Option<&tiny_skia::Pixmap>, purpose: &Purpose) -> String {
    let answer = picture.and_then(|picture| match purpose {
        Purpose::Portal(path) => picture.save_png(path).ok().map(|_| path.display().to_string()),
        _ => picture.pixel(0, 0).map(|c| format!("{} {} {}", c.red(), c.green(), c.blue())),
    });
    format!("portal-shot {}", answer.unwrap_or_default()).trim_end().to_string()
}

/// Draws something off screen and gives back its pixels, as RGBA.
pub fn read(renderer: &mut GlesRenderer, elements: &[Element], size: Size<i32, Physical>, scale: f64) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let buffer_size: Size<i32, Buffer> = (size.w, size.h).into();
    let mut texture: GlesTexture = renderer.create_buffer(Fourcc::Abgr8888, buffer_size)?;
    let mut target = renderer.bind(&mut texture)?;
    let mut tracker = OutputDamageTracker::new(size, scale, Transform::Normal);
    tracker.render_output(renderer, &mut target, 0, elements, [0.0, 0.0, 0.0, 1.0])?;
    let mapping = renderer.copy_framebuffer(&target, Rectangle::from_size(buffer_size), Fourcc::Abgr8888)?;
    let mut pixels = renderer.map_texture(&mapping)?.to_vec();
    // A display has no transparency.
    pixels.chunks_exact_mut(4).for_each(|p| p[3] = 255);
    Ok(pixels)
}

impl Liten {
    pub fn take_shot(&mut self, area: Rectangle<i32, Logical>, purpose: Purpose) {
        if self.lock.locked {
            return self.no_shot(&purpose);
        }
        if let Some((_, before)) = self.desk.shot.replace((area, purpose)) {
            self.no_shot(&before);
        }
        self.dirty = true;
    }

    /// Programs are waiting for an answer, even if it is no.
    pub fn no_shot(&mut self, purpose: &Purpose) {
        if *purpose != Purpose::Keep {
            self.tell_shell("portal-shot");
        }
    }

    pub fn start_selection(&mut self, purpose: Purpose) {
        if self.lock.locked {
            return self.no_shot(&purpose);
        }
        let before = std::mem::replace(&mut self.desk.purpose, purpose);
        self.no_shot(&before);
        self.leave_overview();
        self.desk.selection = Selection::Waiting;
        self.settle_pointer();
        self.cursor_status = CursorImageStatus::Named(CursorIcon::Crosshair);
        self.dirty = true;
    }

    /// Stops picking an area without a picture.
    pub fn cancel_selection(&mut self) {
        let purpose = std::mem::take(&mut self.desk.purpose);
        self.no_shot(&purpose);
        self.end_selection();
    }

    fn end_selection(&mut self) {
        self.desk.selection = Selection::Off;
        self.cursor_status = CursorImageStatus::default_named();
        self.settle_pointer();
        self.dirty = true;
    }

    /// Handles clicks while an area is being picked. Returns true if the click was used.
    pub fn select_click(&mut self, pressed: bool) -> bool {
        let Some(pos) = self.seat.get_pointer().map(|p| p.current_location()) else { return false };
        match (&self.desk.selection, pressed) {
            (Selection::Off, _) => return false,
            (Selection::Waiting, true) if self.desk.purpose == Purpose::Colour => {
                let purpose = std::mem::take(&mut self.desk.purpose);
                self.end_selection();
                self.take_shot(Rectangle::new((pos.x as i32, pos.y as i32).into(), (1, 1).into()), purpose);
            }
            (Selection::Waiting, true) => self.desk.selection = Selection::Dragging(pos),
            (Selection::Dragging(start), false) => {
                let area = span(*start, pos);
                // A click without a drag is a change of mind.
                if area.size.w > 3 && area.size.h > 3 {
                    let purpose = std::mem::take(&mut self.desk.purpose);
                    self.end_selection();
                    self.take_shot(area, purpose);
                } else {
                    self.cancel_selection();
                }
            }
            _ => {}
        }
        self.dirty = true;
        true
    }

    /// Takes a pending screenshot by drawing the scene once more, off screen. Backends call this
    /// before a frame.
    pub fn capture(&mut self, renderer: &mut GlesRenderer) {
        self.take_stills(renderer);
        let Some((area, purpose)) = self.desk.shot.take() else { return };
        let mut seen = Vec::new();
        for output in self.space.outputs().cloned().collect::<Vec<_>>() {
            let view = self.view(&output);
            if !view.area.overlaps(area) {
                continue;
            }
            let elements = self.scene(renderer, &output, true);
            let size = crate::outputs::real_size(&output, &view);
            match read(renderer, &elements, size, view.scale) {
                Ok(pixels) => seen.push(Seen { pixels, size, view }),
                Err(err) => {
                    tracing::warn!(%err, "could not take the screenshot");
                    return self.no_shot(&purpose);
                }
            }
        }
        let mut copy = self.command("wl-copy");
        copy.args(["--type", "image/png"]);
        let (sender, receiver) = channel::channel::<String>();
        let _ = self.handle.insert_source(receiver, |event, _, state| {
            if let channel::Event::Msg(line) = event {
                state.tell_shell(&line);
            }
        });
        // Encoding takes a while, so it happens off the compositor thread.
        std::thread::spawn(move || {
            let picture = cut(seen, area);
            if purpose != Purpose::Keep {
                let _ = sender.send(for_program(picture.as_ref(), &purpose));
                return;
            }
            let Some(picture) = picture else { return };
            match save(&picture) {
                Ok(path) => {
                    let _ = sender.send(format!("shot {}", path.display()));
                    // Also ready to paste. The program stays around for as long as it owns the clipboard.
                    if let Ok(file) = std::fs::File::open(&path) {
                        if let Ok(mut child) = copy.stdin(Stdio::from(file)).spawn() {
                            let _ = child.wait();
                        }
                    }
                }
                Err(err) => {
                    let _ = sender.send(format!("shot-failed {err}"));
                    tracing::warn!(%err, "screenshot failed");
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seen(at: (i32, i32), scale: f64, size: (i32, i32), red: u8) -> Seen {
        let light = crate::paint::Light::PLAIN;
        let real = View { area: Rectangle::new(at.into(), size.into()), scale, light };
        let count = real.whole().size.w * real.whole().size.h;
        Seen { pixels: (0..count).flat_map(|i| [red, i as u8, 0, 255]).collect(), size: real.whole().size, view: real }
    }

    #[test]
    fn cuts_out_the_part_on_screen() {
        let out = cut(vec![seen((10, 0), 1.0, (4, 3), 9)], Rectangle::new((12, 1).into(), (10, 10).into())).unwrap();
        assert_eq!((out.width(), out.height()), (2, 2));
        assert_eq!(out.data().chunks(4).map(|p| p[1]).collect::<Vec<_>>(), [6, 7, 10, 11]);
        assert!(cut(vec![seen((0, 0), 1.0, (4, 3), 9)], Rectangle::new((9, 9).into(), (2, 2).into())).is_none());
    }

    #[test]
    fn a_shot_of_a_display_has_every_pixel_and_no_more() {
        // 1366 pixels at a scale of 1.5 are 910.67 on the desktop.
        for (real, scale) in [((1366, 768), 1.5), ((1920, 1080), 1.75), ((2560, 1440), 1.25), ((1920, 1080), 1.0), ((3840, 2160), 1.6667)] {
            let area: Size<i32, Logical> = Size::<i32, Physical>::from(real).to_f64().to_logical(scale).to_i32_ceil();
            let view = View { area: Rectangle::from_size(area), scale, light: crate::paint::Light::PLAIN };
            let seen = Seen { pixels: vec![255; (real.0 * real.1 * 4) as usize], size: real.into(), view };
            let out = cut(vec![seen], Rectangle::from_size(area)).unwrap();
            assert_eq!((out.width() as i32, out.height() as i32), real, "{scale}");
            assert!(out.pixels().iter().all(|p| p.alpha() == 255), "{scale}");
        }
    }

    #[test]
    fn programs_always_get_an_answer() {
        let picture = cut(vec![seen((0, 0), 1.0, (4, 3), 9)], Rectangle::new((1, 0).into(), (1, 1).into()));
        assert_eq!(for_program(picture.as_ref(), &Purpose::Colour), "portal-shot 9 1 0");
        assert_eq!(for_program(None, &Purpose::Colour), "portal-shot");
        assert_eq!(for_program(picture.as_ref(), &Purpose::Portal("/nowhere/at/all.png".into())), "portal-shot");
    }

    #[test]
    fn joins_displays_of_different_density() {
        let two = vec![seen((0, 0), 1.0, (10, 10), 50), seen((10, 0), 2.0, (10, 10), 200)];
        let out = cut(two, Rectangle::new((5, 2).into(), (10, 4).into())).unwrap();
        assert_eq!((out.width(), out.height()), (20, 8));
        let red = |x: u32, y: u32| out.pixel(x, y).unwrap().red();
        assert_eq!((red(2, 4), red(9, 4), red(10, 4), red(19, 7)), (50, 50, 200, 200));
    }
}

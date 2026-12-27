//! Client surfaces drawn with a program of our own: to round off the bottom corners of a window so
//! that they match the title bar, and to convert the colours of films and games in HDR. Also the
//! last step for displays in HDR mode.

use std::cell::RefCell;

use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            damage::{Error as DamageError, OutputDamageTracker},
            element::{
                surface::{WaylandSurfaceRenderElement, WaylandSurfaceTexture},
                Element, Id, Kind, RenderElement, UnderlyingStorage,
            },
            gles::{
                GlesError, GlesFrame, GlesRenderer, GlesTarget, GlesTexProgram, GlesTexture, Uniform, UniformName, UniformType,
                UniformValue,
            },
            utils::{CommitCounter, DamageSet, OpaqueRegions, RendererSurfaceStateUserData},
            Bind, Color32F, Frame, Offscreen, Renderer, Texture,
        },
    },
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::{Buffer, Physical, Point, Rectangle, Scale, Size, Transform},
    wayland::compositor::{with_surface_tree_downward, TraversalAction},
};

use crate::{
    colour::{self, Colour, Matrix, KNEE},
    deco::Part,
    handlers::colour::colour_of,
    paint::{Light, Pixels},
};

type Surface = WaylandSurfaceRenderElement<GlesRenderer>;

/// What every texture shader starts with, as Smithay asks for.
const START: &str = r#"#version 100
//_DEFINES_
#if defined(EXTERNAL)
#extension GL_OES_EGL_image_external : require
#endif
#if defined(GL_FRAGMENT_PRECISION_HIGH)
precision highp float;
#else
precision mediump float;
#endif
#if defined(EXTERNAL)
uniform samplerExternalOES tex;
#else
uniform sampler2D tex;
#endif
uniform float alpha;
varying vec2 v_coords;
#if defined(DEBUG_FLAGS)
uniform float tint;
#endif
"#;

const SHAPE: &str = r#"
// Turns texture coordinates into a position inside the window.
uniform vec2 to_scale;
uniform vec2 to_offset;
uniform vec2 window;
// Negative leaves the corners alone.
uniform float radius;

// Zero leaves the colours alone, negative is PQ and the rest are gammas.
uniform float power;
uniform float gain;
uniform mat3 gamut;
// The brightest the display can show and the brightest in the picture, as multiples of white.
uniform float peak;
uniform float brightest;
uniform float knee;

void main() {
    vec4 color = texture2D(tex, v_coords);
#if defined(NO_ALPHA)
    color = vec4(color.rgb, 1.0);
#endif
    if (power != 0.0 && color.a > 0.0) {
        vec3 c = color.rgb / color.a;
        c = (power < 0.0 ? from_pq(c) : bend(c, power)) * gain;
        c = c * gamut;
        // Highlights the display can not reach are brought closer together, not cut off.
        float top = max(c.r, max(c.g, c.b));
        if (brightest > peak && top > knee) {
            float x = (top - knee) / (peak - knee);
            float far = (brightest - knee) / (peak - knee);
            c *= (knee + (peak - knee) * min(x * (1.0 + x / (far * far)) / (1.0 + x), 1.0)) / top;
        }
        c = peak > 1.0 ? min(c, peak) : clamp(c, 0.0, 1.0);
        color.rgb = bend(c, 1.0 / 2.2) * color.a;
    }
    float cover = 1.0;
    vec2 at = v_coords * to_scale + to_offset;
    if (radius >= 0.0 && at.y > window.y - radius) {
        vec2 corner = vec2(clamp(at.x, radius, window.x - radius), window.y - radius);
        cover = clamp(radius - distance(at, corner) + 0.5, 0.0, 1.0);
    }
    color = color * (alpha * cover);
#if defined(DEBUG_FLAGS)
    if (tint == 1.0)
        color = vec4(0.0, 0.2, 0.0, 0.2) + color * 0.8;
#endif
    gl_FragColor = color;
}
"#;

const FINISH: &str = r#"
uniform float white;
uniform mat3 gamut;

void main() {
    vec3 light = bend(texture2D(tex, v_coords).rgb, 2.2) * gamut * white / 10000.0;
    gl_FragColor = vec4(to_pq(light), 1.0);
}
"#;

struct Programs {
    shape: Option<GlesTexProgram>,
    finish: Option<GlesTexProgram>,
}

thread_local! {
    /// Made on first use. `None` inside for what does not compile here.
    static PROGRAMS: RefCell<Option<Programs>> = const { RefCell::new(None) };
}

fn program(renderer: &mut GlesRenderer, which: impl FnOnce(&Programs) -> Option<GlesTexProgram>) -> Option<GlesTexProgram> {
    PROGRAMS.with(|slot| {
        let mut slot = slot.borrow_mut();
        let programs = slot.get_or_insert_with(|| {
            let mut make = |body: &str, names: &[(&'static str, UniformType)]| {
                let names: Vec<_> = names.iter().map(|(name, kind)| UniformName::new(*name, *kind)).collect();
                renderer
                    .compile_custom_texture_shader(format!("{START}{}{body}", colour::FUNCTIONS), &names)
                    .map_err(|err| tracing::warn!(%err, "no rounded corners or HDR"))
                    .ok()
            };
            use UniformType::{Matrix3x3, _1f, _2f};
            Programs {
                shape: make(SHAPE, &[
                    ("to_scale", _2f), ("to_offset", _2f), ("window", _2f), ("radius", _1f), ("power", _1f), ("gain", _1f),
                    ("gamut", Matrix3x3), ("peak", _1f), ("brightest", _1f), ("knee", _1f),
                ]),
                finish: make(FINISH, &[("white", _1f), ("gamut", Matrix3x3)]),
            }
        });
        which(programs)
    })
}

/// Rows here are columns there, which is why the shaders multiply from the left.
fn matrix(m: &Matrix) -> UniformValue {
    let flat: [f32; 9] = std::array::from_fn(|i| m[i / 3][i % 3]);
    UniformValue::Matrix3x3 { matrices: vec![flat], transpose: false }
}

/// What the shader needs to know to bring a picture into the space frames are put together in.
fn conversion(colour: Option<(Colour, Light)>) -> [Uniform<'static>; 6] {
    let known = colour.is_some();
    let (colour, light) = colour.unwrap_or((Colour::PLAIN, Light::PLAIN));
    let (power, gain) = colour.decoding();
    [
        Uniform::new("power", if known { power } else { 0.0 }),
        Uniform::new("gain", gain),
        Uniform::new("gamut", matrix(&colour::between(&colour.primaries, &colour::SRGB))),
        Uniform::new("peak", light.peak),
        Uniform::new("brightest", colour.peak / colour.white.max(1.0)),
        Uniform::new("knee", light.peak * KNEE),
    ]
}

/// The visible part of a window and how round its bottom corners are.
#[derive(Clone, Copy)]
pub struct Corners {
    pub window: Pixels,
    pub radius: f32,
}

pub struct Shaped {
    inner: Surface,
    program: GlesTexProgram,
    corners: Option<Corners>,
    colour: Option<(Colour, Light)>,
    /// Of the display, which `inner` needs to know its own size.
    scale: f64,
}

impl Shaped {
    /// Gives the surface back when there is nothing to do or no way to do it.
    fn new(renderer: &mut GlesRenderer, inner: Surface, scale: f64, corners: Option<Corners>, colour: Option<(Colour, Light)>) -> Result<Self, Surface> {
        if !matches!(inner.texture(), WaylandSurfaceTexture::Texture(_)) {
            return Err(inner);
        }
        let geometry = inner.geometry(scale.into());
        let corners = corners.filter(|c| {
            let bottom = c.window.loc.y + c.window.size.h - c.radius.ceil() as i32;
            inner.transform() == Transform::Normal && geometry.loc.y + geometry.size.h > bottom
        });
        if corners.is_none() && colour.is_none() {
            return Err(inner);
        }
        match program(renderer, |p| p.shape.clone()) {
            Some(program) => Ok(Self { inner, program, corners, colour, scale }),
            None => Err(inner),
        }
    }
}

impl Element for Shaped {
    fn id(&self) -> &Id {
        self.inner.id()
    }
    fn current_commit(&self) -> CommitCounter {
        self.inner.current_commit()
    }
    fn location(&self, scale: Scale<f64>) -> Point<i32, Physical> {
        self.inner.location(scale)
    }
    fn src(&self) -> Rectangle<f64, Buffer> {
        self.inner.src()
    }
    fn transform(&self) -> Transform {
        self.inner.transform()
    }
    fn geometry(&self, scale: Scale<f64>) -> Pixels {
        self.inner.geometry(scale)
    }
    fn damage_since(&self, scale: Scale<f64>, commit: Option<CommitCounter>) -> DamageSet<i32, Physical> {
        self.inner.damage_since(scale, commit)
    }
    fn opaque_regions(&self, scale: Scale<f64>) -> OpaqueRegions<i32, Physical> {
        let Some(Corners { window, radius }) = self.corners else { return self.inner.opaque_regions(scale) };
        let at = self.inner.geometry(scale).loc;
        let r = radius.ceil() as i32;
        let y = window.loc.y + window.size.h - r - at.y;
        let left = window.loc.x - at.x;
        let corners = [left, left + window.size.w - r].map(|x| Rectangle::new((x, y).into(), (r, r).into()));
        self.inner.opaque_regions(scale).into_iter().flat_map(|region| region.subtract_rects(corners)).collect()
    }
    fn alpha(&self) -> f32 {
        self.inner.alpha()
    }
    fn kind(&self) -> Kind {
        self.inner.kind()
    }
}

impl RenderElement<GlesRenderer> for Shaped {
    fn draw(
        &self,
        frame: &mut GlesFrame<'_, '_>,
        src: Rectangle<f64, Buffer>,
        dst: Pixels,
        damage: &[Pixels],
        opaque_regions: &[Pixels],
    ) -> Result<(), GlesError> {
        let WaylandSurfaceTexture::Texture(texture) = self.inner.texture() else {
            return self.inner.draw(frame, src, dst, damage, opaque_regions);
        };
        let size = texture.size().to_f64();
        let at = self.inner.geometry(self.scale.into()).to_f64();
        let full = self.inner.src();
        let zoom = (at.size.w / full.size.w, at.size.h / full.size.h);
        let window = self.corners.map_or(at, |c| c.window.to_f64());
        let offset = (at.loc.x - window.loc.x - full.loc.x * zoom.0, at.loc.y - window.loc.y - full.loc.y * zoom.1);
        let mut uniforms = vec![
            Uniform::new("to_scale", ((size.w * zoom.0) as f32, (size.h * zoom.1) as f32)),
            Uniform::new("to_offset", (offset.0 as f32, offset.1 as f32)),
            Uniform::new("window", (window.size.w as f32, window.size.h as f32)),
            Uniform::new("radius", self.corners.map_or(-1.0, |c| c.radius)),
        ];
        uniforms.extend(conversion(self.colour));
        frame.override_default_tex_program(self.program.clone(), uniforms);
        let result = self.inner.draw(frame, src, dst, damage, opaque_regions);
        frame.clear_tex_program_override();
        result
    }

    fn underlying_storage(&self, _renderer: &mut GlesRenderer) -> Option<UnderlyingStorage<'_>> {
        // Never scanned out directly: what we do here would be lost.
        None
    }
}

/// How a surface is to be drawn.
#[derive(Clone, Copy)]
pub struct Style {
    pub scale: f64,
    pub light: Light,
    pub opacity: f32,
    pub corners: Option<Corners>,
    pub kind: Kind,
}

impl Style {
    pub fn plain(scale: f64, light: Light) -> Self {
        Self { scale, light, opacity: 1.0, corners: None, kind: Kind::Unspecified }
    }
}

/// A surface and everything inside it, front to back, with its top left at `at`.
pub fn surface_parts(renderer: &mut GlesRenderer, surface: &WlSurface, at: Point<i32, Physical>, style: Style) -> Vec<Part> {
    let mut found: Vec<(Surface, Option<Colour>)> = Vec::new();
    // Where it is put relative to its parent, or nothing if it shows nothing.
    let offset = |states: &smithay::wayland::compositor::SurfaceData| {
        let data = states.data_map.get::<RendererSurfaceStateUserData>()?;
        let view = data.lock().ok()?.view()?;
        Some(view.offset.to_f64().to_physical(style.scale))
    };
    with_surface_tree_downward(
        surface,
        at.to_f64(),
        |_, states, at| offset(states).map_or(TraversalAction::SkipChildren, |by| TraversalAction::DoChildren(*at + by)),
        |surface, states, at| {
            let Some(by) = offset(states) else { return };
            match Surface::from_surface(renderer, surface, states, *at + by, style.opacity, style.kind) {
                Ok(Some(element)) => found.push((element, colour_of(states).filter(|c| !c.is_plain()))),
                Ok(None) => {}
                Err(err) => tracing::warn!(%err, "could not use a picture from a program"),
            }
        },
        |_, _, _| true,
    );
    found
        .into_iter()
        .map(|(element, colour)| {
            Shaped::new(renderer, element, style.scale, style.corners, colour.map(|c| (c, style.light))).map_or_else(Part::Surface, Part::Shaped)
        })
        .collect()
}

/// Behind everything, for the moment before there is a wallpaper.
pub const BACKGROUND: Color32F = Color32F::new(0.055, 0.063, 0.094, 1.0);

/// Frames for a display in HDR mode are put together here first, with room above white.
pub struct Canvas {
    texture: GlesTexture,
    tracker: OutputDamageTracker,
    fresh: bool,
}

impl Canvas {
    /// Without `deep` it stops at white like any ordinary picture.
    pub fn new(renderer: &mut GlesRenderer, size: Size<i32, Physical>, tracker: OutputDamageTracker, deep: bool) -> Result<Self, GlesError> {
        if deep && program(renderer, |p| p.finish.clone()).is_none() {
            return Err(GlesError::ShaderCompileError);
        }
        let format = if deep { Fourcc::Abgr16161616f } else { Fourcc::Abgr8888 };
        let texture = renderer.create_buffer(format, (size.w, size.h).into())?;
        Ok(Self { texture, tracker, fresh: true })
    }

    pub fn size(&self) -> Size<i32, Physical> {
        let size = self.texture.size();
        (size.w, size.h).into()
    }

    /// Draws the frame. Returns whether anything changed.
    pub fn compose<E: RenderElement<GlesRenderer>>(&mut self, renderer: &mut GlesRenderer, elements: &[E]) -> Result<bool, DamageError<GlesError>> {
        let mut target = renderer.bind(&mut self.texture).map_err(DamageError::Rendering)?;
        // There is only this one, so it always holds the frame before.
        let age = usize::from(!self.fresh);
        let changed = self.tracker.render_output(renderer, &mut target, age, elements, BACKGROUND)?.damage.is_some();
        self.fresh = false;
        Ok(changed)
    }

    /// Lets `read` get at the picture itself.
    pub fn read<T>(&mut self, read: impl FnOnce(&mut GlesTexture) -> T) -> T {
        read(&mut self.texture)
    }

    /// Hands the frame to a display as BT.2020 with PQ.
    pub fn finish(&self, renderer: &mut GlesRenderer, target: &mut GlesTarget<'_>, light: Light) -> Result<smithay::backend::renderer::sync::SyncPoint, GlesError> {
        let program = program(renderer, |p| p.finish.clone());
        let size = self.size();
        let all = Rectangle::from_size(size);
        let from = Rectangle::from_size(self.texture.size()).to_f64();
        let uniforms = [Uniform::new("white", light.white), Uniform::new("gamut", matrix(&colour::between(&colour::SRGB, &colour::BT2020)))];
        let mut frame = renderer.render(target, size, Transform::Normal)?;
        frame.clear(Color32F::BLACK, &[all])?;
        frame.render_texture_from_to(&self.texture, from, all, &[all], &[], Transform::Normal, 1.0, program.as_ref(), &uniforms)?;
        frame.finish()
    }

    /// Puts it into another picture as it is.
    pub fn show(&self, frame: &mut GlesFrame<'_, '_>, at: Point<i32, Physical>) -> Result<(), GlesError> {
        let from = Rectangle::from_size(self.texture.size()).to_f64();
        let to = Rectangle::new(at, self.size());
        let all = Rectangle::from_size(self.size());
        frame.render_texture_from_to(&self.texture, from, to, &[all], &[], Transform::Normal, 1.0, None, &[])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{colour::Transfer, outputs::transform};
    use smithay::{
        backend::{
            allocator::gbm::GbmDevice,
            egl::{EGLContext, EGLDisplay},
            renderer::{element::solid::SolidColorRenderElement, ExportMem, ImportMem},
        },
        utils::DeviceFd,
    };

    /// Draws without a display, which every user may do.
    fn renderer() -> GlesRenderer {
        let nodes = std::fs::read_dir("/dev/dri").unwrap().flatten().map(|e| e.path());
        let mut nodes: Vec<_> = nodes.filter(|p| p.to_string_lossy().contains("renderD")).collect();
        nodes.sort();
        let wanted = std::env::var("LITEN_TEST_NODE").ok().map(Into::into);
        let file = std::fs::File::options().read(true).write(true).open(wanted.unwrap_or(nodes.remove(0))).unwrap();
        let gbm = GbmDevice::new(DeviceFd::from(std::os::fd::OwnedFd::from(file))).unwrap();
        unsafe { GlesRenderer::new(EGLContext::new(&EGLDisplay::new(gbm).unwrap()).unwrap()).unwrap() }
    }

    fn block(x: i32, y: i32, size: i32, color: [f32; 4]) -> SolidColorRenderElement {
        SolidColorRenderElement::new(Id::new(), Rectangle::new((x, y).into(), (size, size).into()), 0, color, Kind::Unspecified)
    }

    /// What goes to the display, as numbers from 0 to 1.
    fn finished(renderer: &mut GlesRenderer, canvas: &Canvas, light: Light) -> impl Fn(i32, i32) -> [f32; 3] {
        let size = canvas.size();
        let mut out: GlesTexture = renderer.create_buffer(Fourcc::Abgr2101010, (size.w, size.h).into()).unwrap();
        let mut target = renderer.bind(&mut out).unwrap();
        canvas.finish(renderer, &mut target, light).unwrap().wait().unwrap();
        let mapping = renderer.copy_framebuffer(&target, Rectangle::from_size((size.w, size.h).into()), Fourcc::Abgr2101010).unwrap();
        let data = renderer.map_texture(&mapping).unwrap().to_vec();
        move |x, y| {
            let at = ((y * size.w + x) * 4) as usize;
            let v = u32::from_le_bytes(data[at..at + 4].try_into().unwrap());
            std::array::from_fn(|i| (v >> (10 * i) & 1023) as f32 / 1023.0)
        }
    }

    /// PQ, written down here once more to check the shaders against.
    fn pq(nits: f32) -> f32 {
        let y = (nits as f64 / 10_000.0).powf(2610.0 / 16384.0);
        ((3424.0 / 4096.0 + 2413.0 / 128.0 * y) / (1.0 + 2392.0 / 128.0 * y)).powf(2523.0 / 32.0) as f32
    }

    fn near(a: [f32; 3], b: [f32; 3]) -> bool {
        a.iter().zip(b).all(|(a, b)| (a - b).abs() < 0.006)
    }

    #[test]
    #[ignore = "needs a graphics card"]
    fn white_is_as_bright_as_asked() {
        let renderer = &mut renderer();
        let size = Size::from((64, 32));
        let mut canvas = Canvas::new(renderer, size, OutputDamageTracker::new(size, 1.0, Transform::Normal), true).unwrap();
        let parts = [block(0, 0, 16, [1.0; 4]), block(16, 0, 16, [0.5, 0.5, 0.5, 1.0]), block(32, 0, 16, [1.0, 0.0, 0.0, 1.0])];
        assert!(canvas.compose(renderer, &parts).unwrap());
        assert!(!canvas.compose(renderer, &parts).unwrap(), "nothing changed");
        for white in [203.0, 100.0, 300.0] {
            let at = finished(renderer, &canvas, Light { white, peak: 3.0 });
            assert!(near(at(5, 5), [pq(white); 3]), "{:?} is not {}", at(5, 5), pq(white));
            assert!(near(at(20, 5), [pq(white * 0.5f32.powf(2.2)); 3]));
            // Red of sRGB, made of the primaries of BT.2020.
            assert!(near(at(40, 5), [0.6274, 0.0691, 0.0164].map(|v| pq(white * v))), "{:?}", at(40, 5));
        }
    }

    #[test]
    #[ignore = "needs a graphics card"]
    fn films_keep_their_light() {
        let renderer = &mut renderer();
        let size = Size::from((64, 32));
        let film = Colour { transfer: Transfer::Pq, primaries: colour::BT2020, full: 10_000.0, white: 203.0, peak: 1000.0 };
        // Grey steps and a green that sRGB does not have.
        let steps = [[pq(10.0); 3], [pq(203.0); 3], [pq(500.0); 3], [pq(1000.0); 3], [0.0, pq(203.0), 0.0], [pq(4000.0); 3]];
        // Four of each, as neighbours are mixed when a picture is made bigger.
        let data: Vec<u8> = (0..24).map(|i| steps[i / 4]).flat_map(|c| [c[0], c[1], c[2], 1.0].map(|v| (v * 255.0).round() as u8)).collect();
        let texture = renderer.import_memory(&data, Fourcc::Abgr8888, (24, 1).into(), false).unwrap();
        let program = program(renderer, |p| p.shape.clone()).unwrap();
        let mut show = |light: Light| {
            let mut canvas = Canvas::new(renderer, size, OutputDamageTracker::new(size, 1.0, Transform::Normal), true).unwrap();
            {
                let mut target = renderer.bind(&mut canvas.texture).unwrap();
                let mut frame = renderer.render(&mut target, size, Transform::Normal).unwrap();
                let mut uniforms: Vec<_> = conversion(Some((film, light))).into();
                uniforms.extend([Uniform::new("radius", -1.0), Uniform::new("window", (6.0, 1.0)), Uniform::new("to_scale", (6.0, 1.0)), Uniform::new("to_offset", (0.0, 0.0))]);
                for i in 0..6 {
                    let from = Rectangle::new(((i * 4 + 1) as f64, 0.0).into(), (2.0, 1.0).into());
                    let to = Rectangle::new((i * 10, 0).into(), (10, 10).into());
                    frame.render_texture_from_to(&texture, from, to, &[Rectangle::from_size(to.size)], &[], Transform::Normal, 1.0, Some(&program), &uniforms).unwrap();
                }
                let _ = frame.finish().unwrap();
            }
            let at = finished(renderer, &canvas, light);
            (0..6).map(|i| at(i * 10 + 5, 5)).collect::<Vec<_>>()
        };
        // A display that can show all of it changes nothing, not even the green.
        let all = show(Light { white: 203.0, peak: 1000.0 / 203.0 });
        for (got, meant) in all.iter().zip(steps).take(4) {
            assert!(near(*got, meant), "{got:?} is not {meant:?}");
        }
        // Rounding leaves a hundredth of a candela of red, which PQ makes look like a lot.
        assert!((all[4][1] - steps[4][1]).abs() < 0.006 && all[4][0] < 0.04 && all[4][2] < 0.04, "{:?}", all[4]);
        // One that can not keeps the dark parts, stays within its limits and still has every step.
        let less = show(Light { white: 203.0, peak: 400.0 / 203.0 });
        assert!(near(less[0], steps[0]) && near(less[1], steps[1]), "{less:?}");
        assert!(less[1][0] < less[2][0] && less[2][0] < less[3][0] && less[3][0] <= pq(402.0), "{less:?}");
        // An ordinary one stops at white.
        let plain = show(Light::PLAIN);
        assert!(near(plain[0], steps[0]) && plain[1][0] < plain[2][0] && plain[3][0] <= pq(204.0), "{plain:?}");
    }

    #[test]
    #[ignore = "needs a graphics card"]
    fn turned_displays() {
        let renderer = &mut renderer();
        // The panel itself is always 60 by 40.
        let size: Size<i32, Physical> = (60, 40).into();
        for (turns, corner) in [(0, (0, 0)), (1, (0, 39)), (2, (59, 39)), (3, (59, 0))] {
            let mut canvas = Canvas::new(renderer, size, OutputDamageTracker::new(size, 1.0, transform(turns)), true).unwrap();
            canvas.compose(renderer, &[block(0, 0, 8, [1.0; 4])]).unwrap();
            let at = finished(renderer, &canvas, Light::PLAIN);
            // A panel turned clockwise has its own bottom left where people see the top left.
            for other in [(0, 0), (0, 39), (59, 39), (59, 0)] {
                assert_eq!(at(other.0, other.1)[0] > 0.5, other == corner, "turned {turns}: {other:?}");
            }
        }
    }
}

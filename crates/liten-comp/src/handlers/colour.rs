//! Lets programs say what the colours in their windows mean (wp_color_management_v1), and tells
//! them what suits the display they are on. This is how films and games get to use HDR.

use std::sync::{
    atomic::{AtomicU32, Ordering},
    Arc, Mutex,
};

use smithay::{
    output::Output,
    reexports::{
        wayland_protocols::wp::color_management::v1::server::{
            wp_color_management_output_v1::{self as on_output, WpColorManagementOutputV1},
            wp_color_management_surface_feedback_v1::{self as feedback, WpColorManagementSurfaceFeedbackV1},
            wp_color_management_surface_v1::{self as on_surface, WpColorManagementSurfaceV1},
            wp_color_manager_v1::{self as manager, Feature, Primaries as Named, RenderIntent, TransferFunction, WpColorManagerV1},
            wp_image_description_creator_params_v1::{self as creator, WpImageDescriptionCreatorParamsV1},
            wp_image_description_info_v1::{self as information, WpImageDescriptionInfoV1},
            wp_image_description_v1::{self as description, WpImageDescriptionV1},
        },
        wayland_server::{
            backend::ClientId, protocol::wl_surface::WlSurface, Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New,
            Resource, WEnum, Weak,
        },
    },
    wayland::compositor::{with_states, Cacheable, SurfaceData},
};

use crate::{
    colour::{Colour, Primaries, Transfer, BT2020, DISPLAY_P3, SRGB},
    Liten,
};

const VERSION: u32 = 1;

/// The names we understand and what they stand for.
const PRIMARIES: &[(Named, Primaries)] = &[
    (Named::Srgb, SRGB),
    (Named::Bt2020, BT2020),
    (Named::DisplayP3, DISPLAY_P3),
    (Named::DciP3, [(0.68, 0.32), (0.265, 0.69), (0.15, 0.06), (0.314, 0.351)]),
    (Named::AdobeRgb, [(0.64, 0.33), (0.21, 0.71), (0.15, 0.06), (0.3127, 0.329)]),
    (Named::Pal, [(0.64, 0.33), (0.29, 0.6), (0.15, 0.06), (0.3127, 0.329)]),
];

/// With the lowest, highest and reference luminance that go with each. The lowest is in ten
/// thousandths.
const TRANSFERS: &[(TransferFunction, Transfer, (u32, u32, u32))] = &[
    (TransferFunction::Gamma22, Transfer::Gamma(2.2), (2000, 80, 80)),
    (TransferFunction::Srgb, Transfer::Gamma(2.2), (2000, 80, 80)),
    (TransferFunction::Bt1886, Transfer::Gamma(2.4), (100, 100, 100)),
    (TransferFunction::Gamma28, Transfer::Gamma(2.8), (2000, 80, 80)),
    (TransferFunction::ExtLinear, Transfer::Linear, (2000, 80, 80)),
    (TransferFunction::St2084Pq, Transfer::Pq, (50, 10_000, 203)),
];

/// Highlights in films without a word about how bright they get.
const USUAL_PEAK: f32 = 1000.0;

fn next_identity() -> u32 {
    static NEXT: AtomicU32 = AtomicU32::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// Double-buffered like everything else about a surface.
#[derive(Clone, Copy, Default)]
struct Meaning(Option<Colour>);

impl Cacheable for Meaning {
    fn commit(&mut self, _dh: &DisplayHandle) -> Self {
        *self
    }
    fn merge_into(self, into: &mut Self, _dh: &DisplayHandle) {
        *into = self;
    }
}

/// Marks surfaces that already have one of the objects that sets it.
#[derive(Default)]
struct Taken(Mutex<bool>);

/// What the program said about the colours of this surface.
pub fn colour_of(states: &SurfaceData) -> Option<Colour> {
    states.cached_state.get::<Meaning>().current().0
}

/// What an image description stands for.
pub struct Known {
    colour: Colour,
    /// Programs may only ask about the ones we made up.
    ours: bool,
}

#[derive(Default)]
pub struct Params {
    transfer: Option<(Transfer, (u32, u32, u32))>,
    primaries: Option<Primaries>,
    luminances: Option<(u32, u32, u32)>,
    mastering: Option<(u32, u32)>,
    mastering_primaries: bool,
    max_cll: Option<u32>,
    max_fall: Option<u32>,
}

/// Everyone who wants to hear when a display goes into or out of HDR.
#[derive(Default)]
pub struct Listeners {
    surfaces: Vec<(WpColorManagementSurfaceFeedbackV1, Weak<WlSurface>, Option<Colour>)>,
    outputs: Vec<(WpColorManagementOutputV1, Output)>,
    /// Descriptions we handed out, as the same one always has to have the same number.
    ours: Vec<(Colour, u32)>,
}

impl Listeners {
    fn identity(&mut self, colour: Colour) -> u32 {
        if let Some((_, id)) = self.ours.iter().find(|(c, _)| *c == colour) {
            return *id;
        }
        let id = next_identity();
        self.ours.push((colour, id));
        id
    }
}

pub fn offer(dh: &DisplayHandle) {
    dh.create_global::<Liten, WpColorManagerV1, ()>(VERSION, ());
}

impl GlobalDispatch<WpColorManagerV1, ()> for Liten {
    fn bind(_: &mut Self, _: &DisplayHandle, _: &Client, resource: New<WpColorManagerV1>, _: &(), init: &mut DataInit<'_, Self>) {
        let manager = init.init(resource, ());
        manager.supported_intent(RenderIntent::Perceptual);
        manager.supported_intent(RenderIntent::Relative);
        for feature in [
            Feature::Parametric, Feature::SetPrimaries, Feature::SetTfPower, Feature::SetLuminances,
            Feature::SetMasteringDisplayPrimaries, Feature::ExtendedTargetVolume, Feature::WindowsScrgb,
        ] {
            manager.supported_feature(feature);
        }
        for (name, ..) in TRANSFERS {
            manager.supported_tf_named(*name);
        }
        for (name, _) in PRIMARIES {
            manager.supported_primaries_named(*name);
        }
        manager.done();
    }
}

impl Dispatch<WpColorManagerV1, ()> for Liten {
    fn request(state: &mut Self, _: &Client, manager: &WpColorManagerV1, request: manager::Request, _: &(), _: &DisplayHandle, init: &mut DataInit<'_, Self>) {
        match request {
            manager::Request::GetOutput { id, output } => {
                let output = Output::from_resource(&output);
                let object = init.init(id, output.clone());
                if let Some(output) = output {
                    state.colours.outputs.push((object, output));
                }
            }
            manager::Request::GetSurface { id, surface } => {
                let taken = with_states(&surface, |states| {
                    states.data_map.insert_if_missing_threadsafe(Taken::default);
                    states.data_map.get::<Taken>().and_then(|t| t.0.lock().ok().map(|mut t| std::mem::replace(&mut *t, true)))
                });
                init.init(id, surface.downgrade());
                if taken == Some(true) {
                    manager.post_error(manager::Error::SurfaceExists, "this surface already has one");
                }
            }
            manager::Request::GetSurfaceFeedback { id, surface } => {
                let object = init.init(id, surface.downgrade());
                let now = state.preferred_colour(&surface);
                state.colours.surfaces.push((object, surface.downgrade(), Some(now)));
            }
            manager::Request::CreateParametricCreator { obj } => {
                init.init(obj, Mutex::new(Params::default()));
            }
            manager::Request::CreateWindowsScrgb { image_description } => {
                // 1 is 80 candela, though white is thought to be at 203.
                let colour = Colour { transfer: Transfer::Linear, primaries: SRGB, full: 80.0, white: 203.0, peak: USUAL_PEAK };
                let object = init.init(image_description, Some(Arc::new(Known { colour, ours: false })));
                object.ready(next_identity());
            }
            manager::Request::CreateIccCreator { .. } => {
                manager.post_error(manager::Error::UnsupportedFeature, "ICC profiles are not supported");
            }
            _ => {}
        }
    }
}

impl Dispatch<WpColorManagementOutputV1, Option<Output>> for Liten {
    fn request(state: &mut Self, _: &Client, _: &WpColorManagementOutputV1, request: on_output::Request, output: &Option<Output>, _: &DisplayHandle, init: &mut DataInit<'_, Self>) {
        if let on_output::Request::GetImageDescription { image_description } = request {
            // A display that has just been unplugged was most likely an ordinary one.
            let colour = output.as_ref().map_or(Colour::PLAIN, |o| state.colour_of_output(o));
            state.describe(image_description, colour, init);
        }
    }

    fn destroyed(state: &mut Self, _: ClientId, object: &WpColorManagementOutputV1, _: &Option<Output>) {
        state.colours.outputs.retain(|(o, _)| o != object);
    }
}

impl Dispatch<WpColorManagementSurfaceV1, Weak<WlSurface>> for Liten {
    fn request(state: &mut Self, _: &Client, object: &WpColorManagementSurfaceV1, request: on_surface::Request, surface: &Weak<WlSurface>, _: &DisplayHandle, _: &mut DataInit<'_, Self>) {
        let set = |colour: Option<Colour>| match surface.upgrade() {
            Ok(surface) => {
                with_states(&surface, |states| states.cached_state.get::<Meaning>().pending().0 = colour);
                true
            }
            Err(_) => false,
        };
        match request {
            on_surface::Request::SetImageDescription { image_description, render_intent } => {
                if !matches!(render_intent, WEnum::Value(RenderIntent::Perceptual | RenderIntent::Relative)) {
                    return object.post_error(on_surface::Error::RenderIntent, "this intent was not offered");
                }
                let Some(Some(known)) = image_description.data::<Option<Arc<Known>>>() else {
                    return object.post_error(on_surface::Error::ImageDescription, "the image description is not ready");
                };
                if !set(Some(known.colour)) {
                    object.post_error(on_surface::Error::Inert, "the surface is gone");
                }
            }
            on_surface::Request::UnsetImageDescription => {
                if !set(None) {
                    object.post_error(on_surface::Error::Inert, "the surface is gone");
                }
            }
            on_surface::Request::Destroy => {
                set(None);
                if let Ok(surface) = surface.upgrade() {
                    with_states(&surface, |states| {
                        if let Some(Ok(mut taken)) = states.data_map.get::<Taken>().map(|t| t.0.lock()) {
                            *taken = false;
                        }
                    });
                }
            }
            _ => {}
        }
        state.dirty = true;
    }
}

impl Dispatch<WpColorManagementSurfaceFeedbackV1, Weak<WlSurface>> for Liten {
    fn request(state: &mut Self, _: &Client, object: &WpColorManagementSurfaceFeedbackV1, request: feedback::Request, surface: &Weak<WlSurface>, _: &DisplayHandle, init: &mut DataInit<'_, Self>) {
        let (feedback::Request::GetPreferred { image_description } | feedback::Request::GetPreferredParametric { image_description }) = request else {
            return;
        };
        match surface.upgrade() {
            Ok(surface) => {
                let colour = state.preferred_colour(&surface);
                state.describe(image_description, colour, init);
            }
            Err(_) => {
                init.init(image_description, None);
                object.post_error(feedback::Error::Inert, "the surface is gone");
            }
        }
    }

    fn destroyed(state: &mut Self, _: ClientId, object: &WpColorManagementSurfaceFeedbackV1, _: &Weak<WlSurface>) {
        state.colours.surfaces.retain(|(o, ..)| o != object);
    }
}

impl Dispatch<WpImageDescriptionCreatorParamsV1, Mutex<Params>> for Liten {
    fn request(_: &mut Self, _: &Client, object: &WpImageDescriptionCreatorParamsV1, request: creator::Request, params: &Mutex<Params>, _: &DisplayHandle, init: &mut DataInit<'_, Self>) {
        use creator::{Error, Request};
        let Ok(mut p) = params.lock() else { return };
        let twice = || object.post_error(Error::AlreadySet, "this can only be set once");
        match request {
            Request::SetTfNamed { tf } => {
                let known = TRANSFERS.iter().find(|(name, ..)| tf == WEnum::Value(*name));
                match known {
                    Some(_) if p.transfer.is_some() => twice(),
                    Some((_, transfer, light)) => p.transfer = Some((*transfer, *light)),
                    None => object.post_error(Error::InvalidTf, "this transfer function was not offered"),
                }
            }
            Request::SetTfPower { eexp } => match eexp {
                _ if p.transfer.is_some() => twice(),
                10_000..=100_000 => p.transfer = Some((Transfer::Gamma(eexp as f32 / 10_000.0), (2000, 80, 80))),
                _ => object.post_error(Error::InvalidTf, "the exponent has to be from 1 to 10"),
            },
            Request::SetPrimariesNamed { primaries } => {
                let known = PRIMARIES.iter().find(|(name, _)| primaries == WEnum::Value(*name));
                match known {
                    Some(_) if p.primaries.is_some() => twice(),
                    Some((_, primaries)) => p.primaries = Some(*primaries),
                    None => object.post_error(Error::InvalidPrimariesNamed, "these primaries were not offered"),
                }
            }
            Request::SetPrimaries { r_x, r_y, g_x, g_y, b_x, b_y, w_x, w_y } => {
                if p.primaries.is_some() {
                    return twice();
                }
                let at = |x: i32, y: i32| (x as f32 / 1e6, y as f32 / 1e6);
                p.primaries = Some([at(r_x, r_y), at(g_x, g_y), at(b_x, b_y), at(w_x, w_y)]);
            }
            Request::SetLuminances { min_lum, max_lum, reference_lum } => {
                let min = min_lum as f32 / 10_000.0;
                if p.luminances.is_some() {
                    twice();
                } else if max_lum as f32 <= min || reference_lum as f32 <= min {
                    object.post_error(Error::InvalidLuminance, "the maximum and the reference have to be above the minimum");
                } else {
                    p.luminances = Some((min_lum, max_lum, reference_lum));
                }
            }
            // Only how bright it gets matters to us: colours are never squeezed.
            Request::SetMasteringDisplayPrimaries { .. } if std::mem::replace(&mut p.mastering_primaries, true) => twice(),
            Request::SetMasteringLuminance { min_lum, max_lum } => {
                if p.mastering.is_some() {
                    twice();
                } else if max_lum as f32 <= min_lum as f32 / 10_000.0 {
                    object.post_error(Error::InvalidLuminance, "the maximum has to be above the minimum");
                } else {
                    p.mastering = Some((min_lum, max_lum));
                }
            }
            Request::SetMaxCll { max_cll } => match p.max_cll {
                Some(_) => twice(),
                None => p.max_cll = Some(max_cll),
            },
            Request::SetMaxFall { max_fall } => match p.max_fall {
                Some(_) => twice(),
                None => p.max_fall = Some(max_fall),
            },
            Request::Create { image_description } => {
                let (Some((transfer, usual)), Some(primaries)) = (p.transfer, p.primaries) else {
                    init.init(image_description, None);
                    return object.post_error(Error::IncompleteSet, "a transfer function and primaries are needed");
                };
                let (_, full, white) = p.luminances.unwrap_or(usual);
                let stated = p.max_cll.filter(|c| *c > 0).or(p.mastering.map(|m| m.1)).map(|v| v as f32);
                let (full, peak) = match transfer {
                    Transfer::Pq => (10_000.0, stated.unwrap_or(USUAL_PEAK)),
                    _ => (full as f32, stated.unwrap_or(full as f32)),
                };
                let colour = Colour { transfer, primaries, full, white: white as f32, peak };
                let object = init.init(image_description, Some(Arc::new(Known { colour, ours: false })));
                object.ready(next_identity());
            }
            _ => {}
        }
    }
}

impl Dispatch<WpImageDescriptionV1, Option<Arc<Known>>> for Liten {
    fn request(state: &mut Self, _: &Client, object: &WpImageDescriptionV1, request: description::Request, known: &Option<Arc<Known>>, _: &DisplayHandle, init: &mut DataInit<'_, Self>) {
        let description::Request::GetInformation { information } = request else { return };
        let info = init.init(information, ());
        let Some(known) = known.as_ref().filter(|k| k.ours) else {
            let error = if known.is_some() { description::Error::NoInformation } else { description::Error::NotReady };
            return object.post_error(error, "there is nothing to tell about this one");
        };
        // The last of these ends the object, which must not happen while it is still being made.
        let colour = known.colour;
        state.handle.insert_idle(move |_| tell(&info, &colour));
    }
}

fn tell(info: &WpImageDescriptionInfoV1, c: &Colour) {
    let whole = |v: f32| (v * 1e6).round() as i32;
    let [r, g, b, w] = c.primaries.map(|(x, y)| (whole(x), whole(y)));
    info.primaries(r.0, r.1, g.0, g.1, b.0, b.1, w.0, w.1);
    if let Some((name, _)) = PRIMARIES.iter().find(|(_, p)| *p == c.primaries) {
        info.primaries_named(*name);
    }
    if let Some((name, _, (min, max, _))) = TRANSFERS.iter().find(|(_, t, _)| *t == c.transfer) {
        info.tf_named(*name);
        info.luminances(*min, *max, c.white as u32);
    }
    info.target_primaries(r.0, r.1, g.0, g.1, b.0, b.1, w.0, w.1);
    info.target_luminance(if c.transfer == Transfer::Pq { 50 } else { 2000 }, c.peak as u32);
    info.done();
}

impl Dispatch<WpImageDescriptionInfoV1, ()> for Liten {
    fn request(_: &mut Self, _: &Client, _: &WpImageDescriptionInfoV1, _: information::Request, _: &(), _: &DisplayHandle, _: &mut DataInit<'_, Self>) {}
}

impl Liten {
    fn describe(&mut self, object: New<WpImageDescriptionV1>, colour: Colour, init: &mut DataInit<'_, Self>) {
        let id = self.colours.identity(colour);
        init.init(object, Some(Arc::new(Known { colour, ours: true }))).ready(id);
    }

    /// What needs the least work to show on this display.
    fn colour_of_output(&self, output: &Output) -> Colour {
        let light = self.view(output).light;
        if light.peak <= 1.0 {
            return Colour::PLAIN;
        }
        Colour { transfer: Transfer::Pq, primaries: BT2020, full: 10_000.0, white: light.white.round(), peak: (light.white * light.peak).round() }
    }

    fn preferred_colour(&self, surface: &WlSurface) -> Colour {
        self.output_showing(surface).or_else(|| self.active_output()).map_or(Colour::PLAIN, |o| self.colour_of_output(&o))
    }

    /// Tells programs when something else suits them better than before: their window has moved to
    /// another display, or that display has changed.
    pub fn refresh_colours(&mut self) {
        let mut surfaces = std::mem::take(&mut self.colours.surfaces);
        for (object, surface, told) in &mut surfaces {
            let Ok(surface) = surface.upgrade() else { continue };
            let now = self.preferred_colour(&surface);
            if told.replace(now) != Some(now) {
                object.preferred_changed(self.colours.identity(now));
            }
        }
        self.colours.surfaces = surfaces;
    }

    pub fn output_colour_changed(&mut self, output: &Output) {
        self.colours.outputs.iter().filter(|(_, o)| o == output).for_each(|(object, _)| object.image_description_changed());
    }
}

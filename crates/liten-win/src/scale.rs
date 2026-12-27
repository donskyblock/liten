//! Drawing at the density of the display, including the ones in between such as 150%.

use smithay_client_toolkit::reexports::protocols::wp::{
    fractional_scale::v1::client::{wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1, wp_fractional_scale_v1},
    viewporter::client::{wp_viewport::WpViewport, wp_viewporter::WpViewporter},
};
use wayland_client::{globals::GlobalList, protocol::wl_surface::WlSurface, Connection, Dispatch, Proxy, QueueHandle};

pub use wp_fractional_scale_v1::WpFractionalScaleV1;

/// Whoever has surfaces and wants to know how dense their display is.
pub trait Scales {
    fn scale_changed(&mut self, surface: &WlSurface, scale: f32);
}

/// Both protocols, if the compositor has them.
pub struct Scaling(Option<(WpFractionalScaleManagerV1, WpViewporter)>);

/// Keeps one surface the same size whatever number of pixels it is drawn with.
pub struct Scaled {
    protocols: Option<(WpFractionalScaleV1, WpViewport)>,
    pub scale: f32,
}

impl Scaling {
    pub fn bind<D>(globals: &GlobalList, qh: &QueueHandle<D>) -> Self
    where
        D: Dispatch<WpFractionalScaleManagerV1, ()> + Dispatch<WpViewporter, ()> + 'static,
    {
        Self(globals.bind(qh, 1..=1, ()).ok().zip(globals.bind(qh, 1..=1, ()).ok()))
    }

    pub fn watch<D>(&self, surface: &WlSurface, qh: &QueueHandle<D>) -> Scaled
    where
        D: Dispatch<WpFractionalScaleV1, WlSurface> + Dispatch<WpViewport, ()> + 'static,
    {
        let protocols = self.0.as_ref().map(|(scales, views)| (scales.get_fractional_scale(surface, qh, surface.clone()), views.get_viewport(surface, qh, ())));
        Scaled { protocols, scale: 1.0 }
    }
}

impl Scaled {
    /// How large the surface is on the desktop. Call before each commit with a new buffer.
    pub fn show_as(&self, size: (u32, u32)) {
        if let Some((_, view)) = &self.protocols {
            view.set_destination(size.0.max(1) as i32, size.1.max(1) as i32);
        }
    }
}

impl Drop for Scaled {
    fn drop(&mut self) {
        if let Some((scale, view)) = &self.protocols {
            scale.destroy();
            view.destroy();
        }
    }
}

impl<D: Scales + Dispatch<WpFractionalScaleV1, WlSurface>> Dispatch<WpFractionalScaleV1, WlSurface, D> for Scaling {
    fn event(state: &mut D, _: &WpFractionalScaleV1, event: wp_fractional_scale_v1::Event, surface: &WlSurface, _: &Connection, _: &QueueHandle<D>) {
        if let wp_fractional_scale_v1::Event::PreferredScale { scale } = event {
            state.scale_changed(surface, (scale as f32 / 120.0).clamp(0.5, 4.0));
        }
    }
}

/// None of these say anything.
macro_rules! silent {
    ($($proxy:ty),*) => {$(
        impl<D: Dispatch<$proxy, ()>> Dispatch<$proxy, (), D> for Scaling {
            fn event(_: &mut D, _: &$proxy, _: <$proxy as Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<D>) {}
        }
    )*};
}
silent!(WpFractionalScaleManagerV1, WpViewporter, WpViewport);

/// Sends the events of both protocols here. Generics go in the brackets, as in `[<A: App>] State<A>`.
#[macro_export]
macro_rules! delegate_scaling {
    ([$($generics:tt)*] $state:ty) => {
        $crate::delegate_scaling!(@one [$($generics)*] $state, $crate::scale::protocol::WpFractionalScaleManagerV1, ());
        $crate::delegate_scaling!(@one [$($generics)*] $state, $crate::scale::protocol::WpViewporter, ());
        $crate::delegate_scaling!(@one [$($generics)*] $state, $crate::scale::protocol::WpViewport, ());
        $crate::delegate_scaling!(@one [$($generics)*] $state, $crate::scale::protocol::WpFractionalScaleV1, $crate::scale::protocol::WlSurface);
    };
    (@one [$($generics:tt)*] $state:ty, $proxy:ty, $data:ty) => {
        impl $($generics)* $crate::scale::protocol::Dispatch<$proxy, $data> for $state {
            fn event(
                state: &mut Self,
                proxy: &$proxy,
                event: <$proxy as $crate::scale::protocol::Proxy>::Event,
                data: &$data,
                conn: &$crate::scale::protocol::Connection,
                qh: &$crate::scale::protocol::QueueHandle<Self>,
            ) {
                <$crate::scale::Scaling as $crate::scale::protocol::Dispatch<$proxy, $data, Self>>::event(state, proxy, event, data, conn, qh)
            }
        }
    };
}

/// Names the macro needs wherever it is used.
#[doc(hidden)]
pub mod protocol {
    pub use smithay_client_toolkit::reexports::protocols::wp::{
        fractional_scale::v1::client::{
            wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1, wp_fractional_scale_v1::WpFractionalScaleV1,
        },
        viewporter::client::{wp_viewport::WpViewport, wp_viewporter::WpViewporter},
    };
    pub use wayland_client::{protocol::wl_surface::WlSurface, Connection, Dispatch, Proxy, QueueHandle};
}

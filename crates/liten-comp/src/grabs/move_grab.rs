use smithay::{
    desktop::Window,
    input::pointer::{
        AxisFrame, ButtonEvent, GestureHoldBeginEvent, GestureHoldEndEvent, GesturePinchBeginEvent,
        GesturePinchEndEvent, GesturePinchUpdateEvent, GestureSwipeBeginEvent, GestureSwipeEndEvent,
        GestureSwipeUpdateEvent, GrabStartData as PointerGrabStartData, MotionEvent, PointerGrab,
        PointerInnerHandle, RelativeMotionEvent,
    },
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::{IsAlive, Logical, Point},
};

use crate::{
    wm::{info, Place},
    Liten,
};

pub struct MoveSurfaceGrab {
    start_data: PointerGrabStartData<Liten>,
    window: Window,
    /// Where the window was for the pointer position in `start_data`.
    from: Point<i32, Logical>,
    /// A press only becomes a drag after a few pixels, so that a click does not tear a
    /// maximised window off.
    moved: bool,
}

impl MoveSurfaceGrab {
    pub fn new(start_data: PointerGrabStartData<Liten>, window: Window, from: Point<i32, Logical>) -> Self {
        Self { start_data, window, from, moved: false }
    }
}

impl PointerGrab<Liten> for MoveSurfaceGrab {
    fn motion(
        &mut self,
        data: &mut Liten,
        handle: &mut PointerInnerHandle<'_, Liten>,
        _focus: Option<(WlSurface, Point<f64, Logical>)>,
        event: &MotionEvent,
    ) {
        // While the grab is active, no client has pointer focus
        handle.motion(data, None, event);
        if !self.window.alive() {
            handle.unset_grab(self, data, event.serial, event.time, true);
            return;
        }
        let delta = event.location - self.start_data.location;
        if !self.moved {
            if delta.x.abs().max(delta.y.abs()) < 5.0 {
                return;
            }
            self.moved = true;
            if info(&self.window).place != Place::Free && !data.desk.tiling {
                data.tear_off(&self.window, event.location);
                self.from = data.space.element_location(&self.window).unwrap_or(self.from);
                self.start_data.location = event.location;
                return;
            }
            info(&self.window).away = None;
        }
        let to = self.from.to_f64() + delta;
        data.space.map_element(self.window.clone(), to.to_i32_round(), true);
        let snaps = data.desk.config.on("snap") && !data.desk.tiling;
        let output = data.output_at(event.location).filter(|_| snaps);
        data.desk.target = output.and_then(|o| Some((Place::at_edge(event.location, data.area_of(&o))?, o)));
        data.dirty = true;
    }

    fn relative_motion(
        &mut self,
        data: &mut Liten,
        handle: &mut PointerInnerHandle<'_, Liten>,
        focus: Option<(WlSurface, Point<f64, Logical>)>,
        event: &RelativeMotionEvent,
    ) {
        handle.relative_motion(data, focus, event);
    }

    fn button(&mut self, data: &mut Liten, handle: &mut PointerInnerHandle<'_, Liten>, event: &ButtonEvent) {
        handle.button(data, event);
        if handle.current_pressed().contains(&self.start_data.button) {
            return;
        }
        // Taken first: letting go of the grab clears it.
        let target = data.desk.target.take();
        handle.unset_grab(self, data, event.serial, event.time, true);
        if !self.moved || !self.window.alive() {
            return;
        }
        if data.desk.tiling {
            data.swap_tiles(&self.window, handle.current_location());
        } else if let Some((place, output)) = target {
            data.set_place_on(&self.window, place, &output);
        } else if let Some(at) = data.space.element_location(&self.window) {
            // Never let go of a window where its title bar can not be reached again.
            let (size, title) = (self.window.geometry().size, crate::deco::title_height(&self.window));
            let there = data.output_of(&self.window).map(|o| data.reachable(at, size, title, &o));
            data.space.map_element(self.window.clone(), there.unwrap_or(at), true);
        }
        data.dirty = true;
    }

    pass_on!();

    fn start_data(&self) -> &PointerGrabStartData<Liten> {
        &self.start_data
    }

    fn unset(&mut self, data: &mut Liten) {
        data.desk.target = None;
    }
}

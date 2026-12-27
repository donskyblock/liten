//! What happens while a mouse button is held on a window's frame.

/// The parts of a grab that just pass events on.
macro_rules! pass_on {
    () => {
        fn axis(
            &mut self,
            data: &mut Liten,
            handle: &mut PointerInnerHandle<'_, Liten>,
            details: AxisFrame,
        ) {
            handle.axis(data, details)
        }

        fn frame(&mut self, data: &mut Liten, handle: &mut PointerInnerHandle<'_, Liten>) {
            handle.frame(data);
        }

        fn gesture_swipe_begin(
            &mut self,
            data: &mut Liten,
            handle: &mut PointerInnerHandle<'_, Liten>,
            event: &GestureSwipeBeginEvent,
        ) {
            handle.gesture_swipe_begin(data, event)
        }

        fn gesture_swipe_update(
            &mut self,
            data: &mut Liten,
            handle: &mut PointerInnerHandle<'_, Liten>,
            event: &GestureSwipeUpdateEvent,
        ) {
            handle.gesture_swipe_update(data, event)
        }

        fn gesture_swipe_end(
            &mut self,
            data: &mut Liten,
            handle: &mut PointerInnerHandle<'_, Liten>,
            event: &GestureSwipeEndEvent,
        ) {
            handle.gesture_swipe_end(data, event)
        }

        fn gesture_pinch_begin(
            &mut self,
            data: &mut Liten,
            handle: &mut PointerInnerHandle<'_, Liten>,
            event: &GesturePinchBeginEvent,
        ) {
            handle.gesture_pinch_begin(data, event)
        }

        fn gesture_pinch_update(
            &mut self,
            data: &mut Liten,
            handle: &mut PointerInnerHandle<'_, Liten>,
            event: &GesturePinchUpdateEvent,
        ) {
            handle.gesture_pinch_update(data, event)
        }

        fn gesture_pinch_end(
            &mut self,
            data: &mut Liten,
            handle: &mut PointerInnerHandle<'_, Liten>,
            event: &GesturePinchEndEvent,
        ) {
            handle.gesture_pinch_end(data, event)
        }

        fn gesture_hold_begin(
            &mut self,
            data: &mut Liten,
            handle: &mut PointerInnerHandle<'_, Liten>,
            event: &GestureHoldBeginEvent,
        ) {
            handle.gesture_hold_begin(data, event)
        }

        fn gesture_hold_end(
            &mut self,
            data: &mut Liten,
            handle: &mut PointerInnerHandle<'_, Liten>,
            event: &GestureHoldEndEvent,
        ) {
            handle.gesture_hold_end(data, event)
        }
    };
}

pub mod move_grab;
pub use move_grab::MoveSurfaceGrab;

pub mod resize_grab;
pub use resize_grab::ResizeSurfaceGrab;

use std::cell::Cell;

use cranpose_foundation::nodes::input::prelude::{PointerEvent, TapGesture, TapGestureEvent};

// Counts the taps. A press that a scrolling parent takes, that moves past the
// touch slop or that a long press claims is no tap, and neither is a click.
#[derive(Default)]
pub(crate) struct FingerTaps {
    gesture: Cell<TapGesture>,
    count: Cell<u32>,
}

impl FingerTaps {
    pub(crate) fn count(&self) -> u32 {
        self.count.get()
    }

    // Takes the next event of the field, whose press a long press `claimed`.
    pub(crate) fn handle_event(&self, event: &PointerEvent, claimed: bool) {
        if claimed || !event.source.is_touch_like() {
            self.gesture.take();
            return;
        }
        let mut gesture = self.gesture.get();
        if matches!(gesture.handle_event(event), TapGestureEvent::Tapped(_)) {
            self.count.set(self.count.get().wrapping_add(1));
        }
        self.gesture.set(gesture);
    }
}

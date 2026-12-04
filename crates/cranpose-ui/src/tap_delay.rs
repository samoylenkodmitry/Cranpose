use cranpose_core::{RuntimeHandle, internal::FrameCallbackRegistration};
use cranpose_foundation::{PointerEvent, TAP_INDICATION_DELAY_NANOS};

// One-shot deadline wait for Compose's `TapIndicationDelay` (100 ms from Down).
// Stored on the node and backed by a single deadline frame callback so waiting
// allocates nothing per frame and fires on the first frame at or after Down +
// 100 ms.
#[derive(Default)]
pub(crate) struct TapDelay {
    registration: Option<FrameCallbackRegistration>,
}

impl TapDelay {
    pub(crate) fn should_delay(event: &PointerEvent) -> bool {
        event.in_scrollable_container() && event.source.is_touch_like()
    }

    pub(crate) fn start(
        &mut self,
        event: &PointerEvent,
        runtime: &RuntimeHandle,
        on_due: impl FnOnce() + 'static,
    ) {
        self.registration = None;
        let down_nanos = event
            .animation_time_nanos
            .or_else(|| runtime.last_frame_time_nanos())
            .unwrap_or(0);
        let due_nanos = down_nanos.saturating_add(TAP_INDICATION_DELAY_NANOS);
        self.registration = Some(runtime.frame_clock().at_frame_nanos(due_nanos, move |_| {
            on_due();
        }));
    }

    pub(crate) fn cancel(&mut self) {
        self.registration = None;
    }
}

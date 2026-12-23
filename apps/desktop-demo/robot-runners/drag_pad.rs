// A pad that fills a window and records the pointer events it gets, for the
// robots that drag with the real pointer of an X server.

use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex,
    },
    thread,
    time::Duration,
};

use cranpose_core::{mutableStateOf, remember};
use cranpose_foundation::PointerEventKind;
use cranpose_ui::{Box, BoxSpec, Modifier, Point, PointerInputScope};

pub(crate) const SLOW_FRAME: Duration = Duration::from_millis(1500);

pub(crate) type PadEvent = (&'static str, PointerEventKind, Point);

static EVENTS: Mutex<Vec<PadEvent>> = Mutex::new(Vec::new());
static SLOW_NEXT_FRAME: AtomicBool = AtomicBool::new(false);

pub(crate) fn forget_events() {
    EVENTS.lock().expect("the events").clear();
}

pub(crate) fn a_pad_has_the_pointer() -> bool {
    !EVENTS.lock().expect("the events").is_empty()
}

pub(crate) fn drag_events() -> Vec<PadEvent> {
    let events = EVENTS.lock().expect("the events").clone();
    let mut pressed = false;
    events
        .into_iter()
        .filter(|(_, kind, _)| {
            match kind {
                PointerEventKind::Down => pressed = true,
                PointerEventKind::Up | PointerEventKind::Cancel => pressed = false,
                _ => return pressed,
            }
            true
        })
        .collect()
}

pub(crate) fn slow_next_frame() {
    SLOW_NEXT_FRAME.store(true, Ordering::Relaxed);
}

pub(crate) fn hold_the_frame_if_asked() {
    if SLOW_NEXT_FRAME.swap(false, Ordering::Relaxed) {
        thread::sleep(SLOW_FRAME);
    }
}

// The kinds of events of the drag so far, without its moves.
pub(crate) fn drag_steps() -> Vec<PadEvent> {
    drag_events()
        .into_iter()
        .filter(|(_, kind, _)| *kind != PointerEventKind::Move)
        .collect()
}

#[cranpose_macros::composable]
pub(crate) fn DragPad(name: &'static str, modifier: Modifier) {
    let presses = remember(|| mutableStateOf(0u32)).with(|state| *state);
    if presses.get() > 0 {
        hold_the_frame_if_asked();
    }
    Box(
        modifier
            .fill_max_size()
            .pointer_input((), move |scope: PointerInputScope| async move {
                scope
                    .await_pointer_event_scope(|events| async move {
                        loop {
                            let event = events.await_pointer_event().await;
                            EVENTS.lock().expect("the events").push((
                                name,
                                event.kind,
                                event.position,
                            ));
                            if event.kind == PointerEventKind::Down {
                                presses.set(presses.get() + 1);
                            }
                        }
                    })
                    .await;
            }),
        BoxSpec::default(),
        || {},
    );
}

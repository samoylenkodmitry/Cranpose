// A finger that a control follows from its press to its lift, wherever it goes.

use std::{cell::Cell, rc::Rc};

use cranpose_core::{remember, rememberUpdatedState};
use cranpose_macros::composable;
use cranpose_ui::{Modifier, Point, PointerEventKind, PointerInputScope, Size};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Touch {
    Down,
    Moved,
}

// What a control does with a finger at a point of a node of a size. A press
// for which it answers `false` belongs to whatever lies behind.
pub(super) type OnTouch = Rc<dyn Fn(Touch, Point, Size) -> bool>;

#[composable(no_skip)]
pub(super) fn follow_finger(on_touch: OnTouch) -> Modifier {
    let on_touch = rememberUpdatedState(on_touch);
    let size = remember(|| Rc::new(Cell::new(Size::ZERO))).with(Rc::clone);
    Modifier::empty()
        .report_size(Rc::clone(&size))
        .pointer_input((), move |scope: PointerInputScope| {
            let size = Rc::clone(&size);
            async move {
                scope
                    .await_pointer_event_scope(|input| async move {
                        let mut finger = None;
                        loop {
                            let event = input.await_pointer_event().await;
                            let touch = match event.kind {
                                PointerEventKind::Down if finger.is_none() => Touch::Down,
                                PointerEventKind::Move if finger == Some(event.id) => Touch::Moved,
                                PointerEventKind::Up | PointerEventKind::Cancel
                                    if finger == Some(event.id) =>
                                {
                                    finger = None;
                                    event.consume();
                                    continue;
                                }
                                _ => continue,
                            };
                            let on_touch = on_touch.get_non_reactive();
                            if on_touch(touch, event.position, size.get()) {
                                finger = Some(event.id);
                                event.consume();
                            }
                        }
                    })
                    .await;
            }
        })
}

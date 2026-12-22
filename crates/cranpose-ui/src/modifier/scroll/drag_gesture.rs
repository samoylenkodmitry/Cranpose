//! The pointer input of a scroller's drag gesture. It feeds the gesture's
//! detector inside the nested scroll containers around the scroller. Its end
//! stops the gesture's motions.

use std::{cell::RefCell, rc::Rc};

use cranpose_foundation::{PointerEvent, PointerId};
use cranpose_ui_layout::Axis;

use super::{
    Modifier, PointerEventKind, ScrollGestureDetector, ScrollGestureState, ScrollMotionContext,
    scroll_target::{NestedTarget, ScrollTarget},
};
use crate::{
    modifier::PointerInputScope,
    nested_scroll::{NestedScrollParent, current_nested_scroll_parent},
};

// The first pointer that goes down holds the gesture, and the others pass by until it lifts: a
// second finger, and the other controller of a headset.
#[derive(Default)]
struct Holder(Option<PointerId>);

impl Holder {
    // Whether `event` is for the gesture: it comes from the holder, or from any pointer while none
    // holds. A down takes the hold, and an up or a cancel of the holder gives it back.
    fn admits(&mut self, event: &PointerEvent) -> bool {
        if self.0.is_some_and(|held| held != event.id) {
            return false;
        }
        match event.kind {
            PointerEventKind::Down => self.0 = Some(event.id),
            PointerEventKind::Up | PointerEventKind::Cancel => self.0 = None,
            _ => {}
        }
        true
    }
}

pub(super) struct DragGesture<S> {
    pub(super) target: S,
    pub(super) axis: Axis,
    pub(super) reverse_input: bool,
    pub(super) motion_context: ScrollMotionContext,
    pub(super) guard: Option<Rc<dyn Fn() -> bool>>,
}

struct ScrollGestureLifetime {
    gesture_state: Rc<RefCell<ScrollGestureState>>,
    target: Rc<dyn ScrollTarget>,
    motion_context: ScrollMotionContext,
}

impl Drop for ScrollGestureLifetime {
    fn drop(&mut self) {
        let state = std::mem::replace(
            &mut *self.gesture_state.borrow_mut(),
            ScrollGestureState {
                disposed: true,
                ..ScrollGestureState::default()
            },
        );
        let was_active = state.is_active();
        if let Some(fling) = state.fling_animation {
            fling.cancel();
        }
        if let Some(settle) = state.settle_animation {
            settle.cancel();
        }
        if let Some(watcher) = state.wheel_settle_watcher {
            watcher.cancel();
        }
        if let Some(id) = state.running_scroll {
            self.target.end_scroll(id);
        }
        if was_active {
            self.motion_context.set_active(false);
        }
    }
}

/// The drag gesture of a scroller, inside the [`crate::NestedScroll`]
/// containers of the composition it is built in.
pub(super) fn nested_drag_gesture_input<K, S>(key: K, gesture: DragGesture<S>) -> Modifier
where
    K: std::hash::Hash + 'static,
    S: ScrollTarget + Clone + 'static,
{
    match current_nested_scroll_parent() {
        Some(parent) => gesture_input((key, parent.identity()), gesture, Some(parent)),
        None => gesture_input(key, gesture, None),
    }
}

pub(super) fn drag_gesture_input<K, S>(key: K, gesture: DragGesture<S>) -> Modifier
where
    K: std::hash::Hash + 'static,
    S: ScrollTarget + Clone + 'static,
{
    gesture_input(key, gesture, None)
}

fn gesture_input<K, S>(
    key: K,
    gesture: DragGesture<S>,
    parent: Option<NestedScrollParent>,
) -> Modifier
where
    K: std::hash::Hash + 'static,
    S: ScrollTarget + Clone + 'static,
{
    let DragGesture {
        target,
        axis,
        reverse_input,
        motion_context,
        guard,
    } = gesture;
    Modifier::empty().pointer_input(key, move |scope| {
        let gesture = DragGesture {
            target: Rc::new(target.clone()) as Rc<dyn ScrollTarget>,
            axis,
            reverse_input,
            motion_context: motion_context.clone(),
            guard: guard.clone(),
        };
        run_drag_gesture(scope, gesture, parent.clone())
    })
}

// Feeds the pointer events of `scope` to the detector of `gesture`, inside the
// nested scroll containers of `parent`.
fn run_drag_gesture(
    scope: PointerInputScope,
    gesture: DragGesture<Rc<dyn ScrollTarget>>,
    parent: Option<NestedScrollParent>,
) -> impl Future<Output = ()> {
    let DragGesture {
        target,
        axis,
        reverse_input,
        motion_context,
        guard,
    } = gesture;
    let target = match parent {
        Some(parent) => Rc::new(NestedTarget {
            target,
            parent,
            axis,
        }),
        None => target,
    };
    let gesture_state = Rc::new(RefCell::new(ScrollGestureState::default()));
    let detector = ScrollGestureDetector::new(
        Rc::clone(&gesture_state),
        Rc::clone(&target),
        axis,
        reverse_input,
        motion_context.overscroll(),
        motion_context.clone(),
        scope.node_id(),
    );
    let lifetime = ScrollGestureLifetime {
        gesture_state,
        target,
        motion_context,
    };

    async move {
        let _lifetime = lifetime;
        scope
            .await_pointer_event_scope(|await_scope| async move {
                let mut holder = Holder::default();
                loop {
                    let event = await_scope.await_pointer_event().await;
                    if holder.admits(&event) && detector.takes(&event, axis, guard.as_deref()) {
                        event.consume();
                    }
                }
            })
            .await;
    }
}

fn claim_scroll_pointer(node_id: Option<cranpose_core::NodeId>, pointer: PointerId) {
    if let (Some(context), Some(node_id)) = (crate::render_state::current_app_context(), node_id) {
        context.claim_pointer_keeping_owner(node_id, pointer);
    }
}

impl ScrollGestureDetector {
    // Feeds `event` to the gesture along `axis` while `guard` lets it scroll,
    // and says whether the gesture takes it. Out of line: the input that
    // awaits events also starts and ends without one.
    #[inline(never)]
    fn takes(&self, event: &PointerEvent, axis: Axis, guard: Option<&dyn Fn() -> bool>) -> bool {
        if event.is_consumed() {
            if matches!(
                event.kind,
                PointerEventKind::Down
                    | PointerEventKind::Move
                    | PointerEventKind::Up
                    | PointerEventKind::Cancel
            ) {
                self.on_cancel();
            }
            return false;
        }
        if guard.is_some_and(|guard| !guard()) {
            if matches!(event.kind, PointerEventKind::Up | PointerEventKind::Cancel) {
                self.on_cancel();
            }
            return false;
        }
        match event.kind {
            PointerEventKind::Down => self.on_down(event),
            PointerEventKind::Move => self.on_move(event.position, event.buttons, event),
            PointerEventKind::Up => self.on_up(event),
            PointerEventKind::Cancel => self.on_cancel(),
            PointerEventKind::Scroll => {
                let delta = if axis.is_vertical() {
                    event.scroll_delta.y
                } else {
                    event.scroll_delta.x
                };
                self.on_scroll(delta, event)
            }
            PointerEventKind::Zoom
            | PointerEventKind::RotaryScrollPre
            | PointerEventKind::RotaryScroll
            | PointerEventKind::Enter
            | PointerEventKind::Exit
            | PointerEventKind::ButtonDown(_)
            | PointerEventKind::ButtonUp(_) => false,
        }
    }

    pub(super) fn claim_pointer(&self, pointer: PointerId) {
        claim_scroll_pointer(self.node_id.get(), pointer);
    }

    pub(super) fn apply_overscroll_candidate(&self, delta: f32, pointer: PointerId) -> bool {
        if self.gesture_state.borrow().disposed {
            return false;
        }
        let consumed = self.apply_overscroll_delta(delta);
        if consumed {
            self.gesture_state.borrow_mut().is_overscrolling = true;
            self.claim_pointer(pointer);
        }
        consumed
    }
}

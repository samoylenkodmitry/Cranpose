use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::atomic::Ordering,
};

use cranpose_animation::{Animatable, AnimationType, Spring, spring};
use cranpose_core::{
    NodeId, OwnedMutableState, RuntimeHandle, internal::FrameCallbackRegistration,
};
use cranpose_foundation::{DRAG_THRESHOLD, PointerId};
use cranpose_ui_graphics::float::is_finite_positive;
use portable_atomic::AtomicU64;

use super::spec::{ConfirmDismissFn, SwipeDismissDirection, SwipeDismissSide};
use crate::modifier::{Modifier, PointerEvent, PointerEventKind};

// Offset (logical px) within which a dismiss animation counts as settled.
const DISMISS_SETTLE_EPSILON: f32 = 0.5;

// Height-scale (fraction of the natural height) at or below which the
// post-dismiss collapse is considered complete.
const COLLAPSE_SETTLE_EPSILON: f32 = 0.01;

// Spring used both for the dismissal fling and the spring-back.
fn swipe_spring() -> AnimationType {
    spring(Spring::DampingRatioNoBouncy, Spring::StiffnessMediumLow)
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum SwipePhase {
    Idle,
    Tracking {
        down_x: f32,
        down_y: f32,
        start_offset: f32,
    },
    Dragging {
        down_x: f32,
        start_offset: f32,
    },
    LockedOut,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SwipeAxisDecision {
    Undecided,
    Horizontal,
    Vertical,
}

pub(crate) fn decide_axis(total_dx: f32, total_dy: f32, slop: f32) -> SwipeAxisDecision {
    let horizontal = total_dx.abs();
    let vertical = total_dy.abs();
    if horizontal > slop && horizontal >= vertical {
        SwipeAxisDecision::Horizontal
    } else if vertical > slop && vertical > horizontal {
        SwipeAxisDecision::Vertical
    } else {
        SwipeAxisDecision::Undecided
    }
}

pub(crate) fn dismissal_target(offset: f32, width: f32, threshold_fraction: f32) -> Option<f32> {
    if !is_finite_positive(width) {
        return None;
    }
    let threshold = width * threshold_fraction.clamp(f32::EPSILON, 1.0);
    (offset.abs() >= threshold).then(|| width * offset.signum())
}

pub(crate) fn clamp_offset(offset: f32, width: f32) -> f32 {
    if is_finite_positive(width) {
        offset.clamp(-width, width)
    } else {
        offset
    }
}

static NEXT_SWIPE_ID: AtomicU64 = AtomicU64::new(0);

pub(crate) struct SwipeToDismissController {
    pub(super) id: u64,
    pub(super) runtime: RuntimeHandle,
    pub(super) offset: RefCell<Animatable<f32>>,
    pub(super) revealed: OwnedMutableState<bool>,
    pub(super) collapse: RefCell<Animatable<f32>>,
    phase: Cell<SwipePhase>,
    pub(super) width_px: Cell<f32>,
    pub(super) threshold_fraction: Cell<f32>,
    pub(super) max_offset_fraction: Cell<f32>,
    pub(super) confirm_dismiss: RefCell<Option<ConfirmDismissFn>>,
    pub(super) on_dismiss: RefCell<Option<Rc<dyn Fn()>>>,
    pub(super) dismissed: OwnedMutableState<bool>,
    pub(super) node_id: Cell<Option<NodeId>>,
    settle_watcher: RefCell<Option<FrameCallbackRegistration>>,
    collapse_watcher: RefCell<Option<FrameCallbackRegistration>>,
    pub(super) identity: Cell<Option<u64>>,
    active_pointer: Cell<Option<PointerId>>,
    pub(super) direction: Cell<SwipeDismissDirection>,
    pub(super) edge_width: Cell<Option<f32>>,
    pub(super) collapse_after_dismiss: Cell<bool>,
    pub(super) reset_after_dismiss: Cell<bool>,
    pub(super) enabled: Cell<bool>,
}

impl SwipeToDismissController {
    pub(super) fn new(runtime: RuntimeHandle) -> Rc<Self> {
        Rc::new(Self {
            id: NEXT_SWIPE_ID.fetch_add(1, Ordering::Relaxed),
            offset: RefCell::new(Animatable::new(0.0, runtime.clone())),
            revealed: OwnedMutableState::with_runtime(false, runtime.clone()),
            collapse: RefCell::new(Animatable::new(1.0, runtime.clone())),
            dismissed: OwnedMutableState::with_runtime(false, runtime.clone()),
            runtime,
            phase: Cell::new(SwipePhase::Idle),
            width_px: Cell::new(f32::NAN),
            threshold_fraction: Cell::new(0.5),
            max_offset_fraction: Cell::new(1.0),
            confirm_dismiss: RefCell::new(None),
            on_dismiss: RefCell::new(None),
            node_id: Cell::new(None),
            settle_watcher: RefCell::new(None),
            collapse_watcher: RefCell::new(None),
            identity: Cell::new(None),
            active_pointer: Cell::new(None),
            direction: Cell::new(SwipeDismissDirection::Both),
            edge_width: Cell::new(None),
            collapse_after_dismiss: Cell::new(true),
            reset_after_dismiss: Cell::new(false),
            enabled: Cell::new(true),
        })
    }

    pub(super) fn reset_to_rest(&self) {
        self.settle_watcher.borrow_mut().take();
        self.collapse_watcher.borrow_mut().take();
        self.offset.borrow_mut().snapTo(0.0);
        self.collapse.borrow_mut().snapTo(1.0);
        self.phase.set(SwipePhase::Idle);
        self.active_pointer.set(None);
        self.set_dismissed(false);
        self.set_revealed(false);
    }

    pub(super) fn current_offset(&self) -> f32 {
        self.offset.borrow().state().value()
    }

    /// How far a window as wide as the row slides to lie where the row left.
    pub(super) fn uncovered(&self) -> f32 {
        let offset = self.current_offset();
        let width = self.width_px.get();
        if !width.is_finite() || offset == 0.0 {
            return 0.0;
        }
        offset - width * offset.signum()
    }

    pub(super) fn revealed_side(&self) -> SwipeDismissSide {
        if self.current_offset() >= 0.0 {
            SwipeDismissSide::Start
        } else {
            SwipeDismissSide::End
        }
    }

    pub(super) fn collapse_fraction(&self) -> f32 {
        self.collapse.borrow().state().value()
    }

    pub(super) fn revealed(&self) -> bool {
        self.revealed.value()
    }

    fn set_revealed(&self, revealed: bool) {
        if self.revealed.get_non_reactive() != revealed {
            self.revealed.set_value(revealed);
        }
    }

    fn set_dismissed(&self, dismissed: bool) {
        if self.dismissed.get_non_reactive() != dismissed {
            self.dismissed.set_value(dismissed);
        }
    }

    fn snap_to(&self, offset: f32) {
        self.offset.borrow_mut().snapTo(offset);
        self.set_revealed(offset != 0.0);
    }

    fn animate_to(&self, target: f32) {
        self.offset.borrow_mut().animateTo(target, swipe_spring());
        if target != 0.0 {
            self.set_revealed(true);
        }
    }
}

pub(super) fn swipe_gesture_modifier(
    base: Modifier,
    controller: Rc<SwipeToDismissController>,
) -> Modifier {
    let key = controller.id;
    base.pointer_input(key, move |scope| {
        let controller = Rc::clone(&controller);
        async move {
            scope
                .await_pointer_event_scope(|await_scope| async move {
                    loop {
                        let event = await_scope.await_pointer_event().await;
                        handle_swipe_event(&controller, &event);
                    }
                })
                .await;
        }
    })
}

pub(super) fn handle_swipe_event(controller: &Rc<SwipeToDismissController>, event: &PointerEvent) {
    if event.kind != PointerEventKind::Down
        && event.kind != PointerEventKind::Cancel
        && controller.active_pointer.get() != Some(event.id)
    {
        return;
    }

    match event.kind {
        PointerEventKind::Down => handle_pointer_down(controller, event),
        PointerEventKind::Move => handle_pointer_move(controller, event),
        PointerEventKind::Up => handle_pointer_up(controller, event),
        PointerEventKind::Cancel => handle_pointer_cancel(controller),
        _ => {}
    }
}

fn starts_inside_edge(
    edge_width: Option<f32>,
    direction: SwipeDismissDirection,
    x: f32,
    width: f32,
) -> bool {
    match (edge_width, direction) {
        (None, _) => true,
        (Some(edge), SwipeDismissDirection::StartToEnd) => x <= edge,
        (Some(edge), SwipeDismissDirection::EndToStart) => width.is_finite() && x >= width - edge,
        (Some(edge), SwipeDismissDirection::Both) => {
            x <= edge || (width.is_finite() && x >= width - edge)
        }
    }
}

fn handle_pointer_down(controller: &Rc<SwipeToDismissController>, event: &PointerEvent) {
    if event.is_consumed() || !controller.enabled.get() || controller.active_pointer.get().is_some()
    {
        return;
    }
    let width = controller.width_px.get();
    if !starts_inside_edge(
        controller.edge_width.get(),
        controller.direction.get(),
        event.global_position.x,
        width,
    ) {
        return;
    }
    controller.active_pointer.set(Some(event.id));
    let current = controller.current_offset();
    controller.snap_to(current);
    controller.phase.set(SwipePhase::Tracking {
        down_x: event.global_position.x,
        down_y: event.global_position.y,
        start_offset: current,
    });
}

fn handle_pointer_move(controller: &Rc<SwipeToDismissController>, event: &PointerEvent) {
    if event.is_consumed() {
        controller.phase.set(SwipePhase::Idle);
        return_to_rest(controller);
        return;
    }
    match controller.phase.get() {
        SwipePhase::Tracking {
            down_x,
            down_y,
            start_offset,
        } => {
            let total_dx = event.global_position.x - down_x;
            let total_dy = event.global_position.y - down_y;
            match decide_axis(total_dx, total_dy, DRAG_THRESHOLD) {
                SwipeAxisDecision::Horizontal => {
                    let disallowed = controller.edge_width.get().is_none()
                        && match controller.direction.get() {
                            SwipeDismissDirection::StartToEnd => {
                                total_dx < 0.0 && start_offset <= 0.0
                            }
                            SwipeDismissDirection::EndToStart => {
                                total_dx > 0.0 && start_offset >= 0.0
                            }
                            SwipeDismissDirection::Both => false,
                        };
                    if disallowed {
                        controller.phase.set(SwipePhase::LockedOut);
                        return_to_rest(controller);
                    } else {
                        controller.phase.set(SwipePhase::Dragging {
                            down_x,
                            start_offset,
                        });
                        apply_drag_offset(controller, start_offset + total_dx);
                        event.consume();
                    }
                }
                SwipeAxisDecision::Vertical => {
                    controller.phase.set(SwipePhase::LockedOut);
                    return_to_rest(controller);
                }
                SwipeAxisDecision::Undecided => {}
            }
        }
        SwipePhase::Dragging {
            down_x,
            start_offset,
        } => {
            apply_drag_offset(
                controller,
                start_offset + (event.global_position.x - down_x),
            );
            event.consume();
        }
        SwipePhase::Idle | SwipePhase::LockedOut => {}
    }
}

fn apply_drag_offset(controller: &SwipeToDismissController, raw_offset: f32) {
    let width = controller.width_px.get();
    let max_travel = if is_finite_positive(width) {
        width
            * controller
                .max_offset_fraction
                .get()
                .clamp(f32::EPSILON, 1.0)
    } else {
        width
    };
    controller.snap_to(constrain_direction(
        clamp_offset(raw_offset, max_travel),
        controller.direction.get(),
    ));
}

fn handle_pointer_up(controller: &Rc<SwipeToDismissController>, event: &PointerEvent) {
    let phase = controller.phase.get();
    controller.phase.set(SwipePhase::Idle);
    if let SwipePhase::Dragging { .. } = phase {
        settle_release(controller);
        event.consume();
    } else {
        return_to_rest(controller);
    }
    controller.active_pointer.set(None);
}

fn handle_pointer_cancel(controller: &Rc<SwipeToDismissController>) {
    controller.phase.set(SwipePhase::Idle);
    return_to_rest(controller);
    controller.active_pointer.set(None);
}

fn constrain_direction(offset: f32, direction: SwipeDismissDirection) -> f32 {
    match direction {
        SwipeDismissDirection::Both => offset,
        SwipeDismissDirection::StartToEnd => offset.max(0.0),
        SwipeDismissDirection::EndToStart => offset.min(0.0),
    }
}

fn settle_release(controller: &Rc<SwipeToDismissController>) {
    let offset = controller.current_offset();
    let width = controller.width_px.get();
    match dismissal_target(offset, width, controller.threshold_fraction.get()) {
        Some(target) => {
            let side = if target >= 0.0 {
                SwipeDismissSide::Start
            } else {
                SwipeDismissSide::End
            };
            let confirm = controller.confirm_dismiss.borrow().clone();
            if confirm.is_some_and(|check| !check(side)) {
                animate_spring_back(controller);
            } else {
                animate_dismiss(controller, target);
            }
        }
        None => animate_spring_back(controller),
    }
}

pub(super) fn animate_dismiss(controller: &Rc<SwipeToDismissController>, target: f32) {
    controller.animate_to(target);
    watch_settle(controller, true);
}

// A finger that lands on a row on its way back holds the row where it is. A gesture that ends up
// elsewhere lets go of it again.
fn return_to_rest(controller: &Rc<SwipeToDismissController>) {
    if !controller.dismissed.get_non_reactive() && controller.current_offset() != 0.0 {
        animate_spring_back(controller);
    }
}

fn animate_spring_back(controller: &Rc<SwipeToDismissController>) {
    controller.animate_to(0.0);
    watch_settle(controller, false);
}

fn watch_settle(controller: &Rc<SwipeToDismissController>, dismissing: bool) {
    let weak = Rc::downgrade(controller);
    let registration =
        controller
            .runtime
            .frame_clock()
            .with_frame_nanos(move |_frame_time_nanos| {
                let Some(controller) = weak.upgrade() else {
                    return;
                };
                controller.settle_watcher.borrow_mut().take();
                if dismissing && controller.dismissed.get_non_reactive() {
                    return;
                }
                if matches!(controller.phase.get(), SwipePhase::Dragging { .. }) {
                    return;
                }
                let target = controller.offset.borrow().target();
                let value = controller.current_offset();
                if (value - target).abs() <= DISMISS_SETTLE_EPSILON {
                    controller.set_revealed(false);
                    if dismissing && !controller.dismissed.get_non_reactive() {
                        controller.set_dismissed(true);
                        if controller.collapse_after_dismiss.get() {
                            start_collapse(&controller);
                        }
                        let on_dismiss = controller.on_dismiss.borrow().clone();
                        if let Some(on_dismiss) = on_dismiss {
                            on_dismiss();
                        }
                        if controller.reset_after_dismiss.get() {
                            controller.reset_to_rest();
                        }
                    }
                } else {
                    watch_settle(&controller, dismissing);
                }
            });
    *controller.settle_watcher.borrow_mut() = Some(registration);
}

fn start_collapse(controller: &Rc<SwipeToDismissController>) {
    controller
        .collapse
        .borrow_mut()
        .animateTo(0.0, swipe_spring());
    watch_collapse(controller);
}

fn watch_collapse(controller: &Rc<SwipeToDismissController>) {
    let weak = Rc::downgrade(controller);
    let registration =
        controller
            .runtime
            .frame_clock()
            .with_frame_nanos(move |_frame_time_nanos| {
                let Some(controller) = weak.upgrade() else {
                    return;
                };
                controller.collapse_watcher.borrow_mut().take();
                if let Some(node_id) = controller.node_id.get() {
                    crate::schedule_measure_repass(node_id);
                }
                crate::request_render_invalidation();
                if controller.collapse_fraction() > COLLAPSE_SETTLE_EPSILON {
                    watch_collapse(&controller);
                }
            });
    *controller.collapse_watcher.borrow_mut() = Some(registration);
}

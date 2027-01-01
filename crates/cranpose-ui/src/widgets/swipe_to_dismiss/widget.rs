use std::{cell::RefCell, rc::Rc};

use cranpose_core::{NodeId, Owned, with_current_composer};
use cranpose_ui_layout::{Measurables, MeasurePolicy, MeasureResult, MeasureScope, Placement};

use super::{
    controller::{SwipeToDismissController, animate_dismiss, swipe_gesture_modifier},
    spec::{BackgroundFn, SwipeDismissDirection, SwipeDismissSide, SwipeToDismissSpec},
};
use crate::{
    composable,
    layout::policies::BoxMeasurePolicy,
    modifier::{GraphicsLayer, Modifier},
    subcompose_layout::Constraints,
    widgets::{
        box_widget::{Box, BoxSpec},
        layout::Layout,
    },
};

#[derive(Clone, Copy, PartialEq)]
enum SwipeLayoutPhase {
    Row,
    Collapse,
}

#[derive(Clone)]
struct SwipeMeasurePolicy {
    controller: Rc<SwipeToDismissController>,
    phase: SwipeLayoutPhase,
}

impl PartialEq for SwipeMeasurePolicy {
    fn eq(&self, other: &Self) -> bool {
        self.phase == other.phase && Rc::ptr_eq(&self.controller, &other.controller)
    }
}

impl MeasurePolicy for SwipeMeasurePolicy {
    fn measure(
        &self,
        scope: &dyn MeasureScope,
        measurables: Measurables<'_>,
        constraints: Constraints,
    ) -> MeasureResult {
        if self.phase == SwipeLayoutPhase::Row {
            self.controller.width_px.set(constraints.max_width);
            return BoxMeasurePolicy::new(crate::Alignment::TOP_START, false).measure(
                scope,
                measurables,
                constraints,
            );
        }
        let child_constraints = Constraints {
            min_height: 0.0,
            ..constraints
        };
        let mut placements = Vec::with_capacity(measurables.len());
        let mut width = 0.0_f32;
        let mut natural_height = 0.0_f32;
        for measurable in measurables {
            let placeable = measurable.measure(child_constraints);
            width = width.max(placeable.width());
            natural_height = natural_height.max(placeable.height());
            placements.push(Placement::new(placeable.node_id(), 0.0, 0.0, 0.0));
        }
        let width = width.clamp(constraints.min_width, constraints.max_width);
        let height = (natural_height * self.controller.collapse_fraction().clamp(0.0, 1.0))
            .clamp(0.0, constraints.max_height);
        MeasureResult::new(crate::modifier::Size { width, height }, placements)
    }

    fn min_intrinsic_width(&self, measurables: Measurables<'_>, height: f32) -> f32 {
        BoxMeasurePolicy::new(crate::Alignment::TOP_START, false)
            .min_intrinsic_width(measurables, height)
    }

    fn max_intrinsic_width(&self, measurables: Measurables<'_>, height: f32) -> f32 {
        BoxMeasurePolicy::new(crate::Alignment::TOP_START, false)
            .max_intrinsic_width(measurables, height)
    }

    fn min_intrinsic_height(&self, measurables: Measurables<'_>, width: f32) -> f32 {
        BoxMeasurePolicy::new(crate::Alignment::TOP_START, false)
            .min_intrinsic_height(measurables, width)
    }

    fn max_intrinsic_height(&self, measurables: Measurables<'_>, width: f32) -> f32 {
        BoxMeasurePolicy::new(crate::Alignment::TOP_START, false)
            .max_intrinsic_height(measurables, width)
    }
}

fn slide(translation_x: f32) -> GraphicsLayer {
    GraphicsLayer {
        translation_x,
        ..GraphicsLayer::default()
    }
}

// What lies under the row, in the room that the row left. The window slides with the row and what it
// shows stays in place, so nothing shows through a row without a ground of its own.
#[composable(no_skip)]
fn Uncovered(controller: Rc<SwipeToDismissController>, background: BackgroundFn) {
    let side = controller.revealed_side();
    let held = Rc::clone(&controller);
    Box(
        Modifier::empty()
            .fill_max_width()
            .graphics_layer(move || slide(controller.uncovered()))
            .clip_to_bounds(),
        BoxSpec::new(),
        move || {
            let background = Rc::clone(&background);
            let held = Rc::clone(&held);
            Box(
                Modifier::empty()
                    .fill_max_width()
                    .graphics_layer(move || slide(-held.uncovered())),
                BoxSpec::new(),
                move || (background.borrow_mut())(side),
            );
        },
    );
}

/// Wraps `content` so it can be swiped away horizontally.
///
/// Dragging moves the content with the finger (clamped to one content width
/// in either direction). Releasing past `spec.threshold_fraction` of the
/// width animates the content off-screen with a spring and then fires
/// `on_dismiss` (exactly once); releasing earlier springs the content back.
/// An optional [`SwipeToDismissSpec::with_background`] content (delete bin,
/// archive icon, ...) is revealed in the room that the row leaves while it is displaced.
///
/// Vertical drags are handed to ancestor scroll containers untouched, so
/// rows inside a `LazyColumn` still scroll the list (see the module docs for
/// the axis-locking rules).
#[composable(no_skip)]
pub fn SwipeToDismiss<D, F>(
    modifier: Modifier,
    spec: SwipeToDismissSpec,
    on_dismiss: D,
    content: F,
) -> NodeId
where
    D: Fn() + 'static,
    F: FnMut() + 'static,
{
    let owned_controller: Rc<SwipeToDismissController> = with_current_composer(|composer| {
        let runtime = composer.runtime_handle();
        let owned: Owned<Rc<SwipeToDismissController>> =
            composer.remember(|| SwipeToDismissController::new(runtime));
        owned.with(Rc::clone)
    });
    let controller = match &spec.state {
        Some(state) => Rc::clone(&state.controller),
        None => owned_controller,
    };

    let identity = spec.key.or_else(crate::lazy_item::lazy_item_key);
    if controller.identity.get() != identity {
        controller.reset_to_rest();
        controller.identity.set(identity);
    }

    controller
        .threshold_fraction
        .set(spec.threshold_fraction.clamp(f32::EPSILON, 1.0));
    controller
        .max_offset_fraction
        .set(spec.max_offset_fraction.clamp(f32::EPSILON, 1.0));
    controller
        .confirm_dismiss
        .borrow_mut()
        .clone_from(&spec.confirm_dismiss);
    controller.direction.set(spec.direction);
    controller.edge_width.set(spec.edge_width);
    controller
        .collapse_after_dismiss
        .set(spec.collapse_after_dismiss);
    controller.reset_after_dismiss.set(spec.reset_after_dismiss);
    controller.enabled.set(spec.enabled);
    *controller.on_dismiss.borrow_mut() = Some(Rc::new(on_dismiss));

    let background = spec.background.clone();
    let content = Rc::new(RefCell::new(content));

    let gesture_modifier = swipe_gesture_modifier(modifier, Rc::clone(&controller))
        .semantics(dismiss_semantics(Rc::clone(&controller), spec.direction));

    let controller_for_layout = Rc::clone(&controller);
    let node = Layout(
        Modifier::empty(),
        SwipeMeasurePolicy {
            phase: SwipeLayoutPhase::Collapse,
            controller: Rc::clone(&controller_for_layout),
        },
        move || {
            let background = background.clone();
            let content = Rc::clone(&content);
            let controller_for_row = Rc::clone(&controller_for_layout);
            let gesture_modifier = gesture_modifier.clone();
            Layout(
                gesture_modifier,
                SwipeMeasurePolicy {
                    phase: SwipeLayoutPhase::Row,
                    controller: Rc::clone(&controller_for_row),
                },
                move || {
                    if controller_for_row.revealed()
                        && let Some(background) = &background
                    {
                        Uncovered(Rc::clone(&controller_for_row), Rc::clone(background));
                    }
                    let content = Rc::clone(&content);
                    let controller_for_layer = Rc::clone(&controller_for_row);
                    Box(
                        Modifier::empty()
                            .graphics_layer(move || slide(controller_for_layer.current_offset())),
                        BoxSpec::new(),
                        move || {
                            (content.borrow_mut())();
                        },
                    );
                },
            );
        },
    );
    controller.node_id.set(Some(node));
    node
}

/// Full-content navigation dismissal. The gesture starts at the leading edge,
/// moves only toward the end edge, and leaves sizing to the navigation owner.
#[composable]
pub fn SwipeToDismissBox<D, F>(modifier: Modifier, on_dismiss: D, content: F) -> NodeId
where
    D: Fn() + 'static,
    F: FnMut() + 'static,
{
    SwipeToDismiss(
        modifier,
        SwipeToDismissSpec::new()
            .with_threshold_fraction(0.35)
            .with_direction(SwipeDismissDirection::StartToEnd)
            .from_edge(32.0)
            .with_collapse_after_dismiss(false)
            .with_reset_after_dismiss(true),
        on_dismiss,
        content,
    )
}

// A screen reader cannot swipe a row away, so the row declares Compose's
// `dismiss` action and offers "Dismiss" as a custom action beside it.
pub(super) fn dismiss_semantics(
    controller: Rc<SwipeToDismissController>,
    direction: SwipeDismissDirection,
) -> impl Fn(&mut cranpose_foundation::SemanticsConfiguration) + 'static {
    move |config| {
        if !controller.enabled.get() {
            return;
        }
        let fling = fling_away(Rc::clone(&controller), direction);
        config
            .custom_actions
            .push(cranpose_foundation::SemanticsCustomAction::new(
                "Dismiss",
                {
                    let fling = Rc::clone(&fling);
                    move || {
                        fling();
                    }
                },
            ));
        config.dismiss = Some(cranpose_foundation::SemanticsDismiss::new(move || fling()));
    }
}

fn fling_away(
    controller: Rc<SwipeToDismissController>,
    direction: SwipeDismissDirection,
) -> Rc<dyn Fn() -> bool> {
    Rc::new(move || {
        let width = controller.width_px.get();
        let (side, target) = match direction {
            SwipeDismissDirection::EndToStart => (SwipeDismissSide::End, -width),
            SwipeDismissDirection::StartToEnd | SwipeDismissDirection::Both => {
                (SwipeDismissSide::Start, width)
            }
        };
        let confirm = controller.confirm_dismiss.borrow().clone();
        if confirm.is_some_and(|check| !check(side)) {
            return true;
        }
        animate_dismiss(&controller, target);
        true
    })
}

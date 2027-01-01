use cranpose_core::{DefaultScheduler, Runtime};
use cranpose_foundation::{
    BasicModifierNodeContext, ModifierNodeChain, PointerButton, PointerButtons, PointerId,
};
use cranpose_ui_graphics::Point;

use super::*;
use crate::{collect_modifier_slices, scroll::ScrollState};

const FRAME_NANOS: u64 = 16_666_667;

fn point(x: f32, y: f32) -> Point {
    Point { x, y }
}

fn primary_buttons() -> PointerButtons {
    PointerButtons::new().with(PointerButton::Primary)
}

fn down(x: f32, y: f32) -> PointerEvent {
    PointerEvent::new(PointerEventKind::Down, point(x, y), point(x, y))
        .with_buttons(primary_buttons())
}

fn down_with_id(id: u64, x: f32, y: f32) -> PointerEvent {
    down(x, y).with_id(PointerId(id))
}

fn move_to(x: f32, y: f32) -> PointerEvent {
    PointerEvent::new(PointerEventKind::Move, point(x, y), point(x, y))
        .with_buttons(primary_buttons())
}

fn move_with_id(id: u64, x: f32, y: f32) -> PointerEvent {
    move_to(x, y).with_id(PointerId(id))
}

fn up(x: f32, y: f32) -> PointerEvent {
    PointerEvent::new(PointerEventKind::Up, point(x, y), point(x, y))
        .with_buttons(primary_buttons())
}

fn cancel() -> PointerEvent {
    PointerEvent::new(PointerEventKind::Cancel, point(0.0, 0.0), point(0.0, 0.0))
}

struct Harness {
    _app_context: crate::render_state::TestAppContextScope,
    _runtime: Runtime,
    controller: Rc<SwipeToDismissController>,
    dismiss_count: Rc<Cell<usize>>,
    frame_time: u64,
}

impl Harness {
    fn new(width: f32, threshold_fraction: f32) -> Self {
        let app_context = crate::render_state::app_context_test_scope();
        let runtime = Runtime::new(std::sync::Arc::new(DefaultScheduler));
        let controller = SwipeToDismissController::new(runtime.handle());
        controller.width_px.set(width);
        controller.threshold_fraction.set(threshold_fraction);

        let dismiss_count = Rc::new(Cell::new(0usize));
        let count = Rc::clone(&dismiss_count);
        *controller.on_dismiss.borrow_mut() = Some(Rc::new(move || {
            count.set(count.get() + 1);
        }));

        Self {
            _app_context: app_context,
            _runtime: runtime,
            controller,
            dismiss_count,
            frame_time: 0,
        }
    }

    fn send(&self, event: &PointerEvent) {
        handle_swipe_event(&self.controller, event);
    }

    fn state(&self) -> SwipeDismissState {
        SwipeDismissState {
            controller: Rc::clone(&self.controller),
        }
    }

    fn offset(&self) -> f32 {
        self.controller.current_offset()
    }

    fn revealed(&self) -> bool {
        self.controller.revealed.get_non_reactive()
    }

    fn collapse(&self) -> f32 {
        self.controller.collapse_fraction()
    }

    fn side(&self) -> SwipeDismissSide {
        self.controller.revealed_side()
    }

    fn pump_frames(&mut self, frames: usize) {
        let handle = self._runtime.handle();
        for _ in 0..frames {
            self.frame_time += FRAME_NANOS;
            handle.drain_frame_callbacks(self.frame_time);
        }
    }
}

#[test]
fn axis_stays_undecided_within_slop() {
    assert_eq!(decide_axis(0.0, 0.0, 8.0), SwipeAxisDecision::Undecided);
    assert_eq!(decide_axis(8.0, 0.0, 8.0), SwipeAxisDecision::Undecided);
    assert_eq!(decide_axis(-7.9, 5.0, 8.0), SwipeAxisDecision::Undecided);
    assert_eq!(decide_axis(0.0, -8.0, 8.0), SwipeAxisDecision::Undecided);
}

#[test]
fn axis_capture_requires_horizontal_dominance() {
    assert_eq!(decide_axis(9.0, 0.0, 8.0), SwipeAxisDecision::Horizontal);
    assert_eq!(decide_axis(-9.0, 4.0, 8.0), SwipeAxisDecision::Horizontal);
    assert_eq!(decide_axis(9.0, 9.0, 8.0), SwipeAxisDecision::Horizontal);
}

#[test]
fn axis_locks_out_on_decisive_vertical_travel() {
    assert_eq!(decide_axis(0.0, 9.0, 8.0), SwipeAxisDecision::Vertical);
    assert_eq!(decide_axis(4.0, -12.0, 8.0), SwipeAxisDecision::Vertical);
}

#[test]
fn dismissal_target_uses_threshold_fraction_and_sign() {
    assert_eq!(dismissal_target(99.0, 200.0, 0.5), None);
    assert_eq!(dismissal_target(100.0, 200.0, 0.5), Some(200.0));
    assert_eq!(dismissal_target(-150.0, 200.0, 0.5), Some(-200.0));
    assert_eq!(dismissal_target(30.0, 200.0, 0.1), Some(200.0));
    assert_eq!(dismissal_target(500.0, f32::NAN, 0.5), None);
    assert_eq!(dismissal_target(500.0, 0.0, 0.5), None);
}

#[test]
fn clamp_offset_limits_travel_to_one_width() {
    assert_eq!(clamp_offset(250.0, 200.0), 200.0);
    assert_eq!(clamp_offset(-250.0, 200.0), -200.0);
    assert_eq!(clamp_offset(50.0, 200.0), 50.0);
    assert_eq!(clamp_offset(250.0, f32::NAN), 250.0);
}

#[test]
fn horizontal_drag_captures_and_follows_the_finger() {
    let harness = Harness::new(200.0, 0.5);

    harness.send(&down(10.0, 10.0));

    let small = move_to(14.0, 10.0);
    harness.send(&small);
    assert!(!small.is_consumed());
    assert_eq!(harness.offset(), 0.0);

    let capture = move_to(30.0, 12.0);
    harness.send(&capture);
    assert!(capture.is_consumed());
    assert_eq!(harness.offset(), 20.0);

    let drag = move_to(140.0, 12.0);
    harness.send(&drag);
    assert!(drag.is_consumed());
    assert_eq!(harness.offset(), 130.0);

    let far = move_to(500.0, 12.0);
    harness.send(&far);
    assert_eq!(harness.offset(), 200.0);
}

#[test]
fn vertical_drag_locks_out_and_leaves_events_for_the_parent() {
    let harness = Harness::new(200.0, 0.5);

    harness.send(&down(10.0, 10.0));

    let vertical = move_to(12.0, 40.0);
    harness.send(&vertical);
    assert!(!vertical.is_consumed());

    let late_horizontal = move_to(80.0, 40.0);
    harness.send(&late_horizontal);
    assert!(!late_horizontal.is_consumed());
    assert_eq!(harness.offset(), 0.0);

    let release = up(80.0, 40.0);
    harness.send(&release);
    assert!(!release.is_consumed());
}

#[test]
fn tap_consumes_nothing() {
    let harness = Harness::new(200.0, 0.5);

    let press = down(10.0, 10.0);
    harness.send(&press);
    assert!(!press.is_consumed());

    let release = up(11.0, 10.0);
    harness.send(&release);
    assert!(!release.is_consumed());
    assert_eq!(harness.offset(), 0.0);
}

#[test]
fn the_first_pointer_id_owns_the_gesture() {
    let harness = Harness::new(200.0, 0.5);
    harness.send(&down_with_id(17, 10.0, 10.0));
    let move_event = move_with_id(17, 40.0, 10.0);
    harness.send(&move_event);
    assert!(move_event.is_consumed());
    assert_eq!(harness.offset(), 30.0);

    let other_pointer = move_with_id(18, 100.0, 10.0);
    harness.send(&other_pointer);
    assert!(!other_pointer.is_consumed());
    assert_eq!(harness.offset(), 30.0);
}

#[test]
fn leading_edge_direction_rejects_interior_and_reverse_drags() {
    let harness = Harness::new(200.0, 0.35);
    harness
        .controller
        .direction
        .set(SwipeDismissDirection::StartToEnd);
    harness.controller.edge_width.set(Some(32.0));

    harness.send(&down(80.0, 10.0));
    let interior = move_to(130.0, 10.0);
    harness.send(&interior);
    assert!(!interior.is_consumed());
    assert_eq!(harness.offset(), 0.0);

    harness.send(&down(10.0, 10.0));
    let reverse = move_to(-30.0, 10.0);
    harness.send(&reverse);
    assert!(reverse.is_consumed());
    assert_eq!(harness.offset(), 0.0);
}

#[test]
fn release_past_threshold_animates_out_and_fires_on_dismiss_once() {
    let mut harness = Harness::new(200.0, 0.5);

    harness.send(&down(10.0, 10.0));
    harness.send(&move_to(30.0, 10.0));
    harness.send(&move_to(140.0, 10.0));

    let release = up(140.0, 10.0);
    harness.send(&release);
    assert!(release.is_consumed());
    assert_eq!(harness.dismiss_count.get(), 0, "fires only after settling");

    harness.pump_frames(300);
    assert_eq!(harness.dismiss_count.get(), 1);
    assert!(
        (harness.offset() - 200.0).abs() <= 0.5,
        "content settles off-screen, got offset {}",
        harness.offset()
    );

    harness.pump_frames(60);
    assert_eq!(harness.dismiss_count.get(), 1);
}

#[test]
fn a_navigation_dismissal_returns_to_rest_after_notifying_the_host() {
    let mut harness = Harness::new(200.0, 0.5);
    harness.controller.reset_after_dismiss.set(true);

    harness.send(&down(10.0, 10.0));
    harness.send(&move_to(30.0, 10.0));
    harness.send(&move_to(140.0, 10.0));
    harness.send(&up(140.0, 10.0));

    harness.pump_frames(300);
    assert_eq!(
        harness.dismiss_count.get(),
        1,
        "the host is still told exactly once"
    );
    assert_eq!(
        harness.offset(),
        0.0,
        "content that stays composed has to be back on screen"
    );
    assert!(
        !harness.state().is_dismissed(),
        "a host that stayed is not in a dismissed state"
    );
    assert!(!harness.revealed(), "nothing is revealed at rest");

    harness.send(&down(10.0, 10.0));
    harness.send(&move_to(30.0, 10.0));
    harness.send(&move_to(140.0, 10.0));
    harness.send(&up(140.0, 10.0));
    harness.pump_frames(300);
    assert_eq!(
        harness.dismiss_count.get(),
        2,
        "a second back gesture is heard, not swallowed"
    );
}

#[test]
fn a_row_dismissal_still_stays_off_screen_for_its_host_to_remove() {
    let mut harness = Harness::new(200.0, 0.5);

    harness.send(&down(10.0, 10.0));
    harness.send(&move_to(30.0, 10.0));
    harness.send(&move_to(140.0, 10.0));
    harness.send(&up(140.0, 10.0));

    harness.pump_frames(300);
    assert_eq!(harness.dismiss_count.get(), 1);
    assert!(
        (harness.offset() - 200.0).abs() <= 0.5,
        "row semantics keep the content off screen, got {}",
        harness.offset()
    );
    assert!(harness.state().is_dismissed());
}

#[test]
fn release_below_threshold_springs_back_without_dismissing() {
    let mut harness = Harness::new(200.0, 0.5);

    harness.send(&down(10.0, 10.0));
    harness.send(&move_to(30.0, 10.0));
    harness.send(&move_to(70.0, 10.0));
    harness.send(&up(70.0, 10.0));

    harness.pump_frames(300);
    assert_eq!(harness.dismiss_count.get(), 0);
    assert!(
        harness.offset().abs() <= 0.5,
        "content springs back to rest, got offset {}",
        harness.offset()
    );
}

#[test]
fn leftward_swipe_dismisses_to_the_left() {
    let mut harness = Harness::new(200.0, 0.5);

    harness.send(&down(150.0, 10.0));
    harness.send(&move_to(30.0, 10.0));

    harness.send(&up(30.0, 10.0));
    harness.pump_frames(300);
    assert_eq!(harness.dismiss_count.get(), 1);
    assert!((harness.offset() + 200.0).abs() <= 0.5);
}

#[test]
fn revealed_side_follows_the_swipe_direction() {
    let mut harness = Harness::new(200.0, 0.5);

    harness.send(&down(20.0, 10.0));
    harness.send(&move_to(120.0, 10.0));
    assert!(harness.offset() > 0.0);
    assert_eq!(harness.side(), SwipeDismissSide::Start);
    harness.send(&cancel());
    harness.pump_frames(300);

    harness.send(&down(180.0, 10.0));
    harness.send(&move_to(60.0, 10.0));
    assert!(harness.offset() < 0.0);
    assert_eq!(harness.side(), SwipeDismissSide::End);
}

#[test]
fn consumed_move_abandons_the_gesture_and_restores() {
    let mut harness = Harness::new(200.0, 0.5);

    harness.send(&down(10.0, 10.0));
    harness.send(&move_to(60.0, 10.0));

    let foreign = move_to(80.0, 10.0);
    foreign.consume();
    harness.send(&foreign);

    harness.pump_frames(300);
    assert_eq!(harness.dismiss_count.get(), 0);
    assert!(harness.offset().abs() <= 0.5);
}

#[test]
fn background_reveal_tracks_displacement() {
    let mut harness = Harness::new(200.0, 0.5);
    assert!(!harness.revealed(), "background hidden at rest");

    harness.send(&down(10.0, 10.0));
    assert!(
        !harness.revealed(),
        "still hidden before the swipe captures"
    );

    harness.send(&move_to(30.0, 10.0));
    assert!(harness.revealed(), "revealed once the row is displaced");

    harness.send(&up(30.0, 10.0));
    harness.pump_frames(300);
    assert!(harness.offset().abs() <= 0.5);
    assert!(
        !harness.revealed(),
        "background hidden again after springing back to rest"
    );
}

#[test]
fn dismiss_hides_background_and_collapses_row() {
    let mut harness = Harness::new(200.0, 0.5);
    assert_eq!(harness.collapse(), 1.0, "row starts at full height");

    harness.send(&down(10.0, 10.0));
    harness.send(&move_to(30.0, 10.0));
    harness.send(&move_to(140.0, 10.0));
    assert!(harness.revealed(), "background revealed while displaced");
    harness.send(&up(140.0, 10.0));
    harness.pump_frames(300);

    assert_eq!(harness.dismiss_count.get(), 1);
    assert!(
        !harness.revealed(),
        "background must be hidden after a dismiss settles, not left as a strip"
    );
    assert!(
        harness.collapse() <= 0.01,
        "row must collapse to zero height after a dismiss, got scale {}",
        harness.collapse()
    );
}

#[test]
fn cancel_springs_back() {
    let mut harness = Harness::new(200.0, 0.5);

    harness.send(&down(10.0, 10.0));
    harness.send(&move_to(90.0, 10.0));
    harness.send(&cancel());

    harness.pump_frames(300);
    assert_eq!(harness.dismiss_count.get(), 0);
    assert!(harness.offset().abs() <= 0.5);
}

fn pointer_handler_for(modifier: Modifier) -> (Rc<dyn Fn(PointerEvent)>, ModifierNodeChain) {
    let elements = modifier.elements();
    let mut chain = ModifierNodeChain::new();
    let mut context = BasicModifierNodeContext::new();
    chain.update_from_slice(&elements, &mut context);
    let slices = collect_modifier_slices(&chain);
    let handler = slices
        .pointer_inputs()
        .first()
        .cloned()
        .expect("swipe modifier should provide a pointer input handler");
    (handler, chain)
}

fn dispatch_nested(
    child: &Rc<dyn Fn(PointerEvent)>,
    parent: &Rc<dyn Fn(PointerEvent)>,
    event: PointerEvent,
) -> PointerEvent {
    child(event.clone());
    parent(event.clone());
    event
}

struct NestedHarness {
    harness: Harness,
    swipe: Rc<dyn Fn(PointerEvent)>,
    _swipe_chain: ModifierNodeChain,
    scroll_state: ScrollState,
    scroll: Rc<dyn Fn(PointerEvent)>,
    _scroll_chain: ModifierNodeChain,
    _app_context: crate::render_state::TestAppContextScope,
}

impl NestedHarness {
    fn new() -> Self {
        let app_context = crate::render_state::app_context_test_scope();
        let harness = Harness::new(200.0, 0.5);

        let (swipe, swipe_chain) = pointer_handler_for(swipe_gesture_modifier(
            Modifier::empty(),
            Rc::clone(&harness.controller),
        ));

        let scroll_state = ScrollState::new(100.0);
        crate::scroll::tests::measure_scroll_max(scroll_state, 400.0);
        let (scroll, scroll_chain) =
            pointer_handler_for(Modifier::empty().vertical_scroll(scroll_state, false));

        Self {
            harness,
            swipe,
            _swipe_chain: swipe_chain,
            scroll_state,
            scroll,
            _scroll_chain: scroll_chain,
            _app_context: app_context,
        }
    }

    fn send(&self, event: PointerEvent) -> PointerEvent {
        dispatch_nested(&self.swipe, &self.scroll, event)
    }
}

#[test]
fn vertical_drag_on_row_scrolls_parent_list() {
    let nested = NestedHarness::new();

    nested.send(down(100.0, 100.0));
    nested.send(move_to(102.0, 60.0));
    nested.send(move_to(104.0, 20.0));
    nested.send(up(104.0, 20.0));

    assert_eq!(nested.harness.offset(), 0.0, "row must not move sideways");
    assert_eq!(nested.harness.dismiss_count.get(), 0);
    assert!(
        (nested.scroll_state.value_non_reactive() - 180.0).abs() < 1.0,
        "vertical drag must scroll the parent list (finger up 80 => offset +80), got {}",
        nested.scroll_state.value_non_reactive()
    );
}

#[test]
fn horizontal_swipe_on_row_does_not_scroll_parent_list() {
    let mut nested = NestedHarness::new();

    nested.send(down(20.0, 100.0));
    let capture = nested.send(move_to(40.0, 104.0));
    assert!(capture.is_consumed(), "swipe must capture horizontal drags");
    nested.send(move_to(160.0, 98.0));
    let release = nested.send(up(160.0, 98.0));
    assert!(release.is_consumed());

    assert_eq!(
        nested.scroll_state.value_non_reactive(),
        100.0,
        "parent list must not scroll during a captured swipe"
    );

    nested.harness.pump_frames(300);
    assert_eq!(
        nested.harness.dismiss_count.get(),
        1,
        "the released swipe crossed the threshold and must dismiss"
    );
}

#[test]
fn pressing_mid_flight_pins_the_content() {
    let mut harness = Harness::new(200.0, 0.5);

    harness.send(&down(10.0, 10.0));
    harness.send(&move_to(90.0, 10.0));
    harness.send(&up(90.0, 10.0));
    harness.pump_frames(3);
    let mid_flight = harness.offset();
    assert!(mid_flight > 0.0 && mid_flight < 80.0);

    harness.send(&down(50.0, 10.0));
    harness.pump_frames(5);
    assert_eq!(harness.offset(), mid_flight);

    let drag = move_to(70.0, 10.0);
    harness.send(&drag);
    assert!(drag.is_consumed());
    assert_eq!(harness.offset(), mid_flight + 20.0);
}

#[test]
fn identity_change_resets_a_dismissed_controller() {
    let mut harness = Harness::new(200.0, 0.5);

    harness.send(&down(10.0, 10.0));
    harness.send(&move_to(30.0, 12.0));
    harness.send(&move_to(180.0, 12.0));
    harness.send(&up(180.0, 12.0));
    harness.pump_frames(240);
    assert_eq!(harness.dismiss_count.get(), 1);
    assert!(
        harness.collapse() < 0.05,
        "dismissed row should have collapsed (got {})",
        harness.collapse()
    );

    harness.controller.identity.set(Some(7));
    harness.controller.reset_to_rest();
    assert_eq!(harness.offset(), 0.0, "offset must snap back to rest");
    assert!(
        (harness.collapse() - 1.0).abs() < 1e-6,
        "row height must be restored"
    );
    assert!(!harness.revealed(), "background must not stay revealed");
    assert!(!harness.controller.dismissed.get());

    harness.send(&down(10.0, 10.0));
    harness.send(&move_to(30.0, 12.0));
    harness.send(&move_to(180.0, 12.0));
    harness.send(&up(180.0, 12.0));
    harness.pump_frames(240);
    assert_eq!(harness.dismiss_count.get(), 2);
}

#[test]
fn a_row_at_rest_reports_no_swipe() {
    let harness = Harness::new(200.0, 0.5);
    let state = harness.state();
    assert_eq!(state.offset(), 0.0);
    assert_eq!(state.progress(), 0.0);
    assert_eq!(state.side(), None);
    assert!(!state.is_displaced());
    assert!(!state.is_dismissed());
}

#[test]
fn progress_reaches_one_where_a_release_would_dismiss() {
    let harness = Harness::new(200.0, 0.5);
    let state = harness.state();

    harness.send(&down(10.0, 10.0));
    harness.send(&move_to(35.0, 10.0));
    assert!(
        (state.progress() - 0.25).abs() < 0.01,
        "25 of a 100 threshold is a quarter of the way, got {}",
        state.progress()
    );
    assert_eq!(state.side(), Some(SwipeDismissSide::Start));
    assert!(state.is_displaced());

    harness.send(&move_to(110.0, 10.0));
    assert_eq!(
        state.progress(),
        1.0,
        "at the threshold a release dismisses, so progress is complete"
    );

    harness.send(&move_to(190.0, 10.0));
    assert_eq!(state.progress(), 1.0, "progress does not run past complete");
}

#[test]
fn the_reported_side_follows_the_direction_of_travel() {
    let harness = Harness::new(200.0, 0.5);
    let state = harness.state();
    harness.send(&down(100.0, 10.0));
    harness.send(&move_to(60.0, 10.0));
    assert_eq!(state.side(), Some(SwipeDismissSide::End));
    assert!(state.offset() < 0.0);
}

#[test]
fn an_unmeasured_row_reports_no_progress() {
    let harness = Harness::new(f32::NAN, 0.5);
    let state = harness.state();
    harness.send(&down(10.0, 10.0));
    harness.send(&move_to(90.0, 10.0));
    assert_eq!(state.progress(), 0.0);
}

#[test]
fn a_dismissal_is_reported_to_the_state() {
    let mut harness = Harness::new(200.0, 0.5);
    let state = harness.state();

    harness.send(&down(10.0, 10.0));
    harness.send(&move_to(150.0, 10.0));
    harness.send(&up(150.0, 10.0));
    harness.pump_frames(90);

    assert!(state.is_dismissed());
    assert_eq!(harness.dismiss_count.get(), 1);
}

#[test]
fn resetting_the_state_returns_the_row_to_rest() {
    let mut harness = Harness::new(200.0, 0.5);
    let state = harness.state();

    harness.send(&down(10.0, 10.0));
    harness.send(&move_to(150.0, 10.0));
    harness.send(&up(150.0, 10.0));
    harness.pump_frames(90);
    assert!(state.is_dismissed());

    state.reset();
    assert_eq!(state.offset(), 0.0);
    assert_eq!(state.progress(), 0.0);
    assert_eq!(state.side(), None);
    assert!(!state.is_displaced());
    assert!(!state.is_dismissed());
    assert_eq!(harness.collapse(), 1.0);
}

#[test]
fn a_reader_dismisses_the_row_through_the_actions_menu() {
    let mut harness = Harness::new(300.0, 0.5);
    let mut config = cranpose_foundation::SemanticsConfiguration::default();
    dismiss_semantics(Rc::clone(&harness.controller), SwipeDismissDirection::Both)(&mut config);

    assert_eq!(config.custom_actions.len(), 1);
    assert_eq!(config.custom_actions[0].label, "Dismiss");

    config.custom_actions[0].invoke();
    harness.pump_frames(120);
    assert!(harness.state().is_dismissed());
    assert_eq!(
        harness.dismiss_count.get(),
        1,
        "on_dismiss fires once, as a swipe does"
    );
}

#[test]
fn a_row_that_takes_no_swipe_offers_no_dismiss_action() {
    let harness = Harness::new(300.0, 0.5);
    harness.controller.enabled.set(false);
    let mut config = cranpose_foundation::SemanticsConfiguration::default();
    dismiss_semantics(Rc::clone(&harness.controller), SwipeDismissDirection::Both)(&mut config);
    assert!(config.custom_actions.is_empty());
    assert!(config.dismiss.is_none());
}

#[test]
fn a_reader_dismisses_the_row_through_the_platform_dismiss() {
    let mut harness = Harness::new(300.0, 0.5);
    let mut config = cranpose_foundation::SemanticsConfiguration::default();
    dismiss_semantics(Rc::clone(&harness.controller), SwipeDismissDirection::Both)(&mut config);

    let dismiss = config
        .dismiss
        .expect("the row says what it does when a reader sends it away");
    assert!(dismiss.invoke(), "the row takes the ask");
    harness.pump_frames(120);
    assert!(harness.state().is_dismissed());
    assert_eq!(
        harness.dismiss_count.get(),
        1,
        "on_dismiss fires once, as a swipe does"
    );
}

#[test]
fn confirm_dismiss_false_reports_side_caps_travel_and_springs_back_without_dismissing() {
    use std::cell::RefCell;

    let mut harness = Harness::new(300.0, 0.2);
    harness.controller.max_offset_fraction.set(0.3);
    let sides: Rc<RefCell<Vec<SwipeDismissSide>>> = Rc::new(RefCell::new(Vec::new()));
    let sides_cb = Rc::clone(&sides);
    *harness.controller.confirm_dismiss.borrow_mut() = Some(Rc::new(move |side| {
        sides_cb.borrow_mut().push(side);
        false
    }));

    // Swipe right past threshold (0.2 * 300 = 60), capped at 0.3 * 300 = 90.
    harness.send(&down(20.0, 20.0));
    harness.send(&move_to(200.0, 20.0));
    assert!(
        (harness.state().offset() - 90.0).abs() < 0.01,
        "drag travel must clamp at max_offset_fraction * width"
    );
    harness.send(&up(200.0, 20.0));
    harness.pump_frames(120);

    assert_eq!(sides.borrow().as_slice(), &[SwipeDismissSide::Start]);
    assert!(!harness.state().is_dismissed());
    assert_eq!(harness.dismiss_count.get(), 0);
    assert!(harness.state().offset().abs() < 1.0);

    // Swipe left immediately after springs back cleanly and reports End.
    harness.send(&down(240.0, 20.0));
    harness.send(&move_to(40.0, 20.0));
    assert!((harness.state().offset() + 90.0).abs() < 0.01);
    harness.send(&up(40.0, 20.0));
    harness.pump_frames(120);

    assert_eq!(
        sides.borrow().as_slice(),
        &[SwipeDismissSide::Start, SwipeDismissSide::End]
    );
    assert!(!harness.state().is_dismissed());
    assert_eq!(harness.dismiss_count.get(), 0);
    assert!(harness.state().offset().abs() < 1.0);
}

#[test]
fn disallowed_horizontal_direction_leaves_events_unconsumed_for_ancestors() {
    // StartToEnd must leave leftward drags unconsumed (e.g. for an enclosing HorizontalPager).
    let start_only = Harness::new(300.0, 0.3);
    start_only
        .controller
        .direction
        .set(SwipeDismissDirection::StartToEnd);
    start_only.send(&down(220.0, 20.0));
    let left_move = move_to(160.0, 20.0);
    start_only.send(&left_move);
    assert!(
        !left_move.is_consumed(),
        "StartToEnd must not consume a leftward drag"
    );
    assert_eq!(start_only.offset(), 0.0);
    let left_up = up(160.0, 20.0);
    start_only.send(&left_up);
    assert!(!left_up.is_consumed());

    // EndToStart must leave rightward drags unconsumed.
    let end_only = Harness::new(300.0, 0.3);
    end_only
        .controller
        .direction
        .set(SwipeDismissDirection::EndToStart);
    end_only.send(&down(60.0, 20.0));
    let right_move = move_to(140.0, 20.0);
    end_only.send(&right_move);
    assert!(
        !right_move.is_consumed(),
        "EndToStart must not consume a rightward drag"
    );
    assert_eq!(end_only.offset(), 0.0);
    let right_up = up(140.0, 20.0);
    end_only.send(&right_up);
    assert!(!right_up.is_consumed());
}

// A requester follows the content that carries it. Content that composes anew
// under another key brings its node before the old one leaves, and a modifier
// that changes brings the requester's new part before the old one goes. A
// request reaches the node that is there afterwards. A requester whose node
// left without another in its place reaches nothing.

use std::{cell::Cell, rc::Rc};

use cranpose_core::{MutableState, key, rememberMutableStateOf};
use cranpose_testing::{RobotTestRule, TestRenderer, create_headless_robot_test};
use cranpose_ui::{Box, BoxSpec, FocusRequestError, FocusRequester, Modifier, active_focus_target};

// A box that carries `requester` and changes with the step.
fn screen(
    content: impl Fn(u32, &FocusRequester) + 'static,
) -> (
    RobotTestRule<TestRenderer>,
    FocusRequester,
    MutableState<u32>,
) {
    let requester = FocusRequester::new();
    let step = Rc::new(Cell::new(None));
    let (carried, captured) = (requester.clone(), Rc::clone(&step));
    let mut robot = create_headless_robot_test(320, 200, move || {
        let step = rememberMutableStateOf(|| 0u32);
        captured.set(Some(step));
        content(step.value(), &carried);
    });
    robot.wait_for_idle();
    let step = step.get().expect("the screen composed");
    (robot, requester, step)
}

fn focusable(before: Modifier, requester: &FocusRequester) {
    Box(
        before
            .width(40.0)
            .height(20.0)
            .focus_requester(requester)
            .focus_target(),
        BoxSpec::default(),
        || {},
    );
}

fn requests_reach_the_box_after_each_step(content: impl Fn(u32, &FocusRequester) + 'static) {
    let (mut robot, requester, step) = screen(content);
    for next in 1..4 {
        step.set(next);
        robot.wait_for_idle();
        assert_eq!(requester.request_focus(), Ok(()), "after step {next}");
        let focused = robot.shell_mut().app_context().enter(active_focus_target);
        assert_eq!(focused, requester.node_id(), "after step {next}");
    }
}

#[test]
fn a_request_reaches_content_that_composed_anew_under_another_key() {
    requests_reach_the_box_after_each_step(|step, requester| {
        key(step, || focusable(Modifier::empty(), requester));
    });
}

#[test]
fn a_request_reaches_a_node_whose_modifiers_changed() {
    requests_reach_the_box_after_each_step(|step, requester| {
        let before = if step % 2 == 0 {
            Modifier::empty()
        } else {
            Modifier::empty().padding(3.0).clip_to_bounds()
        };
        focusable(before, requester);
    });
}

#[test]
fn a_requester_whose_content_left_reaches_nothing() {
    let (mut robot, requester, step) = screen(|step, requester| {
        if step < 2 {
            key(step, || focusable(Modifier::empty(), requester));
        }
    });
    step.set(1);
    robot.wait_for_idle();
    step.set(2);
    robot.wait_for_idle();
    assert_eq!(
        requester.request_focus(),
        Err(FocusRequestError::NotAttached)
    );
    assert_eq!(requester.node_id(), None);
}

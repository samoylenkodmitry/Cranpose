// The handle of a selection glides after its text edge on the clock of the
// frames. So the screen rests as many frames after the last move on a fast
// machine as on a busy one.

use cranpose_app_shell::PointerSource;
use cranpose_core::remember;
use cranpose_testing::create_headless_robot_test;
use cranpose_ui::{BasicTextField, Modifier, TextFieldState, TextStyle};
use cranpose_ui_graphics::Size;

use crate::support_text_field::find_end_selection_handle;

const FIELD_TOP: f32 = 100.0;
const LINE: f32 = FIELD_TOP + 10.0;
const STEP_NANOS: u64 = 16_000_000;
// The menu of the selection fades in within two of these long frames. The glide
// takes some more, because it moves 50 ms at most in a frame.
const FRAME_NANOS: u64 = 200_000_000;
const FRAMES_TO_REST: usize = 6;

#[test]
fn the_screen_rests_soon_after_a_touch_selection_drag() {
    let mut robot = create_headless_robot_test(320, 260, || {
        let state = remember(|| TextFieldState::new("one two three four")).with(|state| *state);
        BasicTextField(
            state,
            Modifier::empty()
                .offset(0.0, FIELD_TOP)
                .size(Size::new(300.0, 100.0)),
            TextStyle::default(),
        );
    });
    robot.wait_for_idle();
    robot.shell_mut().set_pointer_source(PointerSource::Touch);
    robot.mouse_move(5.0, LINE);
    robot.mouse_down();
    robot.mouse_up();
    robot.advance_time(STEP_NANOS);
    robot.mouse_down();
    robot.mouse_up();
    robot.wait_for_motion();

    let before_end = robot
        .shell_mut()
        .ime_editor_state()
        .expect("double-tap focuses field")
        .selection_end;
    let end_handle = find_end_selection_handle(&mut robot, FIELD_TOP - 4.0)
        .expect("touch double-tap raises an end selection handle");
    let start_x = end_handle.x + end_handle.width * 0.5;
    let handle_y = end_handle.y + end_handle.height * 0.5;
    robot.mouse_move(start_x, handle_y);
    robot.mouse_down();
    // Seven 8 px steps keep the trailing handle within its glide window so the
    // release exercises the post-drag spring rather than landing on a snap step.
    for step in 1..=7u8 {
        robot.mouse_move(start_x + 8.0 * f32::from(step), handle_y);
        robot.advance_time(STEP_NANOS);
    }
    robot.mouse_up();
    let after_end = robot
        .shell_mut()
        .ime_editor_state()
        .expect("field stays focused after handle drag")
        .selection_end;
    assert!(
        after_end > before_end,
        "dragging the end handle must extend selection ({before_end} -> {after_end})"
    );
    robot.advance_time(STEP_NANOS);
    assert!(robot.shell_mut().needs_redraw(), "the handle glides");

    let moving = (0..200)
        .take_while(|_| {
            robot.advance_time(FRAME_NANOS);
            robot.shell_mut().needs_redraw()
        })
        .count();
    assert!(
        moving <= FRAMES_TO_REST,
        "the screen still draws {moving} frames after the release"
    );
}

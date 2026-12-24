// The handle of a selection glides after its text edge on the clock of the
// frames. So the screen rests as many frames after the last move on a fast
// machine as on a busy one.

use cranpose_app_shell::PointerSource;
use cranpose_core::remember;
use cranpose_testing::create_headless_robot_test;
use cranpose_ui::{BasicTextField, Modifier, TextFieldState, TextStyle};
use cranpose_ui_graphics::Size;

const LINE: f32 = 10.0;
const STEP_NANOS: u64 = 16_000_000;
// The menu of the selection fades in within two of these long frames. The glide
// takes some more, because it moves 50 ms at most in a frame.
const FRAME_NANOS: u64 = 200_000_000;
const FRAMES_TO_REST: usize = 6;

#[test]
fn the_screen_rests_soon_after_a_mouse_selects() {
    let mut robot = create_headless_robot_test(320, 240, || {
        let state = remember(|| TextFieldState::new("one two three four")).with(|state| *state);
        BasicTextField(
            state,
            Modifier::empty().size(Size::new(300.0, 100.0)),
            TextStyle::default(),
        );
    });
    robot.wait_for_idle();
    robot.shell_mut().set_pointer_source(PointerSource::Mouse);
    robot.mouse_move(5.0, LINE);
    robot.mouse_down();
    for step in 1..=8u8 {
        robot.mouse_move(5.0 + 10.0 * f32::from(step), LINE);
        robot.advance_time(STEP_NANOS);
    }
    robot.mouse_up();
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

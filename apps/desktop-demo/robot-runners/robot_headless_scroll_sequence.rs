use cranpose_testing::find_text_in_semantics_exact;
use cranpose_ui::{
    composable, Column, ColumnSpec, Modifier, Row, RowSpec, Text, TextStyle,
};

use crate::{robot_exit, robot_launch};

const STEPS: u8 = 5;
const WHEEL: f32 = -30.0;
const COLUMN_WIDTH: f32 = 200.0;
const TEST_TIMEOUT_SECS: u64 = 60;

// Two equal lists: a sequence scrolls the left one, single steps the right.
pub(crate) fn main() {
    env_logger::init();
    println!("=== Robot Headless Scroll Sequence Test ===");

    robot_launch::launch("Robot Headless Scroll Sequence", 400, 300)
        .with_test_driver(|robot| {
            robot_exit::arm_timeout(TEST_TIMEOUT_SECS);
            let _ = robot.wait_for_idle();
            let row_at = |list: &str| {
                let _ = robot.wait_for_idle();
                find_text_in_semantics_exact(&robot, &row_name(list, 8))
                    .unwrap_or_else(|| robot_exit::fail(&robot, "a row is missing"))
                    .1
            };
            let start = row_at("left");
            let _ = robot.move_to(0.5 * COLUMN_WIDTH, 100.0);
            if let Err(error) =
                robot.mouse_scroll_sequence_and_wait_for_frames(0.0, WHEEL, u32::from(STEPS))
            {
                robot_exit::fail(&robot, &format!("the sequence failed: {error}"));
            }
            let _ = robot.move_to(1.5 * COLUMN_WIDTH, 100.0);
            for _ in 0..STEPS {
                if let Err(error) = robot.mouse_scroll_and_wait_for_frame(0.0, WHEEL) {
                    robot_exit::fail(&robot, &format!("a step failed: {error}"));
                }
            }
            let (left, right) = (row_at("left"), row_at("right"));
            println!("a row at {start} moved to {left} by the sequence, to {right} by steps");
            if (start - right + WHEEL * f32::from(STEPS)).abs() > 0.5 {
                robot_exit::fail(&robot, "the single steps did not scroll their full way");
            }
            if (left - right).abs() > 0.5 {
                robot_exit::fail(&robot, "the sequence stopped short of the single steps");
            }
            println!("PASS");
            let _ = robot.exit();
        })
        .run(|| {
            Row(Modifier::empty().fill_max_size(), RowSpec::default(), || {
                List("left");
                List("right");
            });
        });
}

fn row_name(list: &str, row: usize) -> String {
    format!("{list} row {row}")
}

#[composable]
fn List(name: &'static str) {
    let scroll = cranpose::rememberScrollState!(0.0);
    Column(
        Modifier::empty()
            .width(COLUMN_WIDTH)
            .fill_max_height()
            .vertical_scroll(scroll, false),
        ColumnSpec::default(),
        move || {
            for row in 0..30 {
                Text(
                    row_name(name, row),
                    Modifier::empty().height(40.0),
                    TextStyle::default(),
                );
            }
        },
    );
}

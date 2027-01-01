// A quick swipe over a lazy list scrolls it. A swipe back lets it go with a
// speed.

use std::time::Duration;

use cranpose_testing::visible_bounds_in_viewport;
use desktop_app::app;

use crate::{
    robot_exit, robot_launch,
    robot_page::{pass, press, see, see_no_more},
};

const SWIPE_STEPS: u16 = 5;
const STEP_MS: u32 = 10;
// In pixels a second.
const LEAST_SPEED: f32 = 50.0;

pub(crate) fn main() {
    env_logger::init();
    println!("=== Robot Fling Test ===");

    robot_launch::launch("Robot Fling Test", 800, 600)
        .with_test_driver(|robot| {
            robot_exit::arm_timeout(50);
            press(&robot, "Lazy List");
            see(&robot, "FirstIndex: 0");
            let list = see(&robot, "LazyListViewport");
            let Some((x, y, width, height)) = visible_bounds_in_viewport(&robot, list, 12.0) else {
                robot_exit::fail(&robot, "the window does not show the list");
            };
            let low = (x + width * 0.5, y + height * 0.8);
            let high = (x + width * 0.5, y + height * 0.2);
            let swipe = |from, to| {
                if let Err(err) = robot.timed_swipe(from, to, SWIPE_STEPS, STEP_MS) {
                    robot_exit::fail(&robot, &format!("swipe over the list: {err}"));
                }
            };

            swipe(low, high);
            see_no_more(&robot, "FirstIndex: 0");

            if let Err(err) = robot.reset_last_fling_velocity() {
                robot_exit::fail(&robot, &format!("forget the speed of the last fling: {err}"));
            }
            swipe(high, low);
            std::thread::sleep(Duration::from_millis(300));
            match robot.last_fling_velocity() {
                Ok(speed) if speed.abs() > LEAST_SPEED => {
                    println!("  ✓ the list flew at {speed:.0} px/s");
                }
                speed => robot_exit::fail(&robot, &format!("the list flew at {speed:?}")),
            }
            pass(&robot, "a swipe scrolls the list and flings it");
        })
        .run(|| app::combined_app_with_initial_tab(Some(app::DemoTab::Counter)));
}

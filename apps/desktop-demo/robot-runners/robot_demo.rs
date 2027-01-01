// A walk over three pages of the demo: the counter follows its button, and each
// tab opens its page.

use desktop_app::app;

use crate::{
    robot_exit, robot_launch,
    robot_page::{pass, press, see, see_no_more},
};

pub(crate) fn main() {
    env_logger::init();
    println!("=== Robot Demo ===");

    robot_launch::launch("Robot Demo", 800, 600)
        .with_test_driver(|robot| {
            robot_exit::arm_timeout(50);
            see(&robot, "Counter: 0");
            for presses in 1..=5 {
                press(&robot, "Increment");
                see(&robot, &format!("Counter: {presses}"));
            }
            press(&robot, "Async Runtime");
            see(&robot, "Async Runtime Demo");
            press(&robot, "Modifiers Showcase");
            see(&robot, "Select Showcase");
            see_no_more(&robot, "Async Runtime Demo");
            press(&robot, "Counter App");
            press(&robot, "Increment");
            see_no_more(&robot, "Select Showcase");
            pass(&robot, "the counter counts and the tabs open their pages");
        })
        .run(|| app::combined_app_with_initial_tab(Some(app::DemoTab::Counter)));
}

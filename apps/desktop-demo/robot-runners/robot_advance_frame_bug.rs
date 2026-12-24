// The button of the page "Dynamic Modifiers" moves its box on by one frame.

use desktop_app::app;

use crate::{
    robot_exit, robot_launch,
    robot_page::{pass, press, see},
};

pub(crate) fn main() {
    env_logger::init();
    println!("=== Robot Advance Frame Bug Test ===");

    robot_launch::launch("Robot Advance Frame Bug Test", 900, 700)
        .with_test_driver(|robot| {
            robot_exit::arm_timeout(50);
            press(&robot, "Modifiers Showcase");
            press(&robot, "Dynamic Modifiers");
            see(&robot, "Frame: 0, X: 0.0");
            press(&robot, "Advance Frame");
            see(&robot, "Frame: 1, X: 10.0");
            pass(&robot, "the box moves on by one frame");
        })
        .run(|| app::combined_app_with_initial_tab(Some(app::DemoTab::Counter)));
}

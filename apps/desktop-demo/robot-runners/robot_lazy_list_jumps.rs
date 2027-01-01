// The lazy list page: its buttons change the count of the items and jump
// through the list. The rows and the index that the page shows follow at once.

use crate::{
    robot_exit, robot_launch,
    robot_page::{center, pass, press, see, see_no_more},
};

pub(crate) fn main() {
    env_logger::init();
    println!("=== Robot Lazy List Jumps ===");

    robot_launch::launch("Robot Lazy List Jumps", 1200, 800)
        .with_test_driver(|robot| {
            robot_exit::arm_timeout(50);
            press(&robot, "Lazy List");
            see(&robot, "Virtualized list with 100 items");
            see(&robot, "FirstIndex: 0");
            let (x, y) = center(see(&robot, "LazyListViewport"));
            if let Err(err) = robot.drag(x, y + 60.0, x, y - 60.0) {
                robot_exit::fail(&robot, &format!("drag the list: {err}"));
            }
            see_no_more(&robot, "FirstIndex: 0");

            press(&robot, "Set usize::MAX");
            see(&robot, "Virtualized list with 10000 items");
            see(&robot, "FirstIndex: 0");
            see(&robot, "Item #0");

            press(&robot, "Jump to Middle");
            see(&robot, "FirstIndex: 5000");
            see(&robot, "Item #5000");
            see_no_more(&robot, "Item #0");

            press(&robot, "⏬ End");
            see(&robot, "Item #9999");
            see_no_more(&robot, "Item #5000");

            press(&robot, "⏫ Start");
            see(&robot, "FirstIndex: 0");
            see(&robot, "Item #0");
            see_no_more(&robot, "Item #9999");
            pass(&robot, "the lazy list jumps to its middle, its end and its start");
        })
        .run(robot_launch::counter_demo);
}

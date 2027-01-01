// A scroll through a list composes few of its items anew, because an item that
// enters takes the slots of one that left. Every item that composes starts one
// effect.

use crate::{
    robot_exit, robot_launch,
    robot_page::{drag_by, item_counts, pass, ItemCounts},
};

use cranpose::Robot;

const LIST_MIDDLE: (f32, f32) = (450.0, 400.0);
// The items composed anew that a scroll by so many drags may cost.
const SCROLLS: [(usize, usize); 2] = [(5, 100), (10, 200)];
// A list between two rows shows one or two items more than one at rest.
const PARTLY_SHOWN: usize = 2;

fn checked_counts(robot: &Robot) -> ItemCounts {
    let _ = robot.wait_for_idle();
    let counts = item_counts(robot, "Lifecycle totals:");
    if counts.composes != counts.effects {
        robot_exit::fail(robot, "an item composed without its effect");
    }
    counts
}

fn check_alive(robot: &Robot, start: &ItemCounts, now: &ItemCounts) {
    let (alive, most) = (now.alive(), start.alive() + PARTLY_SHOWN);
    if alive == 0 || alive > most {
        robot_exit::fail(robot, &format!("{alive} items are alive, and {most} fit at most"));
    }
}

pub(crate) fn main() {
    env_logger::init();
    println!("=== Content-Type Reuse Test ===");

    robot_launch::launch("Content-Type Reuse Test", 900, 700)
        .with_test_driver(|robot| {
            robot_exit::arm_timeout(50);
            let start = checked_counts(&robot);
            if start.disposes != 0 {
                robot_exit::fail(&robot, "the first screen disposed an item");
            }
            for (drags, most) in SCROLLS {
                let before = checked_counts(&robot);
                for _ in 0..drags {
                    drag_by(&robot, LIST_MIDDLE, -300.0);
                }
                let after = checked_counts(&robot);
                let composed = after.composes - before.composes;
                println!("{drags} drags composed {composed} items anew");
                if composed == 0 || composed >= most {
                    robot_exit::fail(
                        &robot,
                        &format!("{drags} drags composed {composed} items, not 1 to {most}"),
                    );
                }
                check_alive(&robot, &start, &after);
            }
            for _ in 0..10 {
                drag_by(&robot, LIST_MIDDLE, 250.0);
            }
            check_alive(&robot, &start, &checked_counts(&robot));
            pass(&robot, "a scroll takes the slots of the items that left");
        })
        .run(desktop_app::app::lazy_list::lazy_list_example);
}

// robot-class: parallel. It prints times and rates and asserts none.

use std::time::Duration;

use cranpose::AppLauncher;
use cranpose_testing::{find_button, find_button_in_semantics, find_in_semantics, find_text};
use desktop_app::fonts::DEMO_FONTS;

fn wait_for_condition(
    _robot: &cranpose::Robot,
    description: &str,
    timeout_ms: u64,
    predicate: impl Fn() -> bool,
) {
    let attempts = (timeout_ms / 100).max(1);
    for _ in 0..attempts {
        if predicate() {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("timed out waiting for {description}");
}

pub(crate) fn main() {
    AppLauncher::new()
        .with_title("Robot: Modifier Render Test")
        .with_size(1200, 900)
        .with_fonts(DEMO_FONTS)
        .with_headless(true)
        .with_fps_counter(true)
        .with_test_driver(|robot| {
            std::thread::sleep(Duration::from_millis(500));
            wait_for_condition(&robot, "initial tab bar", 5_000, || {
                find_button_in_semantics(&robot, "Modifiers Showcase").is_some()
            });
            println!("✓ App launched");

            if let Some((x, y, w, h)) = find_button_in_semantics(&robot, "Modifiers Showcase") {
                let cx = x + w / 2.0;
                let cy = y + h / 2.0;
                robot.click(cx, cy).expect("click modifiers tab");
                wait_for_condition(&robot, "modifier showcase menu", 5_000, || {
                    find_in_semantics(&robot, |elem| find_button(elem, "Positioned Boxes"))
                        .is_some()
                });
                println!("✓ Clicked Modifiers Showcase tab at ({cx:.1}, {cy:.1})");
            } else {
                println!("✗ FAIL: Could not find Modifiers Showcase tab");
                robot.exit().expect("exit");
                return;
            }

            std::thread::sleep(Duration::from_millis(200));

            if let Some((x, y, w, h)) =
                find_in_semantics(&robot, |elem| find_button(elem, "Positioned Boxes"))
            {
                let cx = x + w / 2.0;
                let cy = y + h / 2.0;
                println!("  Found 'Positioned Boxes' at ({cx:.1}, {cy:.1})");

                robot.click(cx, cy).expect("click Positioned Boxes");
                wait_for_condition(&robot, "positioned boxes content", 5_000, || {
                    find_in_semantics(&robot, |elem| find_text(elem, "Layer")).is_some()
                        || find_in_semantics(&robot, |elem| find_text(elem, "Box")).is_some()
                });
                println!("✓ Clicked Positioned Boxes");
            } else {
                println!("✗ FAIL: Could not find Positioned Boxes button");
                robot.exit().expect("exit");
                return;
            }

            std::thread::sleep(Duration::from_millis(500));
            wait_for_condition(&robot, "positioned boxes semantics", 5_000, || {
                find_in_semantics(&robot, |elem| find_text(elem, "Layer")).is_some()
                    || find_in_semantics(&robot, |elem| find_text(elem, "Box")).is_some()
            });

            let has_layer = find_in_semantics(&robot, |elem| find_text(elem, "Layer"));
            let has_box = find_in_semantics(&robot, |elem| find_text(elem, "Box"));

            if has_layer.is_some() || has_box.is_some() {
                println!("  ✓ PASS: Content found after clicking Positioned Boxes");
                println!("✓ ALL TESTS PASSED");
            } else {
                println!("  ✗ FAIL: No content visible after clicking Positioned Boxes!");
                println!("         Expected to find 'Layer' or 'Box' text");
                println!("         This is the recomposition regression!");
            }

            if let Some((x, y, w, h)) =
                find_in_semantics(&robot, |elem| find_button(elem, "Dynamic Modifiers"))
            {
                let cx = x + w / 2.0;
                let cy = y + h / 2.0;
                robot.click(cx, cy).expect("click Dynamic Modifiers");
                wait_for_condition(&robot, "dynamic modifiers content", 5_000, || {
                    find_in_semantics(&robot, |elem| find_text(elem, "Move")).is_some()
                        && find_in_semantics(&robot, |elem| find_button(elem, "Advance Frame"))
                            .is_some()
                });
                println!("✓ Clicked Dynamic Modifiers");
            } else {
                println!("✗ FAIL: Could not find Dynamic Modifiers button");
                robot.exit().expect("exit");
                return;
            }

            std::thread::sleep(Duration::from_millis(300));
            wait_for_condition(&robot, "dynamic modifiers move label", 5_000, || {
                find_in_semantics(&robot, |elem| find_text(elem, "Move")).is_some()
            });

            let before_move = find_in_semantics(&robot, |elem| find_text(elem, "Move"));
            let Some((before_x, _, before_w, _)) = before_move else {
                println!("✗ FAIL: Could not find 'Move' label before frame advance");
                robot.exit().expect("exit");
                return;
            };
            let before_center_x = before_x + before_w / 2.0;

            if let Some((x, y, w, h)) =
                find_in_semantics(&robot, |elem| find_button(elem, "Advance Frame"))
            {
                let cx = x + w / 2.0;
                let cy = y + h / 2.0;
                robot.click(cx, cy).expect("click Advance Frame");
                std::thread::sleep(Duration::from_millis(300));
            } else {
                println!("✗ FAIL: Could not find Advance Frame button");
                robot.exit().expect("exit");
                return;
            }

            std::thread::sleep(Duration::from_millis(300));
            wait_for_condition(&robot, "dynamic modifiers moved label", 5_000, || {
                find_in_semantics(&robot, |elem| find_text(elem, "Move")).is_some()
            });

            let after_move = find_in_semantics(&robot, |elem| find_text(elem, "Move"));
            let Some((after_x, _, after_w, _)) = after_move else {
                println!("✗ FAIL: Could not find 'Move' label after frame advance");
                robot.exit().expect("exit");
                return;
            };
            let after_center_x = after_x + after_w / 2.0;

            let delta = (after_center_x - before_center_x).abs();
            if delta < 4.0 {
                println!("✗ FAIL: Dynamic Modifiers did not update position (Δx={delta:.1})");
            } else {
                println!("✓ Dynamic Modifiers updated position (Δx={delta:.1})");
            }

            robot.exit().expect("exit");
        })
        .run(crate::robot_launch::counter_demo);
}

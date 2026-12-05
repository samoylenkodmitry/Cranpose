// The desktop reports its displays: at least one, each with an id of its
// own, an area and a scale.

use cranpose_ui::{Modifier, Text, TextStyle};

use crate::{robot_exit, robot_launch};

const SCREENS: &str = "screens";

fn describe(screens: &[cranpose_services::Screen]) -> String {
    screens
        .iter()
        .map(|screen| {
            format!(
                "{} {} {} {} {} {}",
                screen.id.get(),
                screen.x,
                screen.y,
                screen.width,
                screen.height,
                screen.scale
            )
        })
        .collect::<Vec<_>>()
        .join(";")
}

pub(crate) fn main() {
    env_logger::init();
    robot_launch::launch("Screens", 400, 200)
        .with_headless(false)
        .with_robot_app_hook(|name, _| match name.as_str() {
            SCREENS => Ok(Some(describe(&cranpose_services::screens()))),
            _ => Err(format!("no app hook {name:?}")),
        })
        .with_test_driver(|robot| {
            robot_exit::arm_timeout(60);
            if let Err(error) = robot.wait_for_idle() {
                robot_exit::fail(&robot, &format!("the app never settled: {error}"));
            }
            let listed = match robot.invoke_app_hook(SCREENS, "") {
                Ok(Some(listed)) => listed,
                other => robot_exit::fail(&robot, &format!("no screen list: {other:?}")),
            };
            println!("screens: {listed}");
            let mut ids = Vec::new();
            for screen in listed.split(';').filter(|line| !line.is_empty()) {
                let mut fields = screen.split(' ');
                let id: Option<u64> = fields.next().and_then(|field| field.parse().ok());
                let numbers: Vec<f32> = fields.filter_map(|field| field.parse().ok()).collect();
                let (Some(id), &[_x, _y, width, height, scale]) = (id, numbers.as_slice()) else {
                    robot_exit::fail(&robot, &format!("a screen reads {screen:?}"));
                };
                if !(width > 0.0 && height > 0.0 && scale > 0.0) {
                    robot_exit::fail(&robot, &format!("a screen has no area: {screen:?}"));
                }
                if ids.contains(&id) {
                    robot_exit::fail(&robot, &format!("two screens share the id {id}"));
                }
                ids.push(id);
            }
            if ids.is_empty() {
                robot_exit::fail(&robot, "the desktop reports no screen");
            }
            println!("PASS: the desktop reports {} screen(s)", ids.len());
            let _ = robot.exit();
        })
        .run(|| {
            Text("screens", Modifier::empty(), TextStyle::default());
        });
}

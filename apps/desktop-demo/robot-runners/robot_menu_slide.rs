// A finger that rests on a tile opens its context menu, slides onto an item of
// the open menu and runs the item by its lift, all in one press.

use std::{
    process::ExitCode,
    sync::{
        atomic::{AtomicBool, AtomicU32, Ordering},
        Arc,
    },
    time::Duration,
};

use cranpose::{
    widgets::{Box as CBox, BoxSpec},
    AppLauncher, Modifier, Rect, Size,
};
use cranpose_liquid::prelude::*;
use cranpose_testing::find_text_in_semantics;
use cranpose_ui::Text;

use crate::robot_exit;

const WINDOW: (u32, u32) = (460, 460);
const TILE: Rect = Rect {
    x: 40.0,
    y: 60.0,
    width: 120.0,
    height: 80.0,
};
const ITEM: &str = "Grid";

static FAILED: AtomicBool = AtomicBool::new(false);

pub(crate) fn main() -> ExitCode {
    let _ = env_logger::try_init();
    let runs = Arc::new(AtomicU32::new(0));
    let ran = Arc::clone(&runs);

    AppLauncher::new()
        .with_title("Menu Slide Contract")
        .with_size(WINDOW.0, WINDOW.1)
        .with_fonts(desktop_app::fonts::DEMO_FONTS)
        .with_headless(std::env::var("CRANPOSE_HEADLESS").as_deref() != Ok("0"))
        .with_test_driver(move |robot| {
            let fail = |message: &str| robot_exit::fail_and_await_shutdown(&robot, &FAILED, message);
            std::thread::sleep(Duration::from_millis(700));
            let _ = robot.wait_for_idle();

            let from = (TILE.x + TILE.width * 0.5, TILE.y + TILE.height * 0.5);
            robot.touch_down(from.0, from.1).expect("press down");
            std::thread::sleep(Duration::from_millis(1_000));
            let Some(item) = find_text_in_semantics(&robot, ITEM) else {
                fail("the menu did not open under the held finger")
            };
            let to = (item.0 + item.2 * 0.5, item.1 + item.3 * 0.5);
            for step in 1..=6_u8 {
                let part = f32::from(step) / 6.0;
                robot
                    .touch_move(
                        from.0 + (to.0 - from.0) * part,
                        from.1 + (to.1 - from.1) * part,
                    )
                    .expect("slide onto the item");
                std::thread::sleep(Duration::from_millis(30));
            }
            if runs.load(Ordering::SeqCst) != 0 {
                fail("the slide ran the item before the lift");
            }
            robot.touch_up(to.0, to.1).expect("lift on the item");
            std::thread::sleep(Duration::from_millis(700));
            let _ = robot.wait_for_idle();
            if runs.load(Ordering::SeqCst) != 1 {
                fail("the lift on the item did not run it once");
            }
            if find_text_in_semantics(&robot, ITEM).is_some() {
                fail("the menu is still open after the lift");
            }

            println!("PASS: menu slide contract");
            robot.exit().expect("exit");
        })
        .try_run(move || {
            let ran = Arc::clone(&ran);
            LiquidTheme(LiquidThemeSpec::system(SchemeMode::Dark), move || {
                screen(&ran);
            });
        })
        .expect("launch menu slide runner");

    robot_exit::exit_code(&FAILED)
}

fn screen(ran: &Arc<AtomicU32>) {
    let ran = Arc::clone(ran);
    CBox(
        Modifier::empty()
            .size(Size::new(WINDOW.0 as f32, WINDOW.1 as f32))
            .background(liquid_colors().background),
        BoxSpec::default(),
        move || {
            let ran = Arc::clone(&ran);
            LiquidContextMenu(
                Modifier::empty()
                    .offset(TILE.x, TILE.y)
                    .size(Size::new(TILE.width, TILE.height)),
                LiquidShape::RoundedRect(16.0),
                "Photo options",
                move |scope| {
                    scope.item(LiquidMenuItem::new("List"), || {});
                    let ran = Arc::clone(&ran);
                    scope.item(LiquidMenuItem::new(ITEM), move || {
                        ran.fetch_add(1, Ordering::SeqCst);
                    });
                },
                || {
                    Text("Photo", Modifier::empty(), liquid_typography().body);
                },
            );
        },
    );
}

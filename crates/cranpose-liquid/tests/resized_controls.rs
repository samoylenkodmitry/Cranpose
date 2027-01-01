use std::{cell::Cell, rc::Rc};

use cranpose_liquid::prelude::*;
use cranpose_macros::composable;
use cranpose_testing::create_headless_robot_test;
use cranpose_ui::Modifier;

use crate::reader::{Robot, middle, slide, tap_node};

const LABELS: [&str; 3] = ["Library", "Scan", "Settings"];

#[composable]
fn Segments(selected: usize, on_select: impl Fn(usize) + 'static) {
    LiquidSegmentedControl(
        Modifier::empty().fill_max_width(),
        selected,
        on_select,
        |scope| {
            for label in LABELS {
                scope.segment(label);
            }
        },
    );
}

#[composable]
fn Tabs(selected: usize, on_select: impl Fn(usize) + 'static) {
    LiquidTabBar(
        Modifier::empty(),
        LiquidTabBarSpec::default(),
        selected,
        on_select,
        |tabs| {
            for label in LABELS {
                tabs.tab(icons::STAR, label);
            }
        },
    );
}

// `control` with its first cell chosen, in a window that grew after its first frame.
fn grown(tabs: bool) -> (Robot, Rc<Cell<usize>>) {
    let picked = Rc::new(Cell::new(0));
    let pick = Rc::clone(&picked);
    let mut robot = create_headless_robot_test(140, 200, move || {
        let pick = Rc::clone(&pick);
        LiquidTheme(LiquidThemeSpec::system(SchemeMode::Light), move || {
            let pick = Rc::clone(&pick);
            if tabs {
                Tabs(0, move |index| pick.set(index));
            } else {
                Segments(0, move |index| pick.set(index));
            }
        });
    });
    robot.shell_mut().set_semantics_enabled(true);
    robot.wait_for_idle();
    robot.set_viewport(400, 200);
    robot.wait_for_motion();
    (robot, picked)
}

#[test]
fn a_tap_picks_the_segment_under_it_after_the_window_grew() {
    let (mut robot, picked) = grown(false);
    tap_node(&mut robot, "Scan");
    assert_eq!(picked.get(), 1);
}

#[test]
fn a_drag_picks_the_tab_under_it_after_the_window_grew() {
    let (mut robot, picked) = grown(true);
    let (from, to) = (middle(&mut robot, "Library"), middle(&mut robot, "Scan"));
    robot.mouse_move(from.x, from.y);
    robot.mouse_down();
    slide(&mut robot, from, to);
    robot.mouse_up();
    assert_eq!(picked.get(), 1);
}

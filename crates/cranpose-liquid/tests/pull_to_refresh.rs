//! `LiquidPullToRefreshBox` through the headless robot: a pull past the
//! threshold refreshes once while the finger is down, a short pull does not, a
//! pull leaves the list at its top, the list and the wheel move as native's do,
//! a refreshing list rests 60 points down, and a screen reader refreshes through
//! the box's named action.

use std::{cell::Cell, rc::Rc};

use cranpose_core::MutableState;
use cranpose_liquid::prelude::*;
use cranpose_testing::{RobotTestRule, TestRenderer, create_headless_robot_test};
use cranpose_ui::{
    Box, BoxSpec, Column, ColumnSpec, Modifier, Point, ScrollState, Size, Text, TextStyle,
    execute_draw_commands,
};
use cranpose_ui_graphics::{Brush, DrawPrimitive};

use crate::reader::{FRAME_NANOS, Robot, boxes, layers_over, slide};

struct Screen {
    robot: RobotTestRule<TestRenderer>,
    refreshes: Rc<Cell<u32>>,
    scroll: ScrollState,
}

fn screen() -> Screen {
    let refreshes = Rc::new(Cell::new(0));
    let counted = Rc::clone(&refreshes);
    let captured: Rc<std::cell::RefCell<Option<ScrollState>>> = Rc::default();
    let installed = Rc::clone(&captured);
    let robot = create_headless_robot_test(240, 874, move || {
        let counted = Rc::clone(&counted);
        let installed = Rc::clone(&installed);
        LiquidTheme(LiquidThemeSpec::default(), move || {
            let scroll = cranpose_ui::rememberScrollState!(0.0);
            *installed.borrow_mut() = Some(scroll);
            let counted = Rc::clone(&counted);
            LiquidPullToRefreshBox(
                Modifier::empty().fill_max_size(),
                false,
                "Refresh",
                move || counted.set(counted.get() + 1),
                move || {
                    Column(
                        Modifier::empty()
                            .fill_max_size()
                            .vertical_scroll(scroll, false),
                        ColumnSpec::default(),
                        || {
                            for _ in 0..30 {
                                Box(
                                    Modifier::empty().size(Size::new(240.0, 40.0)),
                                    BoxSpec::default(),
                                    || {},
                                );
                            }
                        },
                    );
                },
            );
        });
    });
    let scroll = (*captured.borrow()).expect("the list is composed");
    Screen {
        robot,
        refreshes,
        scroll,
    }
}

#[test]
fn a_pull_past_the_threshold_refreshes_once() {
    let mut screen = screen();
    screen.robot.drag(120.0, 80.0, 120.0, 480.0);
    assert_eq!(screen.refreshes.get(), 1);
    assert_eq!(screen.scroll.value(), 0.0, "the list stays at its top");
}

#[test]
fn a_short_pull_does_not_refresh() {
    let mut screen = screen();
    screen.robot.drag(120.0, 80.0, 120.0, 320.0);
    assert_eq!(screen.refreshes.get(), 0);
}

#[test]
fn a_scrolled_list_scrolls_back_before_it_pulls() {
    let mut screen = screen();
    screen.robot.drag(120.0, 300.0, 120.0, 100.0);
    let scrolled = screen.scroll.value();
    assert!(scrolled > 100.0, "the list scrolled down: {scrolled}");
    screen.robot.drag(120.0, 100.0, 120.0, 180.0);
    assert_eq!(screen.refreshes.get(), 0, "the drag scrolled the list back");
    assert!(screen.scroll.value() < scrolled);
}

#[test]
fn a_screen_reader_refreshes_through_the_named_action() {
    let mut screen = screen();
    screen.robot.shell_mut().set_semantics_enabled(true);
    screen.robot.wait_for_idle();
    crate::reader::custom_action(&mut screen.robot, "Refresh").invoke();
    screen.robot.wait_for_idle();
    assert_eq!(screen.refreshes.get(), 1);
}

// A list of 40 point rows, refreshing, whose first two rows log their taps.
fn refreshing_list() -> (Robot, crate::reader::Log) {
    crate::reader::liquid_screen(|log| {
        let record = Rc::clone(log);
        let scroll = cranpose_ui::rememberScrollState!(0.0);
        LiquidPullToRefreshBox(
            Modifier::empty().fill_max_size(),
            true,
            "Refresh",
            || {},
            move || {
                let record = Rc::clone(&record);
                Column(
                    Modifier::empty()
                        .fill_max_size()
                        .vertical_scroll(scroll, false),
                    ColumnSpec::default(),
                    move || {
                        for row in ["row 0", "row 1", "row 2", "row 3"] {
                            let record = Rc::clone(&record);
                            Box(
                                Modifier::empty()
                                    .size(Size::new(400.0, 40.0))
                                    .clickable(move |_| record.borrow_mut().push(row)),
                                BoxSpec::default(),
                                || {},
                            );
                        }
                    },
                );
            },
        );
    })
}

// Half a second of frames: the spinner turns for as long as the list
// refreshes, so the screen never idles.
fn frames(robot: &mut Robot, count: u32) {
    for _ in 0..count {
        robot.advance_time(FRAME_NANOS);
    }
}

fn tap_turning(robot: &mut Robot, x: f32, y: f32) {
    robot.mouse_move(x, y);
    robot.mouse_down();
    robot.mouse_up();
    frames(robot, 30);
}

#[test]
fn a_refreshing_list_rests_60_points_down() {
    let (mut robot, log) = refreshing_list();
    frames(&mut robot, 30);
    tap_turning(&mut robot, 200.0, 20.0);
    tap_turning(&mut robot, 200.0, 70.0);
    assert_eq!(
        *log.borrow(),
        ["row 0"],
        "the gap above the list takes no tap, and the first row sits at 60 to 100"
    );
}

const START: Point = Point::new(200.0, 80.0);

struct PulledList {
    robot: Robot,
    refreshing: MutableState<bool>,
    // Where the finger is, in points below `START`.
    finger: f32,
}

// A list 874 points high that refreshes until the test ends it, with the finger
// down at `START`.
fn pulled_list() -> PulledList {
    let slot: Rc<Cell<Option<MutableState<bool>>>> = Rc::default();
    let captured = Rc::clone(&slot);
    let mut robot = create_headless_robot_test(400, 874, move || {
        let captured = Rc::clone(&captured);
        LiquidTheme(LiquidThemeSpec::system(SchemeMode::Light), move || {
            let refreshing = cranpose_core::rememberMutableStateOf(|| false);
            captured.set(Some(refreshing));
            let scroll = cranpose_ui::rememberScrollState!(0.0);
            LiquidPullToRefreshBox(
                Modifier::empty().fill_max_size(),
                refreshing.get(),
                "Refresh",
                move || refreshing.set(true),
                move || {
                    Column(
                        Modifier::empty()
                            .fill_max_size()
                            .vertical_scroll(scroll, false),
                        ColumnSpec::default(),
                        || {
                            Text("Top row", Modifier::empty(), TextStyle::default());
                            Box(
                                Modifier::empty().size(Size::new(300.0, 1_000.0)),
                                BoxSpec::default(),
                                || {},
                            );
                        },
                    );
                },
            );
        });
    });
    robot.wait_for_idle();
    robot.mouse_move(START.x, START.y);
    robot.mouse_down();
    PulledList {
        robot,
        refreshing: slot.take().expect("the list is composed"),
        finger: 0.0,
    }
}

// A spoke of the wheel: its share of the light and its length.
struct Spoke {
    light: f32,
    length: f32,
}

impl PulledList {
    fn travel(&mut self) -> f32 {
        let row = layers_over(&mut self.robot, "Top row").expect("the row shows");
        row.to_window.map_point(Point::ZERO).y
    }

    fn move_finger_to(&mut self, finger: f32) {
        let at = |finger: f32| Point::new(START.x, START.y + finger);
        slide(&mut self.robot, at(self.finger), at(finger));
        self.finger = finger;
    }

    // Moves the finger down until the list stands at `travel`.
    fn pull_to(&mut self, travel: f32) {
        while self.travel() < travel {
            assert!(self.finger < 700.0, "the list stops at {}", self.travel());
            self.finger += 1.0;
            self.robot.mouse_move(START.x, START.y + self.finger);
            self.robot.advance_time(1_000_000);
        }
    }

    // The levels of the spokes that show, the top one first. A spoke that a pull
    // filled has 143.
    fn spokes(&mut self) -> Vec<Spoke> {
        boxes(&mut self.robot, |node| {
            let commands = node.node_data.modifier_slices().draw_commands();
            execute_draw_commands(commands, node.rect.size())
                .into_iter()
                .filter_map(|primitive| match primitive {
                    DrawPrimitive::Line {
                        brush: Brush::Solid(color),
                        start,
                        end,
                        ..
                    } => Some(Spoke {
                        light: color.a() * 255.0,
                        length: (end.x - start.x).hypot(end.y - start.y),
                    }),
                    _ => None,
                })
                .collect()
        })
    }

    fn lights(&mut self) -> Vec<f32> {
        self.spokes().iter().map(|spoke| spoke.light).collect()
    }
}

#[test]
fn a_pull_refreshes_while_the_finger_is_still_down() {
    let mut list = pulled_list();
    list.pull_to(172.0);
    assert!(!list.refreshing.get());
    list.pull_to(176.0);
    assert!(list.refreshing.get());
    list.refreshing.set(false);
    list.pull_to(190.0);
    assert!(!list.refreshing.get(), "one drag refreshes once");
}

#[test]
fn a_list_follows_the_finger_for_60_points_and_then_stretches() {
    let mut list = pulled_list();
    list.move_finger_to(30.0);
    let slop = 30.0 - list.travel();
    list.move_finger_to(slop + 60.0);
    assert!((list.travel() - 60.0).abs() < 0.1);
    // Native: 238 points more take it to 174.
    list.move_finger_to(slop + 60.0 + 238.0);
    assert!((list.travel() - 174.0).abs() < 1.0);
}

// Native's levels at moments of one pull. Its travel is known to a third of a
// point.
#[test]
fn a_pull_lights_the_spokes_one_after_the_other() {
    let native = [
        (60.0, vec![29.0, 5.0]),
        (77.3, vec![50.0, 16.0]),
        (102.3, vec![85.0, 50.0, 16.0]),
        (128.0, vec![117.0, 95.0, 73.0, 52.0, 30.0, 9.0]),
        (
            151.7,
            vec![136.0, 129.0, 122.0, 115.0, 108.0, 101.0, 94.0, 87.0],
        ),
    ];
    let mut list = pulled_list();
    for (travel, levels) in native {
        list.pull_to(travel);
        let lights = list.lights();
        for (spoke, level) in levels.iter().enumerate() {
            let light = lights.get(spoke).copied().unwrap_or(0.0);
            assert!(
                (light - level).abs() < 7.5,
                "spoke {spoke} at {travel}: {light} against native's {level}"
            );
        }
    }
}

#[test]
fn a_released_list_loses_a_seventh_of_its_way_each_frame() {
    let mut list = pulled_list();
    list.pull_to(140.0);
    let from = list.travel();
    list.robot.mouse_up();
    // The first frame starts the motion.
    frames(&mut list.robot, 2);
    let first = list.travel();
    frames(&mut list.robot, 6);
    let share = (list.travel() / first).powf(1.0 / 6.0);
    assert!((share - 0.857).abs() < 0.01, "{share} a frame");
    assert!(first < from);
    frames(&mut list.robot, 60);
    assert!(list.travel() < 0.5, "a short pull goes back to the top");
}

#[test]
fn a_refresh_fades_the_full_wheel_into_a_turning_one_and_shrinks_it_at_the_end() {
    let mut list = pulled_list();
    list.pull_to(175.0);
    list.robot.mouse_up();
    frames(&mut list.robot, 38);
    let mut lights = list.lights();
    lights.sort_by(f32::total_cmp);
    // Native, 0.61 s after the start.
    assert!((lights[7] - 109.0).abs() < 4.0, "{lights:?}");
    assert!((lights[0] - 69.0).abs() < 4.0, "{lights:?}");
    frames(&mut list.robot, 90);
    assert!((list.travel() - 60.0).abs() < 0.5);
    let length = list.spokes()[0].length;
    list.refreshing.set(false);
    frames(&mut list.robot, 2);
    list.robot.advance_time(150_000_000);
    let travel = list.travel();
    assert!((travel - 30.0).abs() < 3.0, "halfway at {travel}");
    let shrunk = list.spokes()[0].length / length;
    assert!(
        (shrunk - travel / 60.0).abs() < 0.01,
        "{shrunk} of the size"
    );
    list.robot.advance_time(170_000_000);
    assert_eq!(list.travel(), 0.0);
    assert!(list.spokes().is_empty());
}

// Native's levels 0.8 s after the app started a refresh. All spokes began in
// opaque black.
#[test]
fn a_refresh_of_the_app_starts_with_the_full_wheel() {
    let mut list = pulled_list();
    list.refreshing.set(true);
    frames(&mut list.robot, 19);
    let lights = list.lights();
    assert_eq!(lights.len(), 8);
    assert!(lights.iter().all(|light| *light > 200.0), "{lights:?}");
    frames(&mut list.robot, 31);
    let mut lights = list.lights();
    lights.sort_by(f32::total_cmp);
    assert!((lights[7] - 195.0).abs() < 6.0, "{lights:?}");
    assert!((lights[0] - 121.0).abs() < 6.0, "{lights:?}");
}

#[test]
fn a_refresh_of_the_app_after_a_pull_starts_with_the_full_wheel() {
    let mut list = pulled_list();
    list.pull_to(175.0);
    list.robot.mouse_up();
    frames(&mut list.robot, 60);
    list.refreshing.set(false);
    frames(&mut list.robot, 60);
    assert!(list.spokes().is_empty());
    list.refreshing.set(true);
    frames(&mut list.robot, 19);
    let lights = list.lights();
    assert_eq!(lights.len(), 8);
    assert!(lights.iter().all(|light| *light > 200.0), "{lights:?}");
}

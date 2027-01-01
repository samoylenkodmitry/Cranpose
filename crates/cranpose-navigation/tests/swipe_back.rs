mod support;

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use cranpose_animation::{Easing, tween};
use cranpose_core::MutableState;
use cranpose_navigation::{
    NavController, NavHostWithTransitions, NavTransitions, SwipeBackArea, rememberNavController,
};
use cranpose_services::PredictiveBackHandler;
use cranpose_testing::{RobotTestRule, TestRenderer, create_headless_robot_test};
use cranpose_ui::{
    Box, BoxSpec, LazyItems, LazyListScope, LazyRow, LazyRowSpec, Modifier, Size,
    rememberLazyListState, widgets::DialogSpec,
};
use support::{Probe, Screen, settle_robot};

const WIDTH: f32 = 300.0;
const ROW: f32 = 40.0;
const DETAIL: Screen = Screen::Detail(1);
const FRAME_NANOS: u64 = 16_666_667;

fn slow_swipe(robot: &mut RobotTestRule<TestRenderer>, from: (f32, f32), to: f32, lift: bool) {
    robot.mouse_move(from.0, from.1);
    robot.mouse_down();
    const STEPS: u8 = 20;
    for step in 1..=STEPS {
        robot.advance_time(4 * FRAME_NANOS);
        let way = f32::from(step) / f32::from(STEPS);
        robot.mouse_move(from.0 + (to - from.0) * way, from.1);
    }
    // A finger that rests before it lifts is no flick.
    for _ in 0..12 {
        robot.advance_time(FRAME_NANOS);
        robot.mouse_move(to, from.1);
    }
    if lift {
        robot.mouse_up();
        settle_robot(robot);
    }
}

struct Screens {
    robot: RobotTestRule<TestRenderer>,
    probe: Probe,
    nav: Rc<Cell<Option<NavController<Screen>>>>,
    // Turns on a back handler inside the detail screen.
    inner_takes: Rc<Cell<Option<MutableState<bool>>>>,
    inner_backs: Rc<RefCell<i32>>,
}

// Two screens under one area. Each has a row at its top that scrolls sideways.
fn screens() -> Screens {
    let probe = Probe::default();
    let nav = Rc::new(Cell::new(None));
    let inner_takes = Rc::new(Cell::new(None));
    let inner_backs = Rc::new(RefCell::new(0));
    let (captured, shown, switch, backs) = (
        Rc::clone(&nav),
        probe.clone(),
        Rc::clone(&inner_takes),
        Rc::clone(&inner_backs),
    );
    let robot = create_headless_robot_test(300, 400, move || {
        let controller = rememberNavController(Screen::Home);
        captured.set(Some(controller));
        let takes = cranpose_core::rememberMutableStateOf(|| false);
        switch.set(Some(takes));
        let (probe, backs) = (shown.clone(), Rc::clone(&backs));
        SwipeBackArea(Modifier::empty().fill_max_size(), move || {
            let (probe, backs) = (probe.clone(), Rc::clone(&backs));
            NavHostWithTransitions(
                controller,
                NavTransitions::slide(tween(200, Easing::FastOutSlowInEasing)),
                |_| None::<DialogSpec>,
                move |screen| {
                    probe.screen(screen);
                    if screen == DETAIL {
                        let backs = Rc::clone(&backs);
                        PredictiveBackHandler(
                            takes.get(),
                            |_| {},
                            move || *backs.borrow_mut() += 1,
                        );
                    }
                    let tag = if screen == DETAIL { "detail" } else { "home" };
                    Box(
                        Modifier::empty().fill_max_size().test_tag(tag),
                        BoxSpec::default(),
                        || {
                            LazyRow(
                                Modifier::empty().fill_max_width().height(ROW),
                                rememberLazyListState(),
                                LazyRowSpec::default(),
                                |scope| {
                                    scope.items(LazyItems::new(10), |_| {
                                        Box(
                                            Modifier::empty().size(Size::new(100.0, ROW)),
                                            BoxSpec::default(),
                                            || {},
                                        );
                                    });
                                },
                            );
                        },
                    );
                },
            );
        });
    });
    Screens {
        robot,
        probe,
        nav,
        inner_takes,
        inner_backs,
    }
}

// One test per binary: back requests and gestures are process-wide.
#[test]
fn a_drag_over_any_part_of_a_screen_goes_back() {
    let Screens {
        mut robot,
        probe,
        nav,
        inner_takes,
        inner_backs,
    } = screens();
    settle_robot(&mut robot);
    let nav = nav.get().expect("the host composed its controller");

    slow_swipe(&mut robot, (40.0, 200.0), 260.0, true);
    assert_eq!(nav.back_stack(), [Screen::Home], "nothing lies beneath");

    nav.navigate(DETAIL);
    settle_robot(&mut robot);
    slow_swipe(&mut robot, (150.0, 200.0), 200.0, true);
    assert_eq!(
        nav.back_stack(),
        [Screen::Home, DETAIL],
        "a short drag comes back"
    );
    slow_swipe(&mut robot, (260.0, 200.0), 40.0, true);
    assert_eq!(
        nav.back_stack(),
        [Screen::Home, DETAIL],
        "a drag to the left does nothing"
    );

    slow_swipe(&mut robot, (100.0, 200.0), 220.0, false);
    let left = |robot: &mut RobotTestRule<TestRenderer>, tag: &str| {
        robot
            .find_by_tag(tag)
            .bounds()
            .map(|bounds| bounds.x)
            .expect("the screen is in the composition")
    };
    let (home, detail) = (left(&mut robot, "home"), left(&mut robot, "detail"));
    assert!(
        (80.0..=120.0).contains(&detail) && (detail - home - WIDTH).abs() < 1.0,
        "the screens move side by side under the finger: {home} and {detail}"
    );
    robot.mouse_up();
    settle_robot(&mut robot);
    assert_eq!(nav.back_stack(), [Screen::Home], "a long drag goes back");
    assert_eq!(probe.live(), [Screen::Home]);
    assert!(left(&mut robot, "home").abs() < 0.5);

    nav.navigate(DETAIL);
    settle_robot(&mut robot);
    robot.drag(120.0, 200.0, 180.0, 200.0);
    settle_robot(&mut robot);
    assert_eq!(nav.back_stack(), [Screen::Home], "a flick goes back");

    nav.navigate(DETAIL);
    settle_robot(&mut robot);
    slow_swipe(&mut robot, (250.0, 20.0), 50.0, true);
    slow_swipe(&mut robot, (50.0, 20.0), 200.0, true);
    assert_eq!(
        nav.back_stack(),
        [Screen::Home, DETAIL],
        "a row that can scroll back keeps the drag"
    );
    slow_swipe(&mut robot, (50.0, 20.0), 250.0, true);
    assert_eq!(
        nav.back_stack(),
        [Screen::Home],
        "a row at its start leaves the drag to the screen"
    );

    nav.navigate(DETAIL);
    inner_takes.get().expect("the switch").set(true);
    settle_robot(&mut robot);
    slow_swipe(&mut robot, (50.0, 200.0), 250.0, true);
    assert_eq!(*inner_backs.borrow(), 1, "the innermost handler goes back");
    assert_eq!(nav.back_stack(), [Screen::Home, DETAIL]);
}

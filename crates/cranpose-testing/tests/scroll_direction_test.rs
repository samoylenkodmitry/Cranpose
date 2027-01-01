// A scroll container rests at its start, which is the right edge for a row of a
// right-to-left layout and the far edge for a reversed container. From there its
// content follows the finger, the wheel and the focus, as in Compose.

use cranpose_app_shell::WheelScroll;
use cranpose_core::remember;
use cranpose_testing::{RobotTestRule, TestRenderer, create_headless_robot_test};
use cranpose_ui::{
    Box, BoxSpec, Column, ColumnSpec, HorizontalPager, HorizontalScrollbar, IntrinsicSize, Key,
    KeyEvent, LayoutDirection, LazyItems, LazyListScope, LazyRow, LazyRowSpec, Modifier, PagerSpec,
    Point, ProvideLayoutDirection, Row, RowSpec, ScrollState, ScrollbarAdapter, Size,
    VerticalScrollbar, composable, rememberLazyListState, rememberPagerState,
    widgets::{FlowRow, FlowSpec},
};
use cranpose_ui_layout::Axis;

const SIDE: f32 = 300.0;
const WINDOW: u32 = 300;
const ITEMS: usize = 10;
const ITEM: f32 = 100.0;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Container {
    Row { reversed: bool },
    Column { reversed: bool },
    LazyRow { reversed: bool },
    Pager,
}

// Where a container rests and what of it shows there.
struct Rest {
    container: Container,
    direction: LayoutDirection,
    // The item at the edge the container starts from.
    item: usize,
    // Whether that is the right or the bottom edge.
    far: bool,
}

const fn rest(container: Container, direction: LayoutDirection, item: usize, far: bool) -> Rest {
    Rest {
        container,
        direction,
        item,
        far,
    }
}

const RESTS: [Rest; 12] = [
    rest(
        Container::Row { reversed: false },
        LayoutDirection::Ltr,
        0,
        false,
    ),
    rest(
        Container::Row { reversed: false },
        LayoutDirection::Rtl,
        0,
        true,
    ),
    rest(
        Container::Row { reversed: true },
        LayoutDirection::Ltr,
        9,
        true,
    ),
    rest(
        Container::Row { reversed: true },
        LayoutDirection::Rtl,
        9,
        false,
    ),
    rest(
        Container::Column { reversed: false },
        LayoutDirection::Rtl,
        0,
        false,
    ),
    rest(
        Container::Column { reversed: true },
        LayoutDirection::Ltr,
        9,
        true,
    ),
    rest(
        Container::LazyRow { reversed: false },
        LayoutDirection::Ltr,
        0,
        false,
    ),
    rest(
        Container::LazyRow { reversed: false },
        LayoutDirection::Rtl,
        0,
        true,
    ),
    rest(
        Container::LazyRow { reversed: true },
        LayoutDirection::Ltr,
        0,
        true,
    ),
    rest(
        Container::LazyRow { reversed: true },
        LayoutDirection::Rtl,
        0,
        false,
    ),
    rest(Container::Pager, LayoutDirection::Ltr, 0, false),
    rest(Container::Pager, LayoutDirection::Rtl, 0, true),
];

#[composable]
fn Item(index: usize) {
    Box(
        Modifier::empty()
            .size(Size::new(ITEM, ITEM))
            .focusable()
            .test_tag(format!("item {index}")),
        BoxSpec::default(),
        || {},
    );
}

// The bar is 10 points thick.
fn bar(state: impl Into<ScrollbarAdapter> + Clone + PartialEq + 'static, axis: Axis) {
    let bar = Modifier::empty();
    if axis.is_vertical() {
        VerticalScrollbar(bar.width(10.0).fill_max_height(), state);
    } else {
        HorizontalScrollbar(bar.height(10.0).fill_max_width(), state);
    }
}

#[composable]
fn Scroller(container: Container) {
    let size = Modifier::empty().size(Size::new(SIDE, SIDE));
    match container {
        Container::Row { reversed } => {
            let scroll = remember(|| ScrollState::new(0.0)).with(ScrollState::clone);
            Row(
                size.horizontal_scroll(scroll, reversed),
                RowSpec::default(),
                || (0..ITEMS).for_each(Item),
            );
            bar(scroll, Axis::Horizontal);
        }
        Container::Column { reversed } => {
            let scroll = remember(|| ScrollState::new(0.0)).with(ScrollState::clone);
            Column(
                size.vertical_scroll(scroll, reversed),
                ColumnSpec::default(),
                || (0..ITEMS).for_each(Item),
            );
            bar(scroll, Axis::Vertical);
        }
        Container::LazyRow { reversed } => {
            let list = rememberLazyListState();
            let spec = LazyRowSpec::default().reverse_layout(reversed);
            LazyRow(size, list, spec, |scope| {
                scope.items(LazyItems::new(ITEMS), Item);
            });
            bar(list, Axis::Horizontal);
        }
        Container::Pager => {
            HorizontalPager(
                size,
                rememberPagerState(0),
                PagerSpec::default(),
                ITEMS,
                Item,
            );
        }
    }
}

fn screen(container: Container, direction: LayoutDirection) -> RobotTestRule<TestRenderer> {
    let mut robot = create_headless_robot_test(WINDOW, WINDOW, move || {
        ProvideLayoutDirection(direction, || {
            Box(Modifier::empty(), BoxSpec::default(), move || {
                Scroller(container);
            });
        });
    });
    robot.wait_for_idle();
    robot
}

impl Rest {
    fn screen(&self) -> RobotTestRule<TestRenderer> {
        screen(self.container, self.direction)
    }

    fn is_vertical(&self) -> bool {
        matches!(self.container, Container::Column { .. })
    }

    // Where the item at the edge starts, along the scroll.
    fn start(&self, robot: &mut RobotTestRule<TestRenderer>) -> f32 {
        let bounds = robot
            .find_by_tag(&format!("item {}", self.item))
            .bounds()
            .unwrap_or_else(|| panic!("{self}: item {} is laid out", self.item));
        if self.is_vertical() {
            bounds.y
        } else {
            bounds.x
        }
    }

    // A step of `length` into the content.
    fn content_point(&self, length: f32) -> Point {
        let along = if self.far { length } else { -length };
        if self.is_vertical() {
            Point::new(0.0, along)
        } else {
            Point::new(along, 0.0)
        }
    }
}

impl std::fmt::Display for Rest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:?} {:?}", self.container, self.direction)
    }
}

const MIDDLE: Point = Point::new(SIDE * 0.5, SIDE * 0.5);

// The finger goes `by` from `start` and stays down.
fn drag(robot: &mut RobotTestRule<TestRenderer>, start: Point, by: Point) {
    robot.mouse_move(start.x, start.y);
    robot.mouse_down();
    for step in 1..=10 {
        let part = step as f32 / 10.0;
        robot.mouse_move(start.x + by.x * part, start.y + by.y * part);
    }
}

#[test]
fn a_container_rests_at_its_start() {
    for rest in RESTS {
        let mut robot = rest.screen();
        let edge = if rest.far { SIDE - ITEM } else { 0.0 };
        let at_rest = rest.start(&mut robot);
        assert!(
            (at_rest - edge).abs() < 0.5,
            "{rest}: {at_rest}, not {edge}"
        );
    }
}

#[test]
fn the_content_follows_the_finger() {
    for rest in RESTS {
        for length in [80.0, -80.0] {
            let mut robot = rest.screen();
            let before = rest.start(&mut robot);
            let by = rest.content_point(length);
            drag(&mut robot, MIDDLE, by);
            let moved = rest.start(&mut robot) - before;
            let finger = by.x + by.y;
            if length > 0.0 {
                assert!(
                    (moved - finger).abs() < 20.0,
                    "{rest}: the finger went {finger}, the content {moved}"
                );
            } else {
                assert!(
                    moved * finger >= 0.0 && moved.abs() < finger.abs(),
                    "{rest}: past the start the finger went {finger}, the content {moved}"
                );
            }
        }
    }
}

#[test]
fn the_content_follows_the_wheel() {
    for rest in RESTS {
        let mut robot = rest.screen();
        let before = rest.start(&mut robot);
        let by = rest.content_point(40.0);
        let wheel = WheelScroll::new(by, 100);
        assert!(
            robot
                .shell_mut()
                .wheel_scrolled_at(MIDDLE.x, MIDDLE.y, wheel),
            "{rest}: the container takes the wheel"
        );
        robot.mouse_move(MIDDLE.x, MIDDLE.y);
        let moved = rest.start(&mut robot) - before;
        assert!(
            moved * (by.x + by.y) > 0.0,
            "{rest}: {by:?} moved it {moved}"
        );
    }
}

#[test]
fn the_thumb_starts_at_the_start_of_the_content() {
    for rest in RESTS {
        if matches!(rest.container, Container::Pager) {
            continue;
        }
        let mut robot = rest.screen();
        let before = rest.start(&mut robot);
        // The thumb is 90 long: 300 of 1,000 points show.
        let along = if rest.far { SIDE - 45.0 } else { 45.0 };
        let (at, by) = if rest.is_vertical() {
            // The bar stands at the start edge of its box.
            let across = if rest.direction.is_rtl() {
                SIDE - 5.0
            } else {
                5.0
            };
            (Point::new(across, along), Point::new(0.0, 15.0))
        } else {
            (Point::new(along, 5.0), Point::new(15.0, 0.0))
        };
        let inward = if rest.far { -1.0 } else { 1.0 };
        drag(&mut robot, at, Point::new(by.x * inward, by.y * inward));
        let moved = rest.start(&mut robot) - before;
        assert!(
            (moved + 50.0 * inward).abs() < 1.0,
            "{rest}: the thumb went {}, the content {moved}",
            15.0 * inward
        );
    }
}

#[test]
fn a_mirrored_row_brings_the_focused_item_into_view() {
    for container in [
        Container::Row { reversed: false },
        Container::LazyRow { reversed: false },
    ] {
        let mut robot = screen(container, LayoutDirection::Rtl);
        for _ in 0..5 {
            robot
                .shell_mut()
                .on_key_event(&KeyEvent::key_down(Key::DirectionLeft, ""));
            robot.wait_for_motion();
        }
        let item = robot
            .find_by_tag("item 4")
            .bounds()
            .unwrap_or_else(|| panic!("{container:?}: item 4 is laid out"));
        assert!(item.x.abs() < 0.5, "{container:?}: item 4 at {}", item.x);
    }
}

// A container scrolls across, so its content is as tall as it is at its full
// width, however narrow the container.
#[test]
fn the_least_height_of_a_scrolled_row_is_that_of_its_full_width() {
    let mut robot = create_headless_robot_test(WINDOW, WINDOW, || {
        Box(
            Modifier::empty()
                .width(ITEM)
                .height_intrinsic(IntrinsicSize::Min)
                .test_tag("container"),
            BoxSpec::default(),
            || {
                let scroll = remember(|| ScrollState::new(0.0)).with(ScrollState::clone);
                Box(
                    Modifier::empty().horizontal_scroll(scroll, false),
                    BoxSpec::default(),
                    || {
                        FlowRow(Modifier::empty(), FlowSpec::default(), || {
                            (0..ITEMS).for_each(Item);
                        });
                    },
                );
            },
        );
    });
    robot.wait_for_idle();
    let container = robot.find_by_tag("container").bounds().expect("laid out");
    assert_eq!(container.height, ITEM);
}

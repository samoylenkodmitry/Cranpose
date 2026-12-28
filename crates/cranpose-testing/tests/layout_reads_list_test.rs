// A `Modifier::layout` that reads the layout of a lazy list lies where that
// layout puts it, on every frame of a scroll: the pass that lays out the
// scrolled list alone wakes the layouts that read the list and did not run.

use std::{cell::Cell, rc::Rc};

use cranpose_foundation::lazy::{LazyListScope, LazyListState, rememberLazyListState};
use cranpose_testing::{
    create_headless_robot_test,
    robot::{RobotTestRule, TestRenderer},
};
use cranpose_ui::{
    Box, BoxSpec, LayoutModifierMeasureResult, LazyRow, LazyRowSpec, Modifier, Size,
};

const TAB: f32 = 80.0;
const MARKED: usize = 2;

fn tab_left(list: LazyListState) -> Option<f32> {
    list.with_layout_info(|info| {
        let mut tabs = info.visible_items_info.iter();
        tabs.find(|tab| tab.index == MARKED).map(|tab| tab.offset)
    })
    .flatten()
}

// A row of tabs and, after it, a marker that its layout puts under one tab.
fn row_with_marker() -> (RobotTestRule<TestRenderer>, LazyListState, Rc<Cell<u32>>) {
    let list = Rc::new(Cell::new(None));
    let runs = Rc::new(Cell::new(0));
    let (made, counted) = (Rc::clone(&list), Rc::clone(&runs));
    let mut robot = create_headless_robot_test(300, 100, move || {
        let list = rememberLazyListState();
        made.set(Some(list));
        let counted = Rc::clone(&counted);
        Box(
            Modifier::empty().fill_max_size(),
            BoxSpec::default(),
            move || {
                LazyRow(
                    Modifier::empty().fill_max_width(),
                    list,
                    LazyRowSpec::default(),
                    |scope| {
                        for _ in 0..20 {
                            scope.item(|| {
                                Box(
                                    Modifier::empty().size(Size::new(TAB, 30.0)),
                                    BoxSpec::default(),
                                    || {},
                                );
                            });
                        }
                    },
                );
                let counted = Rc::clone(&counted);
                let under_tab = Modifier::empty().layout(move |_, marker, constraints| {
                    counted.set(counted.get() + 1);
                    let marker = marker.measure(constraints);
                    let left = tab_left(list).unwrap_or(-1.0);
                    LayoutModifierMeasureResult::new(
                        Size::new(marker.width(), marker.height()),
                        left,
                        0.0,
                    )
                });
                Box(under_tab, BoxSpec::default(), || {
                    Box(
                        Modifier::empty()
                            .size(Size::new(TAB, 4.0))
                            .test_tag("marker"),
                        BoxSpec::default(),
                        || {},
                    );
                });
            },
        );
    });
    robot.wait_for_idle();
    (robot, list.get().expect("composed list"), runs)
}

#[test]
fn a_layout_that_reads_a_list_follows_every_frame_of_its_scroll() {
    let (mut robot, list, _) = row_with_marker();
    let marker = |robot: &mut RobotTestRule<TestRenderer>| {
        let bounds = robot.find_by_tag("marker").bounds();
        bounds.expect("a marker").x
    };
    assert_eq!(marker(&mut robot), TAB * MARKED as f32);
    for frame in 1..=6 {
        list.dispatch_scroll_delta(-20.0);
        robot.advance_time(16_666_667);
        let tab = tab_left(list).expect("the tab is on screen");
        assert_eq!(tab, TAB * MARKED as f32 - 20.0 * frame as f32);
        assert_eq!(marker(&mut robot), tab, "in frame {frame}");
    }
}

#[test]
fn a_layout_that_reads_a_resting_list_runs_no_more() {
    let (mut robot, list, runs) = row_with_marker();
    list.dispatch_scroll_delta(-20.0);
    robot.wait_for_idle();
    let settled = runs.get();
    for _ in 0..5 {
        robot.advance_time(16_666_667);
    }
    assert_eq!(runs.get(), settled);
}

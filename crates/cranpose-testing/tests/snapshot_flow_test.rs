//! `snapshotFlow` emits what a layout wrote, as the index of a scrolled list.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use cranpose_coroflow::{CollectFlow, snapshotFlow};
use cranpose_foundation::lazy::{LazyItems, LazyListScope, LazyListState, rememberLazyListState};
use cranpose_testing::robot::create_headless_robot_test;
use cranpose_ui::{Box, BoxSpec, LazyColumn, LazyColumnSpec, Modifier};

const SIDE: u16 = 200;
const ROW: f32 = 20.0;

#[test]
fn a_snapshot_flow_emits_the_index_of_a_scrolled_list() {
    let state: Rc<Cell<Option<LazyListState>>> = Rc::default();
    let received: Rc<RefCell<Vec<usize>>> = Rc::default();
    let (held, emitted) = (Rc::clone(&state), Rc::clone(&received));
    let mut robot = create_headless_robot_test(SIDE.into(), SIDE.into(), move || {
        let side = f32::from(SIDE);
        let list = rememberLazyListState();
        held.set(Some(list));
        let emitted = Rc::clone(&emitted);
        CollectFlow(
            (),
            snapshotFlow(move || list.first_visible_item_index()),
            move |index| emitted.borrow_mut().push(index),
        );
        LazyColumn(
            Modifier::empty().size_points(side, side),
            list,
            LazyColumnSpec::default(),
            move |scope| {
                scope.items(LazyItems::new(50), move |_| {
                    Box(
                        Modifier::empty().size_points(side, ROW),
                        BoxSpec::default(),
                        || {},
                    );
                });
            },
        );
    });
    robot.wait_for_idle();
    assert_eq!(*received.borrow(), [0]);

    let list = state.get().expect("the content composed");
    let app = robot.shell_mut().app_context();
    app.enter(|| list.dispatch_scroll_delta(-2.5 * ROW));
    robot.wait_for_idle();
    // The write woke the flow's task, which a platform runs at the wake.
    robot.shell_mut().run_pending_tasks();
    assert_eq!(list.first_visible_item_index_non_reactive(), 2);
    assert_eq!(*received.borrow(), [0, 2]);
}

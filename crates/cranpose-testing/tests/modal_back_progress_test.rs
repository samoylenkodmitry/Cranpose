//! The back gesture of the platform moves the dialog on top, and a scroll in a
//! dialog leaves the page beneath alone.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use cranpose_testing::create_headless_robot_test;
use cranpose_ui::{
    Axis, Box, BoxSpec, ModalBackProgress, Modifier, NestedScroll, NestedScrollConnection,
    NestedScrollSource, Size, dispatch_modal_back_progress, rememberScrollableState,
    widgets::{Dialog, DialogSpec},
};

// Who followed a step of the gesture, and its progress.
type Steps = Vec<(&'static str, Option<f32>)>;

#[test]
fn the_dialog_on_top_follows_the_back_gesture() {
    let seen: Rc<RefCell<Steps>> = Rc::default();
    let inner = Rc::new(Cell::new(None));
    let (log, opened) = (Rc::clone(&seen), Rc::clone(&inner));
    let mut robot = create_headless_robot_test(200, 400, move || {
        let shows_inner = cranpose_core::rememberMutableStateOf(|| true);
        opened.set(Some(shows_inner));
        let follow = |name: &'static str| {
            let log = Rc::clone(&log);
            move |progress| log.borrow_mut().push((name, progress))
        };
        ModalBackProgress(follow("page"));
        let (outer, top) = (follow("outer"), follow("top"));
        Dialog(
            DialogSpec::default(),
            |_| {},
            move || {
                ModalBackProgress(outer.clone());
                if shows_inner.get() {
                    let top = top.clone();
                    Dialog(
                        DialogSpec::default(),
                        |_| {},
                        move || ModalBackProgress(top.clone()),
                    );
                }
            },
        );
    });
    robot.wait_for_idle();
    let context = Rc::clone(robot.shell_mut().app_context());
    context.enter(|| dispatch_modal_back_progress(Some(0.4)));
    assert_eq!(seen.take(), [("top", Some(0.4))]);

    inner.get().expect("the switch").set(false);
    robot.wait_for_idle();
    context.enter(|| dispatch_modal_back_progress(None));
    assert_eq!(seen.take(), [("outer", None)]);
}

#[derive(Default)]
struct Page(Cell<f32>);

impl NestedScrollConnection for Page {
    fn on_post_scroll(&self, _: Axis, _: f32, available: f32, _: NestedScrollSource) -> f32 {
        self.0.set(self.0.get() + available);
        0.0
    }
}

#[test]
fn a_scroll_in_a_dialog_leaves_the_page_beneath_alone() {
    let page = Rc::new(Page::default());
    let around = Rc::clone(&page);
    let mut robot = create_headless_robot_test(200, 400, move || {
        NestedScroll(Rc::<Page>::clone(&around), || {
            Dialog(
                DialogSpec::default(),
                |_| {},
                || {
                    let nothing = rememberScrollableState(|_| 0.0);
                    Box(
                        Modifier::empty()
                            .size(Size::new(200.0, 400.0))
                            .scrollable(Axis::Vertical, nothing),
                        BoxSpec::default(),
                        || {},
                    );
                },
            );
        });
    });
    robot.drag(100.0, 60.0, 100.0, 200.0);
    assert_eq!(page.0.get(), 0.0);
}

// A control that takes focus scrolls its page as far as it takes to show the
// control where its own layer and those round it draw it, not where layout put
// it.

use std::{cell::Cell, rc::Rc};

use cranpose_core::remember;
use cranpose_testing::{RobotTestRule, TestRenderer, create_headless_robot_test};
use cranpose_ui::{Box, BoxSpec, Column, ColumnSpec, FocusRequester, Modifier, ScrollState, Size};

const SCREEN: u32 = 400;
const ITEM: f32 = 100.0;
const ITEMS: usize = 20;

fn item(modifier: Modifier) {
    Box(
        modifier.size(Size::new(SCREEN as f32, ITEM)).focusable(),
        BoxSpec::default(),
        || {},
    );
}

struct Page {
    robot: RobotTestRule<TestRenderer>,
    scroll: ScrollState,
    control: FocusRequester,
}

impl Page {
    // A page of 20 items in a screen that shows 4. Its first one is drawn
    // `down` points under its place, by the scroll of the page.
    fn new(down: fn(f32) -> f32) -> Self {
        let control = FocusRequester::new();
        let seen = Rc::new(Cell::new(None));
        let mut robot = create_headless_robot_test(SCREEN, SCREEN, {
            let (control, seen) = (control.clone(), Rc::clone(&seen));
            move || {
                let scroll = remember(|| ScrollState::new(0.0)).with(|scroll| *scroll);
                seen.set(Some(scroll));
                let control = control.clone();
                Column(
                    Modifier::empty()
                        .fill_max_size()
                        .vertical_scroll(scroll, false),
                    ColumnSpec::default(),
                    move || {
                        item(
                            Modifier::empty()
                                .graphics_layer_block(move |layer| {
                                    layer.translation_y = down(scroll.value());
                                })
                                .focus_requester(&control),
                        );
                        (1..ITEMS).for_each(|_| item(Modifier::empty()));
                    },
                );
            }
        });
        robot.wait_for_idle();
        Self {
            robot,
            scroll: seen.get().expect("the page composed"),
            control,
        }
    }

    // Where the page stands after the control took focus with it at `start`.
    fn focus_from(mut self, start: f32) -> f32 {
        self.scroll.scroll_to(start);
        self.robot.wait_for_idle();
        self.control
            .request_focus()
            .expect("the control is composed");
        self.robot.wait_for_motion();
        self.scroll.value_non_reactive()
    }
}

#[test]
fn a_control_that_a_layer_holds_in_view_leaves_the_page_where_it_is() {
    assert_eq!(Page::new(|scroll| scroll).focus_from(700.0), 700.0);
}

#[test]
fn a_control_that_a_layer_moves_out_of_view_scrolls_into_it() {
    assert_eq!(
        Page::new(|_| 650.0).focus_from(0.0),
        650.0 + ITEM - SCREEN as f32,
        "its lower edge at the lower edge of the screen"
    );
}

#[test]
fn a_control_at_its_place_scrolls_into_view() {
    assert_eq!(Page::new(|_| 0.0).focus_from(700.0), 0.0);
}

// A selection handle shows only while its text edge is in sight. A
// container that scrolls the caret out of its clip, or a system bar that
// covers it, takes the handle off the window, so no handle hangs over
// other content or takes a press there. The handle comes back with the
// caret.

use std::{cell::Cell, rc::Rc};

use cranpose_app_shell::PointerSource;
use cranpose_core::{CompositionLocalProvider, remember};
use cranpose_testing::{RobotTestRule, TestRenderer, create_headless_robot_test};
use cranpose_ui::{
    BasicTextFieldOptions, BasicTextFieldWithOptions, Box, BoxSpec, Column, ColumnSpec, Modifier,
    ScrollState, TextFieldState, TextStyle, local_safe_area_insets,
    text::{AnnotatedString, measure_text},
};
use cranpose_ui_graphics::{EdgeInsets, Point, Rect, Size};

const WINDOW: (u32, u32) = (320, 320);
const FIELD_X: f32 = 10.0;
// Where the scrolling container starts in the window and how tall it is.
const CONTAINER_TOP: f32 = 120.0;
const CONTAINER_HEIGHT: f32 = 80.0;
// The room above the field inside the container's content.
const ROOM: f32 = 20.0;
// How far below the line's bottom the cursor handle's dot hangs.
const DOT_BELOW_LINE: f32 = 10.0;
const FRAME_NANOS: u64 = 16_666_667;

// A field inside a scrolling container that starts `CONTAINER_TOP` px down
// the window, focused by a tap at the start of its text, under a system bar
// `top_inset` px tall.
struct ClippedField {
    robot: RobotTestRule<TestRenderer>,
    scroll: ScrollState,
    field: Rc<Cell<Rect>>,
    line_height: f32,
}

impl ClippedField {
    fn focused(top_inset: f32) -> Self {
        let scroll = Rc::new(Cell::new(None::<ScrollState>));
        let field = Rc::new(Cell::new(Rect::from_size(Size::default())));
        let (scroll_slot, report) = (Rc::clone(&scroll), Rc::clone(&field));
        let mut robot = create_headless_robot_test(WINDOW.0, WINDOW.1, move || {
            let state = remember(|| TextFieldState::new("hello world")).with(|state| *state);
            let inner = remember(|| ScrollState::new(0.0)).with(|scroll| *scroll);
            scroll_slot.set(Some(inner));
            let report = Rc::clone(&report);
            CompositionLocalProvider(
                [local_safe_area_insets()
                    .provides(EdgeInsets::from_components(0.0, top_inset, 0.0, 0.0))],
                move || {
                    let report = Rc::clone(&report);
                    Column(
                        Modifier::empty().fill_max_size(),
                        ColumnSpec::default(),
                        move || {
                            Box(
                                Modifier::empty().fill_max_width().height(CONTAINER_TOP),
                                BoxSpec::default(),
                                || {},
                            );
                            let report = Rc::clone(&report);
                            Column(
                                Modifier::empty()
                                    .fill_max_width()
                                    .height(CONTAINER_HEIGHT)
                                    .vertical_scroll(inner, false),
                                ColumnSpec::default(),
                                move || {
                                    Box(
                                        Modifier::empty().fill_max_width().height(ROOM),
                                        BoxSpec::default(),
                                        || {},
                                    );
                                    BasicTextFieldWithOptions(
                                        state,
                                        Modifier::empty()
                                            .offset(FIELD_X, 0.0)
                                            .width(200.0)
                                            .report_window_rect(Rc::clone(&report)),
                                        BasicTextFieldOptions::default(),
                                    );
                                    Box(
                                        Modifier::empty().fill_max_width().height(400.0),
                                        BoxSpec::default(),
                                        || {},
                                    );
                                },
                            );
                        },
                    );
                },
            );
        });
        robot.wait_for_idle();
        let line_height = robot.shell_mut().app_context().enter(|| {
            measure_text(&AnnotatedString::from("hello world"), &TextStyle::default()).height
        });
        let field_top = field.get().y;
        robot.shell_mut().set_pointer_source(PointerSource::Touch);
        robot.mouse_move(FIELD_X + 1.0, field_top + 0.5 * line_height);
        robot.mouse_down();
        robot.mouse_up();
        robot.wait_for_motion();
        Self {
            robot,
            scroll: scroll.get().expect("the page composed"),
            field,
            line_height,
        }
    }

    // The target the scene takes presses on around the cursor handle's dot
    // under the caret at the start of the text, at the field's place now:
    // the topmost target narrower than the field there. None when no
    // handle is there.
    fn handle(&mut self) -> Option<Rect> {
        let field = self.field.get();
        let dot = Point::new(field.x, field.y + self.line_height + DOT_BELOW_LINE);
        self.robot
            .shell_mut()
            .scene()
            .hit_targets()
            .iter()
            .rev()
            .map(|target| target.rect)
            .find(|rect| rect.contains(dot.x, dot.y) && rect.width < field.width)
    }

    fn scroll_to(&mut self, offset: f32) {
        self.scroll.scroll_to(offset);
        self.robot.advance_time(FRAME_NANOS);
        self.robot.wait_for_idle();
    }
}

#[test]
fn a_container_that_scrolls_the_caret_out_of_its_clip_takes_the_cursor_handle_away() {
    let mut page = ClippedField::focused(0.0);
    assert!(
        page.handle().is_some(),
        "the tap shows the cursor handle under the caret"
    );

    page.scroll_to(ROOM + page.line_height + 4.0);
    let field = page.field.get();
    assert!(
        field.y + page.line_height < CONTAINER_TOP && field.y > 0.0,
        "the container scrolled the caret line above its top and kept it in the window: the \
         field is at {field:?}"
    );
    assert_eq!(
        page.handle(),
        None,
        "the cursor handle of a caret the container cut away hangs over the container's \
         content and takes presses there"
    );

    page.scroll_to(0.0);
    assert!(
        page.handle().is_some(),
        "the cursor handle comes back with the caret the container scrolled back into view"
    );
}

#[test]
fn a_caret_under_the_status_bar_shows_no_cursor_handle() {
    let mut page = ClippedField::focused(0.0);
    let line_bottom = page.field.get().y + page.line_height;
    let mut covered = ClippedField::focused(line_bottom + 1.0);
    assert!(
        page.handle().is_some(),
        "a caret below the status bar shows its cursor handle"
    );
    assert_eq!(
        covered.handle(),
        None,
        "a caret under the status bar shows a cursor handle the platform keeps the touches of"
    );
}

// A focused field's cursor handle moves in the frame that moves its field:
// a scroll, a relayout above the field or an offset its draw reads never
// draws the handle, or takes a press on it, where the field was a frame
// before (#2782).

use std::{cell::Cell, rc::Rc};

use cranpose_core::{MutableState, remember, rememberMutableStateOf};
use cranpose_testing::{RobotTestRule, TestRenderer, create_headless_robot_test};
use cranpose_ui::{
    BasicTextFieldOptions, BasicTextFieldWithOptions, Box, BoxSpec, Column, ColumnSpec, Modifier,
    ScrollState, TextFieldState, TextStyle,
    text::{AnnotatedString, measure_text},
};
use cranpose_ui_graphics::{Point, Rect, Size};

const WINDOW: (u32, u32) = (320, 240);
const FIELD_X: f32 = 10.0;
const FIELD_TOP: f32 = 60.0;
const FIELD_HEIGHT: f32 = 32.0;
// How far below the line's bottom the cursor handle's dot hangs.
const DOT_BELOW_LINE: f32 = 10.0;
// How far the field moves in the one frame the test watches.
const MOVE: f32 = 20.0;
const FRAME_NANOS: u64 = 16_666_667;
// Layout is placed on whole pixels.
const PIXEL: f32 = 1.0;

// A page that scrolls, with room above a field whose height `above` sets,
// and a field that its draw moves down by `shift`.
struct Page {
    robot: RobotTestRule<TestRenderer>,
    scroll: ScrollState,
    above: MutableState<f32>,
    shift: MutableState<f32>,
    field: Rc<Cell<Rect>>,
    line_height: f32,
}

impl Page {
    // The page with its field focused by a tap at the start of its text, so
    // the caret shows its handle.
    fn focused() -> Self {
        let scroll = Rc::new(Cell::new(None::<ScrollState>));
        let above = Rc::new(Cell::new(None::<MutableState<f32>>));
        let shift = Rc::new(Cell::new(None::<MutableState<f32>>));
        let field = Rc::new(Cell::new(Rect::from_size(Size::default())));
        let (scroll_slot, above_slot, shift_slot, report) = (
            Rc::clone(&scroll),
            Rc::clone(&above),
            Rc::clone(&shift),
            Rc::clone(&field),
        );
        let mut robot = create_headless_robot_test(WINDOW.0, WINDOW.1, move || {
            let state = remember(|| TextFieldState::new("hello world")).with(|state| *state);
            let page = remember(|| ScrollState::new(0.0)).with(|scroll| *scroll);
            let room = rememberMutableStateOf(|| FIELD_TOP);
            let drawn_down = rememberMutableStateOf(|| 0.0f32);
            scroll_slot.set(Some(page));
            above_slot.set(Some(room));
            shift_slot.set(Some(drawn_down));
            let report = Rc::clone(&report);
            Column(
                Modifier::empty()
                    .fill_max_size()
                    .vertical_scroll(page, false),
                ColumnSpec::default(),
                move || {
                    Box(
                        Modifier::empty().fill_max_width().height(room.get()),
                        BoxSpec::default(),
                        || {},
                    );
                    BasicTextFieldWithOptions(
                        state,
                        Modifier::empty()
                            .offset(FIELD_X, 0.0)
                            .offset_with(move || Point::new(0.0, drawn_down.get()))
                            .width(200.0)
                            .height(FIELD_HEIGHT)
                            .report_window_rect(Rc::clone(&report)),
                        BasicTextFieldOptions::default(),
                    );
                    Box(
                        Modifier::empty().fill_max_width().height(1000.0),
                        BoxSpec::default(),
                        || {},
                    );
                },
            );
        });
        robot.wait_for_idle();
        let line_height = robot.shell_mut().app_context().enter(|| {
            measure_text(&AnnotatedString::from("hello world"), &TextStyle::default()).height
        });
        robot.mouse_move(FIELD_X + 1.0, FIELD_TOP + 0.5 * line_height);
        robot.mouse_down();
        robot.mouse_up();
        robot.wait_for_motion();
        Self {
            robot,
            scroll: scroll.get().expect("the page composed"),
            above: above.get().expect("the page composed"),
            shift: shift.get().expect("the page composed"),
            field,
            line_height,
        }
    }

    // Where the scene draws the cursor handle under the caret at the start
    // of the text and takes presses on it, at the field's place now: the
    // topmost target narrower than the field around the handle's dot. None
    // when no handle is there.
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

    // Runs one frame after `change` and returns how far the field and its
    // cursor handle moved down in it.
    fn one_frame(&mut self, change: impl FnOnce(&Self)) -> (f32, f32) {
        let field_before = self.field.get().y;
        let handle_before = self.handle().expect("the tap shows the cursor handle").y;
        change(self);
        self.robot.advance_time(FRAME_NANOS);
        let field = self.field.get().y - field_before;
        let handle = self.handle().unwrap_or_else(|| {
            panic!(
                "the frame that moved the field {field} px drew no cursor handle under its caret"
            )
        });
        (field, handle.y - handle_before)
    }
}

fn assert_handle_moved_with_field(field: f32, handle: f32) {
    assert!(
        (field.abs() - MOVE).abs() <= PIXEL,
        "the field moves {MOVE} px in the frame, moved {field}"
    );
    assert!(
        (handle - field).abs() <= PIXEL,
        "the cursor handle moves with its field in the same frame: the field moved {field} px, \
         the handle {handle} px"
    );
}

#[test]
fn a_scroll_moves_the_cursor_handle_in_the_frame_it_moves_the_field() {
    let mut page = Page::focused();
    let (field, handle) = page.one_frame(|page| page.scroll.scroll_to(MOVE));
    assert_handle_moved_with_field(field, handle);
}

#[test]
fn an_offset_the_draw_reads_moves_the_cursor_handle_in_the_frame_it_moves_the_field() {
    let mut page = Page::focused();
    let (field, handle) = page.one_frame(|page| page.shift.set(MOVE));
    assert_handle_moved_with_field(field, handle);
}

#[test]
fn a_relayout_above_the_field_moves_its_cursor_handle_in_the_same_frame() {
    let mut page = Page::focused();
    let (field, handle) = page.one_frame(|page| page.above.set(FIELD_TOP + MOVE));
    assert_handle_moved_with_field(field, handle);
}

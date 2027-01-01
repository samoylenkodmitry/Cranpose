// The caret of the focused field shows above the on-screen keyboard, whatever
// scrolls round the field.

use std::{cell::Cell, rc::Rc};

use cranpose_core::{
    CompositionLocalProvider, MutableState, mutableStateOf, remember, rememberMutableStateOf,
};
use cranpose_foundation::{
    PointerSource,
    text::{TextFieldBuffer, TextRange},
};
use cranpose_testing::robot::{RobotTestRule, TestRenderer, create_headless_robot_test};
use cranpose_ui::{
    BasicTextField, EdgeInsets, FocusRequester, LazyColumn, LazyColumnSpec, LazyListScope,
    Modifier, ScrollState, Size, Spacer, TextFieldState, TextStyle, local_ime_insets,
    rememberLazyListState,
    widgets::{Box, BoxSpec, Column, ColumnSpec, PagerSpec, Row, RowSpec, VerticalPager},
};
use cranpose_ui_graphics::{GraphicsLayer, Rect, TransformOrigin};

const WINDOW: Size = Size {
    width: 320.0,
    height: 400.0,
};
const KEYBOARD: f32 = 200.0;
const TEXT: &str = "one two three four";

#[derive(Clone, Copy)]
struct Field {
    text: TextFieldState,
    keyboard: MutableState<f32>,
}

impl Field {
    fn show(self, modifier: Modifier) {
        BasicTextField(
            self.text,
            modifier.width(300.0).height(30.0),
            TextStyle::default(),
        );
    }
}

struct Page {
    robot: RobotTestRule<TestRenderer>,
    field: Field,
    focus: FocusRequester,
}

// A window with `content`, whose field takes the focus from the tests.
fn page(content: impl Fn(Field, Modifier) + 'static) -> Page {
    let slot: Rc<Cell<Option<Field>>> = Rc::default();
    let captured = Rc::clone(&slot);
    let focus = FocusRequester::new();
    let requester = focus.clone();
    let content = Rc::new(content);
    let mut robot = create_headless_robot_test(320, 400, move || {
        let field = Field {
            text: remember(|| TextFieldState::new(TEXT)).with(|state| *state),
            keyboard: remember(|| mutableStateOf(0.0_f32)).with(|state| *state),
        };
        captured.set(Some(field));
        let insets = EdgeInsets {
            bottom: field.keyboard.get(),
            ..EdgeInsets::default()
        };
        let (content, requester) = (Rc::clone(&content), requester.clone());
        CompositionLocalProvider([local_ime_insets().provides(insets)], move || {
            content(field, Modifier::empty().focus_requester(&requester));
        });
    });
    robot.wait_for_motion();
    let field = slot.get().expect("the page was composed");
    Page {
        robot,
        field,
        focus,
    }
}

impl Page {
    fn frames(&mut self, count: usize) {
        for _ in 0..count {
            self.robot.advance_time(16_000_000);
        }
    }

    fn focus(&mut self) {
        let focus = self.focus.clone();
        self.robot
            .shell_mut()
            .app_context()
            .enter(|| focus.request_focus())
            .expect("the field takes the focus");
        self.frames(4);
    }

    fn keyboard(&mut self, height: f32) {
        self.field.keyboard.set(height);
        self.frames(4);
    }

    fn edit(&mut self, edit: impl FnOnce(&mut TextFieldBuffer)) {
        let field = self.field.text;
        self.robot
            .shell_mut()
            .app_context()
            .enter(|| field.edit(edit));
        self.frames(4);
    }

    // The caret's line in the window.
    fn caret(&mut self) -> Rect {
        let at = self.field.text.selection().start;
        self.robot
            .shell_mut()
            .ime_caret_geometry()
            .expect("the field has the focus")
            .caret_rect(at)
    }

    #[track_caller]
    fn assert_caret_shows(&mut self, height: f32) {
        let caret = self.caret();
        assert!(
            caret.y >= 0.0 && caret.y + caret.height <= height,
            "the caret is at {caret:?} with {height} of the window in sight"
        );
    }
}

fn scrolling_column(scroll: ScrollState, content: impl Fn() + 'static) {
    Column(
        Modifier::empty()
            .size(WINDOW)
            .vertical_scroll(scroll, false),
        ColumnSpec::default(),
        content,
    );
}

#[test]
fn the_last_field_of_a_long_column_shows_above_the_keyboard() {
    let mut page = page(|field, focus| {
        let scroll = cranpose_ui::rememberScrollState!(0.0);
        scrolling_column(scroll, move || {
            Spacer(Modifier::empty().height(1000.0));
            field.show(focus.clone());
        });
    });
    page.focus();
    let resting = page.caret();
    page.assert_caret_shows(WINDOW.height);

    page.keyboard(KEYBOARD);
    page.assert_caret_shows(WINDOW.height - KEYBOARD);

    page.keyboard(0.0);
    let back = page.caret();
    assert!(
        (back.y - resting.y).abs() < 1.0,
        "the column ends where it ended before: {resting:?}, {back:?}"
    );
}

#[test]
fn a_page_that_fits_the_window_scrolls_its_field_above_the_keyboard() {
    let mut page = page(|field, focus| {
        let scroll = cranpose_ui::rememberScrollState!(0.0);
        scrolling_column(scroll, move || {
            Spacer(Modifier::empty().height(340.0));
            field.show(focus.clone());
        });
    });
    page.focus();
    page.keyboard(KEYBOARD);
    page.assert_caret_shows(WINDOW.height - KEYBOARD);
}

#[test]
fn the_field_of_the_last_row_of_a_list_shows_above_the_keyboard() {
    let mut page = page(|field, focus| {
        LazyColumn(
            Modifier::empty().size(WINDOW),
            rememberLazyListState(),
            LazyColumnSpec::new(),
            move |scope| {
                scope.items(6, |_| {
                    Spacer(Modifier::empty().height(60.0));
                });
                let focus = focus.clone();
                scope.items(1, move |_| field.show(focus.clone()));
            },
        );
    });
    page.focus();
    page.keyboard(KEYBOARD);
    page.assert_caret_shows(WINDOW.height - KEYBOARD);
    page.keyboard(0.0);
    let caret = page.caret();
    assert!(
        caret.y > 350.0,
        "the list ends at the window again: {caret:?}"
    );
}

#[test]
fn a_list_in_a_column_leaves_the_rest_of_the_way_to_the_column() {
    let mut page = page(|field, focus| {
        let scroll = cranpose_ui::rememberScrollState!(0.0);
        scrolling_column(scroll, move || {
            Spacer(Modifier::empty().height(500.0));
            let focus = focus.clone();
            LazyColumn(
                Modifier::empty().size(Size::new(320.0, 120.0)),
                rememberLazyListState(),
                LazyColumnSpec::new(),
                move |scope| {
                    scope.items(3, |_| {
                        Spacer(Modifier::empty().height(60.0));
                    });
                    let focus = focus.clone();
                    scope.items(1, move |_| field.show(focus.clone()));
                },
            );
        });
    });
    page.focus();
    page.keyboard(KEYBOARD);
    page.assert_caret_shows(WINDOW.height - KEYBOARD);
}

#[test]
fn a_page_above_a_bar_scrolls_no_further_than_the_keyboard_asks() {
    let mut page = page(|field, focus| {
        Column(
            Modifier::empty().size(WINDOW),
            ColumnSpec::default(),
            move || {
                let scroll = cranpose_ui::rememberScrollState!(0.0);
                let focus = focus.clone();
                Column(
                    Modifier::empty()
                        .size(Size::new(320.0, 340.0))
                        .vertical_scroll(scroll, false),
                    ColumnSpec::default(),
                    move || {
                        Spacer(Modifier::empty().height(300.0));
                        field.show(focus.clone());
                        Spacer(Modifier::empty().height(600.0));
                    },
                );
                Spacer(Modifier::empty().height(60.0));
            },
        );
    });
    page.focus();
    page.keyboard(KEYBOARD);
    let caret = page.caret();
    let below = WINDOW.height - KEYBOARD - (caret.y + caret.height);
    assert!((0.0..30.0).contains(&below), "{below} below the caret");
}

#[test]
fn a_caret_that_moves_scrolls_a_row() {
    let mut page = page(|field, focus| {
        let scroll = cranpose_ui::rememberScrollState!(0.0);
        Row(
            Modifier::empty()
                .size(Size::new(60.0, 40.0))
                .horizontal_scroll(scroll, false),
            RowSpec::default(),
            move || field.show(focus.clone()),
        );
    });
    page.focus();
    page.edit(TextFieldBuffer::place_cursor_at_start);
    let start = page.caret();
    assert!(start.x >= 0.0 && start.x < 60.0, "{start:?}");
    page.edit(TextFieldBuffer::place_cursor_at_end);
    let end = page.caret();
    assert!(end.x >= 0.0 && end.x <= 60.0, "{end:?}");
}

#[test]
fn the_end_of_a_selection_that_grows_scrolls_the_page() {
    let slot: Rc<Cell<Option<ScrollState>>> = Rc::default();
    let captured = Rc::clone(&slot);
    let mut page = page(move |field, focus| {
        let scroll = cranpose_ui::rememberScrollState!(0.0);
        captured.set(Some(scroll));
        scrolling_column(scroll, move || {
            BasicTextField(field.text, focus.clone().width(300.0), TextStyle::default());
        });
    });
    let text = ["line"; 60].join("\n");
    page.edit(|buffer| {
        buffer.clear();
        buffer.append(&text);
        buffer.place_cursor_at_start();
    });
    page.focus();
    let scroll = slot.get().expect("the page was composed");
    assert_eq!(scroll.value_non_reactive(), 0.0, "the first line shows");
    page.edit(|buffer| buffer.select(TextRange::new(0, text.len())));
    let end = scroll.value_non_reactive();
    assert!(end > 100.0, "the last line shows after {end}");
}

#[test]
fn a_field_that_a_finger_scrolls_away_stays_away() {
    let mut page = page(|field, focus| {
        let scroll = cranpose_ui::rememberScrollState!(0.0);
        scrolling_column(scroll, move || {
            Spacer(Modifier::empty().height(300.0));
            field.show(focus.clone());
            Spacer(Modifier::empty().height(600.0));
        });
    });
    page.focus();
    page.keyboard(KEYBOARD);
    page.assert_caret_shows(WINDOW.height - KEYBOARD);
    page.robot
        .shell_mut()
        .set_pointer_source(PointerSource::Touch);
    page.robot.mouse_move(10.0, 20.0);
    page.robot.mouse_down();
    for step in 1..=15_u8 {
        page.robot.mouse_move(10.0, 20.0 + 10.0 * f32::from(step));
        page.frames(1);
    }
    page.frames(10);
    page.robot.mouse_up();
    page.robot.wait_for_motion();
    let caret = page.caret();
    assert!(caret.y > WINDOW.height - KEYBOARD, "{caret:?}");
}

#[test]
fn a_page_of_a_pager_stays_when_the_keyboard_covers_its_field() {
    let mut page = page(|field, focus| {
        let pager = cranpose_ui::widgets::rememberPagerState(0);
        VerticalPager(
            Modifier::empty().size(WINDOW),
            pager,
            PagerSpec::default(),
            3,
            move |index| {
                let scroll = cranpose_ui::rememberScrollState!(0.0);
                let focus = focus.clone();
                scrolling_column(scroll, move || {
                    Spacer(Modifier::empty().height(340.0));
                    if index == 0 {
                        field.show(focus.clone());
                    }
                });
            },
        );
    });
    page.focus();
    page.keyboard(KEYBOARD);
    page.assert_caret_shows(WINDOW.height - KEYBOARD);
}

#[test]
fn a_scaled_page_shows_its_field_above_the_keyboard() {
    let mut page = page(|field, focus| {
        Box(
            Modifier::empty()
                .size(WINDOW)
                .graphics_layer(|| GraphicsLayer {
                    scale_x: 0.8,
                    scale_y: 0.8,
                    transform_origin: TransformOrigin::CENTER,
                    ..GraphicsLayer::default()
                }),
            BoxSpec::default(),
            move || {
                let scroll = cranpose_ui::rememberScrollState!(0.0);
                let focus = focus.clone();
                scrolling_column(scroll, move || {
                    Spacer(Modifier::empty().height(900.0));
                    field.show(focus.clone());
                });
            },
        );
    });
    page.focus();
    page.keyboard(KEYBOARD);
    page.assert_caret_shows(WINDOW.height - KEYBOARD);
}

#[test]
fn a_page_that_scrolls_without_a_field_publishes_no_geometry() {
    let mut robot = create_headless_robot_test(320, 400, || {
        let height = rememberMutableStateOf(|| 1000.0_f32);
        let scroll = cranpose_ui::rememberScrollState!(0.0);
        scrolling_column(scroll, move || {
            Spacer(Modifier::empty().height(height.get()));
        });
    });
    robot.wait_for_motion();
    assert!(!cranpose_ui::window_geometry_sinks_in_use());
}

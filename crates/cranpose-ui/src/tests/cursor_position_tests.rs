use std::{
    hash::{Hash, Hasher},
    sync::Arc,
};

use cranpose_core::{DefaultScheduler, Runtime};
use cranpose_foundation::{
    BasicModifierNodeContext, ModifierNodeChain, modifier_element,
    text::{TextFieldLineLimits, TextFieldState, TextRange},
};

use crate::{
    modifier::collect_modifier_slices,
    text::{SpanStyle, TextStyle, TextUnit},
    text_field_modifier_node::{TextFieldElement, TextFieldModifierNode},
};

fn with_test_runtime<T>(f: impl FnOnce() -> T) -> T {
    let _runtime = Runtime::new(Arc::new(DefaultScheduler));
    f()
}

fn record(
    command: &crate::DrawCommand,
    size: crate::modifier::Size,
) -> Vec<cranpose_ui_graphics::DrawPrimitive> {
    use cranpose_ui_graphics::DrawScope as _;
    let mut recording = cranpose_ui_graphics::CommandRecording::default();
    let mut scope = crate::draw::command_draw_scope(size, &mut recording);
    command.draw(&mut scope);
    scope.into_primitives()
}

fn focused_text_field_chain(state: TextFieldState, style: TextStyle) -> ModifierNodeChain {
    let mut chain = ModifierNodeChain::new();
    let mut context = BasicModifierNodeContext::new();
    let elements = vec![modifier_element(TextFieldElement::new(state, style))];
    chain.update_from_slice(&elements, &mut context);

    let mut node = chain
        .node_mut::<TextFieldModifierNode>(0)
        .expect("text field node exists");
    node.set_focused(true);
    drop(node);

    chain
}

fn element_hash(element: &TextFieldElement) -> u64 {
    let mut hasher = cranpose_core::hash::default::new();
    element.hash(&mut hasher);
    hasher.finish()
}

#[test]
fn text_field_element_hash_tracks_style_and_line_limits() {
    let _app_context = crate::render_state::app_context_test_scope();
    with_test_runtime(|| {
        let state = TextFieldState::new("same");
        let base = TextFieldElement::new(state, TextStyle::default());
        let styled = TextFieldElement::new(
            state,
            TextStyle::from_span_style(SpanStyle {
                font_size: TextUnit::Sp(18.0),
                ..SpanStyle::default()
            }),
        );
        let single_line = TextFieldElement::new(state, TextStyle::default())
            .with_line_limits(TextFieldLineLimits::SingleLine);

        assert_ne!(element_hash(&base), element_hash(&styled));
        assert_ne!(element_hash(&base), element_hash(&single_line));
    });
}

#[test]
fn text_field_semantics_expose_editable_selection_state() {
    let _app_context = crate::render_state::app_context_test_scope();
    with_test_runtime(|| {
        let state = TextFieldState::with_selection("Hello World", TextRange::new(1, 5));
        let chain = focused_text_field_chain(state, TextStyle::default());
        let semantics = chain
            .semantics_sources()
            .configuration()
            .expect("text field semantics");

        assert_eq!(
            semantics.content_description.as_deref(),
            Some("Hello World")
        );
        assert!(semantics.is_editable_text);
        assert_eq!(semantics.text_selection, Some(TextRange::new(1, 5)));
    });
}

#[test]
fn text_field_semantics_publish_line_limits_independently_of_content() {
    let _app_context = crate::render_state::app_context_test_scope();
    with_test_runtime(|| {
        for text in ["", "one line", "two\nlines"] {
            let single = focused_single_line_chain(TextFieldState::new(text), TextStyle::default());
            let multi = focused_text_field_chain(TextFieldState::new(text), TextStyle::default());
            assert!(
                !single
                    .semantics_sources()
                    .configuration()
                    .expect("single-line semantics")
                    .multiline
            );
            assert!(
                multi
                    .semantics_sources()
                    .configuration()
                    .expect("multiline semantics")
                    .multiline
            );
        }
    });
}

#[test]
fn cursor_draw_command_created_when_focused() {
    let _app_context = crate::render_state::app_context_test_scope();
    with_test_runtime(|| {
        let state = TextFieldState::new("Hello");
        let style = TextStyle::default();
        let chain = focused_text_field_chain(state, style);

        let slices = collect_modifier_slices(&chain);

        assert!(
            !slices.draw_commands().is_empty(),
            "Expected cursor draw command when text field is focused"
        );
    });
}

#[test]
fn cursor_x_position_matches_text_width() {
    let _app_context = crate::render_state::app_context_test_scope();
    with_test_runtime(|| {
        let state = TextFieldState::new("Hello");
        assert_eq!(state.selection().start, 5);

        let style = TextStyle::default();
        let chain = focused_text_field_chain(state, style);

        let slices = collect_modifier_slices(&chain);

        let size = crate::modifier::Size {
            width: 200.0,
            height: 40.0,
        };
        let draw_commands = slices.draw_commands();
        assert!(!draw_commands.is_empty());

        let primitives = draw_commands
            .iter()
            .find_map(|command| match command {
                crate::DrawCommand::Overlay(_) => Some(record(command, size)),
                _ => None,
            })
            .expect("Expected Overlay draw command for cursor");

        assert!(!primitives.is_empty(), "Expected cursor primitive");

        let cranpose_ui_graphics::DrawPrimitive::Rect {
            rect: cursor_rect, ..
        } = &primitives[0]
        else {
            panic!("Expected Rect primitive for cursor");
        };

        // Cranpose Test Mono advances 0.6 em: five characters at 14 px.
        let expected_x = 5.0 * 0.6 * 14.0;

        assert!(
            (cursor_rect.x - expected_x).abs() < 0.1,
            "Cursor x position {} should match text width {}",
            cursor_rect.x,
            expected_x
        );
    });
}

#[test]
fn cursor_at_start_for_empty_text() {
    let _app_context = crate::render_state::app_context_test_scope();
    with_test_runtime(|| {
        let state = TextFieldState::new("");
        let style = TextStyle::default();
        let chain = focused_text_field_chain(state, style);

        let slices = collect_modifier_slices(&chain);
        let size = crate::modifier::Size {
            width: 200.0,
            height: 40.0,
        };

        let primitives = slices
            .draw_commands()
            .iter()
            .find_map(|command| match command {
                crate::DrawCommand::Overlay(_) => Some(record(command, size)),
                _ => None,
            })
            .expect("Expected Overlay");

        let cranpose_ui_graphics::DrawPrimitive::Rect {
            rect: cursor_rect, ..
        } = &primitives[0]
        else {
            panic!("Expected Rect");
        };

        assert!(
            cursor_rect.x.abs() < 0.1,
            "Cursor x should be 0 for empty text, got {}",
            cursor_rect.x
        );
    });
}

#[test]
fn selection_draw_command_created_when_selected() {
    let _app_context = crate::render_state::app_context_test_scope();
    with_test_runtime(|| {
        let state = TextFieldState::with_selection("Hello World", TextRange::new(0, 5));
        let style = TextStyle::default();
        let chain = focused_text_field_chain(state, style.clone());

        let slices = collect_modifier_slices(&chain);

        let draw_commands = slices.draw_commands();
        assert!(
            !draw_commands.is_empty(),
            "Expected selection/cursor draw command"
        );

        let size = crate::modifier::Size {
            width: 200.0,
            height: 40.0,
        };

        let primitives = record(&draw_commands[0], size);

        assert!(!primitives.is_empty(), "Expected selection primitive");

        let expected_width =
            crate::text::measure_text(&crate::text::AnnotatedString::from("Hello"), &style).width;
        let selection_rect = primitives.iter().find_map(|primitive| {
            if let cranpose_ui_graphics::DrawPrimitive::Rect { rect, .. } = primitive
                && (rect.width - expected_width).abs() < 1.0
            {
                return Some(rect);
            }
            None
        });

        let selection_rect = selection_rect.expect("Expected selection rect for highlighted text");
        assert!(
            selection_rect.y.abs() < 0.1,
            "Selection y should be 0 without padding, got {}",
            selection_rect.y
        );
    });
}

#[test]
fn cursor_y_position_at_zero_without_padding() {
    let _app_context = crate::render_state::app_context_test_scope();
    with_test_runtime(|| {
        let state = TextFieldState::new("Test");
        let style = TextStyle::default();
        let chain = focused_text_field_chain(state, style);

        let slices = collect_modifier_slices(&chain);
        let size = crate::modifier::Size {
            width: 200.0,
            height: 40.0,
        };

        let cursor_cmd = slices.draw_commands().last().unwrap();
        let primitives = match cursor_cmd {
            crate::DrawCommand::Overlay(_) | crate::DrawCommand::WithContent(_) => {
                record(cursor_cmd, size)
            }
            _ => panic!("Expected Overlay for cursor"),
        };

        if primitives.is_empty() {
            return;
        }

        let cranpose_ui_graphics::DrawPrimitive::Rect {
            rect: cursor_rect, ..
        } = &primitives[0]
        else {
            panic!("Expected Rect");
        };

        assert!(
            cursor_rect.y.abs() < 0.1,
            "Cursor y should be 0 without padding, got {}",
            cursor_rect.y
        );
    });
}

use crate::{modifier::Size, text_field_modifier_node::intersect_rect, text_field_pan::Followed};

const CURSOR_WIDTH: f32 = 2.0;
const LONG_TEXT: &str = "The quick brown fox jumps over the lazy dog and keeps on running";

fn focused_single_line_chain(state: TextFieldState, style: TextStyle) -> ModifierNodeChain {
    let mut chain = ModifierNodeChain::new();
    let mut context = BasicModifierNodeContext::new();
    let elements = vec![modifier_element(
        TextFieldElement::new(state, style).with_line_limits(TextFieldLineLimits::SingleLine),
    )];
    chain.update_from_slice(&elements, &mut context);

    let mut node = chain
        .node_mut::<TextFieldModifierNode>(0)
        .expect("text field node exists");
    node.set_focused(true);
    drop(node);

    chain
}

#[test]
fn tap_count_selects_cursor_word_and_line() {
    use cranpose_foundation::{
        PointerInputNode,
        nodes::input::{PointerEvent, PointerEventKind},
    };
    use cranpose_ui_graphics::Point;

    let _app_context = crate::render_state::app_context_test_scope();
    with_test_runtime(|| {
        let style = TextStyle::default();
        let state = TextFieldState::new("hello world\nsecond line");
        let chain = focused_text_field_chain(state, style.clone());
        let handler = chain
            .node::<TextFieldModifierNode>(0)
            .expect("text field node")
            .pointer_input_handler()
            .expect("pointer handler");

        let tap_x =
            crate::text::measure_text(&crate::text::AnnotatedString::from("hello wor"), &style)
                .width;
        let tap = |time_ms: i64| {
            let position = Point { x: tap_x, y: 0.0 };
            handler(
                PointerEvent::new(PointerEventKind::Down, position, position)
                    .with_time_ms(Some(time_ms)),
            );
        };

        tap(0);
        let single = state.selection();
        assert!(single.collapsed(), "single tap must collapse the selection");
        assert!(
            (6..=11).contains(&single.start),
            "single tap must land inside 'world', got {single:?}"
        );

        tap(150);
        assert_eq!(state.selection(), TextRange::new(6, 11));

        tap(300);
        assert_eq!(state.selection(), TextRange::new(0, 11));

        crate::text_field_focus::clear_focus();
    });
}

fn run_field_draw(
    chain: &ModifierNodeChain,
    size: crate::modifier::Size,
) -> Vec<cranpose_ui_graphics::DrawPrimitive> {
    let slices = collect_modifier_slices(chain);
    let draw_commands = slices.draw_commands();
    assert!(!draw_commands.is_empty(), "expected draw commands");
    draw_commands
        .iter()
        .flat_map(|command| record(command, size))
        .collect()
}

fn compute_horizontal_scroll_offset(
    current: f32,
    cursor_x: f32,
    text_width: f32,
    viewport_width: f32,
) -> f32 {
    Followed {
        caret: cursor_x,
        caret_length: CURSOR_WIDTH,
        text: text_width + CURSOR_WIDTH,
        field: viewport_width,
    }
    .offset_from(current)
}

#[test]
fn horizontal_scroll_offset_math_keeps_cursor_visible() {
    let viewport = 100.0;
    let text_width = 400.0;

    let offset = compute_horizontal_scroll_offset(0.0, 400.0, text_width, viewport);
    assert!(
        (offset - (400.0 - viewport + CURSOR_WIDTH)).abs() < 0.01,
        "cursor at text end must pan to right edge, got {offset}"
    );
    let cursor_in_viewport = 400.0 - offset;
    assert!(cursor_in_viewport >= 0.0 && cursor_in_viewport + CURSOR_WIDTH <= viewport);

    let stable = compute_horizontal_scroll_offset(offset, 350.0, text_width, viewport);
    assert_eq!(stable, offset, "offset must be stable while cursor visible");

    let left = compute_horizontal_scroll_offset(offset, 50.0, text_width, viewport);
    assert!(
        (left - 50.0).abs() < 0.01,
        "cursor left of window must pan back, got {left}"
    );
    assert!((50.0 - left) >= 0.0 && (50.0 - left) + CURSOR_WIDTH <= viewport);

    let start = compute_horizontal_scroll_offset(left, 0.0, text_width, viewport);
    assert_eq!(start, 0.0, "cursor at text start must fully pan back");

    assert_eq!(
        compute_horizontal_scroll_offset(37.0, 40.0, 60.0, viewport),
        0.0
    );

    let clamped = compute_horizontal_scroll_offset(1000.0, 200.0, text_width, viewport);
    assert!(clamped <= text_width + CURSOR_WIDTH - viewport + 0.01);

    assert_eq!(
        compute_horizontal_scroll_offset(10.0, 50.0, 400.0, 0.0),
        0.0
    );
}

#[test]
fn handle_drag_auto_pans_to_keep_dragged_edge_visible() {
    use crate::text_selection::{HandleKind, selection_after_handle_drag};

    let viewport = 100.0;
    let text_width = 400.0;

    let dragged_edge_x = 360.0;
    let panned = compute_horizontal_scroll_offset(0.0, dragged_edge_x, text_width, viewport);
    let edge_in_viewport = dragged_edge_x - panned;
    assert!(
        edge_in_viewport >= 0.0 && edge_in_viewport + CURSOR_WIDTH <= viewport + 0.01,
        "dragged edge must be visible after auto-pan, got {edge_in_viewport}"
    );

    let (min, max) = selection_after_handle_drag(HandleKind::SelectionEnd, 2, 40, 64);
    assert_eq!((min, max), (2, 40));

    let back_edge_x = 20.0;
    let panned_back = compute_horizontal_scroll_offset(panned, back_edge_x, text_width, viewport);
    assert!(
        (back_edge_x - panned_back) >= 0.0,
        "dragging the edge back must pan back to keep it visible"
    );
}

#[test]
fn intersect_rect_clips_to_bounds() {
    let bounds = cranpose_ui_graphics::Rect {
        x: 0.0,
        y: 0.0,
        width: 100.0,
        height: 40.0,
    };
    let inner = cranpose_ui_graphics::Rect {
        x: 10.0,
        y: 5.0,
        width: 20.0,
        height: 10.0,
    };
    assert_eq!(intersect_rect(inner, bounds), Some(inner));
    let overhang = cranpose_ui_graphics::Rect {
        x: 90.0,
        y: 0.0,
        width: 50.0,
        height: 40.0,
    };
    let clipped = intersect_rect(overhang, bounds).expect("clipped rect");
    assert_eq!(clipped.x, 90.0);
    assert_eq!(clipped.width, 10.0);
    let outside = cranpose_ui_graphics::Rect {
        x: 150.0,
        y: 0.0,
        width: 20.0,
        height: 40.0,
    };
    assert_eq!(intersect_rect(outside, bounds), None);
}

#[test]
fn single_line_field_pans_to_keep_cursor_visible() {
    let _app_context = crate::render_state::app_context_test_scope();
    with_test_runtime(|| {
        let style = TextStyle::default();
        let text_width =
            crate::text::measure_text(&crate::text::AnnotatedString::from(LONG_TEXT), &style).width;
        let size = crate::modifier::Size {
            width: 80.0,
            height: 40.0,
        };
        assert!(
            text_width > size.width,
            "test precondition: text must be wider than the field"
        );

        let state = TextFieldState::new(LONG_TEXT);
        let chain = focused_single_line_chain(state, style);
        let primitives = run_field_draw(&chain, size);

        let cursor_rect = primitives
            .iter()
            .find_map(|primitive| match primitive {
                cranpose_ui_graphics::DrawPrimitive::Rect { rect, .. }
                    if rect.width <= CURSOR_WIDTH + 0.01 =>
                {
                    Some(*rect)
                }
                _ => None,
            })
            .expect("cursor rect must be drawn");

        assert!(
            cursor_rect.x + cursor_rect.width <= size.width + 0.01,
            "cursor must stay inside the field, got x={}",
            cursor_rect.x
        );
        assert!(
            cursor_rect.x >= size.width - CURSOR_WIDTH - 0.5,
            "cursor must be panned to the right edge, got x={} (field width {})",
            cursor_rect.x,
            size.width
        );

        let node = chain
            .node::<TextFieldModifierNode>(0)
            .expect("text field node");
        let offset = node.scroll_offset().x;
        assert!(
            (offset - (text_width + CURSOR_WIDTH - size.width)).abs() < 0.5,
            "pan offset {offset} must scroll the text end into view"
        );
    });
}

#[test]
fn single_line_field_pans_back_when_cursor_moves_to_start() {
    let _app_context = crate::render_state::app_context_test_scope();
    with_test_runtime(|| {
        let style = TextStyle::default();
        let size = crate::modifier::Size {
            width: 80.0,
            height: 40.0,
        };
        let state = TextFieldState::new(LONG_TEXT);
        let chain = focused_single_line_chain(state, style);

        let _ = run_field_draw(&chain, size);
        {
            let node = chain
                .node::<TextFieldModifierNode>(0)
                .expect("text field node");
            assert!(node.scroll_offset().x > 0.0, "expected initial pan");
        }

        state.edit(cranpose_foundation::text::TextFieldBuffer::place_cursor_at_start);
        let primitives = run_field_draw(&chain, size);

        let cursor_rect = primitives
            .iter()
            .find_map(|primitive| match primitive {
                cranpose_ui_graphics::DrawPrimitive::Rect { rect, .. }
                    if rect.width <= CURSOR_WIDTH + 0.01 =>
                {
                    Some(*rect)
                }
                _ => None,
            })
            .expect("cursor rect must be drawn");
        assert!(
            cursor_rect.x.abs() < 0.01,
            "cursor at text start must draw at the left edge, got {}",
            cursor_rect.x
        );

        let node = chain
            .node::<TextFieldModifierNode>(0)
            .expect("text field node");
        assert_eq!(node.scroll_offset().x, 0.0, "pan must return to zero");
    });
}

#[test]
fn selection_primitives_clipped_to_field_bounds() {
    let _app_context = crate::render_state::app_context_test_scope();
    with_test_runtime(|| {
        let style = TextStyle::default();
        let size = crate::modifier::Size {
            width: 80.0,
            height: 40.0,
        };
        let state = TextFieldState::with_selection(LONG_TEXT, TextRange::new(0, LONG_TEXT.len()));
        let chain = focused_single_line_chain(state, style);
        let primitives = run_field_draw(&chain, size);
        assert!(!primitives.is_empty(), "expected selection primitives");

        for primitive in &primitives {
            if let cranpose_ui_graphics::DrawPrimitive::Rect { rect, .. } = primitive {
                assert!(
                    rect.x >= -0.01 && rect.x + rect.width <= size.width + 0.01,
                    "primitive escapes field horizontally: {rect:?} (field width {})",
                    size.width
                );
                assert!(
                    rect.y >= -0.01 && rect.y + rect.height <= size.height + 0.01,
                    "primitive escapes field vertically: {rect:?} (field height {})",
                    size.height
                );
            }
        }
    });
}

#[test]
fn only_a_text_longer_than_its_field_pans_it() {
    let _app_context = crate::render_state::app_context_test_scope();
    with_test_runtime(|| {
        let style = TextStyle::default();

        let single = focused_single_line_chain(TextFieldState::new(LONG_TEXT), style.clone());
        let single_slices = collect_modifier_slices(&single);
        let resolver = single_slices
            .text_pan_resolver()
            .expect("a field exposes a pan resolver");
        let offset = resolver(Size::new(80.0, 20.0)).expect("a single line pans");
        assert!(offset.x > 0.0, "long text must pan, got {offset:?}");

        let multi = focused_text_field_chain(TextFieldState::new(LONG_TEXT), style);
        let multi_slices = collect_modifier_slices(&multi);
        assert!(
            multi_slices
                .text_pan_resolver()
                .is_some_and(|resolver| resolver(Size::new(80.0, 20.0)).is_none()),
            "a text of several lines that fits must not pan"
        );
    });
}

#[test]
fn a_reader_can_hand_a_text_field_its_text() {
    let _app_context = crate::render_state::app_context_test_scope();
    with_test_runtime(|| {
        let state = TextFieldState::new("Hello");
        let chain = focused_text_field_chain(state, TextStyle::default());
        let semantics = chain
            .semantics_sources()
            .configuration()
            .expect("text field semantics");

        let set_text = semantics
            .set_text
            .expect("a field takes text from a reader");
        assert!(set_text.invoke("Milk"));
        assert_eq!(state.text(), "Milk");
    });
}

// The rectangles a focused field of `text` draws behind and over its text
// with `selection`.
fn drawn_marks(text: &str, selection: TextRange) -> [Vec<cranpose_ui_graphics::Rect>; 2] {
    let state = TextFieldState::with_selection(text, selection);
    let chain = focused_text_field_chain(state, TextStyle::default());
    let size = crate::modifier::Size {
        width: 400.0,
        height: 400.0,
    };
    let slices = collect_modifier_slices(&chain);
    let rects = |overlay: bool| {
        slices
            .draw_commands()
            .iter()
            .filter(|command| matches!(command, crate::DrawCommand::Overlay(_)) == overlay)
            .flat_map(|command| record(command, size))
            .filter_map(|primitive| match primitive {
                cranpose_ui_graphics::DrawPrimitive::Rect { rect, .. } => Some(rect),
                _ => None,
            })
            .collect()
    };
    [rects(false), rects(true)]
}

#[test]
fn carets_and_highlights_sit_on_lines_of_mixed_heights() {
    let _app_context = crate::render_state::app_context_test_scope();
    let arabic = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../cranpose-fonts/assets/NotoSansArabic-VF.ttf"
    );
    let arabic = std::fs::read(arabic).expect("the Arabic font of the fonts crate");
    let mono = crate::text::test_fonts().typefaces().to_vec();
    let arabic = cranpose_text::Typeface::from_bytes(arabic).expect("the Arabic font reads");
    crate::text::set_text_fonts(cranpose_text::FontFamilyResolver::new(
        mono.into_iter().chain([arabic]),
    ));
    with_test_runtime(|| {
        let text = "ab\nسلام\ncd";
        let result = crate::text::layout_text(
            &crate::text::AnnotatedString::from(text),
            &TextStyle::default(),
        );
        let layout = result.layout();
        let height = |line| layout.line_bottom(line) - layout.line_top(line);
        assert!(height(1) > height(0), "the Arabic line is taller");

        let [_, caret] = drawn_marks(text, TextRange::cursor(text.len()));
        assert_eq!(caret.len(), 1);
        assert_eq!(caret[0].y, layout.line_top(2));
        assert_eq!(caret[0].height, height(2));

        // Right to left text ends at its left edge.
        let arabic_end = text.len() - "\ncd".len();
        let [_, caret] = drawn_marks(text, TextRange::cursor(arabic_end));
        let end = (layout.line_left(1), layout.line_top(1));
        assert_eq!((caret[0].x, caret[0].y), end);
        assert_eq!(caret[0].height, height(1));

        let [highlights, _] = drawn_marks(text, TextRange::new(0, text.len()));
        assert_eq!(highlights.len(), 3);
        for (line, rect) in highlights.iter().enumerate() {
            assert_eq!((rect.y, rect.height), (layout.line_top(line), height(line)));
        }
    });
}

use cranpose_ui::{
    KeyboardOptions, Rect,
    text_field_focus::{ImeCaretGeometry, ImeEditorState, ImeLineGeometry},
};
use cranpose_ui_graphics::ProjectiveTransform;

use super::{active_editor_rect, clamp_rect_to_bounds, css_rects_match};

fn state(text: &str, sel: (usize, usize)) -> ImeEditorState {
    ImeEditorState {
        text: text.to_owned(),
        selection_start: sel.0,
        selection_end: sel.1,
        composition: None,
        single_line: false,
        keyboard_options: KeyboardOptions::default(),
    }
}

fn rect(x: f32, y: f32, width: f32, height: f32) -> Rect {
    Rect {
        x,
        y,
        width,
        height,
    }
}

#[test]
fn places_around_active_caret_inside_field_bounds() {
    let geom = ImeCaretGeometry::single_line(
        vec![10.0, 22.0, 36.0, 50.0],
        120.0,
        24.0,
        ProjectiveTransform::identity(),
    );
    let bounds = rect(8.0, 116.0, 200.0, 32.0);
    let editor = state("abc", (2, 2));

    let placed = active_editor_rect(Some(&geom), Some(&editor), Some(bounds)).expect("editor rect");
    assert_eq!(placed, rect(36.0, 120.0, 2.0, 24.0));

    let selection = state("abc", (1, 3));
    let sel_rect =
        active_editor_rect(Some(&geom), Some(&selection), Some(bounds)).expect("selection rect");
    assert_eq!(sel_rect, rect(22.0, 120.0, 28.0, 24.0));
}

#[test]
fn clamps_horizontally_scrolled_caret_and_selection_to_field_bounds() {
    let bounds = rect(20.0, 50.0, 100.0, 30.0);

    // Caret scrolled past the right edge clamps cleanly inside the right edge.
    let right = clamp_rect_to_bounds(rect(150.0, 52.0, 2.0, 20.0), bounds);
    assert_eq!(right, rect(118.0, 52.0, 2.0, 20.0));

    // Caret scrolled past the left edge clamps cleanly inside the left edge.
    let left = clamp_rect_to_bounds(rect(-10.0, 52.0, 2.0, 20.0), bounds);
    assert_eq!(left, rect(20.0, 52.0, 2.0, 20.0));

    // Selection wider than bounds clamps to the full visible field bounds.
    let wide = clamp_rect_to_bounds(rect(0.0, 40.0, 300.0, 50.0), bounds);
    assert_eq!(wide, bounds);
}

#[test]
fn falls_back_to_field_bounds_for_multiline_text_and_quantizes_changes() {
    let bounds = rect(16.0, 80.0, 240.0, 120.0);
    let editor = state("line1\nline2", (6, 6));
    assert_eq!(
        active_editor_rect(None, Some(&editor), Some(bounds)),
        Some(bounds)
    );
    assert!(css_rects_match(
        [12.344, 56.789, 2.0, 24.0],
        [12.349, 56.791, 2.0, 24.0]
    ));
    assert!(!css_rects_match(
        [12.344, 56.789, 2.0, 24.0],
        [13.0, 56.789, 2.0, 24.0]
    ));
}

#[test]
fn places_caret_on_active_multiline_row_clamped_to_field_bounds() {
    let geom = ImeCaretGeometry::multi_line(
        vec![12.0, 24.0, 36.0, 12.0, 26.0, 40.0],
        vec![
            ImeLineGeometry {
                char_start: 0,
                char_end: 2,
                top: 80.0,
                height: 20.0,
                left: 12.0,
                right: 36.0,
            },
            ImeLineGeometry {
                char_start: 3,
                char_end: 5,
                top: 102.0,
                height: 20.0,
                left: 12.0,
                right: 40.0,
            },
        ],
        vec![0, 0, 0, 1, 1, 1],
        80.0,
        20.0,
        ProjectiveTransform::identity(),
    );
    let bounds = rect(10.0, 76.0, 240.0, 80.0);
    let line2_caret = state("ab\ncd", (4, 4));
    assert_eq!(
        active_editor_rect(Some(&geom), Some(&line2_caret), Some(bounds)),
        Some(rect(26.0, 102.0, 2.0, 20.0))
    );
}

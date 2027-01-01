use cranpose_ui::Rect;

use super::{active_editor_rect, clamp_rect_to_bounds, css_rects_match};

fn rect(x: f32, y: f32, width: f32, height: f32) -> Rect {
    Rect {
        x,
        y,
        width,
        height,
    }
}

#[test]
fn the_editor_covers_the_caret_inside_the_field_or_the_field() {
    let bounds = rect(8.0, 116.0, 200.0, 32.0);
    let caret = rect(36.0, 120.0, 2.0, 24.0);
    assert_eq!(active_editor_rect(Some(caret), Some(bounds)), Some(caret));
    assert_eq!(active_editor_rect(Some(caret), None), Some(caret));
    assert_eq!(active_editor_rect(None, Some(bounds)), Some(bounds));

    let above = rect(36.0, 20.0, 2.0, 24.0);
    assert_eq!(
        active_editor_rect(Some(above), Some(bounds)),
        Some(rect(36.0, 116.0, 2.0, 24.0))
    );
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
fn css_rectangles_match_within_a_hundredth_of_a_pixel() {
    assert!(css_rects_match(
        [12.344, 56.789, 2.0, 24.0],
        [12.349, 56.791, 2.0, 24.0]
    ));
    assert!(!css_rects_match(
        [12.344, 56.789, 2.0, 24.0],
        [13.0, 56.789, 2.0, 24.0]
    ));
}

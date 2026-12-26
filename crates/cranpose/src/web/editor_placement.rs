use cranpose_ui::{
    Rect,
    text_field_focus::{ImeCaretGeometry, ImeEditorState},
};

pub(crate) fn clamp_rect_to_bounds(rect: Rect, bounds: Rect) -> Rect {
    if bounds.width <= 0.0 || bounds.height <= 0.0 {
        return rect;
    }
    let max_x = bounds.x + bounds.width;
    let max_y = bounds.y + bounds.height;
    let min_w = rect.width.max(1.0).min(bounds.width);
    let min_h = rect.height.max(1.0).min(bounds.height);
    let x = rect.x.clamp(bounds.x, (max_x - min_w).max(bounds.x));
    let y = rect.y.clamp(bounds.y, (max_y - min_h).max(bounds.y));
    let right = (rect.x + rect.width).clamp(x + min_w, max_x);
    let bottom = (rect.y + rect.height).clamp(y + min_h, max_y);
    Rect {
        x,
        y,
        width: right - x,
        height: bottom - y,
    }
}

pub(crate) fn active_editor_rect(
    geometry: Option<&ImeCaretGeometry>,
    state: Option<&ImeEditorState>,
    field_bounds: Option<Rect>,
) -> Option<Rect> {
    if let Some(geom) = geometry.filter(|g| !g.caret_xs().is_empty()) {
        let rect = match state {
            Some(state) => {
                let len = state.text.len();
                let start = state
                    .text
                    .floor_char_boundary(state.selection_start.min(len));
                let end = state.text.floor_char_boundary(state.selection_end.min(len));
                let start_char = state
                    .text
                    .char_indices()
                    .take_while(|(byte, _)| *byte < start.min(end))
                    .count();
                let end_char = state
                    .text
                    .char_indices()
                    .take_while(|(byte, _)| *byte < start.max(end))
                    .count();
                geom.range_rect(start_char, end_char)
            }
            None => geom.range_rect(0, geom.caret_xs().len().saturating_sub(1)),
        };
        return Some(match field_bounds {
            Some(bounds) => clamp_rect_to_bounds(rect, bounds),
            None => rect,
        });
    }
    field_bounds
}

pub(crate) fn css_rects_match(a: [f64; 4], b: [f64; 4]) -> bool {
    a.into_iter()
        .zip(b)
        .all(|(lhs, rhs)| (lhs - rhs).abs() < 0.01)
}

#[cfg(test)]
#[path = "tests/editor_placement_tests.rs"]
mod tests;

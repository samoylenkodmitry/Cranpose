use cranpose_ui::Rect;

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
    selected: Option<Rect>,
    field_bounds: Option<Rect>,
) -> Option<Rect> {
    match (selected, field_bounds) {
        (Some(rect), Some(bounds)) => Some(clamp_rect_to_bounds(rect, bounds)),
        (selected, field_bounds) => selected.or(field_bounds),
    }
}

pub(crate) fn css_rects_match(a: [f64; 4], b: [f64; 4]) -> bool {
    a.into_iter()
        .zip(b)
        .all(|(lhs, rhs)| (lhs - rhs).abs() < 0.01)
}

#[cfg(test)]
#[path = "tests/editor_placement_tests.rs"]
mod tests;

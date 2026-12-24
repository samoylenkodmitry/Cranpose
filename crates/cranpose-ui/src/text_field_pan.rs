use std::rc::Rc;

use cranpose_foundation::text::{TextFieldLineLimits, TextFieldState};

use crate::{
    text::{AnnotatedString, TextStyle, measure_text},
    text_field_modifier_node::TextFieldRefs,
};

pub(crate) const CURSOR_WIDTH: f32 = 2.0;

/// Resolver that recomputes (and stores) the horizontal pan offset for a
/// text field given the current content viewport width in px.
pub type TextPanResolver = Rc<dyn Fn(f32) -> f32>;

pub(crate) fn text_pan(
    state: TextFieldState,
    refs: TextFieldRefs,
    line_limits: TextFieldLineLimits,
    style: TextStyle,
) -> TextPanResolver {
    Rc::new(move |viewport_width: f32| {
        if !line_limits.is_single_line() {
            refs.scroll_offset.set(0.0);
            return 0.0;
        }
        let presentation = refs.presentation.get(state);
        let pos = presentation.to_shown(state.selection().start);
        let text_width = measure_text(&presentation.shown, &style).width;
        let cursor_x =
            measure_text(&AnnotatedString::from(&presentation.text()[..pos]), &style).width;
        let offset = compute_horizontal_scroll_offset(
            refs.scroll_offset.get(),
            cursor_x,
            text_width,
            viewport_width,
        );
        refs.scroll_offset.set(offset);
        offset
    })
}

pub(crate) fn compute_horizontal_scroll_offset(
    current_offset: f32,
    cursor_x: f32,
    text_width: f32,
    viewport_width: f32,
) -> f32 {
    if viewport_width <= 0.0 {
        return 0.0;
    }
    let max_offset = (text_width + CURSOR_WIDTH - viewport_width).max(0.0);
    let mut offset = current_offset.clamp(0.0, max_offset);
    let visible_end = offset + viewport_width - CURSOR_WIDTH;
    if cursor_x > visible_end {
        offset = cursor_x - viewport_width + CURSOR_WIDTH;
    } else if cursor_x < offset {
        offset = cursor_x;
    }
    offset.clamp(0.0, max_offset)
}

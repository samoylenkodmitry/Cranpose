use std::{cell::Cell, rc::Rc};

use cranpose_core::NodeId;
use cranpose_foundation::text::{TextFieldLineLimits, TextFieldState};

use crate::{
    modifier::ScrollTarget,
    text::{AnnotatedString, TextStyle, measure_text},
    text_field_modifier_node::TextFieldRefs,
};

pub(crate) const CURSOR_WIDTH: f32 = 2.0;

/// Resolver that recomputes (and stores) the horizontal pan offset for a
/// text field given the current content viewport width in px.
pub type TextPanResolver = Rc<dyn Fn(f32) -> f32>;

// How far the text of a single-line field is moved to the left.
#[derive(Default)]
pub(crate) struct FieldPan {
    offset: Cell<f32>,
    // The offset that shows the end of the text.
    reach: Cell<f32>,
    // The x of the caret, the width of the text and the width of the field that
    // the offset last followed.
    followed: Cell<Option<[f32; 3]>>,
}

impl FieldPan {
    pub(crate) fn offset(&self) -> f32 {
        self.offset.get()
    }

    // Whether the text is longer than the field.
    pub(crate) fn can_scroll(&self) -> bool {
        self.reach.get() > 0.0
    }

    // Brings the caret at `cursor_x` into the field once it, the text or the
    // field changed. A person who dragged the text sees it where they left it.
    fn follow(&self, cursor_x: f32, text_width: f32, viewport_width: f32) -> f32 {
        let reach = (text_width + CURSOR_WIDTH - viewport_width).max(0.0);
        let caret = Some([cursor_x, text_width, viewport_width]);
        let offset = if self.followed.replace(caret) == caret {
            self.offset.get().clamp(0.0, reach)
        } else {
            compute_horizontal_scroll_offset(
                self.offset.get(),
                cursor_x,
                text_width,
                viewport_width,
            )
        };
        self.reach.set(reach);
        self.offset.set(offset);
        offset
    }

    fn rest_at_start(&self) {
        self.offset.set(0.0);
        self.reach.set(0.0);
    }

    // Moves the text by `delta` to the left, as far as it goes, and returns by
    // how much it moved.
    fn move_by(&self, delta: f32) -> f32 {
        let offset = self.offset.get();
        let moved = (offset + delta).clamp(0.0, self.reach.get());
        self.offset.set(moved);
        moved - offset
    }
}

// The drag of a field's text. It redraws the node of the field.
pub(crate) struct PanTarget {
    pub(crate) pan: Rc<FieldPan>,
    pub(crate) field: Rc<Cell<Option<NodeId>>>,
}

impl ScrollTarget for PanTarget {
    fn apply_delta(&self, delta: f32) -> f32 {
        -self.pan.move_by(-delta)
    }

    fn apply_fling_delta(&self, delta: f32) -> f32 {
        self.pan.move_by(delta)
    }

    fn invalidate(&self) {
        if let Some(node) = self.field.get() {
            crate::schedule_draw_repass(node);
        }
        crate::request_render_invalidation();
    }

    fn current_offset(&self) -> f32 {
        self.pan.offset()
    }

    fn can_scroll(&self) -> bool {
        self.pan.can_scroll()
    }

    fn can_consume(&self, gesture_delta: f32) -> bool {
        if gesture_delta < 0.0 {
            self.pan.offset() < self.pan.reach.get()
        } else {
            self.pan.offset() > 0.0
        }
    }
}

pub(crate) fn text_pan(
    state: TextFieldState,
    refs: TextFieldRefs,
    line_limits: TextFieldLineLimits,
    style: TextStyle,
) -> TextPanResolver {
    Rc::new(move |viewport_width: f32| {
        if !line_limits.is_single_line() {
            refs.pan.rest_at_start();
            return 0.0;
        }
        let presentation = refs.presentation.get(state);
        let pos = presentation.to_shown(state.selection().start);
        let text_width = measure_text(&presentation.shown, &style).width;
        let cursor_x =
            measure_text(&AnnotatedString::from(&presentation.text()[..pos]), &style).width;
        refs.pan.follow(cursor_x, text_width, viewport_width)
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

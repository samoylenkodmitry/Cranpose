use std::{cell::Cell, rc::Rc};

use cranpose_core::NodeId;
use cranpose_foundation::text::{TextFieldLineLimits, TextFieldState, TextRange};
use cranpose_ui_graphics::{Point, Size};
use cranpose_ui_layout::Axis;

use crate::{
    modifier::ScrollTarget,
    text::{AnnotatedString, TextAlign, TextStyle, measure_text},
    text_field_lines::FieldLines,
    text_field_modifier_node::TextFieldRefs,
    text_selection::LineAffinity,
};

pub(crate) const CURSOR_WIDTH: f32 = 2.0;

/// Tells how far a text field moves its text to the left and up in a box of a size, so that
/// the caret stays in the box. A text that its alignment moves to the right has a negative
/// offset. `None` stands for a text of several lines that fits.
pub type TextPanResolver = Rc<dyn Fn(Size) -> Option<Point>>;

// How far the text of a field is moved: a single line to the left, less than zero
// where its alignment moves it to the right, several lines up.
pub(crate) struct FieldPan {
    axis: Cell<Axis>,
    offset: Cell<f32>,
    // The offset that shows the end of the text.
    reach: Cell<f32>,
    // What the offset last followed.
    followed: Cell<Option<Followed>>,
    // The selection last seen, and the end of it that moved last.
    selection: Cell<(TextRange, usize)>,
    // The height of the text at its last measure.
    text_height: Cell<f32>,
}

impl Default for FieldPan {
    fn default() -> Self {
        Self {
            axis: Cell::new(Axis::Horizontal),
            offset: Cell::default(),
            reach: Cell::default(),
            followed: Cell::default(),
            selection: Cell::default(),
            text_height: Cell::default(),
        }
    }
}

// The caret, the length of the text and that of the field along the axis on
// which the text moves.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Followed {
    pub(crate) caret: f32,
    pub(crate) caret_length: f32,
    pub(crate) text: f32,
    pub(crate) field: f32,
}

impl Followed {
    // The offset nearest to `current` that shows the caret.
    pub(crate) fn offset_from(self, current: f32) -> f32 {
        if self.field <= 0.0 {
            return 0.0;
        }
        let reach = self.reach();
        let offset = current.clamp(0.0, reach);
        let end = self.caret + self.caret_length;
        let offset = if end > offset + self.field {
            end - self.field
        } else {
            offset.min(self.caret)
        };
        offset.clamp(0.0, reach)
    }

    fn reach(self) -> f32 {
        (self.text - self.field).max(0.0)
    }
}

impl FieldPan {
    pub(crate) fn offset(&self) -> Point {
        let offset = self.offset.get();
        match self.axis.get() {
            Axis::Horizontal => Point::new(offset, 0.0),
            Axis::Vertical => Point::new(0.0, offset),
        }
    }

    // Whether the text is longer than the field.
    pub(crate) fn can_scroll(&self) -> bool {
        self.reach.get() > 0.0
    }

    pub(crate) fn set_text_height(&self, height: f32) {
        self.text_height.set(height);
    }

    // Brings the caret into the field once it, the text or the field changed. A
    // person who dragged the text sees it where they left it.
    fn follow(&self, axis: Axis, now: Followed) -> Point {
        let reach = now.reach();
        let offset = if self.followed.replace(Some(now)) == Some(now) {
            self.offset.get().clamp(0.0, reach)
        } else {
            now.offset_from(self.offset.get())
        };
        self.axis.set(axis);
        self.reach.set(reach);
        self.offset.set(offset);
        self.offset()
    }

    // Leaves the text where it is, in a field that shows no caret.
    fn stay(&self, axis: Axis, reach: f32) -> Point {
        self.axis.set(axis);
        self.reach.set(reach);
        self.offset.set(self.offset.get().clamp(0.0, reach));
        self.followed.set(None);
        self.offset()
    }

    // Leaves the line at `offset`, which shows all of the text.
    fn rest_at(&self, offset: f32) -> Point {
        self.axis.set(Axis::Horizontal);
        self.offset.set(offset);
        self.reach.set(0.0);
        self.followed.set(None);
        self.offset()
    }

    // The end of `selection` that moved last, which the text follows as in
    // Compose.
    pub(crate) fn moved_end(&self, selection: TextRange) -> usize {
        let (seen, end) = self.selection.get();
        if seen == selection {
            return end;
        }
        let end = if selection.start == seen.start {
            selection.end
        } else {
            selection.start
        };
        self.selection.set((selection, end));
        end
    }

    // Moves the text on by `delta`, as far as it goes, and returns by how much it
    // moved.
    fn move_by(&self, delta: f32) -> f32 {
        if !self.can_scroll() {
            return 0.0;
        }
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
        self.pan.offset.get()
    }

    fn can_scroll(&self) -> bool {
        self.pan.can_scroll()
    }

    fn can_consume(&self, gesture_delta: f32) -> bool {
        if gesture_delta < 0.0 {
            self.can_scroll() && self.pan.offset.get() < self.pan.reach.get()
        } else {
            self.pan.offset.get() > 0.0
        }
    }
}

pub(crate) fn text_pan(
    state: TextFieldState,
    refs: TextFieldRefs,
    line_limits: TextFieldLineLimits,
    style: TextStyle,
) -> TextPanResolver {
    Rc::new(move |field: Size| {
        let pan = &refs.pan;
        let single_line = line_limits.is_single_line();
        if !single_line && pan.text_height.get() <= field.height {
            pan.rest_at(0.0);
            return None;
        }
        if !single_line && !*refs.is_focused.borrow() {
            let reach = pan.text_height.get() - field.height;
            return Some(pan.stay(Axis::Vertical, reach));
        }
        let presentation = refs.presentation.get(state);
        let caret = presentation.to_shown(pan.moved_end(state.selection()));
        Some(if single_line {
            let width = measure_text(&presentation.shown, &style).width;
            let start = aligned_start(style.paragraph_style.text_align, width, field.width);
            if start > 0.0 {
                return Some(pan.rest_at(-start));
            }
            let before = AnnotatedString::from(&presentation.text()[..caret]);
            pan.follow(
                Axis::Horizontal,
                Followed {
                    caret: measure_text(&before, &style).width,
                    caret_length: CURSOR_WIDTH,
                    text: width + CURSOR_WIDTH,
                    field: field.width,
                },
            )
        } else {
            let lines = FieldLines::of(&presentation.shown, &style, refs.wrap_width.get());
            let line = lines.span(lines.line_at(caret, LineAffinity::Upstream));
            pan.follow(
                Axis::Vertical,
                Followed {
                    caret: line.start,
                    caret_length: line.end - line.start,
                    text: pan.text_height.get(),
                    field: field.height,
                },
            )
        })
    })
}

// How far right of the left edge `align` places a line of `text_width`. The
// caret behind the line's last letter stays inside the field.
fn aligned_start(align: TextAlign, text_width: f32, field_width: f32) -> f32 {
    let share = match align {
        TextAlign::Center => 0.5,
        TextAlign::Right | TextAlign::End => 1.0,
        TextAlign::Left | TextAlign::Start | TextAlign::Justify | TextAlign::Unspecified => 0.0,
    };
    let free = field_width - text_width;
    (free * share).min(free - CURSOR_WIDTH).max(0.0)
}

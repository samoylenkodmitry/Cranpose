// Where a text field's caret sits in its laid-out text, and the tip of a
// handle that follows it as the field draws.

use std::{cell::Cell, rc::Rc};

use cranpose_ui_graphics::Point;

use crate::{
    text::{AnnotatedString, TextStyle},
    text_field_handle_controller::{TextFieldHandleController, TextFieldHandleMetrics},
    text_field_lines::FieldLines,
    text_field_presentation::FieldPresentation,
    text_selection::LineAffinity,
};

// A caret at shown byte `offset` in text laid out at `wrap_width`, `x` from
// the text's left edge, its foot at `bottom` from the text's top. `affinity` decides the line
// at a shared soft-wrap boundary: selection ENDS, the cursor handle and the
// loupe anchor upstream (the line the finger rides), the selection START
// anchors downstream (the first highlighted glyph).
#[derive(Clone, Copy)]
pub(super) struct LaidCaret {
    offset: usize,
    affinity: LineAffinity,
    wrap_width: Option<f32>,
    x: f32,
    bottom: f32,
}

impl LaidCaret {
    pub(super) fn new(
        text: &str,
        style: &TextStyle,
        wrap_width: Option<f32>,
        offset: usize,
        affinity: LineAffinity,
    ) -> Self {
        let offset = offset.min(text.len());
        let caret =
            FieldLines::of(&AnnotatedString::from(text), style, wrap_width).caret(offset, affinity);
        Self {
            offset,
            affinity,
            wrap_width,
            x: caret.x,
            bottom: caret.y + caret.height,
        }
    }

    // Where the tip of the caret's handle sits: the bottom of its line, in
    // the field's coordinates with the padding and scroll of `metrics`.
    pub(super) fn tip(self, metrics: &TextFieldHandleMetrics) -> Point {
        Point {
            x: metrics.padding_left + self.x - metrics.scroll_offset.x,
            y: metrics.padding_top + self.bottom - metrics.scroll_offset.y,
        }
    }
}

// A handle's caret placed by the field's padding, scroll and wrap width as
// the field last drew, so a field that scrolls or wraps its text again, as a
// narrowing field does, moves the handle in that frame. The caret is laid
// out again only when the wrap width changed.
struct FollowedCaret {
    caret: Cell<LaidCaret>,
    presentation: Rc<FieldPresentation>,
    style: TextStyle,
    controller: TextFieldHandleController,
    composed: TextFieldHandleMetrics,
}

impl FollowedCaret {
    fn tip(&self) -> Point {
        let metrics = self
            .controller
            .metrics_now()
            .filter(|metrics| metrics.focused)
            .unwrap_or(self.composed);
        let mut caret = self.caret.get();
        if caret.wrap_width != metrics.wrap_width {
            let text = self.presentation.text();
            caret = LaidCaret::new(
                text,
                &self.style,
                metrics.wrap_width,
                caret.offset,
                caret.affinity,
            );
            self.caret.set(caret);
        }
        caret.tip(&metrics)
    }
}

// The tip of `caret`'s handle in the field's coordinates as the field is now.
pub(super) fn followed_tip(
    caret: LaidCaret,
    presentation: &Rc<FieldPresentation>,
    style: &TextStyle,
    controller: &TextFieldHandleController,
    composed: TextFieldHandleMetrics,
) -> impl Fn() -> Point + 'static {
    let followed = FollowedCaret {
        caret: Cell::new(caret),
        presentation: Rc::clone(presentation),
        style: style.clone(),
        controller: controller.clone(),
        composed,
    };
    move || followed.tip()
}

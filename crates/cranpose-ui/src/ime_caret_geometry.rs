use std::rc::Rc;

use cranpose_foundation::text::TextRange;
use cranpose_ui_graphics::{Point, ProjectiveTransform, Rect};

use crate::{
    text_field_lines::FieldLines, text_field_pan::CURSOR_WIDTH,
    text_field_presentation::FieldPresentation, text_selection::LineAffinity,
};

/// Window-space places of the carets and the ranges of a focused field, for
/// platforms whose text input places the caret or an input method's window by
/// coordinates: iOS `UITextInput`, Android `CursorAnchorInfo`, the editor of a
/// web page, the candidates of a desktop's input method.
///
/// Offsets are byte offsets in the field's text, as in
/// [`ImeEditorState`](crate::ImeEditorState). One past the end of the text
/// stands for its end, and one inside a character for a side of it, so a host
/// may ask by a text that the next frame lays out. The geometry reads the
/// lines that layout placed, so neither it nor a copy of it costs more for a
/// longer text.
#[derive(Clone)]
pub struct ImeCaretGeometry {
    pub(crate) lines: FieldLines,
    pub(crate) presentation: Rc<FieldPresentation>,
    // Where the text starts in the field.
    pub(crate) origin: Point,
    pub(crate) local_to_window: ProjectiveTransform,
}

impl ImeCaretGeometry {
    /// The caret at `offset`, which ends the upper line where the text wraps
    /// there.
    pub fn caret_rect(&self, offset: usize) -> Rect {
        self.local_to_window
            .bounds_for_rect(self.caret_in_field(offset))
    }

    // The caret at `offset` in the field's own coordinates.
    pub(crate) fn caret_in_field(&self, offset: usize) -> Rect {
        let at = self.presentation.to_shown(offset);
        Rect {
            width: CURSOR_WIDTH,
            ..self.lines.caret(at, LineAffinity::Upstream)
        }
        .translate(self.origin.x, self.origin.y)
    }

    /// The part of each line that `range` covers, from the first line down. A
    /// covered line without text has a rectangle as narrow as a caret; a line
    /// of which the range holds the line break alone has none.
    pub fn selection_rects(&self, range: TextRange) -> Vec<Rect> {
        self.line_rects(range).collect()
    }

    pub(crate) fn line_rects(&self, range: TextRange) -> impl Iterator<Item = Rect> + '_ {
        let (start, end) = self.presentation.range_to_shown(range);
        self.lines.line_rects(start..end).map(|rect| {
            self.local_to_window
                .bounds_for_rect(rect.translate(self.origin.x, self.origin.y))
        })
    }

    /// The bounds of [`Self::selection_rects`], or the caret where there are
    /// none.
    pub fn range_rect(&self, range: TextRange) -> Rect {
        self.line_rects(range)
            .reduce(|bounds, rect| bounds.union(rect))
            .unwrap_or_else(|| self.caret_rect(range.min()))
    }

    /// The offset of the caret nearest to `position`, on the line nearest to
    /// it. `None` for a field that its transform leaves no area.
    pub fn closest_offset(&self, position: Point) -> Option<usize> {
        let local = self.local_to_window.inverse()?.map_point(position);
        let shown = self
            .lines
            .closest_offset(Point::new(local.x - self.origin.x, local.y - self.origin.y));
        Some(self.presentation.to_source(shown))
    }
}

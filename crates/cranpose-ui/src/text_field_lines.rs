// Where the lines of a field's text, as layout breaks and places them, put its
// carets and its ranges, in the text's own coordinates.

use std::{ops::Range, rc::Rc};

use cranpose_ui_graphics::{Point, Rect};

use crate::{
    text::{AnnotatedString, PreparedTextLayout, TextLayoutOptions, TextStyle},
    text_field_pan::CURSOR_WIDTH,
    text_selection::LineAffinity,
};

#[derive(Clone)]
pub(crate) struct FieldLines {
    prepared: Rc<PreparedTextLayout>,
    // The height of a line in the font of the field's style, and the part of
    // it the font covers: its top from the baseline, and its height.
    font_line: f32,
    font_top: f32,
    font_height: f32,
}

impl FieldLines {
    // The lines of `text` in `style` wrapped to `wrap_width`, if any.
    pub(crate) fn of(text: &AnnotatedString, style: &TextStyle, wrap_width: Option<f32>) -> Self {
        let prepared =
            crate::text::prepare_text_layout(text, style, TextLayoutOptions::default(), wrap_width);
        let (font_line, baseline) = crate::text::text_line_box(style).map_or_else(
            || (prepared.metrics().line_height, 0.0),
            |line| (line.height, line.first_baseline()),
        );
        let (top, font_height) = crate::text::glyph_line_box(style, font_line);
        Self {
            prepared,
            font_line,
            font_top: top - baseline,
            font_height,
        }
    }

    // The width of the text.
    pub(crate) fn width(&self) -> f32 {
        self.prepared.metrics().width
    }

    pub(crate) fn line_count(&self) -> usize {
        self.prepared.layout.line_count()
    }

    pub(crate) fn layout(&self) -> &cranpose_text::TextLayout {
        &self.prepared.layout
    }

    // The line the caret at `offset` sits on.
    pub(crate) fn line_at(&self, offset: usize, affinity: LineAffinity) -> usize {
        let layout = &self.prepared.layout;
        let line = layout.line_for_offset(offset);
        let wraps_here = line > 0
            && layout.line_start(line) == offset
            && self.line_range(line - 1).end == offset;
        match affinity {
            LineAffinity::Upstream if wraps_here => line - 1,
            LineAffinity::Upstream | LineAffinity::Downstream => line,
        }
    }

    // From the top to the bottom of `line`.
    pub(crate) fn span(&self, line: usize) -> Range<f32> {
        self.prepared.layout.line_top(line)..self.prepared.layout.line_bottom(line)
    }

    // The text of `line`, without its line break.
    pub(crate) fn line_range(&self, line: usize) -> Range<usize> {
        self.prepared.line_range(line)
    }

    // The caret at `offset`, `affinity` choosing its line where one wraps: a
    // rectangle of no width.
    pub(crate) fn caret(&self, offset: usize, affinity: LineAffinity) -> Rect {
        let line = self.line_at(offset, affinity);
        let (y, height) = self.covered(line);
        Rect {
            x: self
                .prepared
                .layout
                .horizontal_position_on_line(line, offset),
            y,
            width: 0.0,
            height,
        }
    }

    // Whether the line nearest to `at` has text there.
    pub(crate) fn cover(&self, at: Point) -> bool {
        let layout = &self.prepared.layout;
        let line = layout.line_for_vertical_position(at.y);
        at.x >= layout.line_left(line) && at.x < layout.line_right(line)
    }

    // The rectangles that highlight `range`, line by line, on the lines that
    // may reach between the heights of `shown`.
    pub(crate) fn range_rects(&self, range: Range<usize>, shown: Range<f32>) -> Vec<Rect> {
        let layout = &self.prepared.layout;
        // The font may reach past its line, into the lines beside it.
        let first = layout
            .line_for_vertical_position(shown.start)
            .saturating_sub(1);
        let start = layout.line_start(first);
        let after = layout.line_for_vertical_position(shown.end) + 2;
        let end = if after < layout.line_count() {
            layout.line_start(after)
        } else {
            range.end
        };
        let mut rects = Vec::with_capacity(after - first);
        layout.selection_rects(range.start.max(start), range.end.min(end), &mut rects);
        for rect in &mut rects {
            let middle = rect.y + rect.height / 2.0;
            (rect.y, rect.height) = self.covered(layout.line_for_vertical_position(middle));
        }
        rects
    }

    // The part of each line that `range` covers, without its line break: an
    // empty line as narrow as a caret, and none for a line break alone.
    pub(crate) fn line_rects(&self, range: Range<usize>) -> impl Iterator<Item = Rect> + '_ {
        let lines = if range.is_empty() {
            0..0
        } else {
            self.line_at(range.start, LineAffinity::Downstream)
                ..self.line_at(range.end, LineAffinity::Upstream) + 1
        };
        lines.filter_map(move |line| {
            let layout = self.layout();
            let held = self.line_range(line);
            let (starts, ends) = (range.start <= held.start, range.end >= held.end);
            if range.end <= held.start || (range.start >= held.end && !starts) {
                return None;
            }
            let (from, to) = if starts && ends {
                (layout.line_left(line), layout.line_right(line))
            } else {
                let caret = |at| layout.horizontal_position_on_line(line, at);
                (
                    caret(range.start.max(held.start)),
                    caret(range.end.min(held.end)),
                )
            };
            let (y, height) = self.covered(line);
            Some(Rect {
                x: from.min(to),
                y,
                width: (to - from).abs().max(CURSOR_WIDTH),
                height,
            })
        })
    }

    // The offset of the caret nearest to `at`, on the line nearest to it.
    pub(crate) fn closest_offset(&self, at: Point) -> usize {
        self.offset_at(self.layout().line_for_vertical_position(at.y), at.x)
    }

    // The offset nearest to `x` on `line`.
    pub(crate) fn offset_at(&self, line: usize, x: f32) -> usize {
        let layout = &self.prepared.layout;
        let middle = (layout.line_top(line) + layout.line_bottom(line)) / 2.0;
        let range = self.line_range(line);
        layout
            .offset_for_position(x, middle)
            .clamp(range.start, range.end)
    }

    // The part of `line` a caret and a highlight cover, as its top and its
    // height: the font of the field's style on the line's baseline, or the
    // whole line where a taller font of another script made it higher.
    pub(crate) fn covered(&self, line: usize) -> (f32, f32) {
        const ROUNDING: f32 = 0.01;
        let layout = &self.prepared.layout;
        let top = layout.line_top(line);
        let height = layout.line_bottom(line) - top;
        if height > self.font_line + ROUNDING {
            return (top, height);
        }
        (layout.line_baseline(line) + self.font_top, self.font_height)
    }
}

use cranpose_ui_graphics::Rect;

use crate::{
    bidi_level::BidiLevel,
    body_lines::{BodyLines, RunSlice},
    glyph_ink::{InkReach, OutlineBox},
    index_range::widen,
    laid_glyphs::{LaidGlyphs, RunGlyphs},
    paragraph::TextAlign,
    small_one::SmallOneWord,
    synthesized_style::SynthesizedStyle,
    text_layout::{GlyphRun, LayoutLine, LineRun, WidthRange},
    typeface::Typeface,
};

const FLAG_DID_OVERFLOW_HEIGHT: u8 = 1 << 0;
const FLAG_RTL: u8 = 1 << 1;
const FLAG_OFF_INDENT: u8 = 1 << 2;
const FLAG_FOLLOWS_MAX: u8 = 1 << 3;
const FLAG_HAS_HOLD: u8 = 1 << 4;
const FLAG_HAS_SYNTHESIZED_BOLD: u8 = 1 << 5;
const FLAG_SYNTHESIZED_ITALIC: u8 = 1 << 6;

// What a layout holds at every width it is aligned at.
#[derive(Clone, Debug)]
pub(crate) struct LayoutBody {
    // Most text is one line in one run of one typeface, which these hold
    // without allocating.
    pub(crate) faces: SmallOneWord<Typeface>,
    // Shared with the bodies copied to place the lines anew.
    pub(crate) glyphs: LaidGlyphs,
    pub(crate) lines: BodyLines,
    // How far the glyphs reach, as `TextLayout::glyph_reach` gives it.
    // Stored once on the shared body rather than copied into every `TextLayout`.
    pub(crate) glyph_reach: Rect,
    // The widest line with its indent.
    pub(crate) widest: f32,
    pub(crate) height: f32,
    // The first line's height before the paragraph's edges trim it: the
    // distance from its baseline down to the next line's.
    pub(crate) advance: f32,
    // The widths at which the text breaks into the same lines; valid when
    // `FLAG_HAS_HOLD` is set.
    hold: WidthRange,
    // What the width the lines wrap at follows: the max intrinsic width
    // rounded up to whole device pixels.
    pub(crate) content_width: f32,
    // The widest line rounded up to whole device pixels: the width of a
    // paragraph whose lines wrap.
    pub(crate) line_width: f32,
    // How many glyphs, from the first, shaping placed: an ellipsis's and a
    // hyphen's follow them.
    pub(crate) shaped: u32,
    // Size of the largest glyphs whose face lacks bold; valid when
    // `FLAG_HAS_SYNTHESIZED_BOLD` is set.
    synthesized_bold: f32,
    // Whether a glyph may put ink past its advance or its typeface's lines,
    // as the layouter found it.
    pub(crate) ink_reach: InkReach,
    // Packed `FLAG_*` bits.
    flags: u8,
    // The box around the glyphs' outlines in the lines' places.
    pub(crate) outline_box: OutlineBox,
}

const _: () = assert!(
    size_of::<LayoutBody>() <= 184,
    "LayoutBody stays at most 184 B"
);

impl PartialEq for LayoutBody {
    fn eq(&self, other: &Self) -> bool {
        self.faces == other.faces
            && self.glyphs == other.glyphs
            && self.glyph_reach == other.glyph_reach
            && self.widest == other.widest
            && self.height == other.height
            && self.advance == other.advance
            && self.hold == other.hold
            && self.content_width == other.content_width
            && self.line_width == other.line_width
            && self.shaped == other.shaped
            && self.synthesized_bold == other.synthesized_bold
            && self.ink_reach == other.ink_reach
            && self.flags == other.flags
            && self.outline_box == other.outline_box
            && self.lines.eq_with_height(&other.lines, self.height)
    }
}

impl Default for LayoutBody {
    fn default() -> Self {
        Self {
            faces: SmallOneWord::Empty,
            glyphs: LaidGlyphs::default(),
            lines: BodyLines::Empty,
            glyph_reach: Rect::default(),
            widest: 0.0,
            height: 0.0,
            advance: 0.0,
            hold: WidthRange::ALL,
            content_width: 0.0,
            line_width: 0.0,
            shaped: 0,
            synthesized_bold: 0.0,
            ink_reach: InkReach::default(),
            flags: 0,
            outline_box: OutlineBox::default(),
        }
    }
}

impl LayoutBody {
    #[inline]
    fn flag(&self, bit: u8) -> bool {
        (self.flags & bit) != 0
    }

    #[inline]
    fn set_flag(&mut self, bit: u8, value: bool) {
        if value {
            self.flags |= bit;
        } else {
            self.flags &= !bit;
        }
    }

    #[inline]
    pub(crate) fn did_overflow_height(&self) -> bool {
        self.flag(FLAG_DID_OVERFLOW_HEIGHT)
    }

    #[inline]
    pub(crate) fn set_did_overflow_height(&mut self, value: bool) {
        self.set_flag(FLAG_DID_OVERFLOW_HEIGHT, value);
    }

    #[inline]
    pub(crate) fn or_rtl(&mut self, rtl: bool) {
        if rtl {
            self.flags |= FLAG_RTL;
        }
    }

    #[inline]
    pub(crate) fn follows_max(&self) -> bool {
        self.flag(FLAG_FOLLOWS_MAX)
    }

    #[inline]
    pub(crate) fn set_follows_max(&mut self, value: bool) {
        self.set_flag(FLAG_FOLLOWS_MAX, value);
    }

    #[inline]
    pub(crate) fn hold(&self) -> Option<WidthRange> {
        self.flag(FLAG_HAS_HOLD).then_some(self.hold)
    }

    #[inline]
    pub(crate) fn hold_mut(&mut self) -> Option<&mut WidthRange> {
        self.flag(FLAG_HAS_HOLD).then_some(&mut self.hold)
    }

    #[inline]
    pub(crate) fn set_hold(&mut self, hold: Option<WidthRange>) {
        match hold {
            Some(range) => {
                self.hold = range;
                self.flags |= FLAG_HAS_HOLD;
            }
            None => {
                self.hold = WidthRange::ALL;
                self.flags &= !FLAG_HAS_HOLD;
            }
        }
    }

    #[inline]
    pub(crate) fn synthesized(&self) -> SynthesizedStyle {
        SynthesizedStyle {
            bold_size: self
                .flag(FLAG_HAS_SYNTHESIZED_BOLD)
                .then_some(self.synthesized_bold),
            italic: self.flag(FLAG_SYNTHESIZED_ITALIC),
        }
    }

    #[inline]
    pub(crate) fn set_synthesized(&mut self, style: SynthesizedStyle) {
        match style.bold_size {
            Some(size) => {
                self.synthesized_bold = size;
                self.flags |= FLAG_HAS_SYNTHESIZED_BOLD;
            }
            None => {
                self.synthesized_bold = 0.0;
                self.flags &= !FLAG_HAS_SYNTHESIZED_BOLD;
            }
        }
        self.set_flag(FLAG_SYNTHESIZED_ITALIC, style.italic);
    }

    #[inline]
    pub(crate) fn line(&self, index: usize) -> LayoutLine {
        self.lines.line(index, self.height)
    }

    #[inline]
    pub(crate) fn line_runs(&self, index: usize) -> RunSlice<'_> {
        self.lines.line_runs(index)
    }

    // The glyph runs of `line`, left to right.
    pub(crate) fn glyph_runs(&self, line: usize) -> impl Iterator<Item = GlyphRun<'_>> + '_ {
        let layout_line = self.line(line);
        let runs = self.line_runs(line);
        let count = runs.len();
        (0..count).map(move |index| {
            let run = runs[index];
            GlyphRun {
                typeface: &self.faces[widen(run.face)],
                size: run.size,
                glyphs: self.glyphs.run(run.glyphs.range()),
                offsets: self.glyphs.offsets(run.glyphs.range()),
                run,
                pen: layout_line.left + run.left(),
                baseline: layout_line.baseline,
            }
        })
    }

    // The width the lines wrap at between `min_width` and `max_width`, as
    // Compose's `finalMaxWidth` gives it.
    pub(crate) fn wrap_width(&self, min_width: f32, max_width: f32) -> f32 {
        let max_width = if self.follows_max() {
            max_width
        } else {
            f32::INFINITY
        };
        // Equal ends fix the width; a min past the max leaves the max.
        if min_width >= max_width {
            max_width
        } else {
            self.content_width.max(min_width).min(max_width)
        }
    }

    // The width of the paragraph between `min_width` and `max_width`: the
    // width its lines wrap at, save that lines that wrap take the widest of
    // them, as a label shows its lines and not the room around them.
    pub(crate) fn width_between(&self, min_width: f32, max_width: f32) -> f32 {
        self.width_at(self.wrap_width(min_width, max_width), min_width)
    }

    // The width of the paragraph whose lines wrap at `wrap`, at least
    // `min_width` wide.
    pub(crate) fn width_at(&self, wrap: f32, min_width: f32) -> f32 {
        if self.content_width <= wrap {
            wrap
        } else {
            self.line_width.max(min_width).min(wrap)
        }
    }

    // The glyphs when shaping placed them all, which a relayout that adds
    // none keeps.
    pub(crate) fn shaped_glyphs(&self) -> Option<&LaidGlyphs> {
        (self.glyphs.len() == self.shaped as usize).then_some(&self.glyphs)
    }

    #[inline]
    pub(crate) fn take_shaped_glyphs(
        &self,
        from: usize,
        range: &std::ops::Range<usize>,
        out: &mut crate::ShapedGlyphs,
    ) -> usize {
        self.glyphs.take(from..self.shaped as usize, range, out)
    }

    // The glyphs of `run` and their typeface.
    pub(crate) fn run_glyphs(&self, run: &LineRun) -> (RunGlyphs<'_>, &Typeface) {
        (
            self.glyphs.run(run.glyphs.range()),
            &self.faces[widen(run.face)],
        )
    }

    // Empties the body, keeping the storage of all but its shared glyphs.
    pub(crate) fn clear(&mut self) {
        self.faces.clear();
        self.glyphs = LaidGlyphs::default();
        self.lines.clear();
        self.glyph_reach = Rect::default();
        self.widest = 0.0;
        self.height = 0.0;
        self.advance = 0.0;
        self.hold = WidthRange::ALL;
        self.content_width = 0.0;
        self.line_width = 0.0;
        self.shaped = 0;
        self.synthesized_bold = 0.0;
        self.flags = 0;
    }

    // Gives back the room of the faces, lines and runs past four times their
    // length, as a long text left to a short one in the layout they take
    // turns in: a text with half the lines of the last keeps the room their
    // growth left. A body whose parts all sit inline holds no room to give
    // back, so a one-line text pays one test.
    pub(crate) fn give_back_room(&mut self) {
        if self.faces.spilled() | self.lines.spilled() {
            self.give_back_spilled_room();
        }
    }

    // Out of line: only a text of several lines, runs or faces needs it.
    #[inline(never)]
    fn give_back_spilled_room(&mut self) {
        self.faces.give_back_room();
        self.lines.give_back_room();
    }

    // Whether `align` places every line at its indent whatever the width:
    // the start and the left do, of lines that run left to right.
    pub(crate) fn keeps_lines_at_indent(&self, align: TextAlign) -> bool {
        !self.flag(FLAG_RTL)
            && matches!(
                align,
                TextAlign::Start | TextAlign::Left | TextAlign::Unspecified
            )
    }

    // Whether placing the lines across `width` as `align` says moves one:
    // every justified text does, and other text when a line's place across
    // the free width changes.
    pub(crate) fn lines_move(&self, width: f32, align: TextAlign) -> bool {
        if self.keeps_lines_at_indent(align) {
            return self.flag(FLAG_OFF_INDENT);
        }
        if align == TextAlign::Justify {
            return true;
        }
        match &self.lines {
            BodyLines::Empty => false,
            BodyLines::Single(single) => {
                let line = single.line(self.height);
                line_left(&line, width, align).to_bits() != single.left.to_bits()
            }
            other => other.lines_slice().is_some_and(|lines| {
                lines.iter().any(|line| {
                    line.stretch != 0.0
                        || line_left(line, width, align).to_bits() != line.left.to_bits()
                })
            }),
        }
    }

    // Places each line across `width` as `align` says, stretching justified
    // lines to the width. True when a line moved or stretched, moving its
    // glyphs.
    pub(crate) fn align_lines(&mut self, width: f32, align: TextAlign) -> bool {
        self.set_flag(FLAG_OFF_INDENT, false);
        if let BodyLines::Single(single) = &mut self.lines {
            let line = single.line(self.height);
            let free = width - line.width;
            let justified = align == TextAlign::Justify
                && free > 0.0
                && !line.ellipsized
                && !line.ends_paragraph;
            if !justified {
                let next_left = line_left(&line, width, align);
                let moved = next_left.to_bits() != single.left.to_bits();
                single.left = next_left;
                if next_left.to_bits() != 0 {
                    self.flags |= FLAG_OFF_INDENT;
                }
                return moved;
            }
            self.lines.promote_many(self.height);
        }
        let mut moved = false;
        let count = self.lines.len();
        for index in 0..count {
            let Some(lines) = self.lines.lines_slice() else {
                break;
            };
            let line = &lines[index];
            let (before_left, before_stretch) = (line.left, line.stretch);
            self.unjustify(index);
            let Some(lines) = self.lines.lines_slice() else {
                break;
            };
            let line = &lines[index];
            let (free, ellipsized, ends_paragraph) = (
                width - line.indent - line.width,
                line.ellipsized,
                line.ends_paragraph,
            );
            // Justified text stretches the spaces of each line but the last
            // of its paragraph, as Android's inter-word justification does.
            let justified =
                align == TextAlign::Justify && free > 0.0 && !ellipsized && !ends_paragraph;
            let stretched = justified && self.justify(index, free);
            let Some((lines, _)) = self.lines.slices_mut() else {
                break;
            };
            let line = &mut lines[index];
            line.left = if stretched {
                0.0
            } else {
                line_left(line, width, align)
            };
            moved |= line.left.to_bits() != before_left.to_bits()
                || line.stretch.to_bits() != before_stretch.to_bits();
            if line.stretch != 0.0 || line.left.to_bits() != line.indent.to_bits() {
                self.flags |= FLAG_OFF_INDENT;
            }
        }
        moved
    }

    // Takes the stretch of justification off line `index`.
    fn unjustify(&mut self, index: usize) {
        let Some((lines, runs)) = self.lines.slices_mut() else {
            return;
        };
        let line = &mut lines[index];
        line.stretch = 0.0;
        for run in &mut runs[line.runs.range()] {
            run.word_spacing = 0.0;
            run.shift = 0.0;
        }
    }

    // Spreads `free` width over the spaces of the visible text of line
    // `index`; false when the line has none.
    fn justify(&mut self, index: usize, free: f32) -> bool {
        let Self {
            faces,
            lines,
            glyphs,
            ..
        } = self;
        let Some((lines, runs)) = lines.slices_mut() else {
            return false;
        };
        let line = &mut lines[index];
        let runs = &mut runs[line.runs.range()];
        let visible_end = widen(line.visible_end);
        // How many of a run's glyphs are spaces before the line's trailing
        // whitespace.
        let spaces = |run: &LineRun| {
            if run.text.start() >= visible_end {
                return 0;
            }
            let count = glyphs
                .run(run.glyphs.range())
                .iter()
                .filter(|glyph| Some(glyph.id()) == faces[widen(run.face)].space())
                .count();
            u16::try_from(count).unwrap_or(u16::MAX)
        };
        let total: u32 = runs.iter().map(|run| u32::from(spaces(run))).sum();
        if total == 0 {
            return false;
        }
        let per_space = free / f32::from(u16::try_from(total).unwrap_or(u16::MAX));
        let mut shift = 0.0;
        for run in runs {
            run.shift = shift;
            run.spaces = spaces(run);
            if run.spaces > 0 {
                run.word_spacing = per_space;
                shift += per_space * f32::from(run.spaces);
            }
        }
        line.stretch = free;
        true
    }
}

// Where `align` places the left edge of `line` across `width`, unjustified.
fn line_left(line: &LayoutLine, width: f32, align: TextAlign) -> f32 {
    let free = width - line.indent - line.width;
    let left = align_fraction(align, line.level) * free;
    if line.level.is_rtl() {
        left
    } else {
        left + line.indent
    }
}

// How far across the free width of a line `align` places it, in a
// paragraph at `level`.
fn align_fraction(align: TextAlign, level: BidiLevel) -> f32 {
    let start = if level.is_rtl() { 1.0 } else { 0.0 };
    match align {
        TextAlign::Left => 0.0,
        TextAlign::Right => 1.0,
        TextAlign::Center => 0.5,
        TextAlign::Start | TextAlign::Justify | TextAlign::Unspecified => start,
        TextAlign::End => 1.0 - start,
    }
}

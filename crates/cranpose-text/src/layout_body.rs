use std::sync::atomic::{AtomicU32, Ordering};

use cranpose_ui_graphics::Rect;

use crate::{
    bidi_level::BidiLevel,
    body_lines::{BodyLines, RunSlice, SingleLineContext},
    glyph_ink::InkReach,
    index_range::{narrow, widen},
    laid_glyphs::{LaidGlyphs, RunGlyphs},
    paragraph::TextAlign,
    small_one::{SmallOne, SmallOneWord},
    synthesized_style::SynthesizedStyle,
    text_layout::{GlyphRun, LayoutLine, LineRun, WidthRange},
    typeface::Typeface,
};

const FLAG_DID_OVERFLOW_HEIGHT: u8 = 1 << 0;
const FLAG_RTL: u8 = 1 << 1;
const FLAG_OFF_INDENT: u8 = 1 << 2;
const FLAG_FOLLOWS_MAX: u8 = 1 << 3;
const FLAG_SYNTHESIZED_ITALIC: u8 = 1 << 4;
const HOLD_SHIFT: u8 = 5;
const HOLD_MASK: u8 = 0b11 << HOLD_SHIFT;
const FLAG_LINES_ALIGN_APART: u8 = 1 << 7;
const HOLD_NONE: u8 = 0;
const HOLD_ALL: u8 = 1;
const HOLD_FROM_WIDEST: u8 = 2;
const HOLD_EXTRA: u8 = 3;

// Sentinel `f32` quiet-NaN payload stored in `width` until `glyph_reach` is
// first read. Real layout widths are finite (non-NaN), and any NaN width is
// normalized to canonical `f32::NAN` (`0x7FC0_0000`) so it never collides.
const UNCOMPUTED_REACH_BITS: u32 = 0x7FC0_0001;

// Lock-free 16-byte cache for `TextLayout::glyph_reach` inside `Arc<LayoutBody>`,
// keeping `LayoutBody` (`<= 96 B`) and `TextLayout` (`<= 24 B`) unchanged.
pub(crate) struct CachedGlyphReach {
    x: AtomicU32,
    y: AtomicU32,
    width: AtomicU32,
    height: AtomicU32,
}

const _: () = assert!(
    size_of::<CachedGlyphReach>() == size_of::<Rect>(),
    "CachedGlyphReach stays the same size as Rect"
);

impl CachedGlyphReach {
    #[inline]
    pub(crate) const fn uncomputed() -> Self {
        Self {
            x: AtomicU32::new(0),
            y: AtomicU32::new(0),
            width: AtomicU32::new(UNCOMPUTED_REACH_BITS),
            height: AtomicU32::new(0),
        }
    }

    #[inline]
    pub(crate) fn clear(&mut self) {
        *self.width.get_mut() = UNCOMPUTED_REACH_BITS;
    }

    #[inline]
    pub(crate) fn load(&self) -> Option<Rect> {
        let width_bits = self.width.load(Ordering::Acquire);
        if width_bits == UNCOMPUTED_REACH_BITS {
            return None;
        }
        Some(Rect {
            x: f32::from_bits(self.x.load(Ordering::Relaxed)),
            y: f32::from_bits(self.y.load(Ordering::Relaxed)),
            width: f32::from_bits(width_bits),
            height: f32::from_bits(self.height.load(Ordering::Relaxed)),
        })
    }

    #[inline]
    pub(crate) fn store(&self, rect: Rect) {
        self.x.store(rect.x.to_bits(), Ordering::Relaxed);
        self.y.store(rect.y.to_bits(), Ordering::Relaxed);
        self.height.store(rect.height.to_bits(), Ordering::Relaxed);
        let width_bits = rect.width.to_bits();
        let width_bits = if width_bits == UNCOMPUTED_REACH_BITS {
            f32::NAN.to_bits()
        } else {
            width_bits
        };
        self.width.store(width_bits, Ordering::Release);
    }
}

impl Default for CachedGlyphReach {
    fn default() -> Self {
        Self::uncomputed()
    }
}

impl Clone for CachedGlyphReach {
    fn clone(&self) -> Self {
        let copy = Self::uncomputed();
        if let Some(rect) = self.load() {
            copy.store(rect);
        }
        copy
    }
}

impl std::fmt::Debug for CachedGlyphReach {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.load() {
            Some(rect) => rect.fmt(f),
            None => f.write_str("Uncomputed"),
        }
    }
}

// What a layout holds at every width it is aligned at.
#[derive(Clone, Debug)]
pub(crate) struct LayoutBody {
    // Most text uses one typeface, held inline in one word; paragraphs with
    // two or more typefaces store their face slice in `LayoutBodyExtras::faces`.
    first_face: Option<Typeface>,
    // Shared with the bodies copied to place the lines anew.
    pub(crate) glyphs: LaidGlyphs,
    // Holds lines/runs and any cold `LayoutBodyExtras` inline in its boxed variants.
    pub(crate) lines: BodyLines,
    // How far the glyphs reach, computed on first `TextLayout::glyph_reach` read.
    pub(crate) glyph_reach: CachedGlyphReach,
    // The widest line with its indent.
    pub(crate) widest: f32,
    pub(crate) height: f32,
    // The first line's height before the paragraph's edges trim it.
    pub(crate) advance: f32,
    // What the width the lines wrap at follows: the max intrinsic width
    // rounded up to whole device pixels.
    pub(crate) content_width: f32,
}

const _: () = assert!(
    size_of::<LayoutBody>() <= 96,
    "LayoutBody stays at most 96 B"
);

impl PartialEq for LayoutBody {
    fn eq(&self, other: &Self) -> bool {
        self.faces() == other.faces()
            && self.glyphs == other.glyphs
            && self.widest == other.widest
            && self.height == other.height
            && self.advance == other.advance
            && self.hold() == other.hold()
            && self.content_width == other.content_width
            && self.line_width() == other.line_width()
            && self.shaped_len() == other.shaped_len()
            && self.synthesized() == other.synthesized()
            && self.ink_reach() == other.ink_reach()
            && (self.flags() & !HOLD_MASK) == (other.flags() & !HOLD_MASK)
            && self
                .lines
                .eq_with_context(&other.lines, self.line_context())
    }
}

impl Default for LayoutBody {
    fn default() -> Self {
        Self {
            first_face: None,
            glyphs: LaidGlyphs::default(),
            lines: BodyLines::default(),
            glyph_reach: CachedGlyphReach::uncomputed(),
            widest: 0.0,
            height: 0.0,
            advance: 0.0,
            content_width: 0.0,
        }
    }
}

impl LayoutBody {
    #[inline]
    fn flags(&self) -> u8 {
        self.lines.meta().to_le_bytes()[0]
    }

    #[inline]
    fn set_flags(&mut self, flags: u8) {
        let [_, reach] = self.lines.meta().to_le_bytes();
        self.lines.set_meta(u16::from_le_bytes([flags, reach]));
    }

    #[inline]
    pub(crate) fn ink_reach(&self) -> InkReach {
        match self.lines.meta().to_le_bytes()[1] {
            1 => InkReach::Lines,
            2 => InkReach::Glyphs,
            _ => InkReach::Within,
        }
    }

    #[inline]
    pub(crate) fn set_ink_reach(&mut self, reach: InkReach) {
        let [flags, _] = self.lines.meta().to_le_bytes();
        let encoded = match reach {
            InkReach::Within => 0,
            InkReach::Lines => 1,
            InkReach::Glyphs => 2,
        };
        self.lines.set_meta(u16::from_le_bytes([flags, encoded]));
    }

    #[inline]
    fn flag(&self, bit: u8) -> bool {
        (self.flags() & bit) != 0
    }

    #[inline]
    fn set_flag(&mut self, bit: u8, value: bool) {
        let flags = if value {
            self.flags() | bit
        } else {
            self.flags() & !bit
        };
        self.set_flags(flags);
    }

    #[inline]
    pub(crate) fn line_context(&self) -> SingleLineContext {
        SingleLineContext {
            height: self.height,
            widest: self.widest,
            glyph_len: self.glyphs.len(),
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
            self.set_flag(FLAG_RTL, true);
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
        match (self.flags() & HOLD_MASK) >> HOLD_SHIFT {
            HOLD_NONE => None,
            HOLD_ALL => Some(WidthRange::ALL),
            HOLD_FROM_WIDEST => Some(WidthRange {
                min: self.widest,
                max: f32::INFINITY,
            }),
            _ => self.lines.extras().and_then(|extras| extras.hold),
        }
    }

    pub(crate) fn set_hold(&mut self, hold: Option<WidthRange>) {
        let base_flags = self.flags() & !HOLD_MASK;
        self.set_flags(base_flags);
        match hold {
            None => {
                if let Some(extras) = self.lines.extras_mut_if_present() {
                    extras.hold = None;
                }
            }
            Some(range)
                if range.min.to_bits() == f32::NEG_INFINITY.to_bits()
                    && range.max.to_bits() == f32::INFINITY.to_bits() =>
            {
                self.set_flags(base_flags | (HOLD_ALL << HOLD_SHIFT));
                if let Some(extras) = self.lines.extras_mut_if_present() {
                    extras.hold = None;
                }
            }
            Some(range)
                if range.min.to_bits() == self.widest.to_bits()
                    && range.max.to_bits() == f32::INFINITY.to_bits() =>
            {
                self.set_flags(base_flags | (HOLD_FROM_WIDEST << HOLD_SHIFT));
                if let Some(extras) = self.lines.extras_mut_if_present() {
                    extras.hold = None;
                }
            }
            Some(range) => {
                self.set_flags(base_flags | (HOLD_EXTRA << HOLD_SHIFT));
                self.lines.extras_mut().hold = Some(range);
            }
        }
    }

    #[inline]
    pub(crate) fn advance(&self) -> f32 {
        self.advance
    }

    #[inline]
    pub(crate) fn line_width(&self) -> f32 {
        self.lines
            .extras()
            .and_then(|extras| extras.line_width)
            .unwrap_or(self.content_width)
    }

    #[inline]
    pub(crate) fn set_line_width(&mut self, line_width: f32) {
        if line_width.to_bits() == self.content_width.to_bits() {
            if let Some(extras) = self.lines.extras_mut_if_present() {
                extras.line_width = None;
            }
        } else {
            self.lines.extras_mut().line_width = Some(line_width);
        }
    }

    #[inline]
    pub(crate) fn shaped_len(&self) -> usize {
        self.lines
            .extras()
            .and_then(|extras| extras.shaped)
            .map_or_else(|| self.glyphs.len(), widen)
    }

    #[inline]
    pub(crate) fn set_shaped(&mut self, shaped: usize) {
        if shaped == self.glyphs.len() {
            if let Some(extras) = self.lines.extras_mut_if_present() {
                extras.shaped = None;
            }
        } else {
            self.lines.extras_mut().shaped = Some(narrow(shaped));
        }
    }

    #[inline]
    pub(crate) fn lines_reach(&self) -> (f32, f32) {
        if let Some(single) = self.lines.single() {
            return (single.left, single.left + self.widest);
        }
        (0..self.lines.len())
            .map(|index| {
                let line = self.line(index);
                (line.left, line.right())
            })
            .reduce(|(left, right), (line_left, line_right)| {
                (left.min(line_left), right.max(line_right))
            })
            .unwrap_or_default()
    }

    #[inline]
    pub(crate) fn synthesized(&self) -> SynthesizedStyle {
        SynthesizedStyle {
            bold_size: self
                .lines
                .extras()
                .and_then(|extras| extras.synthesized_bold),
            italic: self.flag(FLAG_SYNTHESIZED_ITALIC),
        }
    }

    #[inline]
    pub(crate) fn set_synthesized(&mut self, style: SynthesizedStyle) {
        match style.bold_size {
            Some(size) => self.lines.extras_mut().synthesized_bold = Some(size),
            None => {
                if let Some(extras) = self.lines.extras_mut_if_present() {
                    extras.synthesized_bold = None;
                }
            }
        }
        self.set_flag(FLAG_SYNTHESIZED_ITALIC, style.italic);
    }

    #[inline]
    pub(crate) fn line(&self, index: usize) -> LayoutLine {
        self.lines.line(index, self.height, self.widest)
    }

    #[inline]
    pub(crate) fn line_runs(&self, index: usize) -> RunSlice<'_> {
        self.lines.line_runs(index, self.line_context())
    }

    // The glyph runs of `line`, left to right.
    pub(crate) fn glyph_runs(&self, line: usize) -> impl Iterator<Item = GlyphRun<'_>> + '_ {
        let layout_line = self.line(line);
        let runs = self.line_runs(line);
        let count = runs.len();
        (0..count).map(move |index| {
            let run = runs[index];
            GlyphRun {
                typeface: &self.faces()[widen(run.face)],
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
    // them when Compose's `width` does.
    pub(crate) fn width_between(&self, min_width: f32, max_width: f32) -> f32 {
        self.width_at(self.wrap_width(min_width, max_width), min_width)
    }

    // `width_between` for `wrap`, the width its lines wrap at.
    pub(crate) fn width_at(&self, wrap: f32, min_width: f32) -> f32 {
        if self.lines.len() == 1 {
            wrap
        } else {
            self.line_width().max(min_width).min(wrap)
        }
    }

    // The shaped glyphs, when no ellipsis or hyphen added others after them:
    // a relayout that adds none either keeps them as they are.
    pub(crate) fn shaped_glyphs(&self) -> Option<&LaidGlyphs> {
        (self.glyphs.len() == self.shaped_len()).then_some(&self.glyphs)
    }

    // Copies the shaped glyphs for `range` starting at `from` into `out` and
    // returns the index after the last one copied.
    pub(crate) fn take_shaped_glyphs(
        &self,
        from: usize,
        range: &std::ops::Range<usize>,
        out: &mut crate::glyph_scratch::GlyphScratch,
    ) -> usize {
        self.glyphs.take(from..self.shaped_len(), range, out)
    }

    // The glyphs of `run` and their typeface.
    pub(crate) fn run_glyphs(&self, run: &LineRun) -> (RunGlyphs<'_>, &Typeface) {
        (
            self.glyphs.run(run.glyphs.range()),
            &self.faces()[widen(run.face)],
        )
    }

    #[inline]
    pub(crate) fn faces(&self) -> &[Typeface] {
        if let Some(face) = self.first_face.as_ref() {
            std::slice::from_ref(face)
        } else {
            self.lines
                .extras()
                .map_or(&[], |extras| extras.faces.as_slice())
        }
    }

    pub(crate) fn set_faces(&mut self, faces: SmallOneWord<Typeface>) {
        match faces {
            SmallOne::Empty => {
                self.first_face = None;
                if let Some(extras) = self.lines.extras_mut_if_present() {
                    extras.faces.clear();
                }
            }
            SmallOne::One(face) => {
                self.first_face = Some(face);
                if let Some(extras) = self.lines.extras_mut_if_present() {
                    extras.faces.clear();
                }
            }
            SmallOne::Many(mut list) => match list.len() {
                0 => {
                    self.first_face = None;
                    if let Some(extras) = self.lines.extras_mut_if_present() {
                        extras.faces.clear();
                    }
                }
                1 => {
                    self.first_face = list.pop();
                    if let Some(extras) = self.lines.extras_mut_if_present() {
                        extras.faces.clear();
                    }
                }
                _ => {
                    self.first_face = None;
                    self.lines.extras_mut().faces = *list;
                }
            },
        }
    }

    pub(crate) fn face_index(&mut self, face: &Typeface) -> usize {
        if let Some(index) = self.faces().iter().position(|known| known == face) {
            return index;
        }
        if self.first_face.is_none()
            && self
                .lines
                .extras()
                .is_none_or(|extras| extras.faces.is_empty())
        {
            self.first_face = Some(face.clone());
            return 0;
        }
        if let Some(first) = self.first_face.take() {
            self.lines.extras_mut().faces = vec![first, face.clone()];
            return 1;
        }
        let list = &mut self.lines.extras_mut().faces;
        list.push(face.clone());
        list.len() - 1
    }

    // Empties the body while returning any spilled face list for reuse.
    pub(crate) fn clear_for_reuse(&mut self) -> SmallOneWord<Typeface> {
        let mut faces = self
            .lines
            .extras_mut_if_present()
            .map_or_else(Vec::new, |extras| std::mem::take(&mut extras.faces));
        self.clear();
        faces.clear();
        if faces.capacity() > 0 {
            SmallOne::Many(Box::new(faces))
        } else {
            SmallOne::Empty
        }
    }

    // Empties the body, keeping the storage of all but its shared glyphs.
    pub(crate) fn clear(&mut self) {
        self.first_face = None;
        self.glyphs = LaidGlyphs::default();
        self.lines.clear();
        self.glyph_reach.clear();
        self.widest = 0.0;
        self.height = 0.0;
        self.advance = 0.0;
        self.content_width = 0.0;
        self.set_flags(0);
    }

    // Gives back the room of the faces, lines and runs past four times their
    // length, as a long text left to a short one in the layout they take
    // turns in: a text with half the lines of the last keeps the room their
    // growth left. A body whose parts all sit inline holds no room to give
    // back, so a one-line text pays one test.
    pub(crate) fn give_back_room(&mut self) {
        if self.lines.spilled() {
            self.give_back_spilled_room();
        }
    }

    // Out of line: only a text of several lines, runs or faces needs it.
    #[inline(never)]
    fn give_back_spilled_room(&mut self) {
        self.lines.give_back_room();
    }

    // Whether `align` places every line at its indent whatever the width:
    // the start and the left do, of lines that run left to right.
    pub(crate) fn keeps_lines_at_indent(&self, align: TextAlign) -> bool {
        self.flags() & (FLAG_RTL | FLAG_LINES_ALIGN_APART) == 0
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
        if let Some(single) = self.lines.single() {
            let line = single.line(self.height, self.widest);
            return line_left(&line, width, align).to_bits() != single.left.to_bits();
        }
        // Placing lines that align in ways of their own tells.
        self.flag(FLAG_LINES_ALIGN_APART)
            || self.lines.any_many_line(|line| {
                line.stretch != 0.0
                    || line_left(line, width, align).to_bits() != line.left.to_bits()
            })
    }

    // Places the lines across `width` as `own` says for each, and as `align`
    // says where that is `Unspecified`. A line on its own keeps what its own
    // paragraph says too.
    pub(crate) fn align_lines_apart(&mut self, own: &[TextAlign], width: f32, align: TextAlign) {
        self.lines.promote_many(self.line_context());
        self.lines.set_aligns(own);
        self.set_flag(FLAG_LINES_ALIGN_APART, true);
        self.align_lines(width, align);
    }

    // Places each line across `width` as `align` says, stretching justified
    // lines to the width. True when a line moved or stretched, moving its
    // glyphs.
    pub(crate) fn align_lines(&mut self, width: f32, align: TextAlign) -> bool {
        self.set_flag(FLAG_OFF_INDENT, false);
        let (height, widest) = (self.height, self.widest);
        if let Some(single) = self.lines.single_mut() {
            let line = single.line(height, widest);
            let free = width - line.width;
            let justified = align == TextAlign::Justify && free != 0.0 && line.flags.stretches();
            if !justified {
                let next_left = line_left(&line, width, align);
                let moved = next_left.to_bits() != single.left.to_bits();
                single.left = next_left;
                if next_left.to_bits() != 0 {
                    self.set_flag(FLAG_OFF_INDENT, true);
                }
                return moved;
            }
            let ctx = self.line_context();
            self.lines.promote_many(ctx);
        }
        let mut moved = false;
        let mut off_indent = false;
        let count = self.lines.len();
        let first_face = self.first_face.as_ref().map(std::slice::from_ref);
        for index in 0..count {
            let Some((line, runs, extra_faces)) = self.lines.line_and_runs_mut(index) else {
                break;
            };
            let faces = first_face.unwrap_or(extra_faces);
            let align = line.flags.align_in(align);
            let (before_left, before_stretch) = (line.left, line.stretch);
            line.stretch = 0.0;
            for run in runs.iter_mut() {
                run.word_spacing = 0.0;
                run.shift = 0.0;
            }
            let free = width - line.indent - line.width;
            // Justified text stretches or shrinks the spaces of each line but
            // the last of its paragraph, as Android's inter-word justification
            // does.
            let justified = align == TextAlign::Justify && free != 0.0 && line.flags.stretches();
            let stretched = justified && justify_line(line, runs, free, faces, &self.glyphs);
            line.left = if stretched {
                0.0
            } else {
                line_left(line, width, align)
            };
            moved |= line.left.to_bits() != before_left.to_bits()
                || line.stretch.to_bits() != before_stretch.to_bits();
            if line.stretch != 0.0 || line.left.to_bits() != line.indent.to_bits() {
                off_indent = true;
            }
        }
        if off_indent {
            self.set_flag(FLAG_OFF_INDENT, true);
        }
        moved
    }
}

// Spreads `free` width over the spaces of the visible text of `line`;
// false when the line has none.
fn justify_line(
    line: &mut LayoutLine,
    runs: &mut [LineRun],
    free: f32,
    faces: &[Typeface],
    glyphs: &LaidGlyphs,
) -> bool {
    let visible_end = widen(line.visible_end);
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

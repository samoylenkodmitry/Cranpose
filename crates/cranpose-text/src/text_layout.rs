use std::{
    ops::Range,
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    },
};

use cranpose_ui_graphics::{Rect, whole};

use crate::{
    bidi_level::BidiLevel,
    glyph_id::GlyphId,
    glyph_ink::{InkReach, find_ink_past_lines, may_ink_past_lines, outline_box_cached},
    index_range::{IndexRange, widen},
    laid_glyphs::RunGlyphs,
    layout_body::LayoutBody,
    line_flags::LineFlags,
    line_runs::font_extent,
    paragraph::TextAlign,
    placeholder_box::PlaceholderBox,
    shaped_glyphs::GlyphOffset,
    synthesized_style::SynthesizedStyle,
    typeface::Typeface,
};

/// A paragraph laid out in lines: glyph runs placed for drawing, and the
/// queries of Compose's `TextLayoutResult`. Distances are in pixels from the
/// layout's top left corner; offsets are byte offsets in the text. The
/// default is empty, ready for [`TextLayouter::layout_into`].
///
/// [`TextLayouter::layout_into`]: crate::TextLayouter::layout_into
#[derive(Clone, Debug, Default)]
pub struct TextLayout {
    // The lines and glyphs, shared by the copies aligned at other widths
    // while their lines keep their places.
    pub(crate) body: Arc<LayoutBody>,
    pub(crate) width: f32,
    // The width the lines wrap at.
    pub(crate) wrap: f32,
    pub(crate) did_overflow_width: bool,
    // Whether a glyph asks a bold or an italic of a face that lacks it.
    // Kept beside the body, so the paint of a text that asks none does not
    // load the body.
    pub(crate) synthesizes: bool,
    pub(crate) has_glyphs: bool,
}

const _: () = assert!(
    size_of::<TextLayout>() <= 24,
    "TextLayout stays at most 24 B"
);

impl PartialEq for TextLayout {
    fn eq(&self, other: &Self) -> bool {
        // Copies that share a body hold the same lines and glyphs. A text
        // laid out again into the same lines draws the same, though it
        // takes a new id.
        (Arc::ptr_eq(&self.body, &other.body) || self.body == other.body)
            && self.width == other.width
            && self.did_overflow_width == other.did_overflow_width
    }
}

// The id the next layout made or aligned takes.
static NEXT_ID: AtomicU32 = AtomicU32::new(1);

// A new id for a layout whose glyphs or positions changed.
pub(crate) fn next_id() -> u32 {
    NEXT_ID.fetch_add(1, Ordering::Relaxed).max(1)
}

// Updates `body.glyph_reach` in place from its lines and any ink past them.
pub(crate) fn update_glyph_reach(body: &mut LayoutBody, reach: InkReach) {
    let (left, right) = body.lines_reach();
    let lines = Rect {
        x: left,
        y: 0.0,
        width: right - left,
        height: 0.0,
    };
    body.glyph_reach = if may_ink_past_lines(body, reach) {
        find_ink_past_lines(body, (left, right), reach).map_or(lines, |past| lines.union(past))
    } else {
        lines
    };
}

// Aligns `body`'s lines for `width` and `align`, refreshing its glyph reach
// and id when any line actually moved.
#[inline(never)]
pub(crate) fn align_body_in_place(body: &mut LayoutBody, width: f32, align: TextAlign) {
    if body.align_lines(width, align) {
        let ink_reach = body.ink_reach();
        update_glyph_reach(body, ink_reach);
        body.set_id(next_id());
    }
}

// Widths from `min` up to but not including `max`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct WidthRange {
    pub(crate) min: f32,
    pub(crate) max: f32,
}

impl WidthRange {
    pub(crate) const ALL: Self = Self {
        min: f32::NEG_INFINITY,
        max: f32::INFINITY,
    };

    // The range of the widths that are `width` less.
    pub(crate) fn less(self, width: f32) -> Self {
        Self {
            min: self.min - width,
            max: self.max - width,
        }
    }

    // Narrows the range to the widths from `min` up to `max`.
    pub(crate) fn narrow(&mut self, min: f32, max: f32) {
        self.min = self.min.max(min);
        self.max = self.max.min(max);
    }
}

// A run of one typeface, size and bidi level inside a line, in visual order.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct LineRun {
    pub(crate) text: IndexRange,
    pub(crate) glyphs: IndexRange,
    pub(crate) face: u32,
    pub(crate) size: f32,
    // Extra width of each cluster, half on each side.
    pub(crate) spacing: f32,
    // In a justified line, how many of the run's glyphs are spaces before
    // the line's trailing whitespace and the extra width each of them takes.
    pub(crate) spaces: u16,
    pub(crate) word_spacing: f32,
    // How far the run's baseline sits above the line's.
    pub(crate) baseline_shift: f32,
    pub(crate) level: BidiLevel,
    // The left edge from the line's left edge and the width, before
    // justification, and how far justification moves the run right.
    pub(crate) x: f32,
    pub(crate) width: f32,
    pub(crate) shift: f32,
}

// One cluster of a run, left to right: the offset its text starts at, its
// glyphs within the run and its width with the run's spacing.
struct Cluster {
    offset: usize,
    glyphs: Range<usize>,
    width: f32,
}

impl LineRun {
    // The left edge from the line's left edge.
    pub(crate) fn left(&self) -> f32 {
        self.x + self.shift
    }

    // The right edge from the line's left edge.
    pub(crate) fn right(&self) -> f32 {
        self.left() + self.width + self.word_spacing * f32::from(self.spaces)
    }

    // Whether the text from `start` to `end` holds all of the run, whose first
    // and last cluster then reach from `left` to `right`. They do not in a
    // justified line: its last spaces are wider too, and `right` does not
    // count them.
    fn is_whole_in(&self, start: usize, end: usize) -> bool {
        let (first, last) = (self.text.start(), self.text.end());
        start <= first
            && last <= end
            && start < last
            && first < end
            && self.glyphs.start() < self.glyphs.end()
            && self.word_spacing == 0.0
    }

    // Pixels per design unit of `face`, the run's typeface.
    fn scale(&self, face: &Typeface) -> f32 {
        self.size / f32::from(face.units_per_em())
    }

    // The run's clusters left to right, of its `glyphs` in its typeface
    // `face`.
    fn clusters<'a>(
        &'a self,
        glyphs: RunGlyphs<'a>,
        face: &Typeface,
    ) -> impl Iterator<Item = Cluster> + 'a {
        let scale = self.scale(face);
        let space = face.space();
        let mut at = 0;
        std::iter::from_fn(move || {
            let first = glyphs.get(at)?;
            let start = at;
            let mut width = self.spacing;
            while let Some(glyph) = glyphs
                .get(at)
                .filter(|glyph| glyph.cluster == first.cluster)
            {
                width += font_units(glyph.advance) * scale;
                if space == Some(glyph.id()) {
                    width += self.word_spacing;
                }
                at += 1;
            }
            Some(Cluster {
                offset: first.text_offset(),
                glyphs: start..at,
                width,
            })
        })
    }

    // The run's clusters left to right, each with its left edge from the
    // run's left edge and the offset where its text ends: where the next
    // cluster in text order starts.
    fn cluster_spans<'a>(
        &'a self,
        (glyphs, face): (RunGlyphs<'a>, &Typeface),
    ) -> impl Iterator<Item = (f32, Cluster, usize)> + 'a {
        let mut clusters = self.clusters(glyphs, face).peekable();
        let mut left = 0.0;
        let mut previous = None;
        std::iter::from_fn(move || {
            let cluster = clusters.next()?;
            let end = if self.level.is_rtl() {
                previous.unwrap_or_else(|| self.text.end())
            } else {
                clusters
                    .peek()
                    .map_or_else(|| self.text.end(), |next| next.offset)
            };
            previous = Some(cluster.offset);
            let at = left;
            left += cluster.width;
            Some((at, cluster, end))
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct LayoutLine {
    pub(crate) text: IndexRange,
    // The end of the text before the line's trailing whitespace.
    pub(crate) visible_end: u32,
    pub(crate) runs: IndexRange,
    pub(crate) top: f32,
    pub(crate) baseline: f32,
    pub(crate) bottom: f32,
    // The left edge of the line's visible text, its indent, its width
    // before justification and what justification adds to it.
    pub(crate) left: f32,
    pub(crate) indent: f32,
    pub(crate) width: f32,
    pub(crate) stretch: f32,
    // The level of the paragraph the line is in.
    pub(crate) level: BidiLevel,
    pub(crate) flags: LineFlags,
}

impl LayoutLine {
    // The right edge of the visible text.
    pub(crate) fn right(&self) -> f32 {
        self.left + self.width + self.stretch
    }
}

/// Which of its two places a caret takes where the text before and after it
/// runs in different directions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaretDirection {
    /// The place of the paragraph's direction: Compose's
    /// `usePrimaryDirection = true`.
    Primary,
    /// The other place.
    Secondary,
}

/// The glyphs of one run of a line, ready to draw.
pub struct GlyphRun<'a> {
    /// The typeface the glyphs come from.
    pub typeface: &'a Typeface,
    /// The font size in pixels.
    pub size: f32,
    pub(crate) glyphs: RunGlyphs<'a>,
    pub(crate) offsets: Option<&'a [GlyphOffset]>,
    pub(crate) run: LineRun,
    pub(crate) pen: f32,
    pub(crate) baseline: f32,
}

/// A plain horizontal glyph run (no per-glyph positioning offsets or extra
/// spacing), ready to place along one baseline.
pub struct PlainGlyphRun<'a> {
    /// The typeface the glyphs come from.
    pub typeface: &'a Typeface,
    /// The font size in pixels.
    pub size: f32,
    /// Where the run's baseline sits, from the layout's top edge.
    pub baseline: f32,
    /// Pull iterator of `(GlyphId, x)` pairs left to right.
    pub glyphs: crate::PlainRunGlyphs<'a>,
}

/// A glyph placed in a layout.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PositionedGlyph {
    /// The glyph.
    pub id: GlyphId,
    /// Where its origin sits, from the layout's left edge.
    pub x: f32,
    /// Where its origin sits, from the layout's top edge.
    pub y: f32,
    /// The offset in the text of the character it draws, the first of its
    /// cluster.
    pub offset: usize,
}

impl<'a> GlyphRun<'a> {
    /// Each glyph with the position of its origin in the layout, left to
    /// right.
    pub fn positions(&self) -> impl Iterator<Item = PositionedGlyph> + '_ {
        let run = &self.run;
        let baseline = self.baseline - run.baseline_shift;
        let scale = run.scale(self.typeface);
        let mut pen = self.pen;
        run.clusters(self.glyphs, self.typeface)
            .flat_map(move |cluster| {
                let mut x = pen + run.spacing / 2.0;
                pen += cluster.width;
                cluster.glyphs.filter_map(move |index| {
                    let glyph = self.glyphs.get(index)?;
                    let drawn = self
                        .offsets
                        .and_then(|offsets| offsets.get(index))
                        .copied()
                        .unwrap_or_default();
                    let at = x + font_units(drawn.x) * scale;
                    x += font_units(glyph.advance) * scale;
                    Some(PositionedGlyph {
                        id: glyph.id(),
                        x: at,
                        y: baseline - font_units(drawn.y) * scale,
                        offset: cluster.offset,
                    })
                })
            })
    }

    /// Visits each glyph with the position of its origin in the layout, left to
    /// right.
    #[inline]
    pub fn for_each_position(&self, mut visit: impl FnMut(PositionedGlyph)) {
        let Some(mut plain) = self.plain_glyphs() else {
            self.for_each_positioned_slow(&mut visit);
            return;
        };
        let y = self.baseline - self.run.baseline_shift;
        while let Some((id, x, cluster)) = plain.next_with_cluster() {
            visit(PositionedGlyph {
                id,
                x,
                y,
                offset: usize::try_from(cluster).unwrap_or(usize::MAX),
            });
        }
    }

    /// Pull iterator of `(GlyphId, x)` pairs left to right when the run carries
    /// no per-glyph offsets or extra spacing, or `None` when callers must fall
    /// back to [`Self::for_each_position`].
    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    pub fn plain_glyphs(&self) -> Option<crate::PlainRunGlyphs<'a>> {
        let run = &self.run;
        if self.offsets.is_some() || run.spacing != 0.0 || run.word_spacing != 0.0 {
            return None;
        }
        self.glyphs.plain_glyphs(self.pen, run.scale(self.typeface))
    }

    // One copy for all callers: runs with offsets or spacing are rare.
    #[cold]
    #[inline(never)]
    fn for_each_positioned_slow(&self, visit: &mut dyn FnMut(PositionedGlyph)) {
        for glyph in self.positions() {
            visit(glyph);
        }
    }

    /// Whether any glyph in this run carries a per-glyph positioning offset.
    pub fn has_offsets(&self) -> bool {
        self.offsets.is_some()
    }

    /// The text the run draws.
    pub fn text(&self) -> Range<usize> {
        self.run.text.range()
    }

    /// Where the run's baseline sits, from the layout's top edge.
    pub fn baseline(&self) -> f32 {
        self.baseline - self.run.baseline_shift
    }

    /// The run's left and right edges, from the layout's left edge.
    pub fn edges(&self) -> (f32, f32) {
        (self.pen, self.pen + self.run.right() - self.run.left())
    }
}

impl TextLayout {
    // Lays the layout out again between `widths`: `fill` fills its body, in
    // the body's own storage when no copy shares it, and gives the width its
    // lines wrap at, how the ink of its glyphs reaches and what they ask of
    // their faces.
    pub(crate) fn refill(
        &mut self,
        widths: (f32, f32),
        fill: impl FnOnce(&mut LayoutBody) -> (f32, (InkReach, SynthesizedStyle)),
    ) {
        if Arc::get_mut(&mut self.body).is_none() {
            self.body = Arc::default();
        }
        let body = Arc::make_mut(&mut self.body);
        let (ink_reach, synthesized);
        (self.wrap, (ink_reach, synthesized)) = fill(body);
        body.set_ink_reach(ink_reach);
        body.set_synthesized(synthesized);
        self.synthesizes = synthesized != SynthesizedStyle::default();
        self.has_glyphs = body.glyphs.len() > 0;
        body.set_draw_flags((self.synthesizes, self.has_glyphs));
        self.width = body.width_between(widths.0, widths.1);
        self.did_overflow_width = body.widest > self.width || self.width > widths.1;
        update_glyph_reach(body, ink_reach);
        body.set_id(next_id());
    }

    /// Whether another layout, a copy or one aligned at other widths, holds
    /// this layout's lines and glyphs: [`crate::TextLayouter::layout_into`]
    /// then lays text out into new storage.
    pub fn shares_lines(&self) -> bool {
        Arc::strong_count(&self.body) > 1
    }

    // The body, which the layouter reads glyphs shaped before from.
    pub(crate) fn body(&self) -> &LayoutBody {
        &self.body
    }

    /// A number this layout's glyphs and positions go by: a layout laid out
    /// or aligned again takes a new one, so a renderer keys what it drew of
    /// a layout by it; a clone keeps it.
    pub fn id(&self) -> u32 {
        self.body.id()
    }

    /// Whether the text laid out again between `min_width` and `max_width`,
    /// with the rest of its input the same, breaks into the same lines:
    /// [`TextLayout::align`] then gives that layout without laying the text
    /// out again.
    pub fn holds(&self, min_width: f32, max_width: f32) -> bool {
        self.holds_wrap(self.body.wrap_width(min_width, max_width))
    }

    // Whether lines that wrap at `wrap` are this layout's: a hold ends where
    // the comparisons of a fresh layout change, and a layout without one
    // stands only for the width it wraps at.
    fn holds_wrap(&self, wrap: f32) -> bool {
        self.body.holds_wrap(self.wrap, wrap)
    }

    /// The width the paragraph takes laid out between `min_width` and
    /// `max_width`: its max intrinsic width rounded up to whole device
    /// pixels within them, the max when they are equal, and its widest line
    /// rounded up to whole device pixels within them when its lines wrap.
    pub fn width_between(&self, min_width: f32, max_width: f32) -> f32 {
        self.body.width_between(min_width, max_width)
    }

    /// The max widths, from `.0` up to and with `.1`, at which the paragraph
    /// laid out from `min_width` keeps its width and its lines: every width
    /// when its width follows no max, every width from its own when its text
    /// fits, else the widths its lines wrap the same at below the width it
    /// fits at, or only the one it wraps at when those are not known or its
    /// widest line is wider than that one: its width is then the one it
    /// wraps at, and moves with it.
    pub fn max_widths_kept(&self, min_width: f32) -> (f32, f32) {
        self.body
            .max_widths_kept_at(min_width, self.wrap, self.width)
    }

    /// Places the lines across the width the paragraph takes between
    /// `min_width` and `max_width` as `align` says, for widths the layout
    /// [holds](TextLayout::holds).
    pub fn align(&mut self, min_width: f32, max_width: f32, align: TextAlign) {
        self.place(
            self.body.wrap_width(min_width, max_width),
            (min_width, max_width),
            align,
        );
    }

    /// [Aligns](TextLayout::align) the lines between `min_width` and
    /// `max_width` when the layout [holds](TextLayout::holds) there; `false`,
    /// leaving the layout as it was, when it does not.
    pub fn try_align(&mut self, min_width: f32, max_width: f32, align: TextAlign) -> bool {
        let wrap = self.body.wrap_width(min_width, max_width);
        let held = self.holds_wrap(wrap);
        if held {
            self.place(wrap, (min_width, max_width), align);
        }
        held
    }

    // Places the lines, which wrap at `wrap`, across the width the
    // paragraph takes between `(min_width, max_width)` as `align` says.
    fn place(&mut self, wrap: f32, (min_width, max_width): (f32, f32), align: TextAlign) {
        self.wrap = wrap;
        self.width = self.body.width_at(wrap, min_width);
        self.did_overflow_width = self.body.widest > self.width || self.width > max_width;
        // Lines that keep their places keep the body the copies share, and
        // the id what a renderer drew of the layout goes by.
        if self.body.lines_move(self.width, align) {
            self.move_lines(align);
        }
    }

    // Places the lines across the layout's width as `align` says. Out of
    // line: as a width animates, most lines keep their places, and a call
    // that moves none then saves no registers.
    #[inline(never)]
    fn move_lines(&mut self, align: TextAlign) {
        align_body_in_place(Arc::make_mut(&mut self.body), self.width, align);
    }

    /// The paragraph's width: its max intrinsic width rounded up to whole
    /// device pixels, within the widths it was laid out between.
    pub fn width(&self) -> f32 {
        self.width
    }

    /// The height of all lines.
    pub fn height(&self) -> f32 {
        self.body.height
    }

    /// The distance from the first line's baseline down to the next line's:
    /// the first line's height before the paragraph's edges trim it.
    pub fn line_advance(&self) -> f32 {
        self.body.advance()
    }

    /// The number of lines, at least one.
    pub fn line_count(&self) -> usize {
        self.body.lines.len()
    }

    /// How far the visible text of the lines reaches across: the left edge
    /// of the leftmost line's and the right edge of the rightmost line's,
    /// both zero for the empty default.
    pub fn lines_reach(&self) -> (f32, f32) {
        self.body.lines_reach()
    }

    /// The typefaces the glyphs come from.
    pub fn typefaces(&self) -> &[Typeface] {
        self.body.faces()
    }

    /// Whether the text has a glyph to draw. An empty text has none.
    #[inline]
    pub fn has_glyphs(&self) -> bool {
        self.has_glyphs
    }

    /// The bold and the italic the glyphs ask of faces that lack them, which
    /// a renderer synthesizes and which spread their ink.
    pub fn synthesized_style(&self) -> SynthesizedStyle {
        if self.synthesizes {
            self.body.synthesized()
        } else {
            SynthesizedStyle::default()
        }
    }

    /// How far the glyphs reach, in pixels from the layout's top left
    /// corner: across, the visible text of the lines and the ink a glyph puts
    /// past it, as the overhang of an `f` that ends a line does; down, from
    /// the top, or the ink above it, to the lowest ink, at the top when the
    /// glyphs ink no lower than the box. A renderer joins it with the box it
    /// draws the text in.
    pub fn glyph_reach(&self) -> Rect {
        self.body.glyph_reach
    }

    /// The box around the outlines of the glyphs, in pixels from the
    /// layout's top left corner, in the places the lines give them: where
    /// filled glyphs put ink, a stacked mark's above the ascent and an
    /// overhang's past the advances included. `None` when no glyph inks or
    /// the font of one gives no box for it. Found at the first call and
    /// kept with the lines, which copies of the layout share.
    pub fn outline_box(&self) -> Option<Rect> {
        outline_box_cached(self.body.id(), &self.body)
    }

    /// Whether the text had more lines than the line limit: Compose's
    /// `didOverflowHeight` of a layout the line limit cut.
    pub fn did_overflow_height(&self) -> bool {
        self.body.did_overflow_height()
    }

    /// Whether the paragraph is wider than the widest it was laid out at, or
    /// a line wider than the paragraph: Compose's `didOverflowWidth`.
    pub fn did_overflow_width(&self) -> bool {
        self.did_overflow_width
    }

    /// Whether `line` shows an ellipsis in place of text.
    pub fn is_line_ellipsized(&self, line: usize) -> bool {
        self.body.line(line).flags.is_ellipsized()
    }

    /// The offset where `line` starts. Panics when `line` is out of range, as
    /// Compose throws.
    pub fn line_start(&self, line: usize) -> usize {
        self.body.line(line).text.start()
    }

    /// The offset where `line` ends, after its line break and trailing
    /// whitespace.
    pub fn line_end(&self, line: usize) -> usize {
        self.body.line(line).text.end()
    }

    /// The offset where the visible text of `line` ends, before its line
    /// break and trailing whitespace: Compose's `getLineEnd(line, true)`.
    pub fn line_visible_end(&self, line: usize) -> usize {
        widen(self.body.line(line).visible_end)
    }

    /// The top of `line`.
    pub fn line_top(&self, line: usize) -> f32 {
        self.body.line(line).top
    }

    /// The bottom of `line`.
    pub fn line_bottom(&self, line: usize) -> f32 {
        self.body.line(line).bottom
    }

    /// The baselines of the first and the last line.
    #[inline]
    pub fn baselines(&self) -> (f32, f32) {
        self.body.lines.baselines()
    }

    /// The baseline of `line`.
    pub fn line_baseline(&self, line: usize) -> f32 {
        self.body.lines.baseline(line)
    }

    /// The left edge of the visible text of `line`.
    pub fn line_left(&self, line: usize) -> f32 {
        self.body.line(line).left
    }

    /// The right edge of the visible text of `line`.
    pub fn line_right(&self, line: usize) -> f32 {
        self.body.line(line).right()
    }

    /// The line that holds `offset`; the last line for the end of the text.
    pub fn line_for_offset(&self, offset: usize) -> usize {
        self.body
            .lines
            .partition_point_lines(self.body.height, self.body.widest, |line| {
                line.text.end() <= offset
            })
            .min(self.body.lines.len() - 1)
    }

    /// The line at height `y`, the first above the text and the last below it.
    pub fn line_for_vertical_position(&self, y: f32) -> usize {
        self.body
            .lines
            .partition_point_lines(self.body.height, self.body.widest, |line| line.bottom <= y)
            .min(self.body.lines.len() - 1)
    }

    /// The x of a caret at `offset`. Where the text before and after `offset`
    /// runs in different directions the caret has two places, and `direction`
    /// picks one.
    pub fn horizontal_position(&self, offset: usize, direction: CaretDirection) -> f32 {
        self.position_on_line(self.line_for_offset(offset), offset, direction)
    }

    /// The x of a caret at `offset` on `line`, which holds `offset` or ends at
    /// it: where a line wraps inside a word, its end and the start of the next
    /// line are one offset.
    pub fn horizontal_position_on_line(&self, line: usize, offset: usize) -> f32 {
        self.position_on_line(line, offset, CaretDirection::Primary)
    }

    fn position_on_line(&self, line_index: usize, offset: usize, direction: CaretDirection) -> f32 {
        let line = self.body.line(line_index);
        match self.run_at_caret(line_index, offset, direction) {
            Some(run) => line.left + self.caret_in_run(&run, offset),
            None if line.level.is_rtl() => line.right(),
            None => line.left,
        }
    }

    // The run that a caret at `offset` stands in or beside; `None` on a line
    // with no run there.
    fn run_at_caret(
        &self,
        line_index: usize,
        offset: usize,
        direction: CaretDirection,
    ) -> Option<LineRun> {
        let runs = self.body.line_runs(line_index);
        let after = runs
            .iter()
            .find(|run| run.text.start() <= offset && offset < run.text.end());
        let before = runs
            .iter()
            .find(|run| run.text.start() < offset && offset <= run.text.end());
        match (before, after) {
            (Some(before), Some(after)) if before.level != after.level => {
                let level = self.body.line(line_index).level;
                if (before.level == level) == (direction == CaretDirection::Primary) {
                    Some(*before)
                } else {
                    Some(*after)
                }
            }
            (_, Some(run)) | (Some(run), None) => Some(*run),
            (None, None) => None,
        }
    }

    /// The offset of the caret nearest to the point `x`, `y`.
    pub fn offset_for_position(&self, x: f32, y: f32) -> usize {
        let line_index = self.line_for_vertical_position(y);
        let line = self.body.line(line_index);
        let runs = self.body.line_runs(line_index);
        let local = x - line.left;
        let Some(run) = runs
            .iter()
            .find(|run| local < run.right())
            .or_else(|| runs.last())
        else {
            return line.text.start();
        };
        self.offset_in_run(run, local - run.left())
    }

    /// The number of glyphs the layout holds, those its lines leave out too.
    pub fn glyph_count(&self) -> usize {
        self.body.glyphs.len()
    }

    /// The glyph runs of `line`, left to right.
    pub fn glyph_runs(&self, line: usize) -> impl Iterator<Item = GlyphRun<'_>> + '_ {
        self.body.glyph_runs(line)
    }

    /// The sole plain horizontal run when the layout is a compact single-line,
    /// single-face paragraph without per-glyph offsets.
    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    pub fn single_plain_run(&self) -> Option<PlainGlyphRun<'_>> {
        self.body.single_plain_run()
    }

    /// Compact visual fingerprint of `line` (horizontal placement, width,
    /// stretch, and text length), independent of vertical baseline.
    #[inline]
    pub fn line_fingerprint(&self, line: usize) -> u64 {
        self.body.line_fingerprint(line)
    }

    /// Whether `line` in this layout places the exact same glyphs, advances,
    /// offsets, typefaces, sizes, horizontal coordinates, and spacing as
    /// `other_line` in `other`, apart from vertical baseline position.
    #[inline]
    pub fn line_matches_glyphs(&self, line: usize, other: &Self, other_line: usize) -> bool {
        self.body.line_matches_glyphs(line, &other.body, other_line)
    }

    /// Whether every glyph's ink stays within its line's vertical band and
    /// carries no per-glyph positioning offsets.
    #[inline]
    pub fn glyphs_stay_within_lines(&self) -> bool {
        !may_ink_past_lines(&self.body, self.body.ink_reach())
    }

    /// The box of the character at `offset`, across its line: Compose's
    /// `getBoundingBox`. A zero-width box at the caret for an offset with no
    /// character, such as the end of the text.
    pub fn bounding_box(&self, offset: usize) -> Rect {
        let line_index = self.line_for_offset(offset);
        let line = self.body.line(line_index);
        let runs = self.body.line_runs(line_index);
        let found = runs.iter().find_map(|run| {
            run.cluster_spans(self.body.run_glyphs(run))
                .find(|(_, cluster, end)| (cluster.offset..*end).contains(&offset))
                .map(|(left, cluster, _)| (run.left() + left, cluster.width))
        });
        let (x, width) = found.unwrap_or_else(|| {
            (
                self.horizontal_position(offset, CaretDirection::Primary) - line.left,
                0.0,
            )
        });
        Rect {
            x: line.left + x,
            y: line.top,
            width,
            height: line.bottom - line.top,
        }
    }

    /// The caret at `offset` as a zero-width rectangle across its line:
    /// Compose's `getCursorRect`.
    pub fn cursor_rect(&self, offset: usize) -> Rect {
        let line = self.body.line(self.line_for_offset(offset));
        Rect {
            x: self.horizontal_position(offset, CaretDirection::Primary),
            y: line.top,
            width: 0.0,
            height: line.bottom - line.top,
        }
    }

    /// Pushes onto `rects` the rectangles that cover the text from `start`
    /// to `end` line by line, one for each stretch of it that runs in one
    /// direction, within the paragraph's width or its visible text: Compose's
    /// `getPathForRange` as rectangles. The spaces a wrapped line ends with
    /// hang past the widest line, which they do not widen, and cover nothing
    /// there.
    pub fn selection_rects(&self, start: usize, end: usize, rects: &mut Vec<Rect>) {
        let width = self.width;
        for line_index in self.line_for_offset(start)..self.body.lines.len() {
            let line = self.body.line(line_index);
            if line.text.start() >= end {
                break;
            }
            if line.text.end() <= start {
                continue;
            }
            let mut open: Option<(f32, f32)> = None;
            let runs = self.body.line_runs(line_index);
            for run in runs.iter() {
                if run.is_whole_in(start, end) {
                    let from = open.map_or_else(|| run.left(), |(from, _)| from);
                    open = Some((from, run.right()));
                    continue;
                }
                for (left, cluster, cluster_end) in run.cluster_spans(self.body.run_glyphs(run)) {
                    let x = run.left() + left;
                    let covered = cluster.offset < end && cluster_end > start;
                    match (covered, open) {
                        (true, Some((from, _))) => open = Some((from, x + cluster.width)),
                        (true, None) => open = Some((x, x + cluster.width)),
                        (false, Some(span)) => {
                            push_span(rects, (&line, width), span);
                            open = None;
                        }
                        (false, None) => {}
                    }
                }
            }
            if let Some(span) = open {
                push_span(rects, (&line, width), span);
            }
        }
    }

    // Where the placeholder of `held` whose text starts at `offset` sits, for a
    // layout on a grid of `grid` device pixels a pixel; `None` where the line
    // limit or an ellipsis cuts it off.
    pub(crate) fn placeholder_rect(
        &self,
        offset: usize,
        held: &PlaceholderBox,
        grid: f32,
    ) -> Option<Rect> {
        let index = self.line_for_offset(offset);
        let (line, runs) = (self.body.line(index), self.body.line_runs(index));
        let run = runs
            .iter()
            .find(|run| run.text.start() == offset && run.text.end() > offset)?;
        let (_, face) = self.body.run_glyphs(run);
        let extent = font_extent(face, run.scale(face));
        Some(Rect {
            x: line.left + run.left(),
            y: held.top_in_line((line.top, line.baseline, line.bottom), extent, grid),
            width: held.width,
            height: whole::ceil(held.height * grid) / grid,
        })
    }

    // The caret x of `offset` inside `run`, from the line's left edge.
    fn caret_in_run(&self, run: &LineRun, offset: usize) -> f32 {
        let (glyphs, face) = self.body.run_glyphs(run);
        let clusters = run.clusters(glyphs, face);
        let width = |cluster: Cluster| cluster.width;
        if run.level.is_rtl() {
            let before = clusters.skip_while(|cluster| cluster.offset >= offset);
            run.right() - before.map(width).sum::<f32>()
        } else if run.is_whole_in(0, offset) {
            run.right()
        } else {
            let before = clusters.take_while(|cluster| cluster.offset < offset);
            run.left() + before.map(width).sum::<f32>()
        }
    }

    // The offset nearest to `x` pixels from the left edge of `run`: each
    // cluster's left half gives the offset on its left.
    fn offset_in_run(&self, run: &LineRun, x: f32) -> usize {
        for (left, cluster, end) in run.cluster_spans(self.body.run_glyphs(run)) {
            if x < left + cluster.width / 2.0 {
                return if run.level.is_rtl() {
                    end
                } else {
                    cluster.offset
                };
            }
        }
        if run.level.is_rtl() {
            run.text.start()
        } else {
            run.text.end()
        }
    }
}

// Adds the rectangle of `line` from `left` to `right`, from the line's left
// edge.
// Pushes the rectangle of `line` from `left` to `right` within the
// paragraph's `width`, or past it as far as the line's visible text reaches.
fn push_span(rects: &mut Vec<Rect>, (line, width): (&LayoutLine, f32), (left, right): (f32, f32)) {
    let (low, high) = (line.left.min(0.0), width.max(line.left + line.width));
    let (left, right) = (
        (line.left + left).clamp(low, high),
        (line.left + right).clamp(low, high),
    );
    if left < right {
        rects.push(Rect {
            x: left,
            y: line.top,
            width: right - left,
            height: line.bottom - line.top,
        });
    }
}

// A distance in font design units as a float, exact for every value under
// 2^24: shaped values lie far inside it for any font, whose em is at most
// 16,384 units.
pub(crate) fn font_units(value: i32) -> f32 {
    value as f32
}

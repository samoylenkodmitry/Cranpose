use std::ops::Range;

use cranpose_ui_graphics::{MemoryHeadroom, whole};

use crate::{
    advance_scale::{AdvanceScale, letter_spacing},
    bidi_level::{BidiLevel, reorder_visually},
    body_lines::BuiltLines,
    break_finder::find_breaks,
    ellipsis_at::{ELLIPSIS, EllipsisAt, EllipsisCut, ellipsis_at, take_rest_of_paragraph},
    font_family_resolver::FontFamilyResolver,
    glyph_ink::{InkReach, PendingInkPast, short_line_reach},
    glyph_scratch::GlyphScratch,
    index_range::narrow,
    itemizer::{Itemizer, TextItem},
    laid_glyphs::LaidGlyphs,
    layout_body::LayoutBody,
    layout_input::{LayoutInput, ParagraphLengths},
    layout_options::TextLayoutOptions,
    line_balancer::LineBalancer,
    line_box::{LastLineBox, LineBoxInputs},
    line_breaker::{
        BreakKind, BrokenLine, LineEnd, SHOWS_HYPHENS, WrapWidths, Wrapping, break_lines,
        hard_break, has_hard_break, visible_end,
    },
    line_flags::LineFlags,
    line_hold::{fitting_hold, wrapped_hold},
    line_runs::{line_extent, place_runs},
    line_text::{LineDepth, LineEdges, LineText, before_hard_break, indent},
    paragraph::{Hyphens, ResolvedTextDirection, TextAlign},
    paragraph_intrinsics::ParagraphIntrinsics,
    paragraph_measures::ParagraphMeasures,
    script::Script,
    shaped_glyphs::ShapedGlyphs,
    shaped_item::{
        Piece, ShapedItem, face_index, hyphen, item_at, part_glyphs, set_cluster, shape_inserted,
        shape_item, spaced_width,
    },
    shaper::Shaper,
    text_layout::{LayoutLine, TextLayout, WidthRange, glyph_reach, glyph_reach_with},
    typeface::Typeface,
};
#[cfg(feature = "hyphenation")]
use crate::{hyphen_breaks::HyphenBreaks, hyphenator::Hyphenator};

/// Lays paragraphs out. Keeps its itemizer, shaper, line breaker and scratch
/// storage from one layout to the next.
#[derive(Default)]
pub struct TextLayouter {
    itemizer: Itemizer,
    shaper: Shaper,
    balancer: LineBalancer,
    items: Vec<ShapedItem>,
    // The cluster widths and break opportunities of the text laid out last,
    // which keep their storage from one text to the next.
    measures: ParagraphMeasures,
    lines: Vec<BrokenLine>,
    pieces: Vec<Piece>,
    built: BuiltLines,
    // The glyphs of the text being laid out; a layout takes them once they
    // are all placed.
    glyphs: GlyphScratch,
    // Recycled glyph and face storage kept across layouts.
    spare_glyphs: LaidGlyphs,
    faces: crate::small_one::SmallOneWord<Typeface>,
    line_box: LastLineBox,
    pending_hold: Option<WidthRange>,
    pending_shaped: usize,
    pending_ink_past: PendingInkPast,
    #[cfg(feature = "hyphenation")]
    hyphens: HyphenBreaks,
}

impl TextLayouter {
    /// Lays `input` out with the typefaces of `resolver`.
    pub fn layout(&mut self, input: &LayoutInput<'_>, resolver: &FontFamilyResolver) -> TextLayout {
        self.layout_taking(input, resolver, None)
    }

    /// Lays `input` out as [`TextLayouter::layout`] does, with the glyphs
    /// `shaped` placed for the same text in the same typefaces in place of
    /// shaping it again. Advances that round to the pixels of a size shape
    /// anew.
    pub fn relayout(
        &mut self,
        input: &LayoutInput<'_>,
        resolver: &FontFamilyResolver,
        shaped: &TextLayout,
    ) -> TextLayout {
        let shaped = (!input.lengths.advances.rounds_glyphs()).then_some(shaped);
        self.layout_taking(input, resolver, shaped)
    }

    fn layout_taking(
        &mut self,
        input: &LayoutInput<'_>,
        resolver: &FontFamilyResolver,
        shaped: Option<&TextLayout>,
    ) -> TextLayout {
        let mut faces = crate::small_one::SmallOneWord::new();
        self.shape(input, resolver, shaped, &mut faces);
        self.place(input, resolver, shaped, faces)
    }

    // Places the items just shaped in `faces` into a new layout. Out of
    // line, so the layout and the placing stay off the stack of the
    // shaping, which runs deepest.
    #[inline(never)]
    fn place(
        &mut self,
        input: &LayoutInput<'_>,
        resolver: &FontFamilyResolver,
        shaped: Option<&TextLayout>,
        faces: crate::small_one::SmallOneWord<Typeface>,
    ) -> TextLayout {
        // The body fills in its own heap storage: a body filled on the stack
        // would be copied into the layout's storage once laid out.
        let mut layout = TextLayout::default();
        layout.refill((input.min_width, input.max_width), |body| {
            body.set_faces(faces);
            let width = self.fill(input, resolver, shaped, body);
            body.give_back_room();
            (width, self.finish_glyph_reach(body))
        });
        layout
    }

    /// Lays `input` out into `layout` in place of what it held, in the
    /// storage of its lines and runs when no copy of it shares them.
    pub fn layout_into(
        &mut self,
        input: &LayoutInput<'_>,
        resolver: &FontFamilyResolver,
        layout: &mut TextLayout,
    ) {
        layout.refill((input.min_width, input.max_width), |body| {
            self.spare_glyphs = std::mem::take(&mut body.glyphs);
            let mut faces = body.clear_for_reuse();
            self.shape(input, resolver, None, &mut faces);
            body.set_faces(faces);
            let width = self.fill(input, resolver, None, body);
            body.give_back_room();
            (width, self.finish_glyph_reach(body))
        });
    }

    #[inline]
    fn finish_glyph_reach(
        &mut self,
        layout: &mut LayoutBody,
    ) -> (InkReach, crate::synthesized_style::SynthesizedStyle) {
        let (ink, synthesized) = self.shaper.take_ink_reach();
        let past = std::mem::take(&mut self.pending_ink_past);
        layout.glyph_reach = match past {
            PendingInkPast::Scan => glyph_reach(layout, ink),
            _ if layout.glyphs.has_offsets() => glyph_reach(layout, ink),
            past => glyph_reach_with(layout, ink, past),
        };
        (ink, synthesized)
    }

    // Lays the items just shaped of `input` out into `layout`, with what
    // `shaped` holds when given, and returns the width its lines are placed
    // across. Out of line, as `place` is.
    #[inline(never)]
    fn fill(
        &mut self,
        input: &LayoutInput<'_>,
        resolver: &FontFamilyResolver,
        shaped: Option<&TextLayout>,
        layout: &mut LayoutBody,
    ) -> f32 {
        let options = input.options.normalized();
        (self.pending_shaped, self.pending_hold) = (self.glyphs.len(), None);
        self.pending_ink_past = PendingInkPast::Scan;
        layout.glyphs = shaped
            .and_then(|shaped| shaped.body().shaped_glyphs())
            .cloned()
            .unwrap_or_default();
        let lengths = input.lengths;
        let text = input.text;
        // The piece of a text of one item with no line break and no
        // whitespace at its end, which is its line when it fits.
        let mut lone = (self.items.len() == 1
            && !has_hard_break(text)
            && visible_end(text, 0, text.len()) == text.len())
        .then(|| self.lone_piece(input, layout));
        // The width up to the trailing whitespace of a text with no line
        // break: its one paragraph.
        let unbroken = if let Some(piece) = &lone {
            Some(piece.width)
        } else {
            self.measure_widths(input, layout.faces());
            (!has_hard_break(text)).then(|| {
                self.measures
                    .widths
                    .width(0, visible_end(text, 0, text.len()))
            })
        };
        let widest = unbroken.map_or_else(
            || self.widest_paragraph(input),
            |width| width.max(0.0) + lengths.first_line_indent,
        );
        layout.content_width = lengths.whole_width(widest);
        layout.set_follows_max(options.soft_wrap || options.overflow.is_ellipsis());
        let width = layout.wrap_width(input.min_width, input.max_width);
        let fitting = lengths.fit_slack().map_or(width, |slack| width + slack);
        let wrap = WrapWidths {
            width: if options.soft_wrap {
                fitting
            } else {
                f32::INFINITY
            },
            first_indent: lengths.first_line_indent,
            rest_indent: lengths.rest_line_indent,
        };
        // Most text is one line that fits, its width with its indent; it
        // needs no break opportunities.
        let fits = unbroken
            .map(|line| line + wrap.first_indent)
            .filter(|&line| line <= wrap.width);
        // A lone item that fits with no ellipsis is the line, and needs no
        // cluster widths.
        if let Some(line) = fits.filter(|&line| line <= fitting)
            && let Some(piece) = lone.take()
        {
            let mut hold = fitting_hold(&options, line);
            if ellipsis_at(&options).is_some() {
                hold.narrow(line, f32::INFINITY);
            }
            self.pending_hold = Some(hold);
            self.lay_out_one_line(input, resolver, piece, fitting, layout);
            return width;
        }
        if lone.is_some() {
            self.measure_widths(input, layout.faces());
        }
        self.fill_lines(input, (&options, wrap, fitting), resolver, fits, layout);
        width
    }

    // Breaks the text `fill` measured into lines of `width`, the one line it
    // `fits` on, that wide with its indent, when it does, and lays them out.
    // Out of line: most text is
    // one line that `fill` lays out itself, and a frame that lays out only
    // such text runs none of this.
    #[inline(never)]
    fn fill_lines(
        &mut self,
        input: &LayoutInput<'_>,
        (options, wrap, width): (&TextLayoutOptions, WrapWidths, f32),
        resolver: &FontFamilyResolver,
        fits: Option<f32>,
        layout: &mut LayoutBody,
    ) {
        let text = input.text;
        if let Some(line) = fits {
            self.pending_hold = Some(fitting_hold(options, line));
            self.lines.clear();
            self.lines.push(BrokenLine::plain(0..text.len()));
        } else {
            self.wrap_lines(input, options, wrap, layout);
        }
        layout.set_did_overflow_height(self.lines.len() > options.max_lines);
        if layout.did_overflow_height() && ellipsis_at(options).is_some() {
            let last = options.max_lines - 1;
            take_rest_of_paragraph(&mut self.lines, text, &self.measures.breaks, last);
        }
        self.lines.truncate(options.max_lines);
        self.build_lines(input, options, resolver, width, layout);
    }

    // Breaks `input` into lines of the `wrap` widths, at the opportunities
    // its line break style takes, and sets the layout's hold.
    fn wrap_lines(
        &mut self,
        input: &LayoutInput<'_>,
        options: &TextLayoutOptions,
        wrap: WrapWidths,
        _layout: &mut LayoutBody,
    ) {
        let text = input.text;
        find_breaks(input, &mut self.measures.breaks);
        // Lines that take any width break inside no word.
        #[cfg(feature = "hyphenation")]
        let hyphenates = input.paragraph.hyphens == Hyphens::Auto && wrap.width.is_finite();
        let breaks = (self.measures.breaks.as_slice(), [].as_slice());
        #[cfg(feature = "hyphenation")]
        let breaks = if hyphenates {
            self.hyphens.hyphenate(
                input,
                wrap,
                &self.measures,
                (&self.items, _layout.faces()),
                (&mut self.shaper, &mut self.glyphs),
            )
        } else {
            breaks
        };
        let (breaks, repeated_hyphens) = breaks;
        let wrapping = Wrapping {
            text,
            widths: &self.measures.widths,
            wrap,
            max_lines: options.max_lines,
            repeated_hyphens,
        };
        if input.paragraph.line_break.evens_lines() && wrap.width.is_finite() {
            self.balancer
                .balance(input, &wrapping, breaks, &mut self.lines);
        } else {
            break_lines(&wrapping, breaks, &mut self.lines);
        }
        self.pending_hold = wrapped_hold(&self.lines, input, options, &wrapping, breaks);
        #[cfg(feature = "hyphenation")]
        if hyphenates {
            self.hyphens.repeat_hyphens(&mut self.lines);
        }
    }

    /// The intrinsic widths of `input`, laid out with the typefaces of
    /// `resolver`; its width and options do not count.
    pub fn intrinsics(
        &mut self,
        input: &LayoutInput<'_>,
        resolver: &FontFamilyResolver,
    ) -> ParagraphIntrinsics {
        let mut faces = std::mem::take(&mut self.faces);
        faces.clear();
        self.shape(input, resolver, None, &mut faces);
        self.measure_widths(input, &faces);
        self.faces = faces;
        self.glyphs.end_text();
        let text = input.text;
        find_breaks(input, &mut self.measures.breaks);
        let max_intrinsic_width = self.widest_paragraph(input);
        // An empty text, or one that ends with a line break, ends with an
        // empty line.
        let empty_last = self
            .measures
            .breaks
            .last()
            .is_none_or(|opportunity| opportunity.kind == BreakKind::Hard);
        let mut min_intrinsic_width = if empty_last {
            input.lengths.first_line_indent
        } else {
            0.0
        };
        let mut word = 0;
        for opportunity in &self.measures.breaks {
            let width = self
                .measures
                .widths
                .width(word, visible_end(text, word, opportunity.offset));
            min_intrinsic_width = min_intrinsic_width.max(width + indent(input, word));
            word = opportunity.offset;
        }
        ParagraphIntrinsics {
            min_intrinsic_width,
            max_intrinsic_width,
        }
    }

    // Measures the widths of the clusters shaped last, in storage of the
    // layouter's own.
    fn measure_widths(&mut self, input: &LayoutInput<'_>, faces: &[Typeface]) {
        self.measures
            .widths
            .measure(&self.items, input, faces, &self.glyphs);
    }

    // Ends the layout of a text whose paragraphs it laid out one by one:
    // `built` holds their lines, which reach down to `bottom`, `glyphs` their
    // glyphs and `hold` the widths at which all keep their lines. `input`
    // holds what counts for the whole text.
    pub(crate) fn finish_paragraphs(
        &mut self,
        (built, glyphs): (BuiltLines, ShapedGlyphs),
        hold: Option<WidthRange>,
        (input, bottom): (&LayoutInput<'_>, f32),
        layout: &mut LayoutBody,
    ) {
        (self.pending_shaped, self.pending_hold) = (glyphs.len(), hold);
        self.built = built;
        *self.glyphs = glyphs;
        self.finish_lines(input, bottom, layout);
    }

    // Ends a layout whose lines reach down to `bottom`: the layout takes the
    // glyphs and at least the paragraph's least height, and its lines align
    // across the paragraph's width.
    fn finish_lines(&mut self, input: &LayoutInput<'_>, bottom: f32, layout: &mut LayoutBody) {
        // A relayout that added no glyphs keeps those it took.
        if layout.glyphs.len() != self.glyphs.len() {
            layout.glyphs =
                LaidGlyphs::new_in(&self.glyphs, std::mem::take(&mut self.spare_glyphs));
        }
        self.glyphs.end_text();
        let ParagraphLengths {
            grid, min_height, ..
        } = input.lengths;
        layout.height = if min_height > bottom {
            whole::round(min_height * grid) / grid
        } else {
            bottom
        };
        let line_ctx = layout.line_context();
        self.built.store_into(&mut layout.lines, line_ctx);
        layout.set_shaped(self.pending_shaped);
        layout.set_line_width(input.lengths.whole_width(layout.widest));
        let slack = input.lengths.fit_slack();
        layout.set_hold(
            self.pending_hold
                .map(|hold| slack.map_or(hold, |slack| hold.less(slack))),
        );
        // New lines start at their indents, unstretched.
        let align = input.paragraph.text_align;
        if !layout.keeps_lines_at_indent(align) {
            let width = layout.width_between(input.min_width, input.max_width);
            layout.align_lines(width, align);
        }
    }

    // The widest paragraph of the text measured last on one line, with its
    // first line's indent.
    fn widest_paragraph(&self, input: &LayoutInput<'_>) -> f32 {
        let text = input.text;
        let mut widest: f32 = 0.0;
        let mut start = 0;
        for (at, ch) in text.char_indices() {
            if hard_break(ch) {
                widest = widest.max(
                    self.measures
                        .widths
                        .width(start, visible_end(text, start, at)),
                );
                start = at + ch.len_utf8();
            }
        }
        let last = self
            .measures
            .widths
            .width(start, visible_end(text, start, text.len()));
        widest.max(last) + input.lengths.first_line_indent
    }

    /// Sizes the caches the layouter keeps by how much memory the device
    /// has left: tight memory takes them back to their least.
    pub fn set_memory_headroom(&mut self, headroom: MemoryHeadroom) {
        self.shaper.words.set_headroom(headroom);
    }

    /// Forgets the shaping faces of the fonts it laid text out with, so the
    /// file of a font the app no longer has goes with its last layout.
    pub fn forget_faces(&mut self) {
        self.shaper.forget_faces();
    }

    /// Begins a layout pass, as a frame's first layout does: sizes the
    /// caches as [`TextLayouter::set_memory_headroom`] does, and gives back
    /// the storage for shaped glyphs past twice what the last pass needed,
    /// so a long paragraph laid out each frame keeps it.
    pub fn begin_pass(&mut self, headroom: MemoryHeadroom) {
        self.set_memory_headroom(headroom);
        self.glyphs.begin_pass(headroom);
    }

    /// The texts rest: gives back the storage for shaped glyphs that a long
    /// text took.
    pub fn rest(&mut self) {
        self.glyphs.rest();
    }

    /// The dictionaries `Hyphens.Auto` hyphenates words by.
    #[cfg(feature = "hyphenation")]
    pub fn hyphenator_mut(&mut self) -> &mut Hyphenator {
        self.hyphens.hyphenator_mut()
    }

    // Shapes the items of `input` with the typefaces it adds to `faces`, or
    // takes the glyphs `shaped` placed for them, whose clusters fall in each
    // item's text in item order.
    fn shape(
        &mut self,
        input: &LayoutInput<'_>,
        resolver: &FontFamilyResolver,
        shaped: Option<&TextLayout>,
        faces: &mut crate::small_one::SmallOneWord<Typeface>,
    ) {
        self.items.clear();
        self.glyphs.clear();
        self.shaper.take_ink_reach();
        // A glyph takes at least a byte of text, so the glyphs grow once.
        self.glyphs.reserve(input.text.len());
        let text = input.text;
        let (shaper, items, glyphs) = (&mut self.shaper, &mut self.items, &mut self.glyphs);
        let direction = input.paragraph.text_direction;
        let mut taken = shaped.map(|shaped| (shaped.body(), 0));
        self.itemizer
            .itemize(text, direction, input.spans, resolver, |item| {
                let start = glyphs.len();
                match &mut taken {
                    Some((body, from)) => {
                        *from = body.take_shaped_glyphs(*from, &item.range, glyphs);
                        shaper.note_ink_reach(body.ink_reach());
                        shaper.note_synthesis(&item, &input.spans[item.span]);
                    }
                    None => {
                        shape_item(shaper, input, &item, (text, 0..text.len()), glyphs);
                    }
                }
                items.push(ShapedItem {
                    text: item.range,
                    glyphs: start..glyphs.len(),
                    face: face_index(faces, item.typeface),
                    span: item.span,
                    level: item.level,
                    paragraph_level: item.paragraph_level,
                    script: item.script,
                    spacing: if item.script.takes_letter_spacing() {
                        let span = &input.spans[item.span];
                        let asked = span.letter_spacing;
                        let spacing = asked.unwrap_or_else(|| item.typeface.tracking(span.size));
                        letter_spacing(input, span.size, spacing)
                    } else {
                        0.0
                    },
                });
            });
        if let Some(placeholders) = input.placeholders {
            placeholders.hold(input, resolver, (faces, &mut self.items, &mut self.glyphs));
        }
        // Glyphs spaced closer than their advances overlap past a line's ends.
        if self.items.iter().any(|item| item.spacing < 0.0) {
            self.shaper.note_ink_reach(InkReach::Lines);
        }
    }

    fn build_lines(
        &mut self,
        input: &LayoutInput<'_>,
        options: &TextLayoutOptions,
        resolver: &FontFamilyResolver,
        width: f32,
        layout: &mut LayoutBody,
    ) {
        let mut top = LineDepth::default();
        let last = self.lines.len() - 1;
        let end = self.lines[last].text.end;
        let items = self.items.partition_point(|item| item.text.start < end);
        self.built
            .reset_and_reserve(self.lines.len(), items + 2 * last);
        for index in 0..=last {
            let range = self.lines[index].text.clone();
            let indent = indent(input, range.start);
            let line = LineText {
                visible: visible_end(input.text, range.start, range.end),
                drawn: before_hard_break(input.text, range.start, range.end),
                indent,
                width,
                range,
            };
            let flags = self.collect_line(input, options, resolver, (index, &line), layout);
            reorder_visually(&mut self.pieces, |piece| piece.level);
            let edges = LineEdges {
                top,
                first: index == 0,
                last: index == last,
                flags,
            };
            let reach;
            (top, reach) = self.push_line(input, resolver, line, edges, layout);
            self.shaper.note_ink_reach(reach);
        }
        self.built.mark_paragraph_ends(input.text);
        if input.paragraph.text_align == TextAlign::Justify
            && input.paragraph.line_break.evens_lines()
        {
            layout.widest = self.built.widest_shrunk(width);
        }
        self.finish_lines(input, top.layout, layout);
    }

    // The piece of the one item of a text: the whole item.
    fn lone_piece(&self, input: &LayoutInput<'_>, layout: &LayoutBody) -> Piece {
        let item = &self.items[0];
        let span = &input.spans[item.span];
        let advances = AdvanceScale::of(input, item.span, &layout.faces()[item.face]);
        Piece {
            width: spaced_width(&self.glyphs[item.glyphs.clone()], advances, item.spacing),
            text: item.text.clone(),
            glyphs: item.glyphs.clone(),
            face: item.face,
            advances,
            spacing: item.spacing,
            baseline_shift: span.baseline_shift,
            level: item.level,
        }
    }

    // Lays out the one line of a text whose one item fits it to its end, as
    // `build_lines` lays it out: the item's `piece` is the line's one piece.
    fn lay_out_one_line(
        &mut self,
        input: &LayoutInput<'_>,
        resolver: &FontFamilyResolver,
        piece: Piece,
        width: f32,
        layout: &mut LayoutBody,
    ) {
        self.built.clear();
        self.pieces.clear();
        self.pieces.push(piece);
        let end = input.text.len();
        let indent = input.lengths.first_line_indent;
        let line = LineText {
            range: 0..end,
            visible: end,
            drawn: end,
            indent,
            width,
        };
        let edges = LineEdges {
            top: LineDepth::default(),
            first: true,
            last: true,
            flags: LineFlags::default(),
        };
        let (bottom, reach) = self.push_line(input, resolver, line, edges, layout);
        self.shaper.note_ink_reach(reach);
        self.finish_lines(input, bottom.layout, layout);
    }

    // Places the pieces just collected for `line` as its runs, adds the line
    // below `edges.top` and returns its bottom and how its ink reaches.
    fn push_line(
        &mut self,
        input: &LayoutInput<'_>,
        resolver: &FontFamilyResolver,
        line: LineText,
        edges: LineEdges,
        layout: &mut LayoutBody,
    ) -> (LineDepth, InkReach) {
        let runs = &mut self.built.runs;
        let (runs, width) = place_runs(&self.pieces, &input.lengths, line.visible, runs);
        let extent = line_extent(&self.pieces, input, resolver, layout, line.range.start);
        let asked = input.lengths.line_height.unwrap_or(f32::NAN);
        let (top, grid) = (edges.top, input.lengths.grid);
        let inputs = LineBoxInputs::of(input.paragraph, extent, asked, grid);
        let line_box = self.line_box.of(inputs, &edges);
        let trim_top = if edges.first { line_box.trim_top } else { 0.0 };
        let trim_bottom = if edges.last {
            line_box.trim_bottom
        } else {
            0.0
        };
        if edges.first {
            layout.advance = line_box.height / grid;
        }
        // Whole device pixels add up exactly; each edge is divided once.
        let baseline = (top.pixels + line_box.baseline - trim_top) / grid;
        let bottom = LineDepth::at(top.pixels + line_box.height - trim_top - trim_bottom, grid);
        let level = self.paragraph_level(input, line.range.start);
        layout.or_rtl(level.is_rtl());
        self.built.lines.push(LayoutLine {
            level,
            text: line.range.into(),
            visible_end: narrow(line.visible),
            runs: runs.into(),
            top: top.layout,
            baseline,
            bottom: bottom.layout,
            left: line.indent,
            indent: line.indent,
            width,
            stretch: 0.0,
            flags: edges.flags,
        });
        layout.widest = layout.widest.max(width + line.indent);
        let height = bottom.layout - top.layout;
        let base_in_line = baseline - top.layout;
        let reach = if base_in_line < extent.ascent || height - base_in_line < extent.descent {
            let single_line_height = (edges.first && edges.last && input.placeholders.is_none())
                .then(|| {
                    if input.lengths.min_height > bottom.layout {
                        whole::round(input.lengths.min_height * grid) / grid
                    } else {
                        bottom.layout
                    }
                });
            let (reach, past) = short_line_reach(
                &self.pieces,
                layout.faces(),
                (baseline, top.layout, bottom.layout),
                extent,
                single_line_height,
            );
            if self.shaper.ink_reach() == InkReach::Within {
                self.pending_ink_past = past;
            }
            reach
        } else {
            InkReach::Within
        };
        (bottom, reach)
    }

    // Collects the pieces of line `index`, with an ellipsis where it does
    // not fit and the options ask for one, or the hyphen of a hyphenated
    // line, and narrows the layout's hold to the widths that keep the
    // ellipsis where it is. Returns the line's flags.
    fn collect_line(
        &mut self,
        input: &LayoutInput<'_>,
        options: &TextLayoutOptions,
        resolver: &FontFamilyResolver,
        (index, line): (usize, &LineText),
        layout: &mut LayoutBody,
    ) -> LineFlags {
        self.pieces.clear();
        if index + 1 == self.lines.len()
            && let Some(at) = self.overflow_ellipsis(options, line, layout)
            && self.ellipsize(input, resolver, at, line, layout)
        {
            return LineFlags::ELLIPSIZED;
        }
        if SHOWS_HYPHENS && input.paragraph.hyphens == Hyphens::Auto {
            self.collect_hyphenated_line(input, (index, line), layout);
        } else {
            let text = line.range.start..line.drawn;
            self.collect_pieces(input, text.clone(), (&text, line.visible), layout);
        }
        LineFlags::default()
    }

    // Where the last line shows an ellipsis: when the options ask for one and
    // the line does not fit or text follows it. Narrows the layout's hold to
    // the widths where that stays so.
    fn overflow_ellipsis(
        &mut self,
        options: &TextLayoutOptions,
        line: &LineText,
        layout: &LayoutBody,
    ) -> Option<EllipsisAt> {
        let at = ellipsis_at(options)?;
        // The line's text fits from the width that is its width plus its
        // indent up.
        let fitting = self.measures.widths.width(line.range.start, line.visible) + line.indent;
        let overflows = fitting > line.width;
        let shown = overflows || layout.did_overflow_height();
        if let Some(hold) = self.pending_hold.as_mut() {
            if !shown {
                hold.narrow(fitting, f32::INFINITY);
            } else if overflows {
                hold.narrow(f32::NEG_INFINITY, fitting);
            }
        }
        shown.then_some(at)
    }

    // Collects the pieces of line `index` of a text that hyphenates: all its
    // text and the hyphens it shows around it.
    fn collect_hyphenated_line(
        &mut self,
        input: &LayoutInput<'_>,
        (index, line): (usize, &LineText),
        layout: &mut LayoutBody,
    ) {
        let text = line.range.start..line.drawn;
        let end = self.lines[index].end;
        let before = index
            .checked_sub(1)
            .map_or(LineEnd::Plain, |before| self.lines[before].end);
        if before == LineEnd::HyphenAtNextLine {
            let start = line.range.start;
            self.push_hyphen(input, (start, start), layout);
        }
        // The letters around a hyphen join as they do in one line.
        let hyphenates = |end| end == LineEnd::Hyphen;
        let context = Range {
            start: if hyphenates(before) { 0 } else { text.start },
            end: if hyphenates(end) {
                input.text.len()
            } else {
                text.end
            },
        };
        let text = match end {
            LineEnd::HyphenForMiddleDot => text.start..text.end - '\u{b7}'.len_utf8(),
            LineEnd::Plain | LineEnd::Hyphen | LineEnd::HyphenAtNextLine => text,
        };
        self.collect_pieces(input, text, (&context, line.visible), layout);
        if matches!(end, LineEnd::Hyphen | LineEnd::HyphenForMiddleDot) {
            let end = line.range.end;
            self.push_hyphen(input, (end - 1, end), layout);
        }
    }

    // Collects the pieces of a line that does not fit with an ellipsis where
    // `at` says, cutting its text at cluster boundaries so the rest and the
    // ellipsis fit the width. False when no typeface draws an ellipsis.
    fn ellipsize(
        &mut self,
        input: &LayoutInput<'_>,
        resolver: &FontFamilyResolver,
        at: EllipsisAt,
        line: &LineText,
        layout: &mut LayoutBody,
    ) -> bool {
        let span_at = |offset| {
            input
                .spans
                .iter()
                .position(|span| span.range.contains(&offset))
                .unwrap_or(0)
        };
        let level = self.paragraph_level(input, line.range.start);
        let first = span_at(line.range.start);
        let glyphs = self.glyphs.len();
        // The ellipsis takes the style of the first character it replaces, as
        // Android draws it, and that style's width cuts the line again.
        let mut span = first;
        let (mut ellipsis, cut) = loop {
            let Some(ellipsis) = self.ellipsis_piece(input, resolver, span, level, layout) else {
                return false;
            };
            let hold = &mut self.pending_hold;
            let cut = at.cut(line, ellipsis.width, &self.measures.widths, hold);
            let replaced = span_at(cut.head);
            if span != first || replaced == first {
                break (ellipsis, cut);
            }
            self.glyphs.truncate(glyphs);
            span = replaced;
        };
        let EllipsisCut { head, tail } = cut;
        let visible = line.visible;
        set_cluster(&mut self.glyphs.glyphs_mut()[ellipsis.glyphs.clone()], head);
        ellipsis.text = head..head;
        let start = line.range.start..head;
        self.collect_pieces(input, start.clone(), (&start, visible), layout);
        self.pieces.push(ellipsis);
        if tail < line.drawn {
            let end = tail..line.drawn;
            self.collect_pieces(input, end.clone(), (&end, visible), layout);
        }
        true
    }

    // The ellipsis in the typeface that `span` resolves it to, at `level`.
    fn ellipsis_piece(
        &mut self,
        input: &LayoutInput<'_>,
        resolver: &FontFamilyResolver,
        span: usize,
        level: BidiLevel,
        layout: &mut LayoutBody,
    ) -> Option<Piece> {
        let style = &input.spans[span];
        let mut typeface = None;
        resolver.typeface_runs(ELLIPSIS, style.font, None, |_, face| {
            typeface.get_or_insert(face);
        });
        let typeface = &resolver.typefaces()[typeface?];
        let item = TextItem {
            range: 0..ELLIPSIS.len(),
            level,
            paragraph_level: level,
            script: Script::COMMON,
            typeface,
            span,
        };
        let advances = AdvanceScale::of(input, span, typeface);
        let start = self.glyphs.len();
        let width = shape_inserted(&mut self.shaper, input, &item, ELLIPSIS, &mut self.glyphs);
        Some(Piece {
            width,
            text: 0..0,
            glyphs: start..self.glyphs.len(),
            face: layout.face_index(typeface),
            advances,
            spacing: 0.0,
            baseline_shift: style.baseline_shift,
            level,
        })
    }

    // Adds a hyphen at `at` in the typeface and settings of the text at
    // `beside`, as Android draws it.
    fn push_hyphen(
        &mut self,
        input: &LayoutInput<'_>,
        (beside, at): (usize, usize),
        layout: &mut LayoutBody,
    ) {
        let Some(item) = self.items.get(item_at(&self.items, beside)) else {
            return;
        };
        let span = &input.spans[item.span];
        let face = &layout.faces()[item.face];
        let advances = AdvanceScale::of(input, item.span, face);
        let hyphen = hyphen(face, item.script);
        let start = self.glyphs.len();
        let width = shape_inserted(
            &mut self.shaper,
            input,
            &item.inserted(hyphen, face),
            hyphen,
            &mut self.glyphs,
        );
        set_cluster(&mut self.glyphs.glyphs_mut()[start..], at);
        self.pieces.push(Piece {
            width,
            text: at..at,
            glyphs: start..self.glyphs.len(),
            face: item.face,
            advances,
            spacing: 0.0,
            baseline_shift: span.baseline_shift,
            level: item.level,
        });
    }

    // Adds the parts of the items inside `part` of a line, in text order,
    // shaped with `context` around it, the trailing whitespace from `visible`
    // on at the paragraph's level (rule L1 of UAX #9).
    fn collect_pieces(
        &mut self,
        input: &LayoutInput<'_>,
        part: Range<usize>,
        (context, visible): (&Range<usize>, usize),
        layout: &mut LayoutBody,
    ) {
        let Self {
            items,
            shaper,
            pieces,
            glyphs: all,
            ..
        } = self;
        let first = items.partition_point(|item| item.text.end <= part.start);
        for item in &items[first..] {
            if item.text.start >= part.end {
                break;
            }
            let start = item.text.start.max(part.start);
            let end = item.text.end.min(part.end);
            let middle = visible.clamp(start, end);
            for (sub, level) in [
                (start..middle, item.level),
                (middle..end, item.paragraph_level),
            ] {
                if sub.is_empty() {
                    continue;
                }
                let glyphs = part_glyphs(
                    shaper,
                    input,
                    item,
                    sub.clone(),
                    (part.clone(), context),
                    layout.faces(),
                    all,
                );
                let advances = AdvanceScale::of(input, item.span, &layout.faces()[item.face]);
                pieces.push(Piece {
                    width: spaced_width(&all[glyphs.clone()], advances, item.spacing),
                    text: sub,
                    glyphs,
                    face: item.face,
                    advances,
                    spacing: item.spacing,
                    baseline_shift: input.spans[item.span].baseline_shift,
                    level,
                });
            }
        }
    }

    // The base level of the paragraph that holds `offset`.
    fn paragraph_level(&self, input: &LayoutInput<'_>, offset: usize) -> BidiLevel {
        self.items
            .get(item_at(&self.items, offset))
            .or_else(|| self.items.last())
            .map_or_else(
                || match input.paragraph.text_direction.resolve("") {
                    ResolvedTextDirection::Ltr => BidiLevel::LTR,
                    ResolvedTextDirection::Rtl => BidiLevel::RTL,
                },
                |item| item.paragraph_level,
            )
    }
}

use crate::{
    bidi_level::BidiLevel,
    glyph_ink::InkReach,
    glyph_scratch::GlyphScratch,
    laid_glyphs::LaidGlyphs,
    layout_body::LayoutBody,
    layout_input::LayoutInput,
    line_box::{FontExtent, LastLineBox, LineBoxInputs},
    line_flags::LineFlags,
    line_runs::font_extent,
    line_text::{LineDepth, LineEdges},
    shaped_item::Piece,
    shaper::Shaper,
    single_line_run::SingleLineRun,
    text_layout::WidthRange,
};

// Scratch state lent by `TextLayouter` for single-line direct `BodyLines::Single` placement.
pub(crate) struct OneLineScratch<'a> {
    pub(crate) paragraph_level: BidiLevel,
    pub(crate) pending_shaped: usize,
    pub(crate) pending_hold: Option<WidthRange>,
    pub(crate) line_box: &'a mut LastLineBox,
    pub(crate) shaper: &'a mut Shaper,
    pub(crate) glyphs: &'a mut GlyphScratch,
    pub(crate) spare_glyphs: &'a mut LaidGlyphs,
}

fn is_compact_one_line(
    input: &LayoutInput<'_>,
    piece: &Piece,
    paragraph_level: BidiLevel,
    glyphs_len: usize,
    layout: &LayoutBody,
) -> Option<u16> {
    let end = input.text.len();
    let text_end = u16::try_from(end).ok()?;
    let indent = input.lengths.first_line_indent;
    let valid = layout.faces().len() == 1
        && input.placeholders.is_none()
        && indent.to_bits() == 0
        && piece.spacing.to_bits() == 0
        && piece.baseline_shift.to_bits() == 0
        && piece.face == 0
        && piece.text.start == 0
        && piece.text.end == end
        && piece.glyphs.start == 0
        && piece.glyphs.end == glyphs_len
        && piece.width.to_bits() == 0.0_f32.max(piece.width).to_bits()
        && paragraph_level.value() <= 1
        && piece.level == paragraph_level;
    valid.then_some(text_end)
}

// Lays out a single-item, single-run paragraph directly into `BodyLines::Single`
// without touching `TextLayouter::{pieces, built}` or `BuiltLines::store_into`.
// Returns `false` when the paragraph needs `Small`/`SingleExtra` line storage
// (e.g. `min_height` taller than the line, indents, spacing, placeholders, or
// mixed bidi levels).
#[cfg_attr(target_arch = "wasm32", inline(never))]
pub(crate) fn try_fill(
    input: &LayoutInput<'_>,
    piece: &Piece,
    scratch: OneLineScratch<'_>,
    layout: &mut LayoutBody,
) -> bool {
    let level = scratch.paragraph_level;
    let Some(text_end) = is_compact_one_line(input, piece, level, scratch.glyphs.len(), layout)
    else {
        return false;
    };

    let face = &layout.faces()[0];
    let extent = FontExtent::NONE.holding(font_extent(face, piece.advances.of_line()), 0.0);
    let asked = input.lengths.line_height.unwrap_or(f32::NAN);
    let grid = input.lengths.grid;
    let inputs = LineBoxInputs::of(input.paragraph, extent, asked, grid);
    let edges = LineEdges {
        top: LineDepth::default(),
        first: true,
        last: true,
        flags: LineFlags::default(),
    };
    let line_pixels = scratch.line_box.of(inputs, &edges);
    let bottom = LineDepth::at(
        line_pixels.height - line_pixels.trim_top - line_pixels.trim_bottom,
        grid,
    );
    if input.lengths.min_height > bottom.layout {
        return false;
    }

    let baseline = (line_pixels.baseline - line_pixels.trim_top) / grid;
    let reach = InkReach::of_line(
        baseline,
        bottom.layout,
        extent,
        (std::slice::from_ref(piece), std::slice::from_ref(face)),
    );
    scratch.shaper.note_ink_reach(reach);

    sync_glyphs(layout, scratch.glyphs, scratch.spare_glyphs);

    layout.advance = line_pixels.height / grid;
    layout.widest = piece.width;
    layout.height = bottom.layout;
    layout.or_rtl(level.is_rtl());
    layout.lines.store_single(
        SingleLineRun::new(piece.advances.size, baseline, text_end, level),
        layout.line_context(),
    );
    debug_assert_eq!(scratch.pending_shaped, layout.glyphs.len());
    debug_assert_eq!(
        input.lengths.whole_width(layout.widest).to_bits(),
        layout.content_width.to_bits()
    );
    debug_assert!(
        layout
            .lines
            .extras()
            .is_none_or(crate::body_lines::LayoutBodyExtras::is_empty)
    );
    finish_hold_and_align(input, scratch.pending_hold, layout);
    true
}

#[cfg_attr(not(target_arch = "wasm32"), inline)]
#[cfg_attr(target_arch = "wasm32", inline(never))]
pub(crate) fn sync_glyphs(
    layout: &mut LayoutBody,
    glyphs: &mut GlyphScratch,
    spare_glyphs: &mut LaidGlyphs,
) {
    // A relayout that added no glyphs keeps those it took.
    if layout.glyphs.len() != glyphs.len() {
        layout.glyphs = LaidGlyphs::new_in(glyphs, std::mem::take(spare_glyphs));
    }
    glyphs.end_text();
}

#[cfg_attr(not(target_arch = "wasm32"), inline)]
#[cfg_attr(target_arch = "wasm32", inline(never))]
pub(crate) fn finish_hold_and_align(
    input: &LayoutInput<'_>,
    pending_hold: Option<WidthRange>,
    layout: &mut LayoutBody,
) {
    let slack = input.lengths.fit_slack();
    layout.set_hold(pending_hold.map(|hold| slack.map_or(hold, |slack| hold.less(slack))));
    // New lines start at their indents, unstretched.
    let align = input.paragraph.text_align;
    if !layout.keeps_lines_at_indent(align) {
        let width = layout.width_between(input.min_width, input.max_width);
        layout.align_lines(width, align);
    }
}

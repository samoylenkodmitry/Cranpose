use std::sync::Arc;

use cranpose_ui_graphics::{Rect, float::is_finite_positive, whole};

use super::TextLayouter;
#[cfg(feature = "whole-advances")]
use crate::advance_scale::ShortRounding;
use crate::{
    advance_scale::AdvanceScale,
    bidi_level::BidiLevel,
    ellipsis_at::ellipsis_at,
    font::{FontFamily, FontStyle, FontSynthesis, FontWeight},
    font_fallback::ASCII_CONTROLS,
    font_family_resolver::{FontFamilyResolver, FontRequest},
    glyph_ink::InkReach,
    laid_glyphs::{CompactGlyph, INLINE_GLYPHS, LaidGlyphs},
    layout_body::LayoutBody,
    layout_input::AdvanceRounding,
    layout_options::TextLayoutOptions,
    line_box::{FontExtent, LineBoxInputs, pixel_grid},
    line_hold::fitting_hold,
    line_runs::font_extent,
    paragraph::{TextAlign, TextDirection},
    script::Script,
    shaped_glyphs::BreakBefore,
    single_line_run::SingleLineRun,
    style::{LineHeightStyle, ParagraphStyle},
    synthesized_style::SynthesizedStyle,
    text_layout::{TextLayout, font_units, next_id, update_glyph_reach},
    typeface::Typeface,
};

/// Parameters for [`TextLayouter::try_layout_short_plain_ascii`] and
/// [`TextLayouter::try_layout_short_plain_ascii_into`].
#[derive(Clone, Copy, Debug)]
pub struct ShortPlainAsciiRequest<'a> {
    /// Plain text without spans, placeholders or paragraph styles.
    pub text: &'a str,
    /// Requested font family, weight and style.
    pub font: FontRequest<'a>,
    /// Resolved font size in logical pixels.
    pub size: f32,
    /// Paragraph settings (alignment, direction, line height, line height style, platform style).
    pub paragraph: &'a ParagraphStyle,
    /// Resolved line height in logical pixels, or `None` for the font's natural line height.
    pub line_height: Option<f32>,
    /// Device pixels per logical pixel.
    pub grid: f32,
    /// Advance rounding mode for this paragraph.
    pub advances: AdvanceRounding,
    /// Minimum paragraph width in logical pixels.
    pub min_width: f32,
    /// Maximum paragraph width in logical pixels.
    pub max_width: f32,
    /// Wrapping, line limit and overflow options.
    pub options: TextLayoutOptions,
}

const SHORT_ASCII_SLOTS: usize = 4;

struct ShortAsciiKey {
    resolver_id: usize,
    family: FontFamily,
    weight: FontWeight,
    style: FontStyle,
    size_bits: u32,
    asked_bits: u32,
    line_height_style: Option<LineHeightStyle>,
    include_font_padding: bool,
    grid_bits: u32,
    advances: AdvanceRounding,
    script: Script,
}

impl ShortAsciiKey {
    fn from_request(
        req: &ShortPlainAsciiRequest<'_>,
        resolver_id: usize,
        asked: f32,
        grid: f32,
        script: Script,
    ) -> Self {
        Self {
            resolver_id,
            family: req.font.family.clone(),
            weight: req.font.weight,
            style: req.font.style,
            size_bits: req.size.to_bits(),
            asked_bits: canonical_bits(asked),
            line_height_style: req.paragraph.line_height_style,
            include_font_padding: include_font_padding(req.paragraph),
            grid_bits: grid.to_bits(),
            advances: req.advances,
            script,
        }
    }

    #[inline]
    fn matches(
        &self,
        req: &ShortPlainAsciiRequest<'_>,
        resolver_id: usize,
        asked_bits: u32,
        grid_bits: u32,
        script: Script,
    ) -> bool {
        self.resolver_id == resolver_id
            && self.size_bits == req.size.to_bits()
            && self.asked_bits == asked_bits
            && self.grid_bits == grid_bits
            && self.weight == req.font.weight
            && self.style == req.font.style
            && self.script == script
            && self.advances == req.advances
            && self.line_height_style == req.paragraph.line_height_style
            && self.include_font_padding == include_font_padding(req.paragraph)
            && self.family == *req.font.family
    }
}

struct ShortAsciiEntry {
    typeface: Typeface,
    ascii_mask: u128,
    shaper_epoch: usize,
    face_index: usize,
    plain_index: usize,
    advances: AdvanceScale,
    #[cfg(feature = "whole-advances")]
    rounding: Option<ShortRounding>,
    advance: f32,
    height: f32,
    baseline: f32,
    line_ink_reach: InkReach,
    band_past_y_h: Option<(f32, f32)>,
    synthesized: SynthesizedStyle,
    synthesizes: bool,
}

enum ShortAsciiState {
    Bypass,
    Ready(ShortAsciiEntry),
}

struct ShortAsciiSlot {
    key: ShortAsciiKey,
    state: ShortAsciiState,
}

#[derive(Default)]
pub(super) struct ShortAsciiCache {
    slots: [Option<ShortAsciiSlot>; SHORT_ASCII_SLOTS],
}

impl ShortAsciiCache {
    pub(super) fn clear(&mut self) {
        self.slots = Default::default();
    }

    #[inline]
    fn find_slot(
        &mut self,
        req: &ShortPlainAsciiRequest<'_>,
        resolver_id: usize,
        asked_bits: u32,
        grid_bits: u32,
        script: Script,
    ) -> Option<usize> {
        for (index, slot) in self.slots.iter().enumerate() {
            if let Some(slot) = slot
                && slot
                    .key
                    .matches(req, resolver_id, asked_bits, grid_bits, script)
            {
                // Keep the top two alternating styles write-free in L1; only
                // bubble deeper hits forward.
                if index > 1 {
                    self.slots.swap(index, index - 1);
                    return Some(index - 1);
                }
                return Some(index);
            }
        }
        None
    }

    fn insert(&mut self, slot: ShortAsciiSlot) -> usize {
        self.slots.rotate_right(1);
        self.slots[0] = Some(slot);
        0
    }
}

struct PreparedShortAscii {
    typeface: Typeface,
    glyphs: LaidGlyphs,
    single: SingleLineRun,
    widest: f32,
    content_width: f32,
    height: f32,
    advance: f32,
    follows_max: bool,
    hold: crate::text_layout::WidthRange,
    wrap: f32,
    did_overflow_width: bool,
    align: TextAlign,
    ink_reach: InkReach,
    band_past_y_h: Option<(f32, f32)>,
    synthesized: SynthesizedStyle,
    synthesizes: bool,
}

#[inline]
fn canonical_bits(value: f32) -> u32 {
    if value.is_nan() {
        f32::NAN.to_bits()
    } else {
        value.to_bits()
    }
}

#[inline]
fn include_font_padding(paragraph: &ParagraphStyle) -> bool {
    paragraph
        .platform_style
        .and_then(|platform| platform.include_font_padding)
        .unwrap_or(false)
}

#[inline]
fn validate_short_ascii(req: &ShortPlainAsciiRequest<'_>) -> Option<Script> {
    let bytes = req.text.as_bytes();
    let len = bytes.len();
    if len == 0 || len > INLINE_GLYPHS || bytes[len - 1] == b' ' {
        return None;
    }
    if req.paragraph.text_direction == TextDirection::Rtl
        || !is_finite_positive(req.size)
        || !is_finite_positive(req.grid)
    {
        return None;
    }
    let mut has_letter = false;
    for &byte in bytes {
        if !(b' '..=b'~').contains(&byte) {
            return None;
        }
        has_letter |= byte.is_ascii_alphabetic();
    }
    if req.paragraph.text_direction == TextDirection::ContentOrRtl && !has_letter {
        return None;
    }
    Some(if has_letter {
        Script::LATIN
    } else {
        Script::COMMON
    })
}

#[cold]
#[inline(never)]
fn build_short_ascii_entry(
    shaper: &mut crate::shaper::Shaper,
    req: &ShortPlainAsciiRequest<'_>,
    resolver: &FontFamilyResolver,
    (asked, grid): (f32, f32),
    script: Script,
) -> ShortAsciiState {
    let Some(typeface) = resolver.resolve(req.font) else {
        return ShortAsciiState::Bypass;
    };
    if resolver.typefaces().len() > 1 && typeface.is_color() {
        return ShortAsciiState::Bypass;
    }
    if typeface.tracking(req.size).to_bits() != 0 {
        return ShortAsciiState::Bypass;
    }
    let Some((shaper_epoch, face_index, plain_index)) =
        shaper.plain_ltr_plan(typeface, req.font.weight, req.font.style, script)
    else {
        return ShortAsciiState::Bypass;
    };
    let ascii_mask = if resolver.typefaces().len() == 1 {
        u128::MAX
    } else {
        typeface.coverage().ascii() | ASCII_CONTROLS
    };
    let advances = AdvanceScale::of_parts(req.size, grid, req.advances, typeface);
    #[cfg(feature = "whole-advances")]
    let rounding = ShortRounding::of(
        (req.size, grid, req.advances),
        (shaper.font_at(face_index), typeface),
        advances,
    );
    let extent = FontExtent::NONE.holding(font_extent(typeface, advances.of_line()), 0.0);
    let line_pixels = LineBoxInputs::of(req.paragraph, extent, asked, grid).pixels();
    let advance = line_pixels.height / grid;
    let height = (line_pixels.height - line_pixels.trim_top - line_pixels.trim_bottom) / grid;
    let baseline = (line_pixels.baseline - line_pixels.trim_top) / grid;
    let (line_ink_reach, band_past_y_h) =
        typeface
            .glyph_inks()
            .single_line_reach(advances.scale, extent, (baseline, height));
    let synthesis = typeface.synthesis(req.font.weight, req.font.style, FontSynthesis::All);
    let mut synthesized = SynthesizedStyle::default();
    synthesized.add(synthesis, req.size);
    let synthesizes = synthesized != SynthesizedStyle::default();
    ShortAsciiState::Ready(ShortAsciiEntry {
        typeface: typeface.clone(),
        ascii_mask,
        shaper_epoch,
        face_index,
        plain_index,
        advances,
        #[cfg(feature = "whole-advances")]
        rounding,
        advance,
        height,
        baseline,
        line_ink_reach,
        band_past_y_h,
        synthesized,
        synthesizes,
    })
}

fn populate_short_ascii_body(body: &mut LayoutBody, prepared: PreparedShortAscii) {
    body.set_single_face(prepared.typeface);
    body.glyphs = prepared.glyphs;
    body.widest = prepared.widest;
    body.height = prepared.height;
    body.advance = prepared.advance;
    body.content_width = prepared.content_width;
    body.set_follows_max(prepared.follows_max);
    let line_ctx = body.line_context();
    body.lines.store_single(prepared.single, line_ctx);
    body.set_hold(Some(prepared.hold));
    if !body.keeps_lines_at_indent(prepared.align) {
        body.align_lines(prepared.wrap, prepared.align);
    }
    body.set_ink_reach(prepared.ink_reach);
    body.set_synthesized(prepared.synthesized);
    body.set_draw_flags((prepared.synthesizes, true));
    match prepared.ink_reach {
        InkReach::Within => {
            let (left, right) = body.lines_reach();
            body.glyph_reach = Rect {
                x: left,
                y: 0.0,
                width: right - left,
                height: 0.0,
            };
        }
        InkReach::Lines => {
            let (left, right) = body.lines_reach();
            let lines = Rect {
                x: left,
                y: 0.0,
                width: right - left,
                height: 0.0,
            };
            body.glyph_reach = match prepared.band_past_y_h {
                Some((y, band_height)) => lines.union(Rect {
                    x: left,
                    y,
                    width: right - left,
                    height: band_height,
                }),
                None => lines,
            };
        }
        InkReach::Glyphs => update_glyph_reach(body, InkReach::Glyphs),
    }
    body.set_id(next_id());
}

fn pack_short_glyphs(
    entry: &ShortAsciiEntry,
    shaped: &crate::plain_glyphs::ShortShapedAscii,
) -> Option<(LaidGlyphs, f32)> {
    let len = usize::from(shaped.len);
    let mut final_advances = [0i32; INLINE_GLYPHS];
    #[cfg(feature = "whole-advances")]
    if let Some(rounding) = entry.rounding {
        rounding.round_inline(
            len,
            &shaped.glyph_ids,
            &shaped.own_advances,
            &shaped.kerns,
            &mut final_advances,
        );
    } else {
        for index in 0..len {
            final_advances[index] = shaped.own_advances[index] + shaped.kerns[index];
        }
    }
    #[cfg(not(feature = "whole-advances"))]
    for index in 0..len {
        final_advances[index] = shaped.own_advances[index] + shaped.kerns[index];
    }

    let mut compact = [CompactGlyph::ZERO; INLINE_GLYPHS];
    let mut clusters = [0u8; INLINE_GLYPHS];
    let mut widest = 0.0_f32;
    for index in 0..len {
        let advance = final_advances[index];
        let before = if (shaped.unsafe_before & (1u8 << index)) != 0 {
            BreakBefore::Unsafe
        } else {
            BreakBefore::Safe
        };
        compact[index] = CompactGlyph::try_pack_plain(shaped.glyph_ids[index], advance, before)?;
        clusters[index] = u8::try_from(index).ok()?;
        widest += font_units(advance) * entry.advances.scale;
    }
    if widest.to_bits() != 0.0_f32.max(widest).to_bits() {
        return None;
    }
    Some((
        LaidGlyphs::from_inline(compact, clusters, shaped.len),
        widest,
    ))
}

fn fit_short_ascii(
    req: &ShortPlainAsciiRequest<'_>,
    entry: &ShortAsciiEntry,
    grid: f32,
    (glyphs, widest, len): (LaidGlyphs, f32, u8),
    ink_reach: InkReach,
) -> Option<PreparedShortAscii> {
    let fit_slack = req.advances.rounds_glyphs().then_some(1.0 / 16.0 / grid);
    let adjusted = fit_slack.map_or(widest, |slack| widest - slack);
    let content_width = whole::ceil(adjusted * grid) / grid;
    let options = req.options.normalized();
    let follows_max = options.soft_wrap || options.overflow.is_ellipsis();
    let max_width = if follows_max {
        req.max_width
    } else {
        f32::INFINITY
    };
    let wrap = if req.min_width >= max_width {
        max_width
    } else {
        content_width.max(req.min_width).min(max_width)
    };
    let fitting = fit_slack.map_or(wrap, |slack| wrap + slack);
    let ellipsis = ellipsis_at(&options);
    if (options.soft_wrap || ellipsis.is_some()) && widest > fitting {
        return None;
    }
    let mut hold = fitting_hold(&options, widest);
    if ellipsis.is_some() {
        hold.narrow(widest, f32::INFINITY);
    }
    let hold = fit_slack.map_or(hold, |slack| hold.less(slack));
    let did_overflow_width = widest > wrap || wrap > req.max_width;
    Some(PreparedShortAscii {
        typeface: entry.typeface.clone(),
        glyphs,
        single: SingleLineRun::new(
            entry.advances.size,
            entry.baseline,
            u16::from(len),
            BidiLevel::LTR,
        ),
        widest,
        content_width,
        height: entry.height,
        advance: entry.advance,
        follows_max,
        hold,
        wrap,
        did_overflow_width,
        align: req.paragraph.text_align,
        ink_reach,
        band_past_y_h: entry.band_past_y_h,
        synthesized: entry.synthesized,
        synthesizes: entry.synthesizes,
    })
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "short plain ASCII layout fast path lives in its own submodule"
)]
impl TextLayouter {
    fn resolve_short_ascii_slot(
        &mut self,
        req: &ShortPlainAsciiRequest<'_>,
        resolver: &FontFamilyResolver,
        (asked, grid): (f32, f32),
        script: Script,
    ) -> Option<usize> {
        let resolver_id = resolver.id();
        let asked_bits = canonical_bits(asked);
        let grid_bits = grid.to_bits();
        let slot_index =
            match self
                .short_ascii
                .find_slot(req, resolver_id, asked_bits, grid_bits, script)
            {
                Some(index) => index,
                None => {
                    let state = build_short_ascii_entry(
                        &mut self.shaper,
                        req,
                        resolver,
                        (asked, grid),
                        script,
                    );
                    let key = ShortAsciiKey::from_request(req, resolver_id, asked, grid, script);
                    self.short_ascii.insert(ShortAsciiSlot { key, state })
                }
            };
        let slot = self.short_ascii.slots[slot_index].as_mut()?;
        let ShortAsciiState::Ready(entry) = &mut slot.state else {
            return None;
        };
        if entry.shaper_epoch != self.shaper.plan_epoch() {
            let (epoch, face_index, plain_index) = self.shaper.plain_ltr_plan(
                &entry.typeface,
                req.font.weight,
                req.font.style,
                script,
            )?;
            entry.shaper_epoch = epoch;
            entry.face_index = face_index;
            entry.plain_index = plain_index;
        }
        Some(slot_index)
    }

    fn prepare_short_plain_ascii(
        &mut self,
        req: &ShortPlainAsciiRequest<'_>,
        resolver: &FontFamilyResolver,
    ) -> Option<PreparedShortAscii> {
        let script = validate_short_ascii(req)?;
        let grid = pixel_grid(req.grid);
        let asked = if req.paragraph.line_height.is_unspecified() {
            f32::NAN
        } else {
            req.line_height.unwrap_or(f32::NAN)
        };
        let slot_index = self.resolve_short_ascii_slot(req, resolver, (asked, grid), script)?;
        let ShortAsciiState::Ready(entry) = &self.short_ascii.slots[slot_index].as_ref()?.state
        else {
            return None;
        };
        let bytes = req.text.as_bytes();
        let ascii_mask = entry.ascii_mask;
        if bytes
            .iter()
            .any(|&byte| (ascii_mask >> u32::from(byte)) & 1 == 0)
        {
            return None;
        }
        let shaped = self.shaper.shape_short_ascii(
            (entry.face_index, entry.plain_index),
            &entry.typeface,
            bytes,
        )?;
        let (glyphs, widest) = pack_short_glyphs(entry, &shaped)?;
        let ink_reach = if shaped.inks_out {
            InkReach::Glyphs
        } else {
            entry.line_ink_reach
        };
        fit_short_ascii(req, entry, grid, (glyphs, widest, shaped.len), ink_reach)
    }

    /// Lays out a short (1..=6 byte) plain printable ASCII paragraph that fits
    /// on one line directly into a fresh [`TextLayout`], bypassing span setup,
    /// scratch glyph vectors and line breaking. Returns `None` when the general
    /// [`TextLayouter::layout`] path is needed.
    pub fn try_layout_short_plain_ascii(
        &mut self,
        req: &ShortPlainAsciiRequest<'_>,
        resolver: &FontFamilyResolver,
    ) -> Option<TextLayout> {
        let prepared = self.prepare_short_plain_ascii(req, resolver)?;
        let wrap = prepared.wrap;
        let did_overflow_width = prepared.did_overflow_width;
        let synthesizes = prepared.synthesizes;
        let mut body = LayoutBody::default();
        populate_short_ascii_body(&mut body, prepared);
        Some(TextLayout {
            body: Arc::new(body),
            width: wrap,
            wrap,
            did_overflow_width,
            synthesizes,
            has_glyphs: true,
        })
    }

    /// Like [`TextLayouter::try_layout_short_plain_ascii`], refilling `layout`
    /// in place when its body is uniquely owned. Leaves `layout` untouched and
    /// returns `false` when the general [`TextLayouter::layout_into`] path is
    /// needed.
    pub fn try_layout_short_plain_ascii_into(
        &mut self,
        req: &ShortPlainAsciiRequest<'_>,
        resolver: &FontFamilyResolver,
        layout: &mut TextLayout,
    ) -> bool {
        let Some(prepared) = self.prepare_short_plain_ascii(req, resolver) else {
            return false;
        };
        let wrap = prepared.wrap;
        let did_overflow_width = prepared.did_overflow_width;
        let synthesizes = prepared.synthesizes;
        if let Some(body) = Arc::get_mut(&mut layout.body) {
            if body.glyphs.is_packed() {
                self.spare_glyphs = std::mem::take(&mut body.glyphs);
            }
            body.clear();
            populate_short_ascii_body(body, prepared);
            body.give_back_room();
            layout.width = wrap;
            layout.wrap = wrap;
            layout.did_overflow_width = did_overflow_width;
            layout.synthesizes = synthesizes;
            layout.has_glyphs = true;
        } else {
            let mut body = LayoutBody::default();
            populate_short_ascii_body(&mut body, prepared);
            *layout = TextLayout {
                body: Arc::new(body),
                width: wrap,
                wrap,
                did_overflow_width,
                synthesizes,
                has_glyphs: true,
            };
        }
        true
    }
}

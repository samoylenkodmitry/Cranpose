use std::sync::Arc;

use cranpose_ui_graphics::{
    Rect,
    float::{at_least, is_finite_positive, within},
    whole,
};

use super::TextLayouter;
use crate::{
    advance_scale::AdvanceScale,
    bidi_level::BidiLevel,
    ellipsis_at::ellipsis_at,
    font::{FontFamily, FontStyle, FontSynthesis},
    font_fallback::ASCII_CONTROLS,
    font_family_resolver::{FontFamilyResolver, FontRequest},
    glyph_ink::InkReach,
    laid_glyphs::INLINE_GLYPHS,
    layout_body::{
        LayoutBody,
        short_ascii::{
            SHORT_FOLLOWS_MAX_BIT, SHORT_HOLD_ALL_BITS, SHORT_HOLD_EXTRA_BITS,
            SHORT_HOLD_FROM_WIDEST_BITS, ShortAsciiMetrics, ShortAsciiRare, short_ascii_base_meta,
        },
    },
    layout_input::AdvanceRounding,
    layout_options::TextLayoutOptions,
    line_box::{FontExtent, LineBoxInputs, pixel_grid},
    line_hold::fitting_hold,
    line_runs::font_extent,
    paragraph::{TextAlign, TextDirection},
    script::Script,
    shaper::ShortPackedAscii,
    single_line_run::SingleLineRun,
    style::{LineHeightStyle, ParagraphStyle},
    synthesized_style::SynthesizedStyle,
    text_layout::{TextLayout, WidthRange},
    text_layout_body::TextLayoutBody,
    typeface::Typeface,
};
#[cfg(feature = "whole-advances")]
use crate::{
    advance_scale::ShortRounding,
    laid_glyphs::{CompactGlyph, LaidGlyphs},
    shaped_glyphs::BreakBefore,
    shaper::{IDENTITY_CLUSTERS, ShortShapedAscii},
    text_layout::font_units,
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
const PRINTABLE_ASCII_MASK: u128 = ((1u128 << (b'~' - b' ' + 1)) - 1) << b' ';
const FAMILY_CUSTOM: u8 = 6;

#[inline]
const fn family_tag(family: &FontFamily) -> u8 {
    match family {
        FontFamily::Default => 0,
        FontFamily::SansSerif => 1,
        FontFamily::Serif => 2,
        FontFamily::Monospace => 3,
        FontFamily::Cursive => 4,
        FontFamily::Fantasy => 5,
        FontFamily::Named(_) | FontFamily::FileBacked(_) | FontFamily::LoadedTypeface(_) => {
            FAMILY_CUSTOM
        }
    }
}

#[inline]
const fn advances_tag(advances: AdvanceRounding) -> u8 {
    match advances {
        AdvanceRounding::None => 0,
        #[cfg(feature = "whole-advances")]
        AdvanceRounding::Glyphs => 1,
        #[cfg(feature = "whole-advances")]
        AdvanceRounding::GlyphsAndSpacing => 2,
    }
}

#[inline]
fn pack_key_words(
    req: &ShortPlainAsciiRequest<'_>,
    asked_bits: u32,
    grid_bits: u32,
    script: Script,
) -> (u64, u64) {
    let sizes = (u64::from(req.size.to_bits()) << 32) | u64::from(asked_bits);
    let style_bit = u64::from(matches!(req.font.style, FontStyle::Italic));
    let script_bit = u64::from(script == Script::LATIN);
    let adv_bits = u64::from(advances_tag(req.advances));
    let pad_bit = u64::from(include_font_padding(req.paragraph));
    let lhs_bit = u64::from(req.paragraph.line_height_style.is_some());
    let fam_bits = u64::from(family_tag(req.font.family));
    let attrs = u64::from(grid_bits)
        | (u64::from(req.font.weight.0) << 32)
        | (style_bit << 48)
        | (script_bit << 49)
        | (adv_bits << 50)
        | (pad_bit << 52)
        | (lhs_bit << 53)
        | (fam_bits << 54);
    (sizes, attrs)
}

struct ShortAsciiKey {
    sizes: u64,
    attrs: u64,
    rare: Option<Box<(FontFamily, Option<LineHeightStyle>)>>,
}

impl ShortAsciiKey {
    #[cold]
    #[inline(never)]
    fn new(sizes: u64, attrs: u64, req: &ShortPlainAsciiRequest<'_>) -> Self {
        let needs_rare = family_tag(req.font.family) == FAMILY_CUSTOM
            || req.paragraph.line_height_style.is_some();
        let rare = needs_rare
            .then(|| Box::new((req.font.family.clone(), req.paragraph.line_height_style)));
        Self { sizes, attrs, rare }
    }

    #[inline]
    fn matches(&self, sizes: u64, attrs: u64, req: &ShortPlainAsciiRequest<'_>) -> bool {
        if self.sizes != sizes || self.attrs != attrs {
            return false;
        }
        match &self.rare {
            None => true,
            Some(rare) => Self::matches_rare(rare, req),
        }
    }

    #[cold]
    #[inline(never)]
    fn matches_rare(
        rare: &(FontFamily, Option<LineHeightStyle>),
        req: &ShortPlainAsciiRequest<'_>,
    ) -> bool {
        rare.0 == *req.font.family && rare.1 == req.paragraph.line_height_style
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
    reach_y: f32,
    reach_h: f32,
    fit_slack: Option<f32>,
    grid: f32,
    unit_grid: bool,
    base_flags: u8,
    base_high: u8,
    glyph_ink_high: u8,
    line_ink_reach: InkReach,
    synthesized_bold: Option<f32>,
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
    resolver_id: usize,
    slots: [Option<ShortAsciiSlot>; SHORT_ASCII_SLOTS],
}

impl ShortAsciiCache {
    pub(super) fn clear(&mut self) {
        self.slots = Default::default();
    }

    #[cold]
    #[inline(never)]
    fn reset_for_resolver(&mut self, resolver_id: usize) {
        self.resolver_id = resolver_id;
        self.slots = Default::default();
    }

    #[inline]
    fn find_slot(
        &mut self,
        resolver_id: usize,
        sizes: u64,
        attrs: u64,
        req: &ShortPlainAsciiRequest<'_>,
    ) -> Option<usize> {
        if self.resolver_id != resolver_id {
            self.reset_for_resolver(resolver_id);
            return None;
        }
        for (index, slot) in self.slots.iter().enumerate() {
            if let Some(slot) = slot
                && slot.key.matches(sizes, attrs, req)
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

    #[cold]
    #[inline(never)]
    fn insert(&mut self, slot: ShortAsciiSlot) -> usize {
        self.slots.rotate_right(1);
        self.slots[0] = Some(slot);
        0
    }

    #[inline]
    fn resolve_entry(
        &mut self,
        shaper: &mut crate::shaper::Shaper,
        req: &ShortPlainAsciiRequest<'_>,
        resolver: &FontFamilyResolver,
        (asked, grid): (f32, f32),
        script: Script,
    ) -> Option<&ShortAsciiEntry> {
        let resolver_id = resolver.id();
        let asked_bits = canonical_bits(asked);
        let grid_bits = grid.to_bits();
        let (sizes, attrs) = pack_key_words(req, asked_bits, grid_bits, script);
        let slot_index = match self.find_slot(resolver_id, sizes, attrs, req) {
            Some(index) => index,
            None => {
                let state = build_short_ascii_entry(shaper, req, resolver, (asked, grid), script);
                let key = ShortAsciiKey::new(sizes, attrs, req);
                self.insert(ShortAsciiSlot { key, state })
            }
        };
        let slot = self.slots[slot_index].as_mut()?;
        let ShortAsciiState::Ready(entry) = &mut slot.state else {
            return None;
        };
        if entry.shaper_epoch != shaper.plan_epoch() {
            let (epoch, face_index, plain_index) =
                shaper.plain_ltr_plan(&entry.typeface, req.font.weight, req.font.style, script)?;
            entry.shaper_epoch = epoch;
            entry.face_index = face_index;
            entry.plain_index = plain_index;
        }
        Some(entry)
    }
}

struct BuiltShortAscii {
    body: LayoutBody,
    wrap: f32,
    did_overflow_width: bool,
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

// Per-byte classification for short printable ASCII validation:
// bit 0 = ASCII letter (A-Z, a-z); bit 1 = invalid (outside ' '..='~').
const ASCII_CLASS_LETTER: u8 = 1;
const ASCII_CLASS_INVALID: u8 = 2;
const ASCII_CLASS: [u8; 256] = {
    let mut table = [ASCII_CLASS_INVALID; 256];
    let mut b = b' ';
    while b <= b'~' {
        table[b as usize] = if (b >= b'A' && b <= b'Z') || (b >= b'a' && b <= b'z') {
            ASCII_CLASS_LETTER
        } else {
            0
        };
        b += 1;
    }
    table
};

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
    let mut class = 0u8;
    for &byte in bytes {
        class |= ASCII_CLASS[usize::from(byte)];
    }
    if (class & ASCII_CLASS_INVALID) != 0 {
        return None;
    }
    let has_letter = (class & ASCII_CLASS_LETTER) != 0;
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
    let raw_mask = if resolver.typefaces().len() == 1 {
        u128::MAX
    } else {
        typeface.coverage().ascii() | ASCII_CONTROLS
    };
    let ascii_mask = if (raw_mask & PRINTABLE_ASCII_MASK) == PRINTABLE_ASCII_MASK {
        u128::MAX
    } else {
        raw_mask
    };
    let advances = AdvanceScale::of_parts(req.size, grid, req.advances, typeface);
    #[cfg(feature = "whole-advances")]
    let rounding = ShortRounding::of((req.size, grid, req.advances), typeface, advances);
    let extent = FontExtent::NONE.holding(font_extent(typeface, advances.of_line()), 0.0);
    let line_pixels = LineBoxInputs::of(req.paragraph, extent, asked, grid).pixels();
    let advance = line_pixels.height / grid;
    let height = (line_pixels.height - line_pixels.trim_top - line_pixels.trim_bottom) / grid;
    let baseline = (line_pixels.baseline - line_pixels.trim_top) / grid;
    let (line_ink_reach, band_past_y_h) =
        typeface
            .glyph_inks()
            .single_line_reach(advances.scale, extent, (baseline, height));
    let (reach_y, reach_h) = match (line_ink_reach, band_past_y_h) {
        (InkReach::Lines, Some((y, band_height))) => {
            let top = 0.0_f32.min(y);
            let bottom = 0.0_f32.max(y + band_height);
            (top, (bottom - top).max(0.0))
        }
        _ => (0.0, 0.0),
    };
    let synthesis = typeface.synthesis(req.font.weight, req.font.style, FontSynthesis::All);
    let mut synthesized = SynthesizedStyle::default();
    synthesized.add(synthesis, req.size);
    let synthesizes = synthesized != SynthesizedStyle::default();
    let (base_flags, base_high, glyph_ink_high) =
        short_ascii_base_meta(synthesized, line_ink_reach);
    let fit_slack = req.advances.rounds_glyphs().then_some(1.0 / 16.0 / grid);
    let unit_grid = grid.to_bits() == 1.0_f32.to_bits();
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
        reach_y,
        reach_h,
        fit_slack,
        grid,
        unit_grid,
        base_flags,
        base_high,
        glyph_ink_high,
        line_ink_reach,
        synthesized_bold: synthesized.bold_size,
        synthesizes,
    })
}

#[cfg(feature = "whole-advances")]
#[inline]
fn pack_rounded_glyphs(
    rounding: ShortRounding,
    scale: f32,
    shaped: &ShortShapedAscii,
) -> Option<ShortPackedAscii> {
    let len = usize::from(shaped.len);
    let mut final_advances = [0i32; INLINE_GLYPHS];
    rounding.round_inline(
        len,
        &shaped.glyph_ids,
        &shaped.own_advances,
        &shaped.kerns,
        &mut final_advances,
    );
    let mut compact = [CompactGlyph::ZERO; INLINE_GLYPHS];
    let mut widest = 0.0_f32;
    for index in 0..len {
        let advance = final_advances[index];
        let before = if (shaped.unsafe_before & (1u8 << index)) != 0 {
            BreakBefore::Unsafe
        } else {
            BreakBefore::Safe
        };
        compact[index] = CompactGlyph::try_pack_plain(shaped.glyph_ids[index], advance, before)?;
        widest += font_units(advance) * scale;
    }
    if widest.to_bits() != 0.0_f32.max(widest).to_bits() {
        return None;
    }
    Some(ShortPackedAscii {
        glyphs: LaidGlyphs::from_inline(compact, IDENTITY_CLUSTERS, shaped.len),
        widest,
        len: shaped.len,
        inks_out: shaped.inks_out,
    })
}

#[inline]
fn encode_hold_bits(hold: WidthRange, widest: f32) -> (u8, Option<WidthRange>) {
    if hold.min.to_bits() == f32::NEG_INFINITY.to_bits()
        && hold.max.to_bits() == f32::INFINITY.to_bits()
    {
        (SHORT_HOLD_ALL_BITS, None)
    } else if hold.min.to_bits() == widest.to_bits()
        && hold.max.to_bits() == f32::INFINITY.to_bits()
    {
        (SHORT_HOLD_FROM_WIDEST_BITS, None)
    } else {
        (SHORT_HOLD_EXTRA_BITS, Some(hold))
    }
}

#[cold]
#[inline(never)]
fn resolve_ellipsis_hold(
    options: TextLayoutOptions,
    widest: f32,
    fitting: f32,
    fit_slack: Option<f32>,
) -> Option<(u8, Option<WidthRange>)> {
    let options = options.normalized();
    let ellipsis = ellipsis_at(&options);
    if (options.soft_wrap || ellipsis.is_some()) && widest > fitting {
        return None;
    }
    let mut hold = fitting_hold(&options, widest);
    if ellipsis.is_some() {
        hold.narrow(widest, f32::INFINITY);
    }
    let hold = fit_slack.map_or(hold, |slack| hold.less(slack));
    Some(encode_hold_bits(hold, widest))
}

#[inline]
fn short_ascii_wrap_and_hold(
    req: &ShortPlainAsciiRequest<'_>,
    entry: &ShortAsciiEntry,
    widest: f32,
    content_width: f32,
) -> Option<(f32, u8, Option<WidthRange>, bool)> {
    let is_ellipsis = req.options.overflow.is_ellipsis();
    let follows_max = req.options.soft_wrap || is_ellipsis;
    if !follows_max {
        let wrap = at_least(content_width, req.min_width);
        return Some((wrap, SHORT_HOLD_ALL_BITS, None, false));
    }
    let wrap = if req.min_width >= req.max_width {
        req.max_width
    } else {
        within(content_width, req.min_width, req.max_width)
    };
    let fitting = entry.fit_slack.map_or(wrap, |slack| wrap + slack);
    let (bits, extra) = if !is_ellipsis {
        if widest > fitting {
            return None;
        }
        match entry.fit_slack {
            None => (SHORT_HOLD_FROM_WIDEST_BITS, None),
            Some(slack) => encode_hold_bits(
                WidthRange {
                    min: widest,
                    max: f32::INFINITY,
                }
                .less(slack),
                widest,
            ),
        }
    } else {
        resolve_ellipsis_hold(req.options, widest, fitting, entry.fit_slack)?
    };
    Some((wrap, bits, extra, true))
}

#[inline]
fn build_short_ascii_with<R>(
    req: &ShortPlainAsciiRequest<'_>,
    entry: &ShortAsciiEntry,
    packed: ShortPackedAscii,
    finish: impl FnOnce(LayoutBody, f32, f32, Option<ShortAsciiRare>) -> R,
) -> Option<R> {
    let widest = packed.widest;
    let adjusted = entry.fit_slack.map_or(widest, |slack| widest - slack);
    let content_width = if entry.unit_grid {
        whole::ceil(adjusted)
    } else {
        whole::ceil(adjusted * entry.grid) / entry.grid
    };
    let (wrap, hold_bits, hold_extra, follows_max) =
        short_ascii_wrap_and_hold(req, entry, widest, content_width)?;
    let flags = entry.base_flags
        | hold_bits
        | if follows_max {
            SHORT_FOLLOWS_MAX_BIT
        } else {
            0
        };
    let (ink_reach, high) = if packed.inks_out {
        (InkReach::Glyphs, entry.glyph_ink_high)
    } else {
        (entry.line_ink_reach, entry.base_high)
    };
    let meta = u16::from_le_bytes([flags, high]);
    let align = req.paragraph.text_align;
    let aligned = !matches!(
        align,
        TextAlign::Start | TextAlign::Left | TextAlign::Unspecified
    );
    let rare = (hold_extra.is_some()
        || entry.synthesized_bold.is_some()
        || aligned
        || ink_reach == InkReach::Glyphs)
        .then_some(ShortAsciiRare {
            hold: hold_extra,
            synthesized_bold: entry.synthesized_bold,
            align,
            wrap,
            ink_reach,
        });
    let body = LayoutBody::new_short_ascii(
        entry.typeface.clone(),
        packed.glyphs,
        SingleLineRun::new(
            entry.advances.size,
            entry.baseline,
            u16::from(packed.len),
            BidiLevel::LTR,
        ),
        meta,
        ShortAsciiMetrics {
            widest,
            height: entry.height,
            advance: entry.advance,
            content_width,
            glyph_reach: Rect {
                x: 0.0,
                y: entry.reach_y,
                width: widest,
                height: entry.reach_h,
            },
        },
    );
    Some(finish(body, widest, wrap, rare))
}

#[cold]
#[inline(never)]
fn finish_short_ascii_rare_arc(body: &mut Arc<LayoutBody>, rare: ShortAsciiRare) {
    if let Some(inner) = Arc::get_mut(body) {
        inner.finish_short_ascii_rare(rare);
    }
}

#[inline]
fn build_short_ascii_body(
    req: &ShortPlainAsciiRequest<'_>,
    entry: &ShortAsciiEntry,
    packed: ShortPackedAscii,
) -> Option<BuiltShortAscii> {
    build_short_ascii_with(req, entry, packed, |mut body, widest, wrap, rare| {
        let did_overflow_width = widest > wrap || wrap > req.max_width;
        if let Some(rare) = rare {
            body.finish_short_ascii_rare(rare);
        }
        BuiltShortAscii {
            body,
            wrap,
            did_overflow_width,
            synthesizes: entry.synthesizes,
        }
    })
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "short plain ASCII layout fast path lives in its own submodule"
)]
impl TextLayouter {
    #[inline]
    fn shape_short_plain_ascii(
        &mut self,
        req: &ShortPlainAsciiRequest<'_>,
        resolver: &FontFamilyResolver,
    ) -> Option<(&ShortAsciiEntry, ShortPackedAscii)> {
        let script = validate_short_ascii(req)?;
        let grid = pixel_grid(req.grid);
        let asked = if req.paragraph.line_height.is_unspecified() {
            f32::NAN
        } else {
            req.line_height.unwrap_or(f32::NAN)
        };
        let Self {
            short_ascii,
            shaper,
            ..
        } = self;
        let entry = short_ascii.resolve_entry(shaper, req, resolver, (asked, grid), script)?;
        let bytes = req.text.as_bytes();
        let ascii_mask = entry.ascii_mask;
        if ascii_mask != u128::MAX
            && bytes
                .iter()
                .any(|&byte| (ascii_mask >> u32::from(byte)) & 1 == 0)
        {
            return None;
        }
        #[cfg(feature = "whole-advances")]
        let packed = if let Some(rounding) = entry.rounding {
            let shaped = shaper.shape_short_ascii(
                (entry.face_index, entry.plain_index),
                &entry.typeface,
                bytes,
            )?;
            pack_rounded_glyphs(rounding, entry.advances.scale, &shaped)?
        } else {
            shaper.shape_short_ascii_packed(
                (entry.face_index, entry.plain_index),
                &entry.typeface,
                bytes,
                entry.advances.scale,
            )?
        };
        #[cfg(not(feature = "whole-advances"))]
        let packed = shaper.shape_short_ascii_packed(
            (entry.face_index, entry.plain_index),
            &entry.typeface,
            bytes,
            entry.advances.scale,
        )?;
        Some((entry, packed))
    }

    #[cold]
    #[inline(never)]
    fn prepare_short_plain_ascii(
        &mut self,
        req: &ShortPlainAsciiRequest<'_>,
        resolver: &FontFamilyResolver,
    ) -> Option<BuiltShortAscii> {
        let (entry, packed) = self.shape_short_plain_ascii(req, resolver)?;
        build_short_ascii_body(req, entry, packed)
    }

    /// Lays out a short (1..=6 byte) plain printable ASCII paragraph that fits
    /// on one line directly into a `(wrap, TextLayoutBody)` pair, skipping
    /// intermediate `TextLayout` construction. Returns `None` when the general
    /// [`TextLayouter::layout`] path is needed.
    #[inline(never)]
    pub fn try_layout_short_plain_ascii_body(
        &mut self,
        req: &ShortPlainAsciiRequest<'_>,
        resolver: &FontFamilyResolver,
    ) -> Option<(f32, TextLayoutBody)> {
        let (entry, packed) = self.shape_short_plain_ascii(req, resolver)?;
        build_short_ascii_with(req, entry, packed, |body, _, wrap, rare| {
            let mut body = Arc::new(body);
            if let Some(rare) = rare {
                finish_short_ascii_rare_arc(&mut body, rare);
            }
            (wrap, TextLayoutBody::from_arc(body))
        })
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
        let (_, body) = self.try_layout_short_plain_ascii_body(req, resolver)?;
        Some(body.to_layout((req.min_width, req.max_width)))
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
        let Some(built) = self.prepare_short_plain_ascii(req, resolver) else {
            return false;
        };
        if let Some(body) = Arc::get_mut(&mut layout.body) {
            if body.glyphs.is_packed() {
                self.spare_glyphs = std::mem::take(&mut body.glyphs);
            }
            body.refill(built.body);
            layout.width = built.wrap;
            layout.wrap = built.wrap;
            layout.did_overflow_width = built.did_overflow_width;
            layout.synthesizes = built.synthesizes;
            layout.has_glyphs = true;
        } else {
            *layout = TextLayout {
                body: Arc::new(built.body),
                width: built.wrap,
                wrap: built.wrap,
                did_overflow_width: built.did_overflow_width,
                synthesizes: built.synthesizes,
                has_glyphs: true,
            };
        }
        true
    }
}

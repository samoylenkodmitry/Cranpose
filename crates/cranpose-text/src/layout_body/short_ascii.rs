use cranpose_ui_graphics::Rect;

use super::{
    FLAG_FOLLOWS_MAX, FLAG_SYNTHESIZED_ITALIC, HOLD_ALL, HOLD_EXTRA, HOLD_FROM_WIDEST, HOLD_SHIFT,
    META_HAS_GLYPHS, META_SYNTHESIZES,
};
use crate::{
    glyph_ink::InkReach, paragraph::TextAlign, synthesized_style::SynthesizedStyle,
    text_layout::WidthRange,
};

pub(crate) const SHORT_HOLD_ALL_BITS: u8 = HOLD_ALL << HOLD_SHIFT;
pub(crate) const SHORT_HOLD_FROM_WIDEST_BITS: u8 = HOLD_FROM_WIDEST << HOLD_SHIFT;
pub(crate) const SHORT_HOLD_EXTRA_BITS: u8 = HOLD_EXTRA << HOLD_SHIFT;
pub(crate) const SHORT_FOLLOWS_MAX_BIT: u8 = FLAG_FOLLOWS_MAX;

#[derive(Clone, Copy)]
pub(crate) struct ShortAsciiMetrics {
    pub(crate) widest: f32,
    pub(crate) height: f32,
    pub(crate) advance: f32,
    pub(crate) content_width: f32,
    pub(crate) glyph_reach: Rect,
}

#[derive(Clone, Copy)]
pub(crate) struct ShortAsciiRare {
    pub(crate) hold: Option<WidthRange>,
    pub(crate) synthesized_bold: Option<f32>,
    pub(crate) align: TextAlign,
    pub(crate) wrap: f32,
    pub(crate) ink_reach: InkReach,
}

pub(crate) fn short_ascii_base_meta(
    synthesized: SynthesizedStyle,
    ink_reach: InkReach,
) -> (u8, u8, u8) {
    let base_flags = if synthesized.italic {
        FLAG_SYNTHESIZED_ITALIC
    } else {
        0
    };
    let ink_bits = match ink_reach {
        InkReach::Within => 0,
        InkReach::Lines => 1,
        InkReach::Glyphs => 2,
    };
    let synth_bit = if synthesized != SynthesizedStyle::default() {
        META_SYNTHESIZES
    } else {
        0
    };
    let base_high = ink_bits | META_HAS_GLYPHS | synth_bit;
    let glyph_ink_high = 2 | META_HAS_GLYPHS | synth_bit;
    (base_flags, base_high, glyph_ink_high)
}

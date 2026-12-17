use std::{cell::Cell, sync::Arc};

use crate::{
    density::{Density, intern_density},
    text::{AnnotatedString, RenderString, TextLayoutOptions, layout_cache::CacheAdmission},
};

// `flags` bits (low byte of `density_and_flags`):
// - bit 0: `measured_widths_in_table` (spilled into `UiThreadState::rare_text_measured_widths`)
// - bit 1: `has_measured_bounds`
// - bit 2: `changed`
// - bits 3..=4: `CacheAdmission`
// - bits 5..=7: `TextOverflow` kind (0..=5)
pub(super) const FLAG_MEASURED_WIDTHS_IN_TABLE: u8 = 1 << 0;
pub(super) const FLAG_HAS_MEASURED_BOUNDS: u8 = 1 << 1;
pub(super) const FLAG_CHANGED: u8 = 1 << 2;
pub(super) const FLAG_ADMISSION_SHIFT: u8 = 3;
pub(super) const FLAG_ADMISSION_MASK: u8 = 0b11 << FLAG_ADMISSION_SHIFT;
pub(super) const FLAG_OVERFLOW_SHIFT: u8 = 5;
pub(super) const FLAG_OVERFLOW_MASK: u8 = 0b111 << FLAG_OVERFLOW_SHIFT;
pub(super) const RUNTIME_FLAGS_MASK: u8 =
    FLAG_MEASURED_WIDTHS_IN_TABLE | FLAG_HAS_MEASURED_BOUNDS | FLAG_CHANGED;

// High byte of `density_and_flags`: interned `Density` id (`0..=254` inline,
// `255` stored in `RareTextOptions::rare_density`).
pub(super) const DENSITY_ID_RARE: u8 = u8::MAX;

// `min_lines_and_wrap` bits:
// - bits 0..=6: `min_lines` (`0..=126` inline, `127 = MIN_LINES_RARE`)
// - bit 7: `soft_wrap`
pub(super) const SOFT_WRAP_BIT: u8 = 1 << 7;
pub(super) const MIN_LINES_MASK: u8 = 0x7f;

pub(super) const OVERFLOW_CLIP: u8 = 0;
pub(super) const OVERFLOW_ELLIPSIS: u8 = 1;
pub(super) const OVERFLOW_VISIBLE: u8 = 2;
pub(super) const OVERFLOW_START_ELLIPSIS: u8 = 3;
pub(super) const OVERFLOW_MIDDLE_ELLIPSIS: u8 = 4;
pub(super) const OVERFLOW_SCALE_DOWN: u8 = 5;

// Normalized `max_lines` is always >= 1, so `0` encodes unbounded (`usize::MAX`),
// `1..=254` stay inline, and `255` spills to `RareTextOptions::max_lines`.
pub(super) const MAX_LINES_UNBOUNDED: u8 = 0;
pub(super) const MAX_LINES_RARE: u8 = u8::MAX;
pub(super) const MIN_LINES_RARE: u8 = MIN_LINES_MASK;

#[derive(Debug)]
pub(super) struct RareTextOptions {
    pub(super) scale_down_min_sp: f32,
    pub(super) measured_max_height: Cell<f32>,
    pub(super) max_lines: u32,
    pub(super) min_lines: u16,
    pub(super) rare_density: Density,
    pub(super) annotated_with_handlers: Option<AnnotatedString>,
}

pub(super) struct PackedTextState {
    pub(super) content: Arc<RenderString>,
    pub(super) density_id: u8,
    pub(super) overflow_kind: u8,
    pub(super) max_lines: u8,
    pub(super) min_lines_and_wrap: u8,
    pub(super) rare: Option<Box<RareTextOptions>>,
}

#[inline]
pub(super) fn encode_density_id(density: Density) -> (u8, bool) {
    let id = intern_density(density);
    match u8::try_from(id) {
        Ok(small) if small != DENSITY_ID_RARE => (small, false),
        _ => (DENSITY_ID_RARE, true),
    }
}

#[inline]
pub(super) const fn encode_source_bits(admission: CacheAdmission, overflow_kind: u8) -> u8 {
    let admission_bits = match admission {
        CacheAdmission::First => 0,
        CacheAdmission::Changed => 1,
        CacheAdmission::Drawn => 2,
    };
    (admission_bits << FLAG_ADMISSION_SHIFT) | (overflow_kind << FLAG_OVERFLOW_SHIFT)
}

#[inline]
const fn encode_min_lines_and_wrap(min_inline: u8, soft_wrap: bool) -> u8 {
    (min_inline & MIN_LINES_MASK) | if soft_wrap { SOFT_WRAP_BIT } else { 0 }
}

#[inline]
pub(super) const fn decode_admission(flags: u8) -> CacheAdmission {
    match (flags & FLAG_ADMISSION_MASK) >> FLAG_ADMISSION_SHIFT {
        0 => CacheAdmission::First,
        1 => CacheAdmission::Changed,
        _ => CacheAdmission::Drawn,
    }
}

#[inline]
fn encode_overflow(overflow: crate::text::TextOverflow) -> (u8, Option<f32>) {
    match overflow {
        crate::text::TextOverflow::Clip => (OVERFLOW_CLIP, None),
        crate::text::TextOverflow::Ellipsis => (OVERFLOW_ELLIPSIS, None),
        crate::text::TextOverflow::Visible => (OVERFLOW_VISIBLE, None),
        crate::text::TextOverflow::StartEllipsis => (OVERFLOW_START_ELLIPSIS, None),
        crate::text::TextOverflow::MiddleEllipsis => (OVERFLOW_MIDDLE_ELLIPSIS, None),
        crate::text::TextOverflow::ScaleDown { min_font_size_sp } => {
            (OVERFLOW_SCALE_DOWN, Some(min_font_size_sp))
        }
    }
}

#[cold]
#[inline(never)]
fn box_rare_text_options(
    scale_down_min_sp: f32,
    max_lines: u32,
    min_lines: u16,
    rare_density: Density,
    annotated_with_handlers: Option<AnnotatedString>,
) -> Box<RareTextOptions> {
    Box::new(RareTextOptions {
        scale_down_min_sp,
        measured_max_height: Cell::new(f32::INFINITY),
        max_lines,
        min_lines,
        rare_density,
        annotated_with_handlers,
    })
}

#[inline]
pub(super) fn pack_text_state(
    text: AnnotatedString,
    options: TextLayoutOptions,
    density: Density,
) -> PackedTextState {
    let (overflow_kind, scale_down) = encode_overflow(options.overflow);
    let max_lines_u32 = u32::try_from(options.max_lines).unwrap_or(u32::MAX);
    let min_lines_u16 = u16::try_from(options.min_lines).unwrap_or(u16::MAX);
    let max_inline = if max_lines_u32 == u32::MAX {
        MAX_LINES_UNBOUNDED
    } else if max_lines_u32 > 0 && max_lines_u32 < u32::from(MAX_LINES_RARE) {
        u8::try_from(max_lines_u32).unwrap_or(MAX_LINES_RARE)
    } else {
        MAX_LINES_RARE
    };
    let min_inline = if min_lines_u16 < u16::from(MIN_LINES_RARE) {
        u8::try_from(min_lines_u16).unwrap_or(MIN_LINES_RARE)
    } else {
        MIN_LINES_RARE
    };
    let (density_id, density_is_rare) = encode_density_id(density);
    let has_handlers = text.has_clickable_links();
    let (content, annotated_with_handlers) = if has_handlers {
        (Arc::clone(text.render_string()), Some(text))
    } else {
        (text.into_render_string(), None)
    };
    let rare = (scale_down.is_some()
        || max_inline == MAX_LINES_RARE
        || min_inline == MIN_LINES_RARE
        || density_is_rare
        || has_handlers)
        .then(|| {
            box_rare_text_options(
                scale_down.unwrap_or(1.0),
                max_lines_u32,
                min_lines_u16,
                density,
                annotated_with_handlers,
            )
        });
    PackedTextState {
        content,
        density_id,
        overflow_kind,
        max_lines: max_inline,
        min_lines_and_wrap: encode_min_lines_and_wrap(min_inline, options.soft_wrap),
        rare,
    }
}

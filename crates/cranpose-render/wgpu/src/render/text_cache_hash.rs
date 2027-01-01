use std::hash::{Hash, Hasher};

use cranpose_ui_graphics::Rect;

use super::hash_f32_for_cache;
use crate::scene::TextDraw;

pub(crate) fn hash_text_raster_geometry_for_cache<H: Hasher>(
    rect: Rect,
    static_text_motion: bool,
    state: &mut H,
) {
    hash_f32_for_cache(rect.width, state);
    hash_f32_for_cache(rect.height, state);
    static_text_motion.hash(state);
    if !static_text_motion {
        hash_f32_for_cache(rect.x.fract(), state);
        hash_f32_for_cache(rect.y.fract(), state);
    }
}

// A paragraph can reuse lines with the same paint across different layouts.
pub(crate) fn hash_text_draw_for_cache<H: Hasher>(
    text_draw: &TextDraw,
    raster_rect: Rect,
    text_scale: f32,
    state: &mut H,
) -> u64 {
    text_draw.style_hash.hash(state);
    text_draw.hash_glyph_paint(state);
    hash_text_gradient_phase_for_cache(text_draw, raster_rect, state);
    let size = u64::from(text_draw.font_size.to_bits());
    state.write_u64(size | (u64::from(text_scale.to_bits()) << 32));
    let paint = state.finish();
    text_draw.text_render_hash().hash(state);
    text_draw.layout.id().hash(state);
    paint
}

fn hash_text_gradient_phase_for_cache<H: Hasher>(
    text_draw: &TextDraw,
    raster_rect: Rect,
    state: &mut H,
) {
    if text_draw.has_gradient() {
        for coordinate in [raster_rect.x, raster_rect.y] {
            let phase = if coordinate >= 0.0 {
                coordinate.rem_euclid(4.0)
            } else {
                coordinate
            };
            phase.to_bits().hash(state);
        }
    }
}

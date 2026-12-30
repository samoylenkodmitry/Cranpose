use cranpose_render_common::layer_paint::LayerPaint;
use cranpose_ui_graphics::Rect;

use crate::{
    render::{
        GlyphInstance, GlyphQuads, TargetRect, ViewportUniformParams,
        text_item_cache::MAX_EXACT_ORIGIN,
    },
    scene::TextDraw,
};

// Shared glyph shift-and-append helper so all plain cache emission paths share
// one `Vec::extend` monomorphization.
#[cfg_attr(not(target_arch = "wasm32"), inline)]
pub(crate) fn extend_moved_glyphs(
    out: &mut Vec<GlyphInstance>,
    src: &[GlyphInstance],
    moved: [f32; 2],
) {
    out.extend(src.iter().map(|glyph| glyph.moved(moved)));
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum CachedPlainAlignment {
    Plain,
    Aligned,
}

impl CachedPlainAlignment {
    #[inline]
    pub(crate) fn of(quads: GlyphQuads) -> Self {
        match quads {
            GlyphQuads::Aligned => Self::Aligned,
            GlyphQuads::Plain | GlyphQuads::Turned => Self::Plain,
        }
    }

    #[inline]
    pub(crate) fn quads(self) -> GlyphQuads {
        match self {
            Self::Aligned => GlyphQuads::Aligned,
            Self::Plain => GlyphQuads::Plain,
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct ExactPlainDraw {
    pub(crate) alignment: CachedPlainAlignment,
    pub(crate) scissor: Option<TargetRect>,
    pub(crate) bounds: TargetRect,
}

// Whether a plain cut slice stored in `exact_plain` is tied to an external
// clip/viewport edge (`Clipped`) or was cut solely by the text's own
// `glyph_reach` at whole-pixel `origin`, making it reusable across whole-pixel
// moves while its shifted `rel_bounds` stay inside the viewport and clip.
#[derive(Clone, Copy)]
pub(crate) enum PlainCutKind {
    Clipped,
    ReachCut {
        origin: [f32; 2],
        rel_bounds: [i16; 4],
    },
}

const FLAG_SNAPPED: u8 = 1 << 0;
const FLAG_HAS_CLIP: u8 = 1 << 1;

pub(super) const NO_EXTRA_STYLE: u32 = u32::MAX;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum PaintPresence {
    None,
    Stored,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct ExtraStyle {
    color: [u32; 4],
    scale: u32,
}

impl ExtraStyle {
    pub(super) fn of(text_draw: &TextDraw) -> Self {
        let color = text_draw.color();
        Self {
            color: [
                color.r().to_bits(),
                color.g().to_bits(),
                color.b().to_bits(),
                color.a().to_bits(),
            ],
            scale: text_draw.scale().to_bits(),
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct ContentKey {
    pub(super) text_hash: u64,
    style_hash: u64,
    layout_id: u32,
    font_size: u32,
    root_scale: u32,
    color_rgba8: u32,
}

impl ContentKey {
    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    pub(super) fn of(text_draw: &TextDraw, root_scale: f32) -> Self {
        Self {
            text_hash: text_draw.text_render_hash(),
            style_hash: text_draw.style_hash,
            layout_id: text_draw.layout.id(),
            font_size: text_draw.font_size.to_bits(),
            root_scale: root_scale.to_bits(),
            color_rgba8: text_draw.color_rgba8_bits(),
        }
    }

    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    pub(super) fn matches(
        &self,
        text_draw: &TextDraw,
        root_scale: f32,
        (paint, paint_slot, extra_style_slot): (PaintPresence, u32, u32),
        (paints, extra_styles): (&[LayerPaint], &[ExtraStyle]),
    ) -> bool {
        if self.text_hash != text_draw.text_render_hash()
            || self.style_hash != text_draw.style_hash
            || self.font_size != text_draw.font_size.to_bits()
            || self.root_scale != root_scale.to_bits()
        {
            return false;
        }
        if text_draw.is_plain_extra() {
            return paint == PaintPresence::None
                && extra_style_slot == NO_EXTRA_STYLE
                && self.color_rgba8 == text_draw.color_rgba8_bits()
                && self.layout_id == text_draw.layout.id();
        }
        if self.layout_id != text_draw.layout.id() {
            return false;
        }
        self.matches_extra(
            text_draw,
            (paint, paint_slot, extra_style_slot),
            (paints, extra_styles),
        )
    }

    #[cold]
    #[inline(never)]
    fn matches_extra(
        &self,
        text_draw: &TextDraw,
        (paint, paint_slot, extra_style_slot): (PaintPresence, u32, u32),
        (paints, extra_styles): (&[LayerPaint], &[ExtraStyle]),
    ) -> bool {
        let style_matches = if text_draw.has_exact_color_or_scale() {
            extra_style_slot != NO_EXTRA_STYLE
                && extra_styles
                    .get(extra_style_slot as usize)
                    .is_some_and(|extra| *extra == ExtraStyle::of(text_draw))
        } else {
            extra_style_slot == NO_EXTRA_STYLE && self.color_rgba8 == text_draw.color_rgba8_bits()
        };
        if !style_matches {
            return false;
        }
        match paint {
            PaintPresence::None => *text_draw.layer_paint() == LayerPaint::NONE,
            PaintPresence::Stored => paints
                .get(paint_slot as usize)
                .is_some_and(|held| held == text_draw.layer_paint()),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct ExactKey {
    pub(super) logical: [u32; 4],
    clip: [u32; 4],
    vp_offset: [u32; 2],
    vp_size: [u32; 2],
    transform: [u32; 6],
    flags: u8,
}

impl ExactKey {
    pub(super) const EMPTY: Self = Self {
        logical: [0; 4],
        clip: [0; 4],
        vp_offset: [0; 2],
        vp_size: [0; 2],
        transform: [0; 6],
        flags: 0,
    };

    #[inline]
    pub(super) fn of(
        text_draw: &TextDraw,
        logical: Rect,
        viewport: &ViewportUniformParams,
    ) -> Self {
        let mut flags = u8::from(text_draw.has_snap_anchor()) * FLAG_SNAPPED;
        let clip = match text_draw.clip() {
            Some(clip) => {
                flags |= FLAG_HAS_CLIP;
                [
                    clip.x.to_bits(),
                    clip.y.to_bits(),
                    clip.width.to_bits(),
                    clip.height.to_bits(),
                ]
            }
            None => [0; 4],
        };
        Self {
            logical: [
                logical.x.to_bits(),
                logical.y.to_bits(),
                logical.width.to_bits(),
                logical.height.to_bits(),
            ],
            clip,
            vp_offset: [viewport.offset[0].to_bits(), viewport.offset[1].to_bits()],
            vp_size: [viewport.width, viewport.height],
            transform: viewport.transform.bits(),
            flags,
        }
    }

    // Updates `self` in place on the identity-transform fast path where
    // `logical.height` and `transform` are already known to match.
    #[inline]
    pub(super) fn update_identity(
        &mut self,
        text_draw: &TextDraw,
        logical: Rect,
        viewport: &ViewportUniformParams,
    ) {
        self.logical[0] = logical.x.to_bits();
        self.logical[1] = logical.y.to_bits();
        self.logical[2] = logical.width.to_bits();
        self.vp_offset = [viewport.offset[0].to_bits(), viewport.offset[1].to_bits()];
        self.vp_size = [viewport.width, viewport.height];
        let mut flags = u8::from(text_draw.has_snap_anchor()) * FLAG_SNAPPED;
        self.clip = match text_draw.clip() {
            Some(clip) => {
                flags |= FLAG_HAS_CLIP;
                [
                    clip.x.to_bits(),
                    clip.y.to_bits(),
                    clip.width.to_bits(),
                    clip.height.to_bits(),
                ]
            }
            None => [0; 4],
        };
        self.flags = flags;
    }

    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    pub(super) fn matches(
        &self,
        text_draw: &TextDraw,
        logical: Rect,
        viewport: &ViewportUniformParams,
    ) -> bool {
        if self.logical[1] != logical.y.to_bits()
            || self.logical[0] != logical.x.to_bits()
            || self.logical[2] != logical.width.to_bits()
            || self.logical[3] != logical.height.to_bits()
            || self.vp_offset[0] != viewport.offset[0].to_bits()
            || self.vp_offset[1] != viewport.offset[1].to_bits()
            || self.vp_size[0] != viewport.width
            || self.vp_size[1] != viewport.height
            || self.transform != viewport.transform.bits()
        {
            return false;
        }
        let snapped = (self.flags & FLAG_SNAPPED) != 0;
        if snapped != text_draw.has_snap_anchor() {
            return false;
        }
        let has_clip = (self.flags & FLAG_HAS_CLIP) != 0;
        match text_draw.clip() {
            Some(clip) => {
                has_clip
                    && self.clip
                        == [
                            clip.x.to_bits(),
                            clip.y.to_bits(),
                            clip.width.to_bits(),
                            clip.height.to_bits(),
                        ]
            }
            None => !has_clip,
        }
    }
}

#[inline]
pub(super) fn fast_plain_target_bounds(
    (origin, origin_i32): ([f32; 2], Option<[i32; 2]>),
    rel_bounds: [i32; 4],
    clip: Option<Rect>,
    viewport: &ViewportUniformParams,
    root_scale: f32,
) -> Option<TargetRect> {
    let (dx, dy) = if let Some([ox, oy]) = origin_i32
        && ((viewport.offset[0].to_bits() | viewport.offset[1].to_bits()) & 0x7fff_ffff) == 0
    {
        (i64::from(ox), i64::from(oy))
    } else {
        let rel_x = origin[0] - viewport.offset[0];
        let rel_y = origin[1] - viewport.offset[1];
        if !(rel_x.abs() < MAX_EXACT_ORIGIN && rel_y.abs() < MAX_EXACT_ORIGIN) {
            return None;
        }
        #[expect(
            clippy::cast_possible_truncation,
            reason = "rel_x and rel_y are finite values below MAX_EXACT_ORIGIN"
        )]
        let (ix, iy) = (rel_x as i32, rel_y as i32);
        #[expect(
            clippy::float_cmp,
            reason = "exact integer check for f32 values with magnitude below 2^23"
        )]
        if (ix as f32) != rel_x || (iy as f32) != rel_y {
            return None;
        }
        (i64::from(ix), i64::from(iy))
    };
    let tx0 = dx + i64::from(rel_bounds[0]);
    let ty0 = dy + i64::from(rel_bounds[1]);
    let tx1 = dx + i64::from(rel_bounds[2]);
    let ty1 = dy + i64::from(rel_bounds[3]);
    if tx0 < 0
        || ty0 < 0
        || tx0 >= tx1
        || ty0 >= ty1
        || tx1 > i64::from(viewport.width)
        || ty1 > i64::from(viewport.height)
    {
        return None;
    }
    if let Some(clip) = clip {
        let left = origin[0] + rel_bounds[0] as f32;
        let top = origin[1] + rel_bounds[1] as f32;
        let right = origin[0] + rel_bounds[2] as f32;
        let bottom = origin[1] + rel_bounds[3] as f32;
        if !(left >= clip.x * root_scale
            && top >= clip.y * root_scale
            && right <= (clip.x + clip.width) * root_scale
            && bottom <= (clip.y + clip.height) * root_scale)
        {
            return None;
        }
    }
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "tx0, ty0, tx1, ty1 lie in 0..=viewport (u32)"
    )]
    Some((
        tx0 as u32,
        ty0 as u32,
        (tx1 - tx0) as u32,
        (ty1 - ty0) as u32,
    ))
}

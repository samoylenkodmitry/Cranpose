use cranpose_render_common::layer_paint::LayerPaint;
use cranpose_ui_graphics::{Rect, whole};

use crate::{
    render::{TargetRect, ViewportUniformParams, text_item_cache::MAX_EXACT_ORIGIN},
    scene::TextDraw,
};

const FLAG_SNAPPED: u8 = 1 << 0;
const FLAG_HAS_CLIP: u8 = 1 << 1;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum PaintPresence {
    None,
    Stored,
}

#[derive(Clone, Copy)]
pub(super) struct ContentKey {
    pub(super) text_hash: u64,
    style_hash: u64,
    layout_id: u32,
    font_size: u32,
    scale: u32,
    root_scale: u32,
    color: [u32; 4],
    has_paint: bool,
}

impl ContentKey {
    pub(super) fn of(text_draw: &TextDraw, root_scale: f32, paint: PaintPresence) -> Self {
        Self {
            text_hash: text_draw.text_render_hash(),
            style_hash: text_draw.style_hash,
            layout_id: text_draw.layout.id(),
            font_size: text_draw.font_size.to_bits(),
            scale: text_draw.scale().to_bits(),
            root_scale: root_scale.to_bits(),
            color: [
                text_draw.color().r().to_bits(),
                text_draw.color().g().to_bits(),
                text_draw.color().b().to_bits(),
                text_draw.color().a().to_bits(),
            ],
            has_paint: paint == PaintPresence::Stored,
        }
    }

    #[inline]
    pub(super) fn matches(
        self,
        text_draw: &TextDraw,
        root_scale: f32,
        paint_slot: u32,
        paints: &[LayerPaint],
    ) -> bool {
        if self.text_hash != text_draw.text_render_hash()
            || self.layout_id != text_draw.layout.id()
            || self.style_hash != text_draw.style_hash
            || self.font_size != text_draw.font_size.to_bits()
            || self.scale != text_draw.scale().to_bits()
            || self.root_scale != root_scale.to_bits()
            || self.color
                != [
                    text_draw.color().r().to_bits(),
                    text_draw.color().g().to_bits(),
                    text_draw.color().b().to_bits(),
                    text_draw.color().a().to_bits(),
                ]
        {
            return false;
        }
        if !self.has_paint {
            *text_draw.layer_paint() == LayerPaint::NONE
        } else {
            paints
                .get(paint_slot as usize)
                .is_some_and(|paint| paint == text_draw.layer_paint())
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

    #[inline]
    pub(super) fn matches(
        self,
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
    origin: [f32; 2],
    rel_bounds: [i32; 4],
    clip: Option<Rect>,
    viewport: &ViewportUniformParams,
    root_scale: f32,
) -> Option<TargetRect> {
    let rel_x = origin[0] - viewport.offset[0];
    let rel_y = origin[1] - viewport.offset[1];
    if rel_x.abs() >= MAX_EXACT_ORIGIN
        || rel_y.abs() >= MAX_EXACT_ORIGIN
        || !whole::is_whole(rel_x)
        || !whole::is_whole(rel_y)
    {
        return None;
    }
    #[expect(
        clippy::cast_possible_truncation,
        reason = "rel_x and rel_y are whole values below MAX_EXACT_ORIGIN"
    )]
    let (dx, dy) = (i64::from(rel_x as i32), i64::from(rel_y as i32));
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

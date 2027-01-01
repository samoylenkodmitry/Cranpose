// The backdrop effects of a layer that wait for the page beneath them.

use cranpose_core::NodeId;
use cranpose_render_common::raster_cache::LayerRasterCacheKey;
use cranpose_ui_graphics::{RenderEffect, RenderHash, RuntimeShader, expand_rect};

use super::{
    BatchedEffect, CompositeSlot, CompositeSource, DeviceRect, Window, batched_effect,
    output_support, rounded_mask, stage_plan::expanded_backdrop_rect,
};
use crate::{
    effect_renderer::RoundedCompositeMask, geometry::snap_delta_for_anchor, scene::BackdropLayer,
};

// A backdrop effect waiting for its stage: the device rect it captures,
// the effect rect inside it, the pixels its composite may touch, and how it
// resolves.
pub(super) struct PendingBackdrop<'a> {
    pub(super) z: usize,
    pub(super) alpha: f32,
    pub(super) node_id: Option<NodeId>,
    pub(super) key: Option<LayerRasterCacheKey>,
    pub(super) capture_rect: DeviceRect,
    pub(super) layer_rect: DeviceRect,
    pub(super) visible: DeviceRect,
    pub(super) effect: &'a RenderEffect,
    pub(super) rounded_mask: Option<RoundedCompositeMask>,
    pub(super) batched: Option<BatchedEffect<'a>>,
    // Whether the effect's shader takes the GPU too long for a pass that
    // others share: it draws into a texture of its own.
    pub(super) heavy: bool,
    pub(super) stage: usize,
    pub(super) support: Option<DeviceRect>,
    // What the effect draws without its faint fringe. `None` where only the
    // fringe shows.
    pub(super) body: Option<DeviceRect>,
    // The part of the capture that the body samples.
    pub(super) reads: DeviceRect,
}

// The body of `effect` in `visible`, and the part of `capture_rect` that the
// body samples.
pub(super) fn body_and_reads(
    effect: &RenderEffect,
    layer_rect: DeviceRect,
    visible: DeviceRect,
    capture_rect: DeviceRect,
    scale: f32,
) -> (Option<DeviceRect>, DeviceRect) {
    let fringe = effect.output_fringe();
    if fringe <= 0.0 {
        return (Some(visible), capture_rect);
    }
    let body = layer_rect.expand((effect.output_padding() - fringe) * scale);
    let body = body.intersect(visible);
    let reads = body
        .map(|body| expanded_backdrop_rect(effect, body, Some(layer_rect), scale))
        .and_then(|reads| reads.intersect(capture_rect))
        .unwrap_or(capture_rect);
    (body, reads)
}

impl PendingBackdrop<'_> {
    // The backdrop's slot: at its capture rect, showing its support or what
    // is visible of it.
    pub(super) fn slot(&self, source: CompositeSource) -> CompositeSlot {
        CompositeSlot {
            z: self.z,
            source,
            dest: self.capture_rect,
            visible: self.support.unwrap_or(self.visible),
        }
    }

    // Whether `shader`, drawing last in the effect, draws in the final pass
    // composited over what is beneath rather than into a texture first.
    pub(super) fn composites_tail(&self, shader: &RuntimeShader) -> bool {
        !self.heavy
            && ((self.rounded_mask.is_none() && self.alpha >= 1.0) || shader.batched_source())
    }

    // Whether the cache keeps the output.
    pub(super) fn is_kept(&self) -> bool {
        self.batched.is_some() || self.heavy
    }

    // The effect's part of the key under which the cache keeps the output, or
    // `None` for an output that it never keeps.
    pub(super) fn input_hash(&self) -> Option<u64> {
        match self.batched {
            Some(effect) => Some(effect.input_hash()),
            None => self.heavy.then(|| self.effect.render_hash()),
        }
    }

    pub(super) fn layer_pixel_rect(&self) -> [f32; 4] {
        [
            self.layer_rect.x - self.capture_rect.x,
            self.layer_rect.y - self.capture_rect.y,
            self.layer_rect.width,
            self.layer_rect.height,
        ]
    }
}

pub(super) fn plan_backdrop<'a>(
    backdrop: &'a BackdropLayer,
    z: usize,
    scale: f32,
    window: &Window,
    capture_bounds: Option<DeviceRect>,
) -> Option<PendingBackdrop<'a>> {
    if backdrop.alpha == 0.0 {
        return None;
    }
    let snap = backdrop
        .snap_anchor
        .map_or_default(|anchor| snap_delta_for_anchor(anchor, scale));
    let rect = backdrop.rect.translate(snap.x, snap.y);
    let clip = backdrop.clip.map(|clip| clip.translate(snap.x, snap.y));
    // The effect writes past its rect by the output padding it declares: the
    // shadow it casts, a rim past its edge.
    let reach = expand_rect(rect, backdrop.effect.output_padding());
    let visible = match clip {
        Some(clip) => reach.intersect(clip)?,
        None => reach,
    };
    let visible = window.cut(DeviceRect::from_logical(visible, scale))?;
    let support = match output_support(&backdrop.effect) {
        Some(support) => Some(
            DeviceRect::from_logical(support.translate(rect.x, rect.y), scale)
                .intersect(visible)?,
        ),
        None => None,
    };
    let layer_rect = DeviceRect::from_logical(rect, scale);
    let expanded = expanded_backdrop_rect(&backdrop.effect, visible, Some(layer_rect), scale);
    let capture_bounds = capture_bounds.unwrap_or(expanded);
    let reach = match backdrop.reach {
        Some(reach) => DeviceRect::from_logical(reach.translate(snap.x, snap.y), scale)
            .intersect(capture_bounds)?,
        None => capture_bounds,
    };
    let capture_rect = expanded.intersect(reach).unwrap_or(visible).snap_out();
    let shown = support.unwrap_or(visible);
    let (body, reads) = body_and_reads(&backdrop.effect, layer_rect, shown, capture_rect, scale);
    Some(PendingBackdrop {
        z,
        alpha: backdrop.alpha,
        node_id: backdrop.node_id,
        key: None,
        capture_rect,
        layer_rect,
        visible,
        effect: &backdrop.effect,
        rounded_mask: backdrop
            .rounded_clip
            .map(|clip| rounded_mask(clip, snap, scale)),
        batched: batched_effect(&backdrop.effect),
        heavy: false,
        stage: 0,
        support,
        body,
        reads,
    })
}

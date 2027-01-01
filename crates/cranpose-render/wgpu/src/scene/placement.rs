//! Placement, clip rounding, and pixel-grid snapping for drawn runs.

use std::sync::Arc;

use cranpose_ui_graphics::{ColorFilter, GraphicsLayer, Point, Rect};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct SnapAnchor {
    pub origin: Point,
    pub device_pixel_step: f32,
}

impl SnapAnchor {
    pub(crate) fn rigid(origin: Point) -> Self {
        Self {
            origin,
            device_pixel_step: 1.0,
        }
    }
}

// The rounded rect of a clip that records drawn in place take coverage
// from, as a layer clipped to it composites through the same mask: whole,
// in logical units, even where a rect clip above cuts into it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ClipRounding {
    pub rect: Rect,
    pub radius: f32,
}

// Edges this close count as one: a clip met through other sums lands a few
// ulps away from the rect it bounds.
const CLIP_HOLD_SLACK: f32 = 1e-3;

// Whether `outer` holds `inner` whole, its edges taken within
// `CLIP_HOLD_SLACK`.
pub(crate) fn clip_holds(outer: Rect, inner: Rect) -> bool {
    inner.x >= outer.x - CLIP_HOLD_SLACK
        && inner.y >= outer.y - CLIP_HOLD_SLACK
        && inner.x + inner.width <= outer.x + outer.width + CLIP_HOLD_SLACK
        && inner.y + inner.height <= outer.y + outer.height + CLIP_HOLD_SLACK
}

// The bits of a placement's data that the shape shader reads; shape.wgsl
// declares the same.
pub(crate) const PLACEMENT_CANONICALIZE: u32 = 1;
pub(crate) const PLACEMENT_CLIPPED: u32 = 2;
pub(crate) const PLACEMENT_FILTERED: u32 = 4;
pub(crate) const PLACEMENT_PAINTED: u32 = 8;
pub(crate) const PLACEMENT_TURNED: u32 = 16;
const PLACEMENT_ROUNDING_CUT: u32 = 32;

const PLACEMENT_FLAG_HAS_CLIP: u8 = 1 << 0;
const PLACEMENT_FLAG_HAS_SNAP_ANCHOR: u8 = 1 << 1;
const PLACEMENT_FLAG_HAS_ROUNDING: u8 = 1 << 2;

#[derive(Clone, Debug, PartialEq)]
struct PlacementEffects {
    color_filter: Option<Arc<ColorFilter>>,
    alpha: f32,
    snap_step: f32,
}

impl PlacementEffects {
    fn is_default(&self) -> bool {
        self.color_filter.is_none()
            && self.alpha.to_bits() == 1.0f32.to_bits()
            && self.snap_step.to_bits() == 1.0f32.to_bits()
    }
}

// Where a recording's record space lands in the scene: the logical
// offset of its origin, the rigid anchor it snaps with, the clip its
// records take, and the paint every record takes on the way to the
// device. One placement per run; the vertex stage reads it as a uniform.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Placement {
    pub offset: Point,
    clip_rect: Rect,
    rounding_rect: Rect,
    snap_origin: Point,
    effects: Option<Box<PlacementEffects>>,
    rounding_radius: f32,
    flags: u8,
}

const _: () = assert!(size_of::<Placement>() <= 64, "Placement stays at most 64 B");

impl Placement {
    #[inline]
    fn canonical_effects(
        color_filter: Option<Arc<ColorFilter>>,
        alpha: f32,
        snap_step: f32,
    ) -> Option<Box<PlacementEffects>> {
        if color_filter.is_none()
            && alpha.to_bits() == 1.0f32.to_bits()
            && snap_step.to_bits() == 1.0f32.to_bits()
        {
            None
        } else {
            Some(Box::new(PlacementEffects {
                color_filter,
                alpha,
                snap_step,
            }))
        }
    }

    fn effects_mut(&mut self) -> &mut PlacementEffects {
        self.effects.get_or_insert_with(|| {
            Box::new(PlacementEffects {
                color_filter: None,
                alpha: 1.0,
                snap_step: 1.0,
            })
        })
    }

    fn prune_default_effects(&mut self) {
        if self
            .effects
            .as_deref()
            .is_some_and(PlacementEffects::is_default)
        {
            self.effects = None;
        }
    }

    #[inline]
    pub(crate) fn clip(&self) -> Option<Rect> {
        ((self.flags & PLACEMENT_FLAG_HAS_CLIP) != 0).then_some(self.clip_rect)
    }

    #[inline]
    pub(crate) fn has_snap_anchor(&self) -> bool {
        (self.flags & PLACEMENT_FLAG_HAS_SNAP_ANCHOR) != 0
    }

    #[inline]
    pub(crate) fn snap_anchor(&self) -> Option<SnapAnchor> {
        self.has_snap_anchor().then(|| SnapAnchor {
            origin: self.snap_origin,
            device_pixel_step: self.effects.as_deref().map_or(1.0, |e| e.snap_step),
        })
    }

    pub(crate) fn set_snap_anchor(&mut self, anchor: Option<SnapAnchor>) {
        match anchor {
            Some(anchor) => {
                self.flags |= PLACEMENT_FLAG_HAS_SNAP_ANCHOR;
                self.snap_origin = anchor.origin;
                if anchor.device_pixel_step.to_bits() != 1.0f32.to_bits() {
                    self.effects_mut().snap_step = anchor.device_pixel_step;
                } else if let Some(effects) = self.effects.as_deref_mut() {
                    effects.snap_step = 1.0;
                    self.prune_default_effects();
                }
            }
            None => {
                self.flags &= !PLACEMENT_FLAG_HAS_SNAP_ANCHOR;
                self.snap_origin = Point::default();
                if let Some(effects) = self.effects.as_deref_mut() {
                    effects.snap_step = 1.0;
                    self.prune_default_effects();
                }
            }
        }
    }

    #[inline]
    pub(crate) fn rounding(&self) -> Option<ClipRounding> {
        ((self.flags & PLACEMENT_FLAG_HAS_ROUNDING) != 0).then_some(ClipRounding {
            rect: self.rounding_rect,
            radius: self.rounding_radius,
        })
    }

    #[inline]
    pub(crate) fn alpha(&self) -> f32 {
        self.effects.as_deref().map_or(1.0, |e| e.alpha)
    }

    #[cfg(test)]
    pub(crate) fn set_alpha(&mut self, alpha: f32) {
        if alpha.to_bits() != 1.0f32.to_bits() {
            self.effects_mut().alpha = alpha;
        } else if let Some(effects) = self.effects.as_deref_mut() {
            effects.alpha = 1.0;
            self.prune_default_effects();
        }
    }

    #[inline]
    pub(crate) fn color_filter(&self) -> Option<&Arc<ColorFilter>> {
        self.effects
            .as_deref()
            .and_then(|e| e.color_filter.as_ref())
    }

    // Whether the placement carries no clip, snap anchor, rounding, alpha, or
    // color filter.
    #[cfg(not(any(target_arch = "wasm32", target_os = "zkvm")))]
    #[inline]
    pub(crate) fn is_plain_unclipped(&self) -> bool {
        self.flags == 0 && self.effects.is_none()
    }

    // Whether the placement carries at most a snap anchor, with no clip,
    // rounding, alpha, or color filter.
    #[inline]
    pub(crate) fn is_unclipped_unpainted(&self) -> bool {
        (self.flags & !PLACEMENT_FLAG_HAS_SNAP_ANCHOR) == 0 && self.effects.is_none()
    }

    #[inline]
    pub(crate) fn has_no_effects(&self) -> bool {
        self.effects.is_none()
    }

    #[inline]
    pub(crate) fn raw_flags(&self) -> u8 {
        self.flags
    }

    #[inline]
    pub(crate) fn has_rounding(&self) -> bool {
        (self.flags & PLACEMENT_FLAG_HAS_ROUNDING) != 0
    }

    #[inline]
    pub(crate) fn clip_bits(&self) -> [u32; 4] {
        [
            self.clip_rect.x.to_bits(),
            self.clip_rect.y.to_bits(),
            self.clip_rect.width.to_bits(),
            self.clip_rect.height.to_bits(),
        ]
    }

    #[inline]
    pub(crate) fn rounding_bits(&self) -> ([u32; 4], u32) {
        (
            [
                self.rounding_rect.x.to_bits(),
                self.rounding_rect.y.to_bits(),
                self.rounding_rect.width.to_bits(),
                self.rounding_rect.height.to_bits(),
            ],
            self.rounding_radius.to_bits(),
        )
    }

    #[inline]
    pub(crate) fn snap_origin(&self) -> Point {
        self.snap_origin
    }

    // Whether the placement paints its records: an alpha or a colour
    // filter, which may leave an opaque colour translucent.
    #[inline]
    pub(crate) fn paints(&self) -> bool {
        self.effects
            .as_deref()
            .is_some_and(|e| e.alpha != 1.0 || e.color_filter.is_some())
    }

    #[inline]
    fn from_parts(
        offset: Point,
        snap_anchor: Option<SnapAnchor>,
        clip: Option<Rect>,
        color_filter: Option<Arc<ColorFilter>>,
        alpha: f32,
    ) -> Self {
        let mut flags = 0;
        let clip_rect = match clip {
            Some(rect) => {
                flags |= PLACEMENT_FLAG_HAS_CLIP;
                rect
            }
            None => Rect::default(),
        };
        let (snap_origin, snap_step) = match snap_anchor {
            Some(anchor) => {
                flags |= PLACEMENT_FLAG_HAS_SNAP_ANCHOR;
                (anchor.origin, anchor.device_pixel_step)
            }
            None => (Point::default(), 1.0),
        };
        Self {
            offset,
            clip_rect,
            rounding_rect: Rect::default(),
            snap_origin,
            effects: Self::canonical_effects(color_filter, alpha, snap_step),
            rounding_radius: 0.0,
            flags,
        }
    }

    #[inline]
    pub(crate) fn at(offset: Point, snap_anchor: Option<SnapAnchor>, clip: Option<Rect>) -> Self {
        Self::from_parts(offset, snap_anchor, clip, None, 1.0)
    }

    // The placement whose records take the coverage of `rounding`.
    #[inline]
    pub(crate) fn with_rounding(mut self, rounding: Option<ClipRounding>) -> Self {
        if let Some(rounding) = rounding {
            self.flags |= PLACEMENT_FLAG_HAS_ROUNDING;
            self.rounding_rect = rounding.rect;
            self.rounding_radius = rounding.radius;
        } else if (self.flags & PLACEMENT_FLAG_HAS_ROUNDING) != 0 {
            self.flags &= !PLACEMENT_FLAG_HAS_ROUNDING;
            self.rounding_rect = Rect::default();
            self.rounding_radius = 0.0;
        }
        self
    }

    #[cfg(test)]
    pub(crate) fn with_alpha(mut self, alpha: f32) -> Self {
        self.set_alpha(alpha);
        self
    }

    #[cfg(test)]
    pub(crate) fn with_color_filter(mut self, filter: Option<Arc<ColorFilter>>) -> Self {
        if filter.is_some() {
            self.effects_mut().color_filter = filter;
        } else if let Some(effects) = self.effects.as_deref_mut() {
            effects.color_filter = None;
            self.prune_default_effects();
        }
        self
    }

    // Whether the clip has rounded corners the records take coverage from.
    #[inline]
    pub(crate) fn clip_rounded(&self) -> bool {
        (self.flags & (PLACEMENT_FLAG_HAS_CLIP | PLACEMENT_FLAG_HAS_ROUNDING))
            == (PLACEMENT_FLAG_HAS_CLIP | PLACEMENT_FLAG_HAS_ROUNDING)
    }

    // Whether a rect clip above cuts into the rounding: only the draw's
    // scissor, which a draw under a turn has none of, cuts its records.
    pub(crate) fn rounding_cut(&self) -> bool {
        self.rounding().is_some_and(|rounding| {
            self.clip()
                .is_none_or(|clip| !clip_holds(clip, rounding.rect))
        })
    }

    // The clip in device pixels at `root_scale` as x, y, width and height:
    // snapped to the device grid when the placement is.
    pub(crate) fn device_clip(&self, root_scale: f32) -> Option<[f32; 4]> {
        self.clip().map(|clip| self.device_rect(clip, root_scale))
    }

    // The rect the placement's records test in device pixels: a rounded
    // clip's whole rect, from which the draw's scissor cuts what the clips
    // above leave, else the clip.
    pub(crate) fn tested_device_clip(&self, root_scale: f32) -> Option<[f32; 4]> {
        let rounding = self.rounding().filter(|_| self.clip_rounded());
        rounding
            .map(|rounding| rounding.rect)
            .or_else(|| self.clip())
            .map(|clip| self.device_rect(clip, root_scale))
    }

    // `rect` in device pixels at `root_scale` as x, y, width and height:
    // snapped to the device grid when the placement is.
    pub(crate) fn device_rect(&self, rect: Rect, root_scale: f32) -> [f32; 4] {
        let device = crate::geometry::device_rect(rect, root_scale, self.has_snap_anchor());
        [device.x, device.y, device.width, device.height]
    }

    pub(crate) fn data_flags(&self) -> u32 {
        let mut flags = 0;
        if self.has_snap_anchor() {
            flags |= PLACEMENT_CANONICALIZE;
        }
        if self.paints() {
            flags |= PLACEMENT_PAINTED;
        }
        // A rounded clip's records test its whole rect, and the clips above
        // cut it by the paint's scissor alone, which interiors draw without.
        if self.clip_rounded() && self.rounding_cut() {
            flags |= PLACEMENT_ROUNDING_CUT;
        }
        flags
    }

    // A placement that paints its records with the layer's alpha and
    // colour filter; the layer's affine part is identity for anything
    // drawn direct.
    #[inline]
    pub(crate) fn painted(
        offset: Point,
        snap_anchor: Option<SnapAnchor>,
        clip: Option<Rect>,
        layer: &GraphicsLayer,
    ) -> Self {
        if std::ptr::eq(layer, &GraphicsLayer::DEFAULT)
            || (layer.alpha.to_bits() == 1.0_f32.to_bits() && layer.color_filter.is_none())
        {
            return Self::at(offset, snap_anchor, clip);
        }
        Self::painted_with_layer(offset, snap_anchor, clip, layer)
    }

    #[cold]
    #[inline(never)]
    fn painted_with_layer(
        offset: Point,
        snap_anchor: Option<SnapAnchor>,
        clip: Option<Rect>,
        layer: &GraphicsLayer,
    ) -> Self {
        let alpha = layer.alpha.clamp(0.0, 1.0);
        let color_filter = layer
            .color_filter
            .as_ref()
            .map(|filter| Arc::new(filter.clone()));
        Self::from_parts(offset, snap_anchor, clip, color_filter, alpha)
    }

    pub(crate) fn translated_bounds(&self, local: Rect) -> Rect {
        local.translate(self.offset.x, self.offset.y)
    }
}

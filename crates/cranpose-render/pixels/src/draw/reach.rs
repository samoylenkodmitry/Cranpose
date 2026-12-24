//! Where the items of a raster scene reach: the pixels each can draw in a
//! window, and whether one paints the whole window over.

use cranpose_ui_graphics::{Rect, whole};

use super::{
    ClipBounds, PlacedShape, RenderItem, ShapeCoverage, clip_rect_to_window, image_rect,
    paints_opaque, place_shape, placed_shadow, snap_delta_for_anchor, text_raster_rect,
};
use crate::{
    backdrop::BackdropWork,
    rounded_box::RoundedBox,
    scene::{RasterScene, TextDraw},
    scene_item::ItemRef,
};

impl RasterScene {
    /// The pixels `item` can reach before its clip, for the items drawn into
    /// a frame directly; text reaches what its rasterized image covers.
    pub(crate) fn item_reach(&self, item: RenderItem) -> Option<Rect> {
        match item {
            RenderItem::Shape(index) => {
                let placed = place_shape(&self.shapes[index])?;
                Some(placed.coverage.reach(placed.rect))
            }
            RenderItem::Image(index) => Some(image_rect(&self.images[index])),
            RenderItem::Shadow(index) => {
                let draw = &self.shadows[index];
                let snap = draw.snap_anchor.map_or_default(snap_delta_for_anchor);
                Some(draw.shape.bounds().translate(snap.x, snap.y))
            }
            RenderItem::Text(_) => None,
            RenderItem::Backdrop(index) => Some(self.backdrops[index].rect),
        }
    }

    /// Whether `item` paints every pixel of `window` with opaque bytes: an
    /// opaque solid fill whose clipped bounds hold the window and, when
    /// rounded, whose shape holds the window's corner pixels, and so every
    /// pixel between them, the shape being convex.
    pub(super) fn covers_window(&self, item: RenderItem, window: ClipBounds) -> bool {
        let RenderItem::Shape(index) = item else {
            return false;
        };
        let draw = &self.shapes[index];
        if !paints_opaque(&draw.brush, draw.blend_mode) {
            return false;
        }
        let Some(PlacedShape {
            coverage: ShapeCoverage::Fill { rect, radii },
            ..
        }) = place_shape(draw)
        else {
            return false;
        };
        if clip_rect_to_window(rect, draw.clip, window) != Some(window) {
            return false;
        }
        radii.is_none_or(|radii| RoundedBox { rect, radii }.holds_pixels(window))
    }

    // The place in the order of the last item that covers `window` and that no
    // round corners cut there. Out of line: most scenes have no round clip.
    #[inline(never)]
    pub(super) fn last_cover_past_corners(
        &self,
        reach: &[Option<ClipBounds>],
        window: ClipBounds,
    ) -> Option<usize> {
        // How many corners that cut the window lie around the item.
        let mut around = 0_usize;
        self.order.iter().zip(reach).rposition(|(&item, bounds)| {
            if let RenderItem::Backdrop(index) = item {
                let draw = &self.backdrops[index];
                match draw.work {
                    BackdropWork::Blur { .. } => {}
                    _ if bounds.is_none() || draw.bounds(window).is_none() => {}
                    BackdropWork::KeepOutside => around -= 1,
                    BackdropWork::PutBackOutside => around += 1,
                }
                return false;
            }
            around == 0
                && bounds.is_some_and(|bounds| bounds.holds(window))
                && self.covers_window(item, window)
        })
    }

    /// Puts into `reach` where each item of the order can draw in `window`,
    /// in order: what a host that draws a picture in strips would otherwise
    /// work out again for every strip.
    pub(crate) fn reach_into(&self, window: ClipBounds, reach: &mut Vec<Option<ClipBounds>>) {
        reach.clear();
        reach.extend(
            self.order
                .iter()
                .map(|&item| self.item_bounds(item, window)),
        );
    }

    pub(crate) fn item_bounds(&self, item: RenderItem, window: ClipBounds) -> Option<ClipBounds> {
        self.item(item).bounds(window)
    }
}

impl ItemRef<'_> {
    // The pixels of `window` the item can reach.
    pub(crate) fn bounds(self, window: ClipBounds) -> Option<ClipBounds> {
        match self {
            ItemRef::Shape(draw) => {
                let placed = place_shape(draw)?;
                clip_rect_to_window(placed.coverage.reach(placed.rect), draw.clip, window)
            }
            ItemRef::Image(draw) => {
                if draw.alpha <= 0.0 {
                    return None;
                }
                clip_rect_to_window(image_rect(draw), draw.clip, window)
            }
            ItemRef::Shadow(draw) => {
                let (shape, clip) = placed_shadow(draw);
                clip_rect_to_window(shape.bounds(), clip, window)
            }
            ItemRef::Text(draw) => text_bounds(draw, window),
            ItemRef::Backdrop(draw) => draw.bounds(window),
        }
    }
}

/// The pixels of `window` that the rasterized `draw` can reach.
pub(super) fn text_bounds(draw: &TextDraw, window: ClipBounds) -> Option<ClipBounds> {
    let lines = draw.glyph_reach(text_raster_rect(draw)?);
    let reach = Rect {
        width: whole::ceil(lines.width).max(1.0),
        height: whole::ceil(lines.height).max(1.0),
        ..lines
    };
    clip_rect_to_window(reach, draw.clip, window)
}

//! What a layer does to the pixels that lie under it.

use cranpose_ui_graphics::{CornerRadii, Point, Rect};

use crate::{
    draw::{ClipBounds, clip_rect_to_window},
    rounded_box::RoundedBox,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum BackdropWork {
    // Blurs those within the corners.
    Blur { radius_x: f32, radius_y: f32 },
    // Keeps those outside the corners, before the content of the layer draws.
    KeepOutside,
    // Puts them back, after it drew: the corners cut the content.
    PutBackOutside,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct BackdropDraw {
    pub rect: Rect,
    pub snap_anchor: Option<Point>,
    pub radii: Option<CornerRadii>,
    pub clip: Option<Rect>,
    pub work: BackdropWork,
}

impl BackdropDraw {
    pub(crate) fn shape(&self) -> RoundedBox {
        RoundedBox {
            rect: self.rect,
            radii: self.radii.unwrap_or_default(),
        }
    }

    // The pixels of `window` that the work reaches. Corners that leave out no
    // pixel of the clip there have none to keep. Out of line: the caller asks
    // for each item of a scene, and few scenes have a backdrop.
    #[inline(never)]
    pub(crate) fn bounds(&self, window: ClipBounds) -> Option<ClipBounds> {
        match self.work {
            BackdropWork::Blur { .. } => clip_rect_to_window(self.rect, self.clip, window),
            BackdropWork::KeepOutside | BackdropWork::PutBackOutside => {
                clip_rect_to_window(self.clip.unwrap_or(self.rect), None, window)
                    .filter(|&bounds| !self.shape().holds_pixels(bounds))
            }
        }
    }
}

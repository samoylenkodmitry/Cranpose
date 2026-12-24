//! The round corners that layers cut their content to.

use std::sync::Arc;

use cranpose_ui_graphics::Rect;

use crate::{draw::ClipBounds, rounded_box::RoundedBox};

// The round corners that cut an item: those of the layer nearest to it whose
// corners its clip reaches, and of the layers around that one.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct RoundClip {
    // The clip of the item, which the corners cut further.
    pub rect: Rect,
    // The bounds of the layer where its snap puts them, and its corners.
    shape: RoundedBox,
    around: Option<Arc<Self>>,
}

impl RoundClip {
    // What cuts an item in a layer whose clip is `rect` and whose corners are
    // those of `shape`, within the corners `around` it. `None` when `rect`
    // reaches no corner.
    pub(crate) fn within(
        around: Option<&Arc<Self>>,
        rect: Rect,
        shape: Option<RoundedBox>,
    ) -> Option<Arc<Self>> {
        let around = around.and_then(|around| {
            if around.rect == rect {
                return Some(Arc::clone(around));
            }
            Self::within(around.around.as_ref(), rect, Some(around.shape))
        });
        let shape = shape.filter(|shape| {
            ClipBounds::around(rect).is_some_and(|bounds| !shape.holds_pixels(bounds))
        });
        match shape {
            Some(shape) => Some(Arc::new(Self {
                rect,
                shape,
                around,
            })),
            None => around,
        }
    }

    // The rounded boxes whose corners cut, the nearest first.
    pub(crate) fn shapes(&self) -> impl Iterator<Item = &RoundedBox> {
        std::iter::successors(Some(self), |clip| clip.around.as_deref()).map(|clip| &clip.shape)
    }

    // Whether the corners leave out a pixel of `bounds`.
    pub(crate) fn cuts(&self, bounds: ClipBounds) -> bool {
        self.shapes().any(|shape| !shape.holds_pixels(bounds))
    }

    // The one rounded box that cuts an item which fills the whole clip.
    pub(crate) fn only_shape(&self) -> Option<&RoundedBox> {
        self.around.is_none().then_some(&self.shape)
    }

    pub(crate) fn translated(&self, dx: f32, dy: f32) -> Arc<Self> {
        Arc::new(Self {
            rect: self.rect.translate(dx, dy),
            shape: self.shape.translated(dx, dy),
            around: self.around.as_ref().map(|around| around.translated(dx, dy)),
        })
    }
}

//! What cuts an item of a raster scene.

use std::sync::Arc;

use cranpose_ui_graphics::Rect;

use crate::round_clip::RoundClip;

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) enum ItemClip {
    #[default]
    None,
    Rect(Rect),
    // The rect of the clip and the round corners of the layers around the item.
    Round(Arc<RoundClip>),
}

impl From<Option<Rect>> for ItemClip {
    fn from(rect: Option<Rect>) -> Self {
        rect.map_or(Self::None, Self::Rect)
    }
}

impl ItemClip {
    pub(crate) fn rect(&self) -> Option<Rect> {
        match self {
            Self::None => None,
            Self::Rect(rect) => Some(*rect),
            Self::Round(round_clip) => Some(round_clip.rect),
        }
    }

    pub(crate) fn round(&self) -> Option<&Arc<RoundClip>> {
        match self {
            Self::Round(round_clip) => Some(round_clip),
            Self::None | Self::Rect(_) => None,
        }
    }

    // Cuts the item by the corners `around` it too, which its own clip may
    // stay clear of.
    #[inline(never)]
    pub(crate) fn cut_by(&mut self, around: &Arc<RoundClip>) {
        let rect = self.rect().unwrap_or(around.rect);
        *self = RoundClip::within(Some(around), rect, None).map_or(Self::Rect(rect), Self::Round);
    }
}

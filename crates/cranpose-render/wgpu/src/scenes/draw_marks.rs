// Marks of where a layer's draws stand in its bank's lists, and the draws
// pushed after one.

use crate::scene::{EffectLayer, ImageDraw, RRectShadowDraw, ShadowDraw, TextDraw};

// Where a layer's draws that take a snap anchor stand in its bank's lists,
// for the draws pushed after.
#[derive(Clone, Copy)]
pub(crate) struct DrawsMark {
    pub(super) images: usize,
    pub(super) texts: usize,
    pub(super) shadow_draws: usize,
    pub(super) rrect_shadows: ShadowMark,
    pub(super) effect_layers: usize,
}

// Where a layer's rounded-rect shadows stand in its bank's list, for the
// shadows pushed after.
#[derive(Clone, Copy)]
pub(crate) struct ShadowMark(pub(super) usize);

// The draws a layer pushed since a [`DrawsMark`].
pub(crate) struct DrawsSince<'w> {
    pub(crate) images: &'w mut [ImageDraw],
    pub(crate) texts: &'w mut [TextDraw],
    pub(crate) shadow_draws: &'w mut [ShadowDraw],
    pub(crate) rrect_shadows: &'w mut [RRectShadowDraw],
    pub(crate) effect_layers: &'w mut [EffectLayer],
}

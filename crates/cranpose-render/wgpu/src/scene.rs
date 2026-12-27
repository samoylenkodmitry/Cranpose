//! Scene structures for GPU rendering

mod draws;
mod placement;
mod text_draw;

pub use cranpose_render_common::graph_scene::{HitRegion, Scene};
pub(crate) use draws::{
    BackdropLayer, ContentContext, DRAW_OP_TAG_IMAGE, DRAW_OP_TAG_RETAINED_CHUNK,
    DRAW_OP_TAG_RRECT_SHADOW, DRAW_OP_TAG_RUN, DRAW_OP_TAG_SHADOW, DRAW_OP_TAG_SOLID_FILL,
    DRAW_OP_TAG_TEXT, DrawOp, DrawOpKind, EffectLayer, ImageDraw, LayerRoundedClip,
    RRectShadowDraw, RunDraw, ShadowDraw, ShadowOwner, SolidFillDraw, draw_op_z,
};
pub(crate) use placement::{
    ClipRounding, FoldKey, PLACEMENT_CANONICALIZE, PLACEMENT_CLIPPED, PLACEMENT_FILTERED,
    PLACEMENT_PAINTED, PLACEMENT_TURNED, Placement, SnapAnchor, clip_holds,
};
pub(crate) use text_draw::{DrawnText, TextDraw, TextDrawInit};

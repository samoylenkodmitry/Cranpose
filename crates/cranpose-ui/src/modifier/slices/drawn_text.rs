use std::sync::Arc;

use cranpose_text::{RenderString, SharedTextStyle, TextLayout, TextOverflow};
use cranpose_ui_graphics::Rect;

use crate::text_field_pan::TextPanResolver;

/// The text of a node as its layout put it, for a renderer to draw.
pub struct DrawnText {
    /// The rect its layout put the text in, after every layout modifier before
    /// it, in the node's own coordinates.
    pub rect: Rect,
    /// How far a text field moves its text: see
    /// [`ModifierNodeSlices::text_pan_resolver`](crate::ModifierNodeSlices::text_pan_resolver).
    pub pan: Option<TextPanResolver>,
    /// The text that was laid out, with its spans.
    pub text: Arc<RenderString>,
    /// The visual style the text draws in.
    pub visual_style: SharedTextStyle,
    /// The laid-out lines and glyphs.
    pub layout: TextLayout,
    /// The overflow handling the layout was prepared with.
    pub overflow: TextOverflow,
}

impl DrawnText {
    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    #[cfg_attr(target_arch = "wasm32", inline(never))]
    pub(super) fn from_prepared(
        rect: Rect,
        pan: Option<TextPanResolver>,
        prepared: &crate::text::PreparedTextLayout,
    ) -> Self {
        Self {
            rect,
            pan,
            text: prepared.render_text(),
            visual_style: prepared.visual_style.clone(),
            layout: prepared.layout.clone(),
            overflow: prepared.overflow(),
        }
    }
}

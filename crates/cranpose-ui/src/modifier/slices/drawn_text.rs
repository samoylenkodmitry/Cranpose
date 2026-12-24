use std::rc::Rc;

use cranpose_ui_graphics::Rect;

use crate::{text::PreparedTextLayout, text_field_modifier_node::TextPanResolver};

/// The text of a node as its layout put it, for a renderer to draw.
pub struct DrawnText {
    /// The rect its layout put the text in, after every layout modifier before
    /// it, in the node's own coordinates.
    pub rect: Rect,
    /// The pan of a single-line text field: see
    /// [`ModifierNodeSlices::text_pan_resolver`](crate::ModifierNodeSlices::text_pan_resolver).
    pub pan: Option<TextPanResolver>,
    /// The layout the text measured.
    pub layout: Rc<PreparedTextLayout>,
}

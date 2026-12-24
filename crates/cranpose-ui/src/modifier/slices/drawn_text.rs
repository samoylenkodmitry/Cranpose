use std::rc::Rc;

use cranpose_ui_graphics::Rect;

use crate::{text::PreparedTextLayout, text_field_pan::TextPanResolver};

/// The text of a node as its layout put it, for a renderer to draw.
pub struct DrawnText {
    /// The rect its layout put the text in, after every layout modifier before
    /// it, in the node's own coordinates.
    pub rect: Rect,
    /// How far a text field moves its text: see
    /// [`ModifierNodeSlices::text_pan_resolver`](crate::ModifierNodeSlices::text_pan_resolver).
    pub pan: Option<TextPanResolver>,
    /// The layout the text measured.
    pub layout: Rc<PreparedTextLayout>,
}

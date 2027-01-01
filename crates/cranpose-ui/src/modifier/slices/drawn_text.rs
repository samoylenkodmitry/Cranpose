use std::{rc::Rc, sync::Arc};

use cranpose_text::{RenderString, SharedTextStyle, TextLayout, TextOverflow};
use cranpose_ui_graphics::{Rect, Size};

use crate::{
    modifier::slices::TextSliceRef, text::PreparedTextLayout, text_field_pan::TextPanResolver,
};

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
    #[cfg_attr(target_arch = "wasm32", inline(never))]
    pub(crate) fn from_prepared(
        rect: Rect,
        pan: Option<TextPanResolver>,
        prepared: &PreparedTextLayout,
    ) -> Self {
        Self {
            rect,
            pan,
            text: Arc::clone(&prepared.text),
            visual_style: prepared.visual_style.clone(),
            layout: prepared.layout.clone(),
            overflow: prepared.overflow(),
        }
    }
}

pub(super) fn drawn_text_for_slice(text: TextSliceRef<'_>, node_size: Size) -> Option<DrawnText> {
    let rect = text.rect(node_size);
    match text {
        TextSliceRef::Field(field) => {
            let prepared = field.layout.measured_layout(&field.style);
            Some(DrawnText::from_prepared(
                rect,
                Some(Rc::clone(&field.pan)),
                &prepared,
            ))
        }
        text => text.borrow_text_node()?.drawn_text(rect),
    }
}

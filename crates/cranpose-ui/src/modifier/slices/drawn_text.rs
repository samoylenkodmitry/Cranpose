use std::sync::Arc;

use cranpose_text::{
    RenderString, SharedTextStyle, SynthesizedStyle, TextLayout, TextLayoutBody, TextOverflow,
};
use cranpose_ui_graphics::{Point, Rect, Size};

use crate::{modifier::slices::TextSliceRef, text_field_pan::TextPanResolver};

/// Borrowed layout payload for [`DrawnTextRef`], allowing scene refresh to
/// inspect or update a [`TextLayout`] without cloning `Arc<LayoutBody>` when
/// unchanged.
#[derive(Clone, Copy)]
pub enum DrawnLayoutRef<'a> {
    /// Compact body plus the `(min_width, max_width)` constraints it was
    /// measured under.
    Compact {
        /// Shared paragraph lines and glyphs.
        body: &'a TextLayoutBody,
        /// `(min_width, max_width)` constraints used when measuring.
        widths: (f32, f32),
    },
    /// Full pre-built [`TextLayout`] (text fields and `ScaleDown` texts).
    Prepared(&'a TextLayout),
}

impl DrawnLayoutRef<'_> {
    /// Converts this borrowed layout into an owned [`TextLayout`].
    #[inline]
    pub fn to_layout(self) -> TextLayout {
        match self {
            Self::Compact { body, widths } => body.to_layout(widths),
            Self::Prepared(layout) => layout.clone(),
        }
    }

    /// Updates `target` in place from `self`, skipping `Arc` refcount churn
    /// when `target` already holds the same underlying layout body.
    #[inline]
    pub fn assign_to(self, target: &mut TextLayout) {
        match self {
            Self::Compact { body, widths } => target.assign_body(body, widths),
            Self::Prepared(layout) => *target = layout.clone(),
        }
    }

    /// Returns `(width, height, did_overflow_width, did_overflow_height)`.
    #[inline]
    pub fn placement_metrics(self) -> (f32, f32, bool, bool) {
        match self {
            Self::Compact { body, widths } => {
                let (width, _, did_overflow_width, _, _) = body.metrics_at(widths);
                (
                    width,
                    body.height(),
                    did_overflow_width,
                    body.did_overflow_height(),
                )
            }
            Self::Prepared(layout) => (
                layout.width(),
                layout.height(),
                layout.did_overflow_width(),
                layout.did_overflow_height(),
            ),
        }
    }

    /// The synthesized bold or italic style requested by glyphs in this layout.
    #[inline]
    pub fn synthesized_style(self) -> SynthesizedStyle {
        match self {
            Self::Compact { body, .. } => body.synthesized_style(),
            Self::Prepared(layout) => layout.synthesized_style(),
        }
    }
}

/// Borrowed view of a node's laid-out text, passed to scene lowering without
/// cloning `Arc` handles or returning a large owned struct across call frames.
pub struct DrawnTextRef<'a> {
    /// The rect its layout put the text in, after every layout modifier before
    /// it, in the node's own coordinates.
    pub rect: Rect,
    pan: Option<&'a TextPanResolver>,
    /// The text that was laid out, with its spans.
    pub text: &'a Arc<RenderString>,
    /// The visual style the text draws in.
    pub visual_style: &'a SharedTextStyle,
    /// The laid-out lines and glyphs.
    pub layout: DrawnLayoutRef<'a>,
    /// The overflow handling the layout was prepared with.
    pub overflow: TextOverflow,
}

impl<'a> DrawnTextRef<'a> {
    #[inline]
    pub(crate) fn new(
        rect: Rect,
        pan: Option<&'a TextPanResolver>,
        text: &'a Arc<RenderString>,
        visual_style: &'a SharedTextStyle,
        layout: DrawnLayoutRef<'a>,
        overflow: TextOverflow,
    ) -> Self {
        Self {
            rect,
            pan,
            text,
            visual_style,
            layout,
            overflow,
        }
    }

    /// Resolves the scroll offset that keeps a text field's cursor visible in
    /// a viewport of `viewport_size`, or `None` for non-panning text.
    #[inline]
    pub fn pan_offset(&self, viewport_size: Size) -> Option<Point> {
        self.pan.and_then(|resolve| resolve(viewport_size))
    }

    /// Materializes an owned [`DrawnText`] by cloning the shared handles.
    pub fn to_owned(&self) -> DrawnText {
        DrawnText {
            rect: self.rect,
            pan: self.pan.cloned(),
            text: Arc::clone(self.text),
            visual_style: self.visual_style.clone(),
            layout: self.layout.to_layout(),
            overflow: self.overflow,
        }
    }
}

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

pub(super) fn visit_slice_drawn_text(
    text: TextSliceRef<'_>,
    node_size: Size,
    visit: &mut dyn FnMut(DrawnTextRef<'_>),
) -> bool {
    let rect = text.rect(node_size);
    match text {
        TextSliceRef::Field(field) => {
            let prepared = field.layout.measured_layout(&field.style);
            visit(DrawnTextRef::new(
                rect,
                Some(&field.pan),
                &prepared.text,
                &prepared.visual_style,
                DrawnLayoutRef::Prepared(&prepared.layout),
                prepared.overflow(),
            ));
            true
        }
        text => text
            .text_layout()
            .is_some_and(|handle| handle.with_drawn_text(rect, visit)),
    }
}

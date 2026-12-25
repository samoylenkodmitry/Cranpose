use std::{rc::Rc, sync::Arc};

use cranpose_text::{RenderString, SharedTextStyle, TextLayout, TextLayoutBody};

use super::{AnnotatedString, PreparedTextLayout, style::TextStyle, text_frame::TextFrame};

// Shaped glyphs from an earlier layout of the same text and style at other
// widths, reused in place of shaping the text again.
#[derive(Clone, Copy)]
pub(crate) enum ShapedGlyphSource<'a> {
    Layout(&'a TextLayout),
    Body(&'a TextLayoutBody),
}

// Compact layout body paired with whether the shared `LayoutCache` also holds
// it, so node retirement and drop can mirror `PreparedTextLayout`'s ownership
// checks without allocating an `Rc`.
pub(crate) struct CompactLayout {
    pub(crate) body: TextLayoutBody,
    pub(crate) in_cache: bool,
}

// Result of preparing a text layout: either a single-pointer `TextLayoutBody`
// (zero `Rc<PreparedTextLayout>` allocation) or a full `Rc<PreparedTextLayout>`
// for custom overflow / finite `max_height` / draw-scope callers.
pub(crate) enum PreparedLayout {
    Compact(CompactLayout),
    Prepared(Rc<PreparedTextLayout>),
}

impl PreparedLayout {
    #[cfg_attr(target_arch = "wasm32", inline(never))]
    pub(super) fn into_prepared(
        self,
        source: &LayoutSource<'_>,
        frame: TextFrame,
    ) -> Rc<PreparedTextLayout> {
        match self {
            Self::Prepared(prepared) => prepared,
            Self::Compact(compact) => Rc::new(PreparedTextLayout::from_compact(
                source.shared_render_string(),
                source.shared_style(),
                &compact.body,
                (frame.min_width, frame.max_width),
                frame.options,
            )),
        }
    }
}

// The text and style a layout is prepared from: borrowed, which the layout
// copies, or shared with the node that holds them.
#[derive(Clone, Copy)]
pub(super) enum LayoutSource<'a> {
    Borrowed {
        text: &'a AnnotatedString,
        style: &'a TextStyle,
    },
    Shared {
        text: &'a SharedText<'a>,
        shaped: Option<ShapedGlyphSource<'a>>,
    },
}

#[derive(Clone, Copy)]
pub(crate) enum SharedTextContent<'a> {
    Annotated(&'a AnnotatedString),
    Render(&'a Arc<RenderString>),
}

impl SharedTextContent<'_> {
    #[inline]
    pub(super) fn render_string(&self) -> &RenderString {
        match self {
            Self::Annotated(text) => text.render_string(),
            Self::Render(render) => render,
        }
    }

    #[inline]
    pub(super) fn shared_render_string(&self) -> Arc<RenderString> {
        match self {
            Self::Annotated(text) => Arc::clone(text.render_string()),
            Self::Render(render) => Arc::clone(render),
        }
    }
}

// A text and the style a node shows it in.
pub(crate) struct SharedText<'a> {
    pub(crate) text: SharedTextContent<'a>,
    pub(crate) style: &'a SharedTextStyle,
}

pub(super) enum AnnotatedRef<'a> {
    Borrowed(&'a AnnotatedString),
    Owned(AnnotatedString),
}

impl std::ops::Deref for AnnotatedRef<'_> {
    type Target = AnnotatedString;

    #[inline]
    fn deref(&self) -> &Self::Target {
        match self {
            Self::Borrowed(text) => text,
            Self::Owned(text) => text,
        }
    }
}

impl<'a> LayoutSource<'a> {
    #[inline]
    pub(super) fn render_string(&self) -> &RenderString {
        match self {
            Self::Borrowed { text, .. } => text.render_string(),
            Self::Shared { text, .. } => text.text.render_string(),
        }
    }

    #[inline]
    pub(super) fn shared_render_string(&self) -> Arc<RenderString> {
        match self {
            Self::Borrowed { text, .. } => Arc::clone(text.render_string()),
            Self::Shared { text, .. } => text.text.shared_render_string(),
        }
    }

    pub(super) fn annotated(&self) -> AnnotatedRef<'a> {
        match self {
            Self::Borrowed { text, .. }
            | Self::Shared {
                text:
                    SharedText {
                        text: SharedTextContent::Annotated(text),
                        ..
                    },
                ..
            } => AnnotatedRef::Borrowed(text),
            Self::Shared {
                text:
                    SharedText {
                        text: SharedTextContent::Render(render),
                        ..
                    },
                ..
            } => AnnotatedRef::Owned(AnnotatedString::from(Arc::clone(render))),
        }
    }

    #[inline]
    pub(super) fn style(&self) -> &TextStyle {
        match self {
            Self::Borrowed { style, .. } => style,
            Self::Shared { text, .. } => text.style,
        }
    }

    pub(super) fn shared_style(&self) -> SharedTextStyle {
        match self {
            Self::Borrowed { style, .. } => SharedTextStyle::new((*style).clone()),
            Self::Shared { text, .. } => text.style.clone(),
        }
    }

    #[inline]
    pub(super) fn style_hash(&self) -> u64 {
        match self {
            Self::Borrowed { style, .. } => style.render_hash(),
            Self::Shared { text, .. } => text.style.render_hash(),
        }
    }

    #[inline]
    pub(super) fn shaped(&self) -> Option<ShapedGlyphSource<'a>> {
        match self {
            Self::Borrowed { .. } => None,
            Self::Shared { shaped, .. } => *shaped,
        }
    }
}

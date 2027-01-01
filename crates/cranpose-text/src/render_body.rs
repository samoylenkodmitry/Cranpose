use std::hash::{Hash, Hasher};

use compact_str::CompactString;
use cranpose_ui_graphics::FxHasher;

use crate::{
    LinkKey, MultiParagraph, ParagraphStyle, Placeholder, RangeStyle, SpanStyle, StringAnnotation,
    style::hash_text_unit,
};

#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct RenderExtras {
    pub(crate) span_styles: Vec<RangeStyle<SpanStyle>>,
    pub(crate) string_annotations: Vec<RangeStyle<StringAnnotation>>,
    pub(crate) links: Vec<RangeStyle<LinkKey>>,
    pub(crate) paragraphs: Option<Box<OwnParagraphs>>,
}

// The paragraph styles and the placeholders of a string, with what lays such a
// string out.
#[derive(Debug, Clone)]
pub(crate) struct OwnParagraphs {
    pub(crate) styles: Vec<RangeStyle<ParagraphStyle>>,
    pub(crate) placeholders: Vec<RangeStyle<Placeholder>>,
    pub(crate) layout: MultiParagraph,
}

impl OwnParagraphs {
    // No styles and no placeholders, for the caller to add some.
    pub(crate) fn laid_out_by(layout: MultiParagraph) -> Box<Self> {
        Box::new(Self {
            styles: Vec::new(),
            placeholders: Vec::new(),
            layout,
        })
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.styles.is_empty() && self.placeholders.is_empty()
    }

    fn hash_into(&self, hasher: &mut FxHasher) {
        self.styles.len().hash(hasher);
        for paragraph in &self.styles {
            paragraph.range.hash(hasher);
            paragraph.item.render_hash().hash(hasher);
        }
        for placeholder in &self.placeholders {
            placeholder.range.hash(hasher);
            hash_text_unit(placeholder.item.width, hasher);
            hash_text_unit(placeholder.item.height, hasher);
            placeholder.item.placeholder_vertical_align.hash(hasher);
        }
    }
}

impl PartialEq for OwnParagraphs {
    fn eq(&self, other: &Self) -> bool {
        self.styles == other.styles && self.placeholders == other.placeholders
    }
}

impl RenderExtras {
    fn is_empty(&self) -> bool {
        self.span_styles.is_empty()
            && self.string_annotations.is_empty()
            && self.links.is_empty()
            && self.paragraphs.is_none()
    }
}

#[derive(Debug, Clone)]
pub(crate) struct StyledRenderString {
    pub(crate) text: String,
    pub(crate) extras: RenderExtras,
}

// A text of up to 24 bytes, 12 where a pointer takes four, lies in the body
// itself beside its length.
#[derive(Debug, Clone)]
pub(crate) enum RenderBody {
    Plain(CompactString),
    Styled(Box<StyledRenderString>),
}

const _: () = assert!(
    size_of::<RenderBody>() == size_of::<String>(),
    "RenderBody fits inside String's size via niche optimization"
);

impl RenderBody {
    // `text` with `extras`, plain when they hold nothing.
    pub(crate) fn from_parts(text: String, extras: RenderExtras) -> Self {
        if extras.is_empty() {
            Self::Plain(text.into())
        } else {
            Self::Styled(Box::new(StyledRenderString { text, extras }))
        }
    }

    #[inline]
    pub(crate) fn as_str(&self) -> &str {
        match self {
            Self::Plain(text) => text.as_str(),
            Self::Styled(styled) => styled.text.as_str(),
        }
    }

    #[inline]
    pub(crate) fn extras(&self) -> Option<&RenderExtras> {
        match self {
            Self::Plain(_) => None,
            Self::Styled(styled) => Some(&styled.extras),
        }
    }
}

// The hash of a plain `text`: that of `text` with no styles.
#[cfg_attr(not(target_arch = "wasm32"), inline)]
pub(crate) fn plain_render_hash(text: &str) -> u64 {
    let mut hasher = FxHasher::default();
    text.hash(&mut hasher);
    0_usize.hash(&mut hasher);
    0_usize.hash(&mut hasher);
    hasher.finish()
}

// The hash of `text` with its styles in `extras`.
pub(crate) fn styled_render_hash(text: &str, extras: &RenderExtras) -> u64 {
    let mut hasher = FxHasher::default();
    text.hash(&mut hasher);
    extras.span_styles.len().hash(&mut hasher);
    for span in &extras.span_styles {
        span.range.hash(&mut hasher);
        span.item.render_hash().hash(&mut hasher);
    }
    match &extras.paragraphs {
        Some(own) => own.hash_into(&mut hasher),
        None => 0_usize.hash(&mut hasher),
    }
    hasher.finish()
}

use std::hash::{Hash, Hasher};

use compact_str::CompactString;
use cranpose_ui_graphics::FxHasher;

use crate::{
    LinkKey, ParagraphStyle, Placeholder, RangeStyle, SpanStyle, StringAnnotation,
    style::hash_text_unit,
};

#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct RenderExtras {
    pub(crate) span_styles: Vec<RangeStyle<SpanStyle>>,
    pub(crate) paragraph_styles: Vec<RangeStyle<ParagraphStyle>>,
    pub(crate) string_annotations: Vec<RangeStyle<StringAnnotation>>,
    pub(crate) links: Vec<RangeStyle<LinkKey>>,
    pub(crate) placeholders: Vec<RangeStyle<Placeholder>>,
}

impl RenderExtras {
    fn is_empty(&self) -> bool {
        self.span_styles.is_empty()
            && self.paragraph_styles.is_empty()
            && self.string_annotations.is_empty()
            && self.links.is_empty()
            && self.placeholders.is_empty()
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
    extras.paragraph_styles.len().hash(&mut hasher);
    for paragraph in &extras.paragraph_styles {
        paragraph.range.hash(&mut hasher);
        paragraph.item.render_hash().hash(&mut hasher);
    }
    for placeholder in &extras.placeholders {
        placeholder.range.hash(&mut hasher);
        hash_text_unit(placeholder.item.width, &mut hasher);
        hash_text_unit(placeholder.item.height, &mut hasher);
        let align = placeholder.item.placeholder_vertical_align;
        align.hash(&mut hasher);
    }
    hasher.finish()
}

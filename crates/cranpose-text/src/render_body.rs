use crate::{LinkKey, ParagraphStyle, RangeStyle, SpanStyle, StringAnnotation};

#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct RenderExtras {
    pub(crate) span_styles: Box<[RangeStyle<SpanStyle>]>,
    pub(crate) paragraph_styles: Box<[RangeStyle<ParagraphStyle>]>,
    pub(crate) string_annotations: Box<[RangeStyle<StringAnnotation>]>,
    pub(crate) links: Box<[RangeStyle<LinkKey>]>,
}

#[derive(Debug, Clone)]
pub(crate) struct StyledRenderString {
    pub(crate) text: String,
    pub(crate) extras: RenderExtras,
}

#[derive(Debug, Clone)]
pub(crate) enum RenderBody {
    Plain(String),
    Styled(Box<StyledRenderString>),
}

const _: () = assert!(
    size_of::<RenderBody>() == size_of::<String>(),
    "RenderBody fits inside String's size via niche optimization"
);

impl RenderBody {
    #[inline]
    pub(crate) fn from_str_plain(text: &str) -> Self {
        Self::Plain(text.to_owned())
    }

    #[inline]
    pub(crate) fn from_owned_plain(text: String) -> Self {
        Self::Plain(text)
    }

    #[inline]
    pub(crate) fn as_str(&self) -> &str {
        match self {
            Self::Plain(text) => text,
            Self::Styled(styled) => &styled.text,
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

pub(crate) fn render_hash_impl(
    text: &str,
    span_styles: &[RangeStyle<SpanStyle>],
    paragraph_styles: &[RangeStyle<ParagraphStyle>],
) -> u64 {
    use std::hash::{Hash, Hasher};

    let mut hasher = cranpose_ui_graphics::FxHasher::default();
    text.hash(&mut hasher);
    span_styles.len().hash(&mut hasher);
    for span in span_styles {
        span.range.start.hash(&mut hasher);
        span.range.end.hash(&mut hasher);
        span.item.render_hash().hash(&mut hasher);
    }
    paragraph_styles.len().hash(&mut hasher);
    for paragraph in paragraph_styles {
        paragraph.range.start.hash(&mut hasher);
        paragraph.range.end.hash(&mut hasher);
        paragraph.item.render_hash().hash(&mut hasher);
    }
    hasher.finish()
}

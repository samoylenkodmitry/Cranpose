use std::ops::Range;

use crate::{
    ParagraphStyle, SpanStyle,
    annotated_string::{
        AnnotatedString, INLINE_CONTENT_TAG, LinkAnnotation, LinkKey, RangeStyle, RenderString,
        StringAnnotation, count_overlapping_ranges,
    },
    multi_paragraph::MultiParagraph,
    render_body::{OwnParagraphs, RenderExtras},
};

/// A builder to construct `AnnotatedString`.
#[derive(Debug, Default, Clone)]
pub struct Builder {
    text: String,
    span_styles: Vec<RangeStyle<SpanStyle>>,
    paragraphs: Option<Box<OwnParagraphs>>,
    string_annotations: Vec<RangeStyle<StringAnnotation>>,
    link_annotations: Vec<RangeStyle<LinkAnnotation>>,
    style_stack: smallvec::SmallVec<[StyleStackRecord; 4]>,
}

#[derive(Debug, Clone, Copy)]
struct StyleStackRecord(u32);

impl StyleStackRecord {
    const TYPE_SHIFT: u32 = 30;
    const INDEX_MASK: u32 = (1 << Self::TYPE_SHIFT) - 1;

    fn new(style_type: StyleType, index: usize) -> Self {
        let index = u32::try_from(index).expect("AnnotatedString style count fits in u32");
        assert!(
            index <= Self::INDEX_MASK,
            "AnnotatedString style index overflow"
        );
        Self(((style_type as u32) << Self::TYPE_SHIFT) | index)
    }

    fn style_type(self) -> StyleType {
        match self.0 >> Self::TYPE_SHIFT {
            0 => StyleType::Span,
            1 => StyleType::Paragraph,
            2 => StyleType::StringAnnotation,
            _ => StyleType::LinkAnnotation,
        }
    }

    fn index(self) -> usize {
        (self.0 & Self::INDEX_MASK) as usize
    }
}

const _: () = assert!(
    size_of::<smallvec::SmallVec<[StyleStackRecord; 4]>>() <= 24,
    "Builder::style_stack stays 24 B so by-value builder methods copy no extra bytes"
);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StyleType {
    Span,
    Paragraph,
    StringAnnotation,
    LinkAnnotation,
}

pub(crate) fn clamp_subsequence_range(text: &str, range: Range<usize>) -> Range<usize> {
    let start = range.start.min(text.len());
    let end = range.end.max(start).min(text.len());
    start..end
}

fn append_clipped_ranges<T: Clone>(
    target: &mut Vec<RangeStyle<T>>,
    source: &[RangeStyle<T>],
    source_range: Range<usize>,
    target_offset: usize,
) {
    target.reserve_exact(count_overlapping_ranges(
        source,
        source_range.start,
        source_range.end,
    ));
    for style in source {
        let intersection_start = style.range.start.max(source_range.start);
        let intersection_end = style.range.end.min(source_range.end);
        if intersection_start < intersection_end {
            let shift = |offset: usize| offset - source_range.start + target_offset;
            target.push(RangeStyle {
                item: style.item.clone(),
                range: shift(intersection_start)..shift(intersection_end),
            });
        }
    }
}

impl Builder {
    /// Creates a builder with no text.
    pub fn new() -> Self {
        Self::default()
    }

    /// Appends the given String to this Builder.
    pub fn append(mut self, text: &str) -> Self {
        if self.text.capacity() == 0 && !text.is_empty() {
            self.text.reserve(text.len().max(64));
        }
        self.text.push_str(text);
        self
    }

    /// Appends the text of `annotated` together with its styles and annotations.
    pub fn append_annotated(self, annotated: &AnnotatedString) -> Self {
        self.append_annotated_subsequence(annotated, 0..annotated.len())
    }

    /// Appends the bytes of `annotated` in `range` with the styles and annotations that overlap
    /// them. The range is clamped to the text and both ends must lie on character boundaries.
    pub fn append_annotated_subsequence(
        mut self,
        annotated: &AnnotatedString,
        range: Range<usize>,
    ) -> Self {
        let range = clamp_subsequence_range(annotated.text(), range);
        if range.is_empty() {
            return self;
        }

        debug_assert!(
            annotated.text().is_char_boundary(range.start),
            "the clamped range starts on a character"
        );
        debug_assert!(
            annotated.text().is_char_boundary(range.end),
            "the clamped range ends on a character"
        );

        let target_offset = self.text.len();
        self.text.push_str(&annotated.text()[range.clone()]);
        append_clipped_ranges(
            &mut self.span_styles,
            annotated.span_styles(),
            range.clone(),
            target_offset,
        );
        if let Some(own) = annotated.render_string().own_paragraphs() {
            let paragraphs = self
                .paragraphs
                .get_or_insert_with(|| OwnParagraphs::laid_out_by(own.layout));
            append_clipped_ranges(
                &mut paragraphs.styles,
                &own.styles,
                range.clone(),
                target_offset,
            );
            append_clipped_ranges(
                &mut paragraphs.placeholders,
                &own.placeholders,
                range.clone(),
                target_offset,
            );
        }
        append_clipped_ranges(
            &mut self.string_annotations,
            annotated.string_annotations(),
            range.clone(),
            target_offset,
        );
        self.link_annotations
            .reserve_exact(count_overlapping_ranges(
                annotated.render_string().links(),
                range.start,
                range.end,
            ));
        for link in annotated.link_annotations() {
            let start = link.range.start.max(range.start);
            let end = link.range.end.min(range.end);
            if start < end {
                let shift = |offset: usize| offset - range.start + target_offset;
                self.link_annotations.push(RangeStyle {
                    item: link.item,
                    range: shift(start)..shift(end),
                });
            }
        }
        self
    }

    #[inline]
    fn push_open_range<T>(
        ranges: &mut Vec<RangeStyle<T>>,
        stack: &mut smallvec::SmallVec<[StyleStackRecord; 4]>,
        style_type: StyleType,
        start: usize,
        item: T,
    ) {
        let index = ranges.len();
        ranges.push(RangeStyle {
            item,
            range: start..usize::MAX,
        });
        stack.push(StyleStackRecord::new(style_type, index));
    }

    /// Applies the given `SpanStyle` to any appended text until a corresponding `pop` is called.
    ///
    /// Returns the index of the pushed style, which can be passed to `pop_to` or used as an ID.
    pub fn push_style(mut self, style: SpanStyle) -> Self {
        Self::push_open_range(
            &mut self.span_styles,
            &mut self.style_stack,
            StyleType::Span,
            self.text.len(),
            style,
        );
        self
    }

    /// Applies the given `ParagraphStyle` to any appended text until a corresponding `pop` is called.
    pub fn push_paragraph_style(mut self, style: ParagraphStyle) -> Self {
        Self::push_open_range(
            &mut self
                .paragraphs
                .get_or_insert_with(|| OwnParagraphs::laid_out_by(MultiParagraph::STACKED))
                .styles,
            &mut self.style_stack,
            StyleType::Paragraph,
            self.text.len(),
            style,
        );
        self
    }

    /// Pushes a string annotation covering subsequent appended text until the matching `pop`.
    ///
    /// JC parity: `Builder.pushStringAnnotation(tag, annotation)`
    pub fn push_string_annotation(mut self, tag: &str, annotation: &str) -> Self {
        let item = StringAnnotation {
            tag: tag.to_string(),
            annotation: annotation.to_string(),
        };
        Self::push_open_range(
            &mut self.string_annotations,
            &mut self.style_stack,
            StyleType::StringAnnotation,
            self.text.len(),
            item,
        );
        self
    }

    /// Leaves room for the inline content `id` of a text widget, which
    /// `alternate_text` stands for where the widget has no such content and
    /// for a screen reader. Compose's `appendInlineContent`, whose alternate
    /// text is U+FFFD unless a caller gives another.
    ///
    /// # Panics
    ///
    /// When `alternate_text` is empty, as the content would have no place in
    /// the text.
    pub fn append_inline_content(self, id: &str, alternate_text: &str) -> Self {
        assert!(
            !alternate_text.is_empty(),
            "the alternate text of inline content holds a character"
        );
        self.push_string_annotation(INLINE_CONTENT_TAG, id)
            .append(alternate_text)
            .pop()
    }

    /// Pushes a [`LinkAnnotation`] covering subsequent appended text.
    /// Call `pop` when done, or use `with_link` for the block form.
    ///
    /// JC parity: `Builder.pushLink(link)`
    pub fn push_link(mut self, link: LinkAnnotation) -> Self {
        Self::push_open_range(
            &mut self.link_annotations,
            &mut self.style_stack,
            StyleType::LinkAnnotation,
            self.text.len(),
            link,
        );
        self
    }

    /// Block form of `push_link` — mirrors JC's `withLink(link) { ... }` DSL.
    ///
    /// # Example
    ///
    /// ```rust,ignore
    /// builder
    ///     .append("Visit ")
    ///     .with_link(
    ///         LinkAnnotation::Url("https://developer.android.com".into()),
    ///         |b| b.append("Android Developers"),
    ///     )
    ///     .append(".")
    ///     .to_annotated_string()
    /// ```
    pub fn with_link(self, link: LinkAnnotation, block: impl FnOnce(Self) -> Self) -> Self {
        let b = self.push_link(link);
        let b = block(b);
        b.pop()
    }

    fn close_style(&mut self, record: StyleStackRecord) {
        let end = self.text.len();
        let index = record.index();
        match record.style_type() {
            StyleType::Span => self.span_styles[index].range.end = end,
            StyleType::Paragraph => {
                if let Some(paragraphs) = &mut self.paragraphs {
                    paragraphs.styles[index].range.end = end;
                }
            }
            StyleType::StringAnnotation => self.string_annotations[index].range.end = end,
            StyleType::LinkAnnotation => self.link_annotations[index].range.end = end,
        }
    }

    /// Ends the style that was most recently pushed.
    pub fn pop(mut self) -> Self {
        if let Some(record) = self.style_stack.pop() {
            self.close_style(record);
        }
        self
    }

    /// Completes the builder, resolving open styles to the end of the text.
    pub fn to_annotated_string(mut self) -> AnnotatedString {
        while let Some(record) = self.style_stack.pop() {
            self.close_style(record);
        }

        let mut handlers = Vec::new();
        let links = self
            .link_annotations
            .into_iter()
            .map(|link| RangeStyle {
                item: match link.item {
                    LinkAnnotation::Url(url) => LinkKey::Url(url),
                    LinkAnnotation::Clickable { tag, handler } => {
                        handlers.push(handler);
                        LinkKey::Clickable(tag)
                    }
                },
                range: link.range,
            })
            .collect();
        AnnotatedString::of_parts(
            RenderString::from_parts(
                self.text,
                RenderExtras {
                    span_styles: self.span_styles,
                    string_annotations: self.string_annotations,
                    links,
                    paragraphs: self.paragraphs.filter(|own| !own.is_empty()),
                },
            ),
            handlers,
        )
    }

    /// Applies `style` to the bytes of the text in `range`, as Compose's
    /// `addStyle(style, start, end)`.
    pub fn add_style(mut self, style: SpanStyle, range: Range<usize>) -> Self {
        self.span_styles.push(RangeStyle { item: style, range });
        self
    }
}

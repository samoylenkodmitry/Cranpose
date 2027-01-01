use std::{ops::Range, rc::Rc, sync::Arc};

use crate::{
    ParagraphStyle, SpanStyle,
    annotated_string_builder::clamp_subsequence_range,
    multi_paragraph::MultiParagraph,
    placeholder::Placeholder,
    render_body::{OwnParagraphs, RenderBody, RenderExtras, plain_render_hash, styled_render_hash},
};

/// Mirrors Jetpack Compose's `LinkAnnotation` sealed class.
///
/// Attach to a text range via [`Builder::push_link`] or [`Builder::with_link`].
/// `cranpose_ui::widgets::LinkedText` automatically opens URLs and invokes handlers
/// when the user taps the annotated text.
///
/// # JC ref
/// `androidx.compose.foundation.text.input.internal.selection.LinkAnnotation`
///
/// # Example
///
/// ```rust,ignore
/// let text = AnnotatedString::builder()
///     .append("Visit ")
///     .with_link(
///         LinkAnnotation::Url("https://developer.android.com".into()),
///         |b| b.append("Android Developers"),
///     )
///     .to_annotated_string();
/// ```
#[derive(Clone)]
pub enum LinkAnnotation {
    /// Opens the given URL via the platform URI handler when clicked.
    ///
    /// JC parity: `LinkAnnotation.Url(url)`
    Url(String),

    /// Calls an arbitrary handler when clicked.
    ///
    /// JC parity: `LinkAnnotation.Clickable(tag, linkInteractionListener)`
    Clickable {
        /// Name that identifies the link.
        tag: String,
        /// Called when the user clicks the link.
        handler: Rc<dyn Fn()>,
    },
}

impl std::fmt::Debug for LinkAnnotation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Url(url) => f.debug_tuple("Url").field(url).finish(),
            Self::Clickable { tag, .. } => f.debug_struct("Clickable").field("tag", tag).finish(),
        }
    }
}

impl PartialEq for LinkAnnotation {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Url(a), Self::Url(b)) => a == b,
            (
                Self::Clickable {
                    tag: ta,
                    handler: ha,
                },
                Self::Clickable {
                    tag: tb,
                    handler: hb,
                },
            ) => ta == tb && Rc::ptr_eq(ha, hb),
            _ => false,
        }
    }
}

/// Mirrors Jetpack Compose's `AnnotatedString.Range<String>` — a tag+value
/// annotation covering a byte range.
///
/// JC ref: `androidx.compose.ui.text.AnnotatedString.Range`
#[derive(Debug, Clone, PartialEq)]
pub struct StringAnnotation {
    /// Name that groups annotations. Look annotations up by it with
    /// `AnnotatedString::get_string_annotations`.
    pub tag: String,
    /// The value stored for the tag.
    pub annotation: String,
}

/// Link identity without the link behavior: what rendering may know about a
/// [`LinkAnnotation`]. URL links keep their URL, clickable links keep their
/// tag — the handler stays UI-side.
#[derive(Debug, Clone, PartialEq)]
pub enum LinkKey {
    /// Identity of a [`LinkAnnotation::Url`].
    Url(String),
    /// Identity of a [`LinkAnnotation::Clickable`] — its tag.
    Clickable(String),
}

/// A borrowed plain string paired with its precomputed [`RenderString::render_hash`],
/// so callers can probe a table and construct a [`RenderString`] or [`AnnotatedString`]
/// without hashing the bytes twice.
#[derive(Clone, Copy, Debug)]
pub struct HashedPlainStr<'a> {
    text: &'a str,
    hash: u64,
}

impl<'a> HashedPlainStr<'a> {
    /// Hashes plain `text` once for table lookup and string creation.
    #[cfg_attr(not(any(target_arch = "wasm32", target_os = "espidf")), inline)]
    #[cfg_attr(any(target_arch = "wasm32", target_os = "espidf"), inline(never))]
    pub fn new(text: &'a str) -> Self {
        Self {
            text,
            hash: plain_render_hash(text),
        }
    }

    /// The borrowed characters.
    #[inline]
    pub fn text(self) -> &'a str {
        self.text
    }

    /// The [`RenderString::render_hash`] of this plain string.
    #[inline]
    pub fn render_hash(self) -> u64 {
        self.hash
    }
}

/// What rendering reads from an [`AnnotatedString`]: content, styles, and
/// link identity — never the link handlers, which live UI-side only.
///
/// Unlike `AnnotatedString` this is plain owned data (`Send + Sync`), so a
/// lowered scene that carries it can cross threads. An `AnnotatedString`
/// keeps its content in one of these, which the renderer shares.
///
/// Built once and never changed, it hashes itself when built: renderers key
/// caches by [`RenderString::render_hash`] every frame.
#[derive(Debug, Clone)]
pub struct RenderString {
    body: RenderBody,
    hash: u64,
}

const _: () = assert!(
    size_of::<RenderString>() <= 32,
    "RenderString stays at most 32 B"
);

impl Default for RenderString {
    fn default() -> Self {
        Self::plain_str("")
    }
}

impl PartialEq for RenderString {
    fn eq(&self, other: &Self) -> bool {
        self.hash == other.hash
            && self.text() == other.text()
            && self.body.extras() == other.body.extras()
    }
}

const _: () = {
    fn assert_send<T: Send + Sync>() {}
    #[expect(dead_code, reason = "a compile-time check that is never called")]
    fn assert_render_string_is_send_sync() {
        assert_send::<RenderString>();
    }
};

impl RenderString {
    pub(crate) fn from_parts(text: String, extras: RenderExtras) -> Self {
        let hash = styled_render_hash(&text, &extras);
        Self {
            body: RenderBody::from_parts(text, extras),
            hash,
        }
    }

    // `text` with no styles, annotations or links.
    pub(crate) fn plain(text: String) -> Self {
        let hash = plain_render_hash(&text);
        Self {
            body: RenderBody::Plain(text.into()),
            hash,
        }
    }

    /// Creates a plain string from borrowed `text`, stored inline when short.
    pub fn plain_str(text: &str) -> Self {
        Self::from_hashed_plain(HashedPlainStr::new(text))
    }

    /// Creates a plain string from `text` using its precomputed [`RenderString::render_hash`].
    #[cfg_attr(not(any(target_arch = "wasm32", target_os = "espidf")), inline)]
    pub fn from_hashed_plain(text: HashedPlainStr<'_>) -> Self {
        Self {
            body: RenderBody::Plain(text.text.into()),
            hash: text.hash,
        }
    }

    /// Whether this string holds plain text with no span styles or annotations.
    #[inline]
    pub fn is_plain_text(&self) -> bool {
        matches!(self.body, RenderBody::Plain(_))
    }

    /// Heap byte capacity of this plain string, `Some(0)` when stored inline,
    /// or `None` when it carries styles or annotations.
    pub fn plain_capacity(&self) -> Option<usize> {
        match &self.body {
            RenderBody::Plain(text) if text.is_heap_allocated() => Some(text.capacity()),
            RenderBody::Plain(_) => Some(0),
            RenderBody::Styled(_) => None,
        }
    }

    /// Refills a plain string in place with `text`, reusing existing heap room when present.
    pub fn refill_plain(&mut self, text: &str) {
        self.refill_hashed_plain(HashedPlainStr::new(text));
    }

    /// Refills a plain string in place with `text` using its precomputed hash.
    pub fn refill_hashed_plain(&mut self, text: HashedPlainStr<'_>) {
        match &mut self.body {
            RenderBody::Plain(buf) if buf.is_heap_allocated() => {
                buf.clear();
                buf.push_str(text.text);
            }
            RenderBody::Plain(_) | RenderBody::Styled(_) => {
                self.body = RenderBody::Plain(text.text.into());
            }
        }
        self.hash = text.hash;
    }

    // Makes a plain string hold `text`, keeping short text inline or moving `text`'s room.
    pub(crate) fn replace_plain(&mut self, text: String) {
        self.hash = plain_render_hash(&text);
        self.body = RenderBody::Plain(text.into());
    }

    /// The characters.
    #[inline]
    pub fn text(&self) -> &str {
        self.body.as_str()
    }

    /// Character styles with the byte ranges they cover.
    pub fn span_styles(&self) -> &[RangeStyle<SpanStyle>] {
        self.body.extras().map_or(&[], |extras| &extras.span_styles)
    }

    /// Paragraph styles with the byte ranges they cover.
    pub fn paragraph_styles(&self) -> &[RangeStyle<ParagraphStyle>] {
        self.own_paragraphs().map_or(&[], |own| &own.styles)
    }

    // The paragraph styles and the placeholders, `None` without any.
    pub(crate) fn own_paragraphs(&self) -> Option<&OwnParagraphs> {
        self.body.extras()?.paragraphs.as_deref()
    }

    /// Tag and value annotations with the byte ranges they cover.
    pub fn string_annotations(&self) -> &[RangeStyle<StringAnnotation>] {
        self.body
            .extras()
            .map_or(&[], |extras| &extras.string_annotations)
    }

    /// Link ranges by identity (tag/url): enough to hash and to key caches,
    /// never enough to invoke a link.
    pub fn links(&self) -> &[RangeStyle<LinkKey>] {
        self.body.extras().map_or(&[], |extras| &extras.links)
    }

    /// The room left in the text for content that is not text, with the
    /// byte ranges it takes the place of, in text order.
    pub fn placeholders(&self) -> &[RangeStyle<Placeholder>] {
        self.own_paragraphs().map_or(&[], |own| &own.placeholders)
    }

    /// Whether this string carries plain `text` with no styles, annotations or links.
    pub fn is_plain(&self, text: &str) -> bool {
        self.body.extras().is_none() && self.text() == text
    }

    /// Length of the text in bytes.
    pub fn len(&self) -> usize {
        self.text().len()
    }

    /// Returns true when the text is empty.
    pub fn is_empty(&self) -> bool {
        self.text().is_empty()
    }

    /// Returns a sorted list of unique byte indices where styles change.
    pub fn span_boundaries(&self) -> SpanBoundaries {
        span_boundaries_impl(self.text(), self.span_styles())
    }

    /// Hash of the text and of the span and paragraph styles, as renderers
    /// use it to key caches.
    pub fn render_hash(&self) -> u64 {
        self.hash
    }

    /// Returns a new `RenderString` containing a substring of the original
    /// text and any styles that overlap with the new range, with indices
    /// adjusted.
    pub fn subsequence(&self, range: Range<usize>) -> Self {
        let text = self.text();
        let start = range.start.min(text.len());
        let end = range.end.max(start).min(text.len());
        if start == end {
            return Self::default();
        }
        let slice = &text[start..end];
        if self.body.extras().is_none() {
            return Self::plain_str(slice);
        }

        Self::from_parts(
            slice.to_string(),
            RenderExtras {
                span_styles: clip_range_styles(self.span_styles(), start, end),
                string_annotations: clip_range_styles(self.string_annotations(), start, end),
                links: clip_range_styles(self.links(), start, end),
                paragraphs: self
                    .own_paragraphs()
                    .map(|own| {
                        Box::new(OwnParagraphs {
                            styles: clip_range_styles(&own.styles, start, end),
                            placeholders: clip_range_styles(&own.placeholders, start, end),
                            layout: own.layout,
                        })
                    })
                    .filter(|own| !own.is_empty()),
            },
        )
    }
}

// Compose's `intersect`: whether two ranges share a character, or one is
// empty and the other contains it.
fn intersect(a: &Range<usize>, b: &Range<usize>) -> bool {
    a.start.max(b.start) < a.end.min(b.end) || contains(a, b) || contains(b, a)
}

// Compose's `contains`: whether `base` holds `target`; equal ends count only
// when both ranges are empty or both are not.
fn contains(base: &Range<usize>, target: &Range<usize>) -> bool {
    base.start <= target.start
        && target.end <= base.end
        && (base.end != target.end || (target.start == target.end) == (base.start == base.end))
}

pub(crate) fn count_overlapping_ranges<T>(
    styles: &[RangeStyle<T>],
    start: usize,
    end: usize,
) -> usize {
    styles
        .iter()
        .filter(|style| style.range.start.max(start) < style.range.end.min(end))
        .count()
}

fn clip_range_styles<T: Clone>(
    styles: &[RangeStyle<T>],
    start: usize,
    end: usize,
) -> Vec<RangeStyle<T>> {
    let mut clipped = Vec::with_capacity(count_overlapping_ranges(styles, start, end));
    for style in styles {
        let intersection_start = style.range.start.max(start);
        let intersection_end = style.range.end.min(end);
        if intersection_start < intersection_end {
            clipped.push(RangeStyle {
                item: style.item.clone(),
                range: (intersection_start - start)..(intersection_end - start),
            });
        }
    }
    clipped
}

/// Byte offsets where a string's styles change, held inline for the few
/// spans most text carries.
pub type SpanBoundaries = smallvec::SmallVec<[usize; 8]>;

fn span_boundaries_impl(text: &str, span_styles: &[RangeStyle<SpanStyle>]) -> SpanBoundaries {
    let mut boundaries: SpanBoundaries = smallvec::smallvec![0, text.len()];
    boundaries.reserve_exact(span_styles.len() * 2);
    for span in span_styles {
        boundaries.push(span.range.start);
        boundaries.push(span.range.end);
    }
    boundaries.sort_unstable();
    boundaries.dedup();
    boundaries.retain(|boundary| *boundary <= text.len() && text.is_char_boundary(*boundary));
    boundaries
}

// The tag of the annotation that marks inline content, whose value is the
// content's id: Compose's `INLINE_CONTENT_TAG`.
pub(crate) const INLINE_CONTENT_TAG: &str = "androidx.compose.foundation.text.inlineContent";

// What a clickable link calls when it is clicked.
type LinkHandler = Rc<dyn Fn()>;

// The content every empty string shares, so an empty string allocates
// nothing.
static EMPTY: std::sync::LazyLock<Arc<RenderString>> =
    std::sync::LazyLock::new(|| Arc::new(RenderString::plain_str("")));

/// The basic data structure of text with multiple styles: Compose's
/// `AnnotatedString`. Its content, the text, styles, annotations and link
/// identities, is shared with every layout and draw made from it, so a clone
/// copies no text. The handlers of its clickable links stay with it.
///
/// To construct an `AnnotatedString` with styles you can use
/// `AnnotatedString::builder()`.
#[derive(Clone)]
pub struct AnnotatedString {
    content: Arc<RenderString>,
    // The handler of each clickable link of `content`, in the links' order;
    // `None` when it has none. Thin pointer keeps `AnnotatedString` at 16 B.
    handlers: Option<Rc<Vec<LinkHandler>>>,
}

const _: () = assert!(
    size_of::<AnnotatedString>() <= 16,
    "AnnotatedString stays at most 16 B"
);

impl Default for AnnotatedString {
    fn default() -> Self {
        Self {
            content: Arc::clone(&EMPTY),
            handlers: None,
        }
    }
}

impl std::fmt::Debug for AnnotatedString {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AnnotatedString")
            .field("content", &self.content)
            .field(
                "handlers",
                &self.handlers.as_ref().map_or(0, |handlers| handlers.len()),
            )
            .finish()
    }
}

impl PartialEq for AnnotatedString {
    fn eq(&self, other: &Self) -> bool {
        let same_handlers = match (&self.handlers, &other.handlers) {
            (None, None) => true,
            (Some(a), Some(b)) => {
                a.len() == b.len() && a.iter().zip(b.iter()).all(|(a, b)| Rc::ptr_eq(a, b))
            }
            _ => false,
        };
        (Arc::ptr_eq(&self.content, &other.content) || *self.content == *other.content)
            && same_handlers
    }
}

/// A style applied to a range of an `AnnotatedString`.
#[derive(Debug, Clone, PartialEq)]
pub struct RangeStyle<T> {
    /// The style or annotation that applies to the range.
    pub item: T,
    /// Byte range of the text the item covers. Both ends lie on character boundaries.
    pub range: Range<usize>,
}

impl AnnotatedString {
    // The string's content, when it has no link handlers.
    pub(crate) fn into_plain_content(self) -> Option<Arc<RenderString>> {
        self.handlers.is_none().then_some(self.content)
    }

    /// Creates a string holding `text` with no styles and no annotations.
    pub fn new(text: String) -> Self {
        if text.is_empty() {
            return Self::default();
        }
        Self {
            content: Arc::new(RenderString::plain(text)),
            handlers: None,
        }
    }

    // The string of `content`'s links, with `handlers` for its clickable
    // ones in their order.
    pub(crate) fn of_parts(content: RenderString, handlers: Vec<LinkHandler>) -> Self {
        Self {
            content: Arc::new(content),
            handlers: (!handlers.is_empty()).then(|| Rc::new(handlers)),
        }
    }

    /// Starts a [`Builder`] for a string with styles and annotations.
    pub fn builder() -> Builder {
        Builder::new()
    }

    /// Creates a plain string from `text` using its precomputed hash, sharing the empty sentinel
    /// when empty.
    #[cfg_attr(not(any(target_arch = "wasm32", target_os = "espidf")), inline)]
    pub fn from_hashed_plain(text: HashedPlainStr<'_>) -> Self {
        if text.text.is_empty() {
            return Self::default();
        }
        Self {
            content: Arc::new(RenderString::from_hashed_plain(text)),
            handlers: None,
        }
    }

    // Creates a plain string from borrowed `text` without allocating a `String` when short.
    fn from_str_plain(text: &str) -> Self {
        if text.is_empty() {
            return Self::default();
        }
        Self::from_hashed_plain(HashedPlainStr::new(text))
    }

    /// The characters.
    pub fn text(&self) -> &str {
        self.content.text()
    }

    /// Whether this is `text` with no styles, annotations or links: the
    /// string [`AnnotatedString::new`] makes of `text`.
    pub fn is_plain(&self, text: &str) -> bool {
        self.handlers.is_none()
            && self.content.body.extras().is_none()
            && self.content.text() == text
    }

    /// Character styles with the byte ranges they cover.
    pub fn span_styles(&self) -> &[RangeStyle<SpanStyle>] {
        self.content.span_styles()
    }

    /// Paragraph styles with the byte ranges they cover.
    pub fn paragraph_styles(&self) -> &[RangeStyle<ParagraphStyle>] {
        self.content.paragraph_styles()
    }

    /// What lays this text out when its paragraphs have styles of their own
    /// or it holds placeholders; `None` for any other text.
    pub fn multi_paragraph(&self) -> Option<MultiParagraph> {
        self.content.own_paragraphs().map(|own| own.layout)
    }

    /// Tag and value annotations with the byte ranges they cover.
    pub fn string_annotations(&self) -> &[RangeStyle<StringAnnotation>] {
        self.content.string_annotations()
    }

    /// The room left in the text for content that is not text, with the
    /// byte ranges it takes the place of, in text order.
    pub fn placeholders(&self) -> &[RangeStyle<Placeholder>] {
        self.content.placeholders()
    }

    /// Whether a link annotation covers part of `[start, end)`.
    ///
    /// JC parity: `AnnotatedString.hasLinkAnnotations(start, end)`
    pub fn has_link_annotations(&self, start: usize, end: usize) -> bool {
        self.content
            .links()
            .iter()
            .any(|link| intersect(&link.range, &(start..end)))
    }

    /// This string with the room `place` gives inline content, by its id and
    /// alternate text, left where the content stands, in place of its
    /// annotation. Content that `place` gives none shows its alternate text.
    pub fn with_placeholders(
        &self,
        mut place: impl FnMut(&str, &str) -> Option<Placeholder>,
    ) -> Self {
        let mut content = RenderString::clone(&self.content);
        if let RenderBody::Styled(styled) = &mut content.body {
            let text = styled.text.as_str();
            let RenderExtras {
                string_annotations,
                paragraphs,
                ..
            } = &mut styled.extras;
            string_annotations.retain(|annotation| {
                if annotation.item.tag != INLINE_CONTENT_TAG {
                    return true;
                }
                let alternate_text = text.get(annotation.range.clone()).unwrap_or_default();
                let placeholder = place(&annotation.item.annotation, alternate_text);
                if let Some(item) = placeholder {
                    let own = paragraphs
                        .get_or_insert_with(|| OwnParagraphs::laid_out_by(MultiParagraph::STACKED));
                    own.placeholders.push(RangeStyle {
                        item,
                        range: annotation.range.clone(),
                    });
                }
                placeholder.is_none()
            });
            if let Some(own) = paragraphs {
                own.placeholders.sort_by_key(|held| held.range.start);
            }
            content.hash = styled_render_hash(&styled.text, &styled.extras);
        }
        Self {
            content: Arc::new(content),
            handlers: self.handlers.clone(),
        }
    }

    /// Length of the text in bytes.
    pub fn len(&self) -> usize {
        self.content.len()
    }

    /// Returns true when the text is empty.
    pub fn is_empty(&self) -> bool {
        self.content.is_empty()
    }

    /// Returns a sorted list of unique byte indices where styles change.
    pub fn span_boundaries(&self) -> SpanBoundaries {
        self.content.span_boundaries()
    }

    /// The content as rendering reads it (text, styles, link identity), never
    /// the link handlers. Shared: every clone of this string holds the same.
    pub fn render_string(&self) -> &Arc<RenderString> {
        &self.content
    }

    /// Unwraps the shared [`RenderString`] content, discarding any link handlers.
    pub fn into_render_string(self) -> Arc<RenderString> {
        self.content
    }

    /// Whether this string carries any clickable link handlers.
    pub fn has_clickable_links(&self) -> bool {
        self.handlers.is_some()
    }

    /// Hash of the span styles' ranges and the attributes that change how
    /// the text measures: two strings with the same text and hash measure
    /// alike, whatever their spans' colors, backgrounds or decorations.
    pub fn span_measurement_hash(&self) -> u64 {
        use std::hash::Hasher;
        let spans = self.span_styles();
        let mut hasher = cranpose_ui_graphics::FxHasher::default();
        hasher.write_usize(spans.len());
        for span in spans {
            hasher.write_usize(span.range.start);
            hasher.write_usize(span.range.end);
            crate::style::hash_span_measurement(&span.item, &mut hasher);
        }
        hasher.finish()
    }

    /// Hash of the text and of the span and paragraph styles, as renderers use it to key caches.
    pub fn render_hash(&self) -> u64 {
        self.content.hash
    }

    /// This string with `map` applied to each of its span styles: the same
    /// text, ranges, annotations and links.
    pub fn map_span_styles(&self, mut map: impl FnMut(&mut SpanStyle)) -> Self {
        if self.content.span_styles().is_empty() {
            return self.clone();
        }
        let mut content = RenderString::clone(&self.content);
        if let RenderBody::Styled(styled) = &mut content.body {
            for span in &mut styled.extras.span_styles {
                map(&mut span.item);
            }
            content.hash = styled_render_hash(&styled.text, &styled.extras);
        }
        Self {
            content: Arc::new(content),
            handlers: self.handlers.clone(),
        }
    }

    /// Returns a new `AnnotatedString` containing a substring of the original text
    /// and any styles that overlap with the new range, with indices adjusted.
    pub fn subsequence(&self, range: Range<usize>) -> Self {
        let range = clamp_subsequence_range(self.text(), range);
        if range.is_empty() {
            return Self::default();
        }
        Builder::new()
            .append_annotated_subsequence(self, range)
            .to_annotated_string()
    }

    /// Returns all string annotations with the given `tag` whose range overlaps `[start, end)`.
    ///
    /// JC parity: `AnnotatedString.getStringAnnotations(tag, start, end) -> List<Range<String>>`
    pub fn get_string_annotations(
        &self,
        tag: &str,
        start: usize,
        end: usize,
    ) -> Vec<&RangeStyle<StringAnnotation>> {
        self.string_annotations()
            .iter()
            .filter(|ann| ann.item.tag == tag && intersect(&ann.range, &(start..end)))
            .collect()
    }

    /// Returns all link annotations whose range overlaps `[start, end)`.
    ///
    /// JC parity: `AnnotatedString.getLinkAnnotations(start, end)`
    pub fn get_link_annotations(
        &self,
        start: usize,
        end: usize,
    ) -> Vec<RangeStyle<LinkAnnotation>> {
        self.link_annotations()
            .filter(|ann| intersect(&ann.range, &(start..end)))
            .collect()
    }

    // Every link annotation in order, each clickable one with its handler.
    pub(crate) fn link_annotations(&self) -> impl Iterator<Item = RangeStyle<LinkAnnotation>> + '_ {
        let mut handlers = self.handlers.iter().flat_map(|handlers| handlers.iter());
        self.content.links().iter().map(move |link| RangeStyle {
            item: match &link.item {
                LinkKey::Url(url) => LinkAnnotation::Url(url.clone()),
                LinkKey::Clickable(tag) => LinkAnnotation::Clickable {
                    tag: tag.clone(),
                    handler: Rc::clone(
                        handlers.next().expect("a clickable link holds its handler"),
                    ),
                },
            },
            range: link.range.clone(),
        })
    }
}

impl From<String> for AnnotatedString {
    fn from(text: String) -> Self {
        Self::new(text)
    }
}

// The text and spans of `content`, shared, with no link handlers: what a
// renderer draws of a text.
impl From<Arc<RenderString>> for AnnotatedString {
    fn from(content: Arc<RenderString>) -> Self {
        Self {
            content,
            handlers: None,
        }
    }
}

impl From<&str> for AnnotatedString {
    fn from(text: &str) -> Self {
        Self::from_str_plain(text)
    }
}

impl From<&String> for AnnotatedString {
    fn from(text: &String) -> Self {
        Self::from_str_plain(text)
    }
}

impl From<&mut String> for AnnotatedString {
    fn from(text: &mut String) -> Self {
        Self::from_str_plain(text)
    }
}

pub use crate::annotated_string_builder::Builder;

#[cfg(test)]
#[path = "tests/annotated_string_tests.rs"]
mod tests;

use std::sync::Arc;

use crate::{
    layout_body::LayoutBody,
    paragraph::TextAlign,
    text_layout::{TextLayout, align_body_in_place},
};

/// Metrics and single-line status of a [`TextLayoutBody`] read in one pass.
#[derive(Clone, Copy, Debug)]
pub struct CompactLayoutSummary {
    /// The paragraph's intrinsic content width.
    pub content_width: f32,
    /// The widest laid-out line width.
    pub widest: f32,
    /// The height of all lines.
    pub height: f32,
    /// The first and last line baselines.
    pub baselines: (f32, f32),
    /// Whether the body holds an inline single line.
    pub is_single: bool,
}

/// The shared lines, glyphs, and identity of a laid-out paragraph in a single
/// pointer (`8 B`).
///
/// Callers that already hold the paragraph's constraint widths can keep a
/// `TextLayoutBody` inline instead of a full `TextLayout` or wrapper
/// allocation and reconstruct an identical [`TextLayout`] on the stack when
/// drawing or querying.
#[derive(Clone, Debug)]
pub struct TextLayoutBody(Arc<LayoutBody>);

const _: () = assert!(
    size_of::<TextLayoutBody>() <= 8,
    "TextLayoutBody stays a single pointer (8 B)"
);

/// A handle to a [`TextLayoutBody`] held by a shared layout cache or by a
/// pool of retired layouts.
///
/// While at least one `CachedBody` is alive for a body,
/// [`TextLayoutBody::is_in_shared_cache`] returns `true`, so no caller
/// retires a body that the cache still retains or that the pool holds.
#[derive(Debug)]
pub struct CachedBody(TextLayoutBody);

const _: () = assert!(
    size_of::<CachedBody>() <= 8,
    "CachedBody stays a single pointer (8 B)"
);

impl CachedBody {
    /// Wraps `body` as a shared-cache entry, incrementing its cache handle count.
    #[inline]
    pub fn new(body: TextLayoutBody) -> Self {
        body.0.lines.increment_cache_refs();
        Self(body)
    }

    /// Borrows the underlying [`TextLayoutBody`].
    #[inline]
    pub fn body(&self) -> &TextLayoutBody {
        &self.0
    }

    /// Releases this shared-cache handle and returns the underlying [`TextLayoutBody`].
    #[inline]
    pub fn into_body(self) -> TextLayoutBody {
        let body = self.0.clone();
        drop(self);
        body
    }
}

impl Clone for CachedBody {
    #[inline]
    fn clone(&self) -> Self {
        Self::new(self.0.clone())
    }
}

impl Drop for CachedBody {
    #[inline]
    fn drop(&mut self) {
        self.0.0.lines.decrement_cache_refs();
    }
}

impl TextLayoutBody {
    #[cfg(not(any(target_arch = "wasm32", target_os = "espidf")))]
    #[inline]
    pub(crate) fn from_arc(body: Arc<LayoutBody>) -> Self {
        Self(body)
    }

    #[inline]
    pub(crate) fn strong_count(&self) -> usize {
        Arc::strong_count(&self.0)
    }

    /// Whether another layout or copy shares these lines and glyphs.
    #[inline]
    pub fn shares_lines(&self) -> bool {
        Arc::strong_count(&self.0) > 1
    }

    /// Whether this body shares the same underlying allocation as `other`.
    #[inline]
    pub fn ptr_eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    /// Whether any [`CachedBody`] handle currently retains this body in a
    /// shared layout cache or in a pool of retired layouts.
    #[inline]
    pub fn is_in_shared_cache(&self) -> bool {
        self.0.lines.is_in_shared_cache()
    }

    /// The height of all lines.
    #[inline]
    pub fn height(&self) -> f32 {
        self.0.height
    }

    /// The paragraph's intrinsic content width.
    #[inline]
    pub fn content_width(&self) -> f32 {
        self.0.content_width
    }

    /// Reads intrinsic metrics, single-line status, and baselines in one deref.
    #[inline]
    pub fn compact_summary(&self) -> CompactLayoutSummary {
        let body = &*self.0;
        let (is_single, baselines) = body.lines.single_and_baselines();
        CompactLayoutSummary {
            content_width: body.content_width,
            widest: body.widest,
            height: body.height,
            baselines,
            is_single,
        }
    }

    /// Whether this body is a single-line paragraph whose wrap width and
    /// measured width both equal `content_width` without width overflow under
    /// `(0.0, max_width)`.
    #[inline]
    pub fn is_single_exact_content(&self, max_width: f32) -> bool {
        self.0.lines.is_single()
            && self.0.content_width <= max_width
            && self.0.widest <= self.0.content_width
    }

    /// Whether this body is a single-line paragraph whose wrap width and
    /// measured width both equal `max_width`, whose kept width range extends
    /// to infinity, and that has no width overflow under `(max_width, max_width)`.
    #[inline]
    pub fn is_single_exact_max(&self, max_width: f32) -> bool {
        self.0.lines.is_single() && self.0.content_width <= max_width && self.0.widest <= max_width
    }

    /// Whether aligning this body with `align` keeps every line at its current
    /// indent regardless of width.
    #[inline]
    pub fn keeps_aligned_at_indent(&self, align: TextAlign) -> bool {
        self.0.keeps_aligned_at_indent(align)
    }

    /// The width the lines wrap at between `min_width` and `max_width`.
    #[inline]
    pub fn wrap_width(&self, min_width: f32, max_width: f32) -> f32 {
        self.0.wrap_width(min_width, max_width)
    }

    /// The width the paragraph takes laid out between `min_width` and
    /// `max_width`.
    #[inline]
    pub fn width_between(&self, min_width: f32, max_width: f32) -> f32 {
        self.0.width_between(min_width, max_width)
    }

    /// The first and last line baselines.
    #[inline]
    pub fn baselines(&self) -> (f32, f32) {
        self.0.lines.baselines()
    }

    /// Whether the paragraph carries an explicit hold range so `holds_wrap`
    /// does not depend on storing the original wrap width.
    #[inline]
    pub fn has_hold(&self) -> bool {
        self.0.hold().is_some()
    }

    /// Whether the paragraph wrapped at `current_wrap` breaks into the same
    /// lines between `target`.
    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    pub fn holds_wrap(&self, current_wrap: f32, target: (f32, f32)) -> bool {
        if self.0.holds_all_finite_wrap(target.0) {
            return true;
        }
        let target_wrap = self.0.wrap_width(target.0, target.1);
        self.0.holds_wrap(current_wrap, target_wrap)
    }

    /// Whether the paragraph laid out between `current` breaks into the same
    /// lines between `target`.
    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    pub fn holds(&self, current: (f32, f32), target: (f32, f32)) -> bool {
        let current_wrap = self.0.wrap_width(current.0, current.1);
        self.holds_wrap(current_wrap, target)
    }

    /// Computes `(width, (low, high))` for the max widths at which a paragraph
    /// laid out between `(min_width, max_width)` keeps its width and its lines.
    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    pub fn kept_width_range(&self, (min_width, max_width): (f32, f32)) -> (f32, (f32, f32)) {
        let wrap = self.0.wrap_width(min_width, max_width);
        let width = self.0.width_at(wrap, min_width);
        let kept = self.0.max_widths_kept_at(min_width, wrap, width);
        (width, kept)
    }

    /// Aligns this body in place from `current` widths to `target` widths when
    /// the same lines hold and either no line moves or this body is unshared,
    /// returning the clamped paragraph width on success.
    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    pub fn try_realign(
        &mut self,
        current: (f32, f32),
        target: (f32, f32),
        align: TextAlign,
    ) -> Option<f32> {
        let target_wrap = self.0.wrap_width(target.0, target.1);
        let holds = match self.0.hold() {
            Some(hold) => hold.min <= target_wrap && target_wrap < hold.max,
            None => target_wrap.to_bits() == self.0.wrap_width(current.0, current.1).to_bits(),
        };
        if !holds {
            return None;
        }
        let width = self.0.width_at(target_wrap, target.0);
        if !self.0.lines_move(width, align) {
            return Some(width.min(target.1));
        }
        let body = Arc::get_mut(&mut self.0)?;
        align_body_in_place(body, width, align);
        Some(width.min(target.1))
    }

    /// Returns a body aligned for `target`, sharing this allocation when no
    /// line moves and cloning a fresh body when alignment shifts lines.
    pub fn aligned_at(&self, target: (f32, f32), align: TextAlign) -> Self {
        if self.0.keeps_aligned_at_indent(align) {
            return self.clone();
        }
        let width = self.0.width_between(target.0, target.1);
        if !self.0.lines_move(width, align) {
            return self.clone();
        }
        let mut aligned = (*self.0).clone();
        align_body_in_place(&mut aligned, width, align);
        Self(Arc::new(aligned))
    }

    /// Clones this body into a [`TextLayout`] with pre-verified exact `width`
    /// (`wrap == width` and no width overflow) and no heap allocation.
    #[inline]
    pub fn to_exact_layout(&self, width: f32) -> TextLayout {
        let (synthesizes, has_glyphs) = self.0.draw_flags();
        TextLayout {
            body: Arc::clone(&self.0),
            width,
            wrap: width,
            did_overflow_width: false,
            synthesizes,
            has_glyphs,
        }
    }

    /// Clones this body into a [`TextLayout`] laid out between `widths` with
    /// no heap allocation.
    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    pub fn to_layout(&self, (min_width, max_width): (f32, f32)) -> TextLayout {
        TextLayout::from_arc_and_widths(Arc::clone(&self.0), (min_width, max_width))
    }
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "compact body conversion in its own module"
)]
impl TextLayout {
    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    pub(crate) fn from_arc_and_widths(
        body: Arc<LayoutBody>,
        (min_width, max_width): (f32, f32),
    ) -> Self {
        let wrap = body.wrap_width(min_width, max_width);
        let width = body.width_at(wrap, min_width);
        let did_overflow_width = body.widest > width || width > max_width;
        let (synthesizes, has_glyphs) = body.draw_flags();
        Self {
            body,
            width,
            wrap,
            did_overflow_width,
            synthesizes,
            has_glyphs,
        }
    }

    /// Moves the underlying shared body out as a [`TextLayoutBody`] for
    /// compact storage or retirement.
    #[inline]
    pub fn into_body(self) -> TextLayoutBody {
        TextLayoutBody(self.body)
    }

    /// Moves the underlying shared body out alongside the wrap width it was
    /// laid out at.
    #[inline]
    pub fn into_body_with_wrap(self) -> (f32, TextLayoutBody) {
        (self.wrap, TextLayoutBody(self.body))
    }

    /// Wraps an owned [`TextLayoutBody`] so [`crate::TextLayouter::layout_into`]
    /// can reuse its allocation in place.
    #[inline]
    pub fn from_owned_body(body: TextLayoutBody) -> Self {
        Self {
            body: body.0,
            width: 0.0,
            wrap: 0.0,
            did_overflow_width: false,
            synthesizes: false,
            has_glyphs: false,
        }
    }
}

use std::sync::Arc;

use crate::{
    layout_body::LayoutBody,
    paragraph::TextAlign,
    synthesized_style::SynthesizedStyle,
    text_layout::{TextLayout, align_body_in_place},
};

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

impl TextLayoutBody {
    #[inline]
    pub(crate) fn body(&self) -> &LayoutBody {
        &self.0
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

    /// The height of all lines.
    #[inline]
    pub fn height(&self) -> f32 {
        self.0.height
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

    /// Whether the paragraph laid out between `current` breaks into the same
    /// lines between `target`.
    #[inline]
    pub fn holds(&self, current: (f32, f32), target: (f32, f32)) -> bool {
        let target_wrap = self.0.wrap_width(target.0, target.1);
        let current_wrap = self.0.wrap_width(current.0, current.1);
        self.0.holds_wrap(current_wrap, target_wrap)
    }

    /// Computes `(width, low, high)` in one pass for the max widths at which a
    /// paragraph laid out between `(min_width, max_width)` keeps its width and
    /// its lines.
    #[inline]
    pub fn kept_width_range(&self, (min_width, max_width): (f32, f32)) -> (f32, (f32, f32)) {
        let wrap = self.0.wrap_width(min_width, max_width);
        let width = self.0.width_at(wrap, min_width);
        let kept = self.0.max_widths_kept_at(min_width, wrap, width);
        (width, kept)
    }

    /// Aligns the lines from `current` to `target` in place when this body
    /// holds `target` and either no line moves or no other handle shares the
    /// body. Returns `false`, leaving the body unchanged, otherwise.
    pub fn try_align_in_place(
        &mut self,
        current: (f32, f32),
        target: (f32, f32),
        align: TextAlign,
    ) -> bool {
        let target_wrap = self.0.wrap_width(target.0, target.1);
        let current_wrap = self.0.wrap_width(current.0, current.1);
        if !self.0.holds_wrap(current_wrap, target_wrap) {
            return false;
        }
        let width = self.0.width_at(target_wrap, target.0);
        if !self.0.lines_move(width, align) {
            return true;
        }
        let Some(body) = Arc::get_mut(&mut self.0) else {
            return false;
        };
        align_body_in_place(body, width, align);
        true
    }

    /// Returns a body aligned for `target`, sharing this allocation when no
    /// line moves and cloning into `spare` (when unshared) or a fresh body
    /// when alignment shifts lines.
    pub fn aligned_at(&self, target: (f32, f32), align: TextAlign, spare: Option<Self>) -> Self {
        let width = self.0.width_between(target.0, target.1);
        if !self.0.lines_move(width, align) {
            return self.clone();
        }
        let mut aligned = (*self.0).clone();
        align_body_in_place(&mut aligned, width, align);
        if let Some(mut spare) = spare
            && let Some(slot) = Arc::get_mut(&mut spare.0)
        {
            *slot = aligned;
            return spare;
        }
        Self(Arc::new(aligned))
    }

    /// Clones this body into a [`TextLayout`] laid out between `widths` with
    /// no heap allocation.
    #[inline]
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
    #[cfg_attr(target_arch = "wasm32", inline(never))]
    pub(crate) fn from_arc_and_widths(
        body: Arc<LayoutBody>,
        (min_width, max_width): (f32, f32),
    ) -> Self {
        let wrap = body.wrap_width(min_width, max_width);
        let width = body.width_at(wrap, min_width);
        let did_overflow_width = body.widest > width || width > max_width;
        let synthesizes = body.synthesized() != SynthesizedStyle::default();
        let has_glyphs = body.glyphs.len() > 0;
        Self {
            body,
            width,
            wrap,
            did_overflow_width,
            synthesizes,
            has_glyphs,
        }
    }

    /// Packs `self` into a single-pointer [`TextLayoutBody`] when every
    /// width-dependent field can be reconstructed bit-for-bit from `widths`.
    /// Returns `Err(self)` unchanged otherwise.
    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    #[cfg_attr(target_arch = "wasm32", inline(never))]
    pub fn into_compact_body(
        self,
        (min_width, max_width): (f32, f32),
    ) -> Result<TextLayoutBody, Self> {
        let wrap = self.body.wrap_width(min_width, max_width);
        let width = self.body.width_at(wrap, min_width);
        let did_overflow_width = self.body.widest > width || width > max_width;
        if wrap.to_bits() == self.wrap.to_bits()
            && width.to_bits() == self.width.to_bits()
            && did_overflow_width == self.did_overflow_width
        {
            Ok(TextLayoutBody(self.body))
        } else {
            Err(self)
        }
    }

    /// Moves the underlying shared body out as a [`TextLayoutBody`] for
    /// retirement/reuse.
    #[inline]
    pub fn into_body(self) -> TextLayoutBody {
        TextLayoutBody(self.body)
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

use std::sync::Arc;

use crate::{
    layout_body::LayoutBody,
    paragraph::TextAlign,
    synthesized_style::SynthesizedStyle,
    text_layout::{TextLayout, next_id, update_glyph_reach},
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
        let count = self.0.lines.len();
        let first = self.0.line(0).baseline;
        let last = if count <= 1 {
            first
        } else {
            self.0.line(count - 1).baseline
        };
        (first, last)
    }

    /// Whether the paragraph laid out between `current` breaks into the same
    /// lines between `target`.
    #[inline]
    pub fn holds(&self, current: (f32, f32), target: (f32, f32)) -> bool {
        let wrap = self.0.wrap_width(target.0, target.1);
        match self.0.hold() {
            Some(hold) => hold.min <= wrap && wrap < hold.max,
            None => wrap.to_bits() == self.0.wrap_width(current.0, current.1).to_bits(),
        }
    }

    /// The max widths at which a paragraph laid out between `widths` keeps its
    /// width and its lines.
    #[inline]
    pub fn max_widths_kept(&self, (min_width, max_width): (f32, f32)) -> (f32, f32) {
        let body = &self.0;
        let wrap = body.wrap_width(min_width, max_width);
        let width = body.width_at(wrap, min_width);
        if !body.follows_max() {
            (f32::NEG_INFINITY, f32::INFINITY)
        } else if width >= body.content_width.max(min_width) {
            (width, f32::INFINITY)
        } else if let Some(hold) = body
            .hold()
            .filter(|_| body.line_width().max(min_width) <= wrap)
        {
            let low = hold.min.max(width);
            let high = hold.max.min(body.content_width).next_down();
            if low <= high {
                (low, high)
            } else {
                (wrap, wrap)
            }
        } else {
            (wrap, wrap)
        }
    }

    /// Aligns the lines from `current` to `target` in place when this body
    /// holds `target` and either no line moves or no other handle shares the
    /// body. Returns `false`, leaving the body unchanged, otherwise.
    #[inline]
    pub fn try_align_in_place(
        &mut self,
        current: (f32, f32),
        target: (f32, f32),
        align: TextAlign,
    ) -> bool {
        let wrap = self.0.wrap_width(target.0, target.1);
        let held = match self.0.hold() {
            Some(hold) => hold.min <= wrap && wrap < hold.max,
            None => wrap.to_bits() == self.0.wrap_width(current.0, current.1).to_bits(),
        };
        if !held {
            return false;
        }
        let width = self.0.width_at(wrap, target.0);
        if !self.0.lines_move(width, align) {
            return true;
        }
        let Some(body) = Arc::get_mut(&mut self.0) else {
            return false;
        };
        if body.align_lines(width, align) {
            let ink_reach = body.ink_reach();
            update_glyph_reach(body, ink_reach);
            body.id = next_id();
        }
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
        if aligned.align_lines(width, align) {
            let ink_reach = aligned.ink_reach();
            update_glyph_reach(&mut aligned, ink_reach);
            aligned.id = next_id();
        }
        if let Some(mut spare) = spare
            && let Some(slot) = Arc::get_mut(&mut spare.0)
        {
            *slot = aligned;
            return spare;
        }
        Self(Arc::new(aligned))
    }

    /// Reconstructs the [`TextLayout`] laid out between `widths` from this
    /// body with no heap allocation.
    #[inline]
    pub fn into_layout(self, (min_width, max_width): (f32, f32)) -> TextLayout {
        TextLayout::from_arc_and_widths(self.0, (min_width, max_width))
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
    #[inline]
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
    #[inline]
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

    /// Borrows this layout's shared body as a [`TextLayoutBody`] when its
    /// width-dependent fields match `widths` bit-for-bit.
    #[inline]
    pub fn as_compact_body(&self, (min_width, max_width): (f32, f32)) -> Option<TextLayoutBody> {
        let wrap = self.body.wrap_width(min_width, max_width);
        let width = self.body.width_at(wrap, min_width);
        let did_overflow_width = self.body.widest > width || width > max_width;
        (wrap.to_bits() == self.wrap.to_bits()
            && width.to_bits() == self.width.to_bits()
            && did_overflow_width == self.did_overflow_width)
            .then(|| TextLayoutBody(Arc::clone(&self.body)))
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

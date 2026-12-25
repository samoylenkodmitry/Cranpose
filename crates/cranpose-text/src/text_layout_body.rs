use std::sync::Arc;

use crate::{
    layout_body::LayoutBody,
    paragraph::TextAlign,
    synthesized_style::SynthesizedStyle,
    text_layout::{TextLayout, align_body_in_place},
};

/// Whether [`TextLayoutBody::try_measure_in_place`] may update the caller's
/// stored widths and realign lines in place for the new constraint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompactWidthUpdate {
    /// Update widths and realign in place when unshared or lines do not move.
    Allow,
    /// Only accept `target` when `current` already holds its lines and width.
    Keep,
}

/// Outcome of checking whether a compact [`TextLayoutBody`] can satisfy a new
/// measurement constraint without laying the text out anew.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CompactMeasure {
    /// Lines held and are now aligned for `target`; caller updates stored
    /// constraint widths. Carries the measured paragraph width.
    Aligned(f32),
    /// Lines and width already stand for `target` under `current`; caller
    /// keeps stored constraint widths. Carries the measured paragraph width.
    Kept(f32),
    /// Lines break differently or require mutating a shared body; caller must
    /// lay the text out anew.
    Missed,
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

impl TextLayoutBody {
    #[inline]
    pub(crate) fn body(&self) -> &LayoutBody {
        &self.0
    }

    /// Number of strong handles sharing these lines and glyphs.
    #[inline]
    pub fn strong_count(&self) -> usize {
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

    /// The height of all lines.
    #[inline]
    pub fn height(&self) -> f32 {
        self.0.height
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
    #[inline]
    pub fn holds_wrap(&self, current_wrap: f32, target: (f32, f32)) -> bool {
        let target_wrap = self.0.wrap_width(target.0, target.1);
        self.0.holds_wrap(current_wrap, target_wrap)
    }

    /// Whether a paragraph with an explicit hold range (`has_hold() == true`)
    /// breaks into the same lines between `target`.
    #[inline]
    pub fn holds_held(&self, target: (f32, f32)) -> bool {
        self.holds_wrap(f32::NAN, target)
    }

    /// Whether the paragraph laid out between `current` breaks into the same
    /// lines between `target`.
    #[inline]
    pub fn holds(&self, current: (f32, f32), target: (f32, f32)) -> bool {
        let current_wrap = self.0.wrap_width(current.0, current.1);
        self.holds_wrap(current_wrap, target)
    }

    /// Computes `(width, low, high)` in one pass for the max widths at which a
    /// paragraph laid out between `(min_width, max_width)` keeps its width and
    /// its lines.
    #[inline]
    pub fn kept_width_range(&self, (min_width, max_width): (f32, f32)) -> (f32, (f32, f32)) {
        let body = &self.0;
        if body.lines.is_single() && body.follows_max() && min_width < max_width {
            let width = body.content_width.max(min_width);
            if width <= max_width {
                return (width, (width, f32::INFINITY));
            }
        }
        self.kept_width_range_slow((min_width, max_width))
    }

    #[cold]
    #[inline(never)]
    fn kept_width_range_slow(&self, (min_width, max_width): (f32, f32)) -> (f32, (f32, f32)) {
        let wrap = self.0.wrap_width(min_width, max_width);
        let width = self.0.width_at(wrap, min_width);
        let kept = self.0.max_widths_kept_at(min_width, wrap, width);
        (width, kept)
    }

    /// Checks whether this body satisfies `target` under `current` without
    /// laying out anew, aligning in place when `update` is [`CompactWidthUpdate::Allow`].
    pub fn try_measure_in_place(
        &mut self,
        current: (f32, f32),
        target: (f32, f32),
        update: CompactWidthUpdate,
        align: TextAlign,
    ) -> CompactMeasure {
        let target_wrap = self.0.wrap_width(target.0, target.1);
        let current_wrap = self.0.wrap_width(current.0, current.1);
        if !self.0.holds_wrap(current_wrap, target_wrap) {
            return CompactMeasure::Missed;
        }
        if update == CompactWidthUpdate::Allow {
            let width = self.0.width_at(target_wrap, target.0);
            if !self.0.lines_move(width, align) {
                return CompactMeasure::Aligned(width.min(target.1));
            }
            if let Some(body) = Arc::get_mut(&mut self.0) {
                align_body_in_place(body, width, align);
                return CompactMeasure::Aligned(width.min(target.1));
            }
        }
        if target.0.to_bits() != current.0.to_bits() {
            return CompactMeasure::Missed;
        }
        let width = self.0.width_at(current_wrap, current.0);
        let (low, high) = self.0.max_widths_kept_at(current.0, current_wrap, width);
        let (low, high) = if current.1 < width {
            (current.1, current.1)
        } else {
            (low.max(width), high)
        };
        if low <= target.1 && target.1 <= high {
            CompactMeasure::Kept(width.min(current.1))
        } else {
            CompactMeasure::Missed
        }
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

    /// The synthesized bold or italic style requested by glyphs in this body.
    #[inline]
    pub fn synthesized_style(&self) -> SynthesizedStyle {
        let (synthesizes, _) = self.0.draw_flags();
        if synthesizes {
            self.0.synthesized()
        } else {
            SynthesizedStyle::default()
        }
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

    /// Updates `self` in place from `body` at `widths`, skipping `Arc`
    /// reference-count traffic when `self` already holds the same body.
    #[inline]
    pub fn assign_body(&mut self, body: &TextLayoutBody, (min_width, max_width): (f32, f32)) {
        if !Arc::ptr_eq(&self.body, &body.0) {
            self.body = Arc::clone(&body.0);
        }
        let wrap = body.0.wrap_width(min_width, max_width);
        let width = body.0.width_at(wrap, min_width);
        self.width = width;
        self.wrap = wrap;
        self.did_overflow_width = body.0.widest > width || width > max_width;
        (self.synthesizes, self.has_glyphs) = body.0.draw_flags();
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

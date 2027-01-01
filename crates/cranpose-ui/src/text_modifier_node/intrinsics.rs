use cranpose_foundation::Size;
use cranpose_ui_graphics::float::is_finite_positive;
use cranpose_ui_layout::{BoundRange, HeldIntrinsic, IntrinsicKind};

use super::{LayoutStamp, TextBounds, TextModifierNode, cache::StoreMode};

// The max width an intrinsic height is asked at; a width that is not positive
// and finite is no limit.
fn intrinsic_width(width: f32) -> f32 {
    if is_finite_positive(width) {
        width
    } else {
        f32::INFINITY
    }
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "intrinsic range lookup lives in its own submodule"
)]
impl TextModifierNode {
    // The widest word of the text: see `crate::text::measure::min_intrinsic_text_width`.
    pub(super) fn min_intrinsic_text_width(&self) -> f32 {
        let annotated = self.annotated_text();
        crate::text::measure::min_intrinsic_text_width(&annotated, &self.style)
    }

    pub(super) fn measure_text_content(&self, widths: (f32, f32)) -> Size {
        let (bounds, now) = (TextBounds::between(widths), LayoutStamp::now());
        self.with_cache_mut(|cache| {
            if let Some(size) = cache.size_in(bounds, now) {
                return size;
            }
            self.lay_out(
                None,
                cache,
                self.flags(),
                bounds,
                now,
                StoreMode::Unmeasured,
            )
            .size
        })
    }

    pub(super) fn intrinsic_height(&self, width: f32) -> f32 {
        self.pixel_size(self.measure_text_content((0.0, intrinsic_width(width))))
            .height
    }

    pub(super) fn intrinsic_size_range(&self, kind: IntrinsicKind) -> HeldIntrinsic {
        match kind {
            IntrinsicKind::MinWidth(_) => HeldIntrinsic::any(cranpose_ui_layout::ceil_to_grid(
                self.min_intrinsic_text_width(),
                self.density_px(),
            )),
            IntrinsicKind::MaxWidth(_) => HeldIntrinsic::any(
                self.pixel_size(self.measure_text_content((0.0, f32::INFINITY)))
                    .width,
            ),
            IntrinsicKind::MinHeight(width) | IntrinsicKind::MaxHeight(width) => {
                let iw = intrinsic_width(width);
                let bounds = TextBounds::between((0.0, iw));
                let now = LayoutStamp::now();
                let (size, kept) = self.with_cache_mut(|cache| {
                    if let Some((size, range)) = cache.find_kept(bounds, now) {
                        return (size, Some(range));
                    }
                    if let Some(size) = cache.size_in(bounds, now) {
                        return (size, None);
                    }
                    let measured = self.lay_out(
                        None,
                        cache,
                        self.flags(),
                        bounds,
                        now,
                        StoreMode::Unmeasured,
                    );
                    if let Some((size, range)) = cache.find_kept(bounds, now) {
                        return (size, Some(range));
                    }
                    (measured.size, None)
                });
                let height = self.pixel_size(size).height;
                // `intrinsic_width` maps non-positive widths to `INFINITY`; if
                // `kept` has a finite upper bound, clamp `low` strictly above
                // zero so a later `width <= 0.0` query cannot hit a wrapped height.
                let range = kept
                    .map(|range| {
                        if range.high.is_finite() && range.low <= 0.0 {
                            BoundRange {
                                low: f32::MIN_POSITIVE,
                                high: range.high,
                            }
                        } else {
                            range
                        }
                    })
                    .filter(|range| range.contains(width))
                    .unwrap_or_else(|| BoundRange::exactly(width));
                HeldIntrinsic {
                    size: height,
                    range,
                }
            }
        }
    }
}

use cranpose_ui_graphics::float::is_finite_positive;
use cranpose_ui_layout::IntrinsicSize;

use super::{
    DimensionConstraint, Modifier, Size, inspector_metadata,
    packed::{IntrinsicSpec, Packed, Plain, SizeSpec},
};
use crate::modifier_nodes::SizeElement;

impl Modifier {
    /// Declare the preferred size of the content to be exactly `size`.
    ///
    /// The incoming measurement constraints may override this value, forcing the content
    /// to be either smaller or larger.
    ///
    /// Matches Kotlin: `Modifier.size(size: Dp)`
    ///
    /// Example: `Modifier::empty().size(Size { width: 100.0, height: 200.0 })`
    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    pub fn size(self, size: Size) -> Self {
        let width = size.width;
        let height = size.height;
        if super::inspector_metadata_enabled() {
            return self.size_inspected(width, height);
        }
        self.push_raw_2(Packed::CODE_SIZE_EXACT, width.to_bits(), height.to_bits())
    }

    #[cold]
    #[inline(never)]
    fn size_inspected(self, width: f32, height: f32) -> Self {
        self.push_plain_with_metadata(
            &Plain::Size(SizeSpec::Exact(width, height)),
            inspector_metadata("size", move |info| {
                info.add_dimension("width", DimensionConstraint::Points(width));
                info.add_dimension("height", DimensionConstraint::Points(height));
            }),
        )
    }

    /// Declare the preferred size of the content to be exactly `width`dp by `height`dp.
    ///
    /// Convenience method for `size(Size { width, height })`.
    ///
    /// Example: `Modifier::empty().size_points(100.0, 200.0)`
    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    pub fn size_points(self, width: f32, height: f32) -> Self {
        self.size(Size { width, height })
    }

    /// Declare the preferred width of the content to be exactly `width`dp.
    ///
    /// The incoming measurement constraints may override this value, forcing the content
    /// to be either smaller or larger.
    ///
    /// Matches Kotlin: `Modifier.width(width: Dp)`
    ///
    /// Example: `Modifier::empty().width(100.0).height(200.0)`
    pub fn width(self, width: f32) -> Self {
        if super::inspector_metadata_enabled() {
            return self.push_plain_with_metadata(
                &Plain::Size(SizeSpec::Width(width)),
                inspector_metadata("width", move |info| {
                    info.add_dimension("width", DimensionConstraint::Points(width));
                }),
            );
        }
        self.push_raw_1(Packed::CODE_SIZE_WIDTH, width.to_bits())
    }

    /// Declare the preferred height of the content to be exactly `height`dp.
    ///
    /// The incoming measurement constraints may override this value, forcing the content
    /// to be either smaller or larger.
    ///
    /// Matches Kotlin: `Modifier.height(height: Dp)`
    ///
    /// Example: `Modifier::empty().width(100.0).height(200.0)`
    pub fn height(self, height: f32) -> Self {
        if super::inspector_metadata_enabled() {
            return self.push_plain_with_metadata(
                &Plain::Size(SizeSpec::Height(height)),
                inspector_metadata("height", move |info| {
                    info.add_dimension("height", DimensionConstraint::Points(height));
                }),
            );
        }
        self.push_raw_1(Packed::CODE_SIZE_HEIGHT, height.to_bits())
    }

    /// Declare the width of the content based on its intrinsic size.
    ///
    /// Matches Kotlin: `Modifier.width(IntrinsicSize)`
    pub fn width_intrinsic(self, intrinsic: IntrinsicSize) -> Self {
        self.push_plain_inspected(
            &Plain::Intrinsic(IntrinsicSpec::Width(intrinsic)),
            move || {
                inspector_metadata("widthIntrinsic", move |info| {
                    info.add_dimension("width", DimensionConstraint::Intrinsic(intrinsic));
                })
            },
        )
    }

    /// Declare the height of the content based on its intrinsic size.
    ///
    /// Matches Kotlin: `Modifier.height(IntrinsicSize)`
    pub fn height_intrinsic(self, intrinsic: IntrinsicSize) -> Self {
        self.push_plain_inspected(
            &Plain::Intrinsic(IntrinsicSpec::Height(intrinsic)),
            move || {
                inspector_metadata("heightIntrinsic", move |info| {
                    info.add_dimension("height", DimensionConstraint::Intrinsic(intrinsic));
                })
            },
        )
    }

    /// Declare the size of the content to be exactly `size`, ignoring incoming constraints.
    ///
    /// The incoming measurement constraints will not override this value. If the content
    /// chooses a size that does not satisfy the incoming constraints, the parent layout
    /// will be reported a size coerced in the constraints, and the content stands centered
    /// on that size. Put [`Modifier::wrap_content_size`] before it to align it otherwise.
    ///
    /// Matches Kotlin: `Modifier.requiredSize(size: Dp)`
    pub fn required_size(self, size: Size) -> Self {
        self.push_plain(&Plain::Size(SizeSpec::Full(SizeElement::with_constraints(
            Some(size.width),
            Some(size.width),
            Some(size.height),
            Some(size.height),
            false,
        ))))
    }

    /// Declare the width of the content to be exactly `width`, ignoring
    /// incoming constraints; the height follows them.
    /// Content that breaks them is centered, as with [`Modifier::required_size`].
    ///
    /// Matches Kotlin: `Modifier.requiredWidth(width: Dp)`
    pub fn required_width(self, width: f32) -> Self {
        self.push_plain(&Plain::Size(SizeSpec::Full(SizeElement::with_constraints(
            Some(width),
            Some(width),
            None,
            None,
            false,
        ))))
    }

    /// Declare the height of the content to be exactly `height`, ignoring
    /// incoming constraints; the width follows them.
    /// Content that breaks them is centered, as with [`Modifier::required_size`].
    ///
    /// Matches Kotlin: `Modifier.requiredHeight(height: Dp)`
    pub fn required_height(self, height: f32) -> Self {
        self.push_plain(&Plain::Size(SizeSpec::Full(SizeElement::with_constraints(
            None,
            None,
            Some(height),
            Some(height),
            false,
        ))))
    }

    /// Keep the width of the content between `min` and `max`, as far as the
    /// incoming constraints allow. `f32::INFINITY` leaves the upper side open.
    ///
    /// Matches Kotlin: `Modifier.widthIn(min: Dp, max: Dp)`
    ///
    /// Example: `Modifier::empty().width_in(48.0, f32::INFINITY)`
    pub fn width_in(self, min: f32, max: f32) -> Self {
        self.push_plain_inspected(
            &Plain::Size(SizeSpec::Full(SizeElement::with_constraints(
                bound(min),
                bound(max),
                None,
                None,
                true,
            ))),
            move || {
                inspector_metadata("widthIn", move |info| {
                    info.add_dimension("minWidth", DimensionConstraint::Points(min));
                })
            },
        )
    }

    /// Keep the height of the content between `min` and `max`, as far as the
    /// incoming constraints allow. `f32::INFINITY` leaves the upper side open.
    /// A text field or a chip that a finger has to find gets its 24 points
    /// this way without growing to the 48 of
    /// [`minimum_interactive_component_size`](Self::minimum_interactive_component_size).
    ///
    /// Matches Kotlin: `Modifier.heightIn(min: Dp, max: Dp)`
    ///
    /// Example: `Modifier::empty().height_in(24.0, f32::INFINITY)`
    pub fn height_in(self, min: f32, max: f32) -> Self {
        self.push_plain_inspected(
            &Plain::Size(SizeSpec::Full(SizeElement::with_constraints(
                None,
                None,
                bound(min),
                bound(max),
                true,
            ))),
            move || {
                inspector_metadata("heightIn", move |info| {
                    info.add_dimension("minHeight", DimensionConstraint::Points(min));
                })
            },
        )
    }

    /// Keep the size of the content between `min` and `max` on each side, as
    /// far as the incoming constraints allow. `f32::INFINITY` on a side of
    /// `max` leaves it open.
    ///
    /// Matches Kotlin: `Modifier.sizeIn(minWidth, minHeight, maxWidth, maxHeight)`
    ///
    /// Example: `Modifier::empty().size_in(Size::new(24.0, 24.0), Size::new(f32::INFINITY, 40.0))`
    pub fn size_in(self, min: Size, max: Size) -> Self {
        self.push_plain_inspected(
            &Plain::Size(SizeSpec::Full(SizeElement::with_constraints(
                bound(min.width),
                bound(max.width),
                bound(min.height),
                bound(max.height),
                true,
            ))),
            move || {
                inspector_metadata("sizeIn", move |info| {
                    info.add_dimension("minWidth", DimensionConstraint::Points(min.width));
                    info.add_dimension("minHeight", DimensionConstraint::Points(min.height));
                })
            },
        )
    }
}

/// A finite side of a size bound; an infinite or zero bound is no bound.
fn bound(value: f32) -> Option<f32> {
    is_finite_positive(value).then_some(value)
}

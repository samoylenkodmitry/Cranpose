use super::{
    DimensionConstraint, Modifier, inspector_metadata,
    packed::{FillAxis, Packed, Plain},
};

impl Modifier {
    /// Have the content fill the maximum available width.
    ///
    /// The `fraction` parameter allows filling only a portion of the available width (0.0 to 1.0).
    ///
    /// Matches Kotlin: `Modifier.fillMaxWidth(fraction: Float)`
    ///
    /// Example: `Modifier::empty().fill_max_width()`
    pub fn fill_max_width(self) -> Self {
        if !super::inspector_metadata_enabled() {
            return self.push_raw_0(Packed::CODE_FILL_WIDTH_FULL);
        }
        self.fill_max_width_fraction(1.0)
    }

    /// Fill a fraction of the maximum available width.
    ///
    /// Example: `Modifier::empty().fill_max_width_fraction(0.5)`
    pub fn fill_max_width_fraction(self, fraction: f32) -> Self {
        let clamped = fraction.clamp(0.0, 1.0);
        self.push_plain_inspected(&Plain::Fill(FillAxis::Width, clamped), move || {
            inspector_metadata("fillMaxWidth", move |info| {
                info.add_dimension("width", DimensionConstraint::Fraction(clamped));
            })
        })
    }

    /// Have the content fill the maximum available height.
    ///
    /// The `fraction` parameter allows filling only a portion of the available height (0.0 to 1.0).
    ///
    /// Matches Kotlin: `Modifier.fillMaxHeight(fraction: Float)`
    ///
    /// Example: `Modifier::empty().fill_max_height()`
    pub fn fill_max_height(self) -> Self {
        if !super::inspector_metadata_enabled() {
            return self.push_raw_0(Packed::CODE_FILL_HEIGHT_FULL);
        }
        self.fill_max_height_fraction(1.0)
    }

    /// Fill a fraction of the maximum available height.
    ///
    /// Example: `Modifier::empty().fill_max_height_fraction(0.5)`
    pub fn fill_max_height_fraction(self, fraction: f32) -> Self {
        let clamped = fraction.clamp(0.0, 1.0);
        self.push_plain_inspected(&Plain::Fill(FillAxis::Height, clamped), move || {
            inspector_metadata("fillMaxHeight", move |info| {
                info.add_dimension("height", DimensionConstraint::Fraction(clamped));
            })
        })
    }

    /// Have the content fill the maximum available size (both width and height).
    ///
    /// The `fraction` parameter allows filling only a portion of the available size (0.0 to 1.0).
    ///
    /// Matches Kotlin: `Modifier.fillMaxSize(fraction: Float)`
    ///
    /// Example: `Modifier::empty().fill_max_size()`
    pub fn fill_max_size(self) -> Self {
        if !super::inspector_metadata_enabled() {
            return self.push_raw_0(Packed::CODE_FILL_SIZE_FULL);
        }
        self.fill_max_size_fraction(1.0)
    }

    /// Fill a fraction of the maximum available size.
    ///
    /// Example: `Modifier::empty().fill_max_size_fraction(0.8)`
    pub fn fill_max_size_fraction(self, fraction: f32) -> Self {
        let clamped = fraction.clamp(0.0, 1.0);
        self.push_plain_inspected(&Plain::Fill(FillAxis::Size, clamped), move || {
            inspector_metadata("fillMaxSize", move |info| {
                info.add_dimension("width", DimensionConstraint::Fraction(clamped));
                info.add_dimension("height", DimensionConstraint::Fraction(clamped));
            })
        })
    }
}

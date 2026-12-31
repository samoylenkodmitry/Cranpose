use super::{
    Color, Modifier, RoundedCornerShape, inspector_metadata,
    packed::{CornerSpec, Packed, PackedColor, Plain},
};

impl Modifier {
    /// Set the background color.
    ///
    /// Example: `Modifier::empty().background(Color::rgb(1.0, 0.0, 0.0))`
    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    pub fn background(self, color: Color) -> Self {
        if !super::inspector_metadata_enabled()
            && let PackedColor::Srgb8(bytes) = PackedColor::from_color(color)
        {
            return self.push_raw_1(Packed::CODE_BACKGROUND_SRGB8, u32::from_le_bytes(bytes));
        }
        self.background_slow(color)
    }

    #[cold]
    #[inline(never)]
    fn background_slow(self, color: Color) -> Self {
        if super::inspector_metadata_enabled() {
            return self
                .push_plain_with_metadata(&Plain::Background(color), background_metadata(color));
        }
        self.push_plain(&Plain::Background(color))
    }

    /// Add rounded corners with uniform radius.
    ///
    /// Example: `Modifier::empty().rounded_corners(8.0)`
    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    pub fn rounded_corners(self, radius: f32) -> Self {
        self.push_raw_1(Packed::CODE_CORNER_UNIFORM, radius.to_bits())
    }

    /// Add rounded corners with a custom shape.
    ///
    /// Example: `Modifier::empty().rounded_corner_shape(shape)`
    pub fn rounded_corner_shape(self, shape: RoundedCornerShape) -> Self {
        self.push_plain(&Plain::Corner(CornerSpec::Shape(shape)))
    }
}

fn background_metadata(color: Color) -> super::InspectorMetadata {
    inspector_metadata("background", |info| {
        info.add_property("backgroundColor", format!("{color:?}"));
    })
}

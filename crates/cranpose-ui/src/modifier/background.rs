use super::{
    Color, Modifier, RoundedCornerShape, inspector_metadata,
    packed::{CornerSpec, Plain},
};

impl Modifier {
    /// Set the background color.
    ///
    /// Example: `Modifier::empty().background(Color::rgb(1.0, 0.0, 0.0))`
    pub fn background(self, color: Color) -> Self {
        self.push_plain_inspected(&Plain::Background(color), move || {
            background_metadata(color)
        })
    }

    /// Add rounded corners with uniform radius.
    ///
    /// Example: `Modifier::empty().rounded_corners(8.0)`
    pub fn rounded_corners(self, radius: f32) -> Self {
        self.push_plain(&Plain::Corner(CornerSpec::Uniform(radius)))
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

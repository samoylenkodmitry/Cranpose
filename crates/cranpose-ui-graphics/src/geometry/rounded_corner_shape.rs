/// The radius of each corner of a rounded rectangle, in logical pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CornerRadii {
    /// Radius of the top-left corner, in logical pixels.
    pub top_left: f32,
    /// Radius of the top-right corner, in logical pixels.
    pub top_right: f32,
    /// Radius of the bottom-right corner, in logical pixels.
    pub bottom_right: f32,
    /// Radius of the bottom-left corner, in logical pixels.
    pub bottom_left: f32,
}

impl CornerRadii {
    /// Returns the radii in clockwise order from the top left.
    pub const fn clockwise(self) -> [f32; 4] {
        [
            self.top_left,
            self.top_right,
            self.bottom_right,
            self.bottom_left,
        ]
    }

    /// Creates radii with the same value on all four corners.
    pub const fn uniform(radius: f32) -> Self {
        Self {
            top_left: radius,
            top_right: radius,
            bottom_right: radius,
            bottom_left: radius,
        }
    }
}

/// A rectangle shape with rounded corners. Compose's `RoundedCornerShape`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RoundedCornerShape {
    radii: CornerRadii,
}

impl RoundedCornerShape {
    /// Creates a shape with a separate radius for each corner, in logical pixels.
    pub const fn new(top_left: f32, top_right: f32, bottom_right: f32, bottom_left: f32) -> Self {
        Self {
            radii: CornerRadii {
                top_left,
                top_right,
                bottom_right,
                bottom_left,
            },
        }
    }

    /// Creates a shape with the same radius on all four corners.
    pub const fn uniform(radius: f32) -> Self {
        Self {
            radii: CornerRadii::uniform(radius),
        }
    }

    /// Creates a shape from a `CornerRadii` value.
    pub const fn with_radii(radii: CornerRadii) -> Self {
        Self { radii }
    }

    /// Returns the radii for a rectangle of `width` by `height`, with each radius limited to half
    /// the width and half the height so the corners fit.
    pub fn resolve(&self, width: f32, height: f32) -> CornerRadii {
        let mut resolved = self.radii;
        let max_width = (width / 2.0).max(0.0);
        let max_height = (height / 2.0).max(0.0);
        resolved.top_left = resolved.top_left.clamp(0.0, max_width).min(max_height);
        resolved.top_right = resolved.top_right.clamp(0.0, max_width).min(max_height);
        resolved.bottom_right = resolved.bottom_right.clamp(0.0, max_width).min(max_height);
        resolved.bottom_left = resolved.bottom_left.clamp(0.0, max_width).min(max_height);
        resolved
    }

    /// The radii as given, before any clamping to a size.
    pub const fn radii(&self) -> CornerRadii {
        self.radii
    }
}

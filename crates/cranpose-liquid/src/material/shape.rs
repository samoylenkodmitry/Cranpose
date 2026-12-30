use cranpose_ui_graphics::{
    GLASS_COVER_CORNERS_UNIFORM, LayerShape, RoundedCornerShape, RuntimeShader,
};

const CAPSULE_CLIP_RADIUS: f32 = 1.0e6;
const CAPSULE_SHADER_RADIUS: f32 = -1.0;

/// The shape of a glass element (also its clip and shadow shape).
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub enum LiquidShape {
    /// A pill: corner radius follows the smaller half-extent.
    #[default]
    Capsule,
    /// Rounded rectangle with the radius in dp.
    RoundedRect(f32),
    /// A rounded rectangle with independent corner radii in dp.
    Corners(RoundedCornerShape),
    /// A circle (capsule of a square node).
    Circle,
}

impl LiquidShape {
    /// The clip shape handed to the graphics layer.
    pub fn clip_shape(&self) -> RoundedCornerShape {
        match self {
            Self::Capsule | Self::Circle => RoundedCornerShape::uniform(CAPSULE_CLIP_RADIUS),
            Self::RoundedRect(radius) => RoundedCornerShape::uniform(*radius),
            Self::Corners(shape) => *shape,
        }
    }

    /// The layer shape (clip + shadow geometry).
    pub fn layer_shape(&self) -> LayerShape {
        LayerShape::Rounded(self.clip_shape())
    }

    pub(super) fn set_shader_corners(self, shader: &mut RuntimeShader, density: f32) {
        let radius = match self {
            Self::Capsule | Self::Circle => CAPSULE_SHADER_RADIUS,
            Self::RoundedRect(radius) => radius * density,
            Self::Corners(corners) => {
                let [tl, tr, br, bl] = corners.radii().clockwise().map(|r| r.max(0.0) * density);
                if tl.to_bits() != tr.to_bits()
                    || tr.to_bits() != br.to_bits()
                    || br.to_bits() != bl.to_bits()
                {
                    shader.set_float4(GLASS_COVER_CORNERS_UNIFORM, tl, tr, br, bl);
                }
                // The renderer bounds the flat interior with one conservative radius.
                tl.max(tr).max(br).max(bl)
            }
        };
        shader.set_float(6, radius);
    }

    pub(super) fn radius_dp(self) -> f32 {
        match self {
            Self::Capsule | Self::Circle => f32::MAX,
            Self::RoundedRect(radius) => radius,
            Self::Corners(shape) => shape.radii().clockwise().into_iter().fold(0.0, f32::max),
        }
    }
}

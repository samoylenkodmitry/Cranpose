#![deny(missing_docs)]
#![doc = include_str!("../README.md")]

pub mod appearance;
pub mod dynamics;
mod glass_contour_highlight;
mod glass_dynamics_match;
mod glass_edge;
mod glass_face_tone;
mod glass_lens;
pub mod glass_morph;
mod glass_padding;
mod glass_ripple;
mod glass_touch;
pub mod icons;
mod inverted_colors;
pub mod material;
pub mod motion;
mod palette;
pub mod theme;
mod thread_state;
mod touch_answer;
mod web_shaders;
pub mod widgets;

pub use appearance::{GlassTintAmount, InvalidGlassTintAmount};
pub use dynamics::{LiquidDynamics, LiquidPose, rememberLiquidDynamics};
pub use glass_lens::{GlassLean, GlassLens};
pub use glass_morph::{GlassDeformation, GlassMorph, GlassTail, GlassTailEdge};
pub use glass_ripple::{GlassRipple, GlassSlosh};
pub use glass_touch::GlassTouch;
pub use material::{
    Glass, GlassContourHighlight, GlassDynamics, GlassFaceResponse, GlassFaceTone, GlassKeyFill,
    GlassRefraction, GlassShadow, GlassSpectrum, GlassSpecularHighlight, GlassVariant,
    LiquidModifierExt, LiquidShape, glass_light_direction, set_glass_light_direction,
};
pub use motion::{LiquidMotion, liquid_press_scale};
pub use palette::LiquidPalette;
pub use theme::{
    LiquidColors, LiquidSegmentedStyle, LiquidTheme, LiquidThemeSpec, LiquidTypography,
    ProvideLiquidSegmentedStyle, SchemeMode, liquid_colors, liquid_glass_tint_amount,
    liquid_segmented_style, liquid_typography,
};
pub use widgets::*;

/// Everything an app needs to build Liquid UI.
pub mod prelude {
    pub use crate::{
        LiquidPalette,
        appearance::{GlassTintAmount, InvalidGlassTintAmount},
        dynamics::{LiquidDynamics, LiquidPose, rememberLiquidDynamics},
        glass_lens::{GlassLean, GlassLens},
        glass_morph::{GlassDeformation, GlassMorph, GlassTail, GlassTailEdge},
        glass_ripple::{GlassRipple, GlassSlosh},
        glass_touch::GlassTouch,
        icons,
        material::{
            Glass, GlassContourHighlight, GlassDynamics, GlassFaceResponse, GlassFaceTone,
            GlassKeyFill, GlassRefraction, GlassShadow, GlassSpectrum, GlassSpecularHighlight,
            GlassVariant, LiquidModifierExt, LiquidShape,
        },
        motion::{LiquidMotion, liquid_press_scale},
        theme::{
            LiquidColors, LiquidSegmentedStyle, LiquidTheme, LiquidThemeSpec, LiquidTypography,
            ProvideLiquidSegmentedStyle, SchemeMode, liquid_colors, liquid_glass_tint_amount,
            liquid_segmented_style, liquid_typography,
        },
        widgets::*,
    };
}

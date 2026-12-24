use cranpose_services::{AccessibilityOptions, SystemBarIcons, isSystemInDarkTheme};
use cranpose_ui_graphics::Color;

use crate::theme::{LiquidColors, SchemeMode};

// The blue of the controls of iOS 27.2 in its light and in its dark appearance.
pub(crate) const LIGHT_ACCENT: Color = Color::from_rgb_u8(0, 136, 255);
const DARK_ACCENT: Color = Color::from_rgb_u8(0, 145, 255);

// A system color of iOS 27.2 and what it is with more contrast.
type Contrast = (Color, Color);

const LIGHT_CONTRAST: [Contrast; 4] = [
    (LIGHT_ACCENT, Color::from_rgb_u8(30, 110, 244)),
    (
        Color::from_rgb_u8(255, 56, 60),
        Color::from_rgb_u8(233, 21, 45),
    ),
    (
        Color::from_rgb_u8(52, 199, 89),
        Color::from_rgb_u8(0, 137, 50),
    ),
    (
        Color::from_rgb_u8(255, 141, 40),
        Color::from_rgb_u8(197, 83, 0),
    ),
];
const DARK_CONTRAST: [Contrast; 4] = [
    (DARK_ACCENT, Color::from_rgb_u8(92, 184, 255)),
    (
        Color::from_rgb_u8(255, 66, 69),
        Color::from_rgb_u8(255, 97, 101),
    ),
    (
        Color::from_rgb_u8(48, 209, 88),
        Color::from_rgb_u8(74, 217, 104),
    ),
    (
        Color::from_rgb_u8(255, 146, 48),
        Color::from_rgb_u8(255, 160, 86),
    ),
];

// Gives the system colors of a palette more contrast. As on iOS, a color of the
// app's own stays.
pub(crate) fn strengthen(colors: &mut LiquidColors) {
    let pairs = if colors.is_dark {
        &DARK_CONTRAST
    } else {
        &LIGHT_CONTRAST
    };
    for color in [
        &mut colors.accent,
        &mut colors.toggle_on,
        &mut colors.destructive,
        &mut colors.success,
        &mut colors.warning,
    ] {
        if let Some(&(_, strong)) = pairs.iter().find(|(plain, _)| plain == color) {
            *color = strong;
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
#[expect(
    clippy::large_enum_variant,
    reason = "palettes are fixed values without heap allocation"
)]
/// The source of a [`crate::LiquidTheme`]'s semantic colors.
pub enum LiquidPalette {
    /// Generate system colors from an appearance mode and an accent.
    System {
        /// Whether to follow the system or use a fixed appearance.
        scheme: SchemeMode,
        /// The accent color of controls. `None` is the blue of iOS 27, which is
        /// lighter in the dark appearance.
        accent: Option<Color>,
    },
    /// Supply all semantic colors, including their light or dark appearance.
    ///
    /// Accessibility inversion complements RGB channels, preserves opacity and
    /// reverses `is_dark`. Increased contrast is applied after inversion.
    Custom(LiquidColors),
}

impl Default for LiquidPalette {
    fn default() -> Self {
        Self::System {
            scheme: SchemeMode::Auto,
            accent: None,
        }
    }
}

impl LiquidPalette {
    // The system bar icons to show over `colors`, the resolved colors of this
    // palette. A palette that follows the system leaves them to the system.
    pub(crate) fn system_bar_icons(&self, colors: &LiquidColors) -> SystemBarIcons {
        match self {
            Self::System {
                scheme: SchemeMode::Auto,
                ..
            } => SystemBarIcons::FollowSystem,
            _ if colors.is_dark => SystemBarIcons::Light,
            _ => SystemBarIcons::Dark,
        }
    }

    pub(crate) fn colors(self, options: AccessibilityOptions) -> LiquidColors {
        let colors = match self {
            Self::System { scheme, accent } => {
                let dark = match scheme {
                    SchemeMode::Auto => isSystemInDarkTheme(),
                    SchemeMode::Light => false,
                    SchemeMode::Dark => true,
                } != options.invert_colors;
                if dark {
                    LiquidColors::dark(accent.unwrap_or(DARK_ACCENT))
                } else {
                    LiquidColors::light(accent.unwrap_or(LIGHT_ACCENT))
                }
            }
            Self::Custom(colors) if options.invert_colors => crate::inverted_colors::invert(colors),
            Self::Custom(colors) => colors,
        };
        if options.increase_contrast {
            colors.with_more_contrast()
        } else {
            colors
        }
    }
}

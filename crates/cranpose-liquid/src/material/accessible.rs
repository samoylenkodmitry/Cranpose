// Glass for a person who asked the system for less transparency or for more
// contrast.

use cranpose_services::AccessibilityOptions;
use cranpose_ui_graphics::Color;

use super::ResolvedGlass;
use crate::theme::LiquidColors;

// How much of the opaque face lies over the glass at more contrast, measured on
// the buttons, cards and menus of iOS 27.2 over a checkerboard. In dark a small
// glass, whose backdrop is sharp, gets more of it than a card or a menu.
const LIGHT_COVER: f32 = 0.45;
const DARK_COVER: f32 = 0.6;
const DARK_SHARP_COVER: f32 = 0.84;

pub(super) fn accessible(
    glass: ResolvedGlass,
    colors: &LiquidColors,
    options: AccessibilityOptions,
) -> ResolvedGlass {
    // The lens over a held toggle or slider stays as it is, as on iOS.
    let is_lens = glass.rim_style > 0.0;
    if is_lens {
        glass
    } else if options.reduce_transparency {
        opaque(glass, colors)
    } else if options.increase_contrast {
        covered(glass, colors)
    } else {
        glass
    }
}

// The same glass as a flat surface: its tint over the surface color with no
// blur, no refraction and no spectrum, the shape and the shadow as they were.
fn opaque(glass: ResolvedGlass, colors: &LiquidColors) -> ResolvedGlass {
    ResolvedGlass {
        tint: over(glass.tint, colors.surface),
        tint_transmission: None,
        tint_amount: None,
        backdrop_blur: None,
        face_tone: None,
        contour_highlight: None,
        specular_highlight: None,
        adaptive_tone: false,
        blur_radius_dp: 0.0,
        saturation: 1.0,
        refraction_depth: 0.0,
        refraction_depth_dp: None,
        dispersion: 0.0,
        edge_spectrum: None,
        transmission_refraction: 0.0,
        meniscus_absorption: 0.0,
        rim_reflection: 0.0,
        adaptive_frost: 0.0,
        ..glass
    }
}

// Glass with part of its opaque face over it. Glass in a color of its own keeps
// it, since the palette gives that color its contrast.
fn covered(glass: ResolvedGlass, colors: &LiquidColors) -> ResolvedGlass {
    if glass.tint_transmission.is_some() {
        return glass;
    }
    let is_sharp = glass.blur_radius_dp <= 0.0 && glass.pane_image_blur_radius <= 0.0;
    let cover = match (colors.is_dark, is_sharp) {
        (false, _) => LIGHT_COVER,
        (true, false) => DARK_COVER,
        (true, true) => DARK_SHARP_COVER,
    };
    ResolvedGlass {
        tint: over(colors.surface.with_alpha(cover), glass.tint),
        ..glass
    }
}

// `top` laid over `under`, as one color.
fn over(top: Color, under: Color) -> Color {
    let kept = under.a() * (1.0 - top.a());
    let alpha = top.a() + kept;
    if alpha <= 0.0 {
        return Color::TRANSPARENT;
    }
    let mix = |top_channel: f32, under_channel: f32| {
        (top_channel * top.a() + under_channel * kept) / alpha
    };
    Color::rgba(
        mix(top.r(), under.r()),
        mix(top.g(), under.g()),
        mix(top.b(), under.b()),
        alpha,
    )
}

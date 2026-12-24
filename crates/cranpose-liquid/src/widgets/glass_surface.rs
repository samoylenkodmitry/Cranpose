use cranpose_macros::composable;
use cranpose_ui::{
    Modifier,
    widgets::{Box, BoxSpec},
};
use cranpose_ui_graphics::Color;
use cranpose_ui_layout::Alignment;

use crate::{
    appearance::GlassTintAmount,
    material::{
        Glass, GlassContourHighlight, GlassDynamics, GlassFaceResponse, GlassFaceTone,
        GlassKeyFill, GlassRefraction, GlassShadow, GlassSpecularHighlight, LiquidModifierExt,
        LiquidShape, foreground_is_dark,
    },
    theme::LiquidColors,
};

pub(crate) fn surface_material(foreground: Color) -> Glass {
    Glass::regular()
        .face_lighting(false)
        .key_fill(GlassKeyFill {
            height_dp: 1.0,
            curvature: 0.7,
            angle_radians: std::f32::consts::FRAC_PI_4,
            saturation: 1.5,
            luma_gain: 0.1,
            offset: 0.9,
            scale_with_surface: false,
        })
        .face_response(GlassFaceResponse {
            gain: 0.97,
            start_dp: 1.0 / 3.0,
            end_dp: 2.0 / 3.0,
            illumination: 0.0,
        })
        .tint(Color::TRANSPARENT)
        .blur_radius(6.0)
        .surface_refraction(31.0)
        .refraction_depth_dp(15.5)
        .transmission_refraction(1.0)
        .saturation(1.0)
        .lift(0.0)
        .contrast(1.0)
        .highlight(1.0)
        .adaptive_frost(foreground, 0.0)
        .adaptive_tone(foreground)
        .shadow_style(GlassShadow::new(
            Color::BLACK.with_alpha(0.162),
            32.0,
            8.0,
            1.5,
        ))
}

// A pane that hides `percent` of its sharp share at the default tint amount and
// follows the amount of the theme.
fn themed_pane(mut glass: Glass, percent: f32) -> Glass {
    glass.tint_amount = GlassTintAmount::from_percent(percent).ok();
    glass.follows_tint = true;
    glass
}

// The glass of a menu with corners of `radius`, fitted to the pull-down menu
// and the context menu of iOS 27, over the bare screen and the dimmed one, and
// to the tint of the lifted tile below the context menu's top edge.
pub(crate) fn menu_material(foreground: Color, radius: f32) -> Glass {
    let dark = !foreground_is_dark(foreground);
    let tone = GlassFaceTone {
        black: if dark { 0.126 } else { 0.512 },
        white: if dark { 1.034 } else { 1.156 },
        saturation: if dark { 1.228 } else { 1.111 },
        max_luminance: if dark { 0.486 } else { 0.840 },
    };
    let panel = panel_material(foreground, radius, tone, if dark { 0.63 } else { 0.47 });
    themed_pane(panel, 60.0).pane_blur_radius(72.0)
}

// The glass of an alert and of a popover: a menu's with a wider shadow, which
// leaves 0.2 levels to native's on a white screen.
pub(crate) fn dialog_material(foreground: Color, radius: f32) -> Glass {
    menu_material(foreground, radius).shadow_style(GlassShadow::new(
        Color::BLACK.with_alpha(0.287),
        86.0,
        8.0,
        -50.0,
    ))
}

// The glass of a floating sheet with corners of `radius`, fitted to the medium
// sheet of iOS 27 over the dimmed screen.
pub(crate) fn sheet_material(foreground: Color, radius: f32) -> Glass {
    let dark = !foreground_is_dark(foreground);
    let tone = GlassFaceTone {
        black: if dark { 0.125 } else { 0.531 },
        white: if dark { 0.910 } else { 0.998 },
        saturation: if dark { 1.18 } else { 1.02 },
        max_luminance: 1.0,
    };
    panel_material(foreground, radius, tone, if dark { 0.75 } else { 0.64 })
}

// A panel over the screen. The pane mixes the backdrop blurred by a sigma of
// 6 points with one blurred by a wide sigma, 28 points in a sheet and 36 in a
// menu. Its lens moves the backdrop by up to 60 points within 19 of the edge, as
// measured on the stripes under native's menu, card and sheet. A black line of
// the opacity `outline` stands around it, faint at the top and the bottom, where
// a light lies inside the edge.
fn panel_material(foreground: Color, radius: f32, tone: GlassFaceTone, outline: f32) -> Glass {
    let dark = !foreground_is_dark(foreground);
    let mut glass = themed_pane(surface_material(foreground), 50.0)
        .surface_refraction(60.0)
        .refraction_depth_dp(19.0)
        .pane_blur_radius(56.0)
        .pane_image_blur_radius(12.0)
        .highlight(0.0)
        .face_tone(tone)
        .shape(LiquidShape::RoundedRect(radius))
        .shadow_style(GlassShadow::new(
            Color::BLACK.with_alpha(if dark { 0.16 } else { 0.11 }),
            26.0,
            8.0,
            0.0,
        ))
        .no_clip();
    glass.face_response = None;
    glass.contour_highlight = Some(edge_line(foreground, outline));
    glass.specular_highlight = Some(edge_light(11.3));
    glass
}

// The glass of a card with corners of `radius`, fitted to `glassEffect` in a
// rounded rectangle on iOS 27.2 over flat colors and a checkerboard. The line
// around native's lies outside the edge. This one lies inside, so that the
// glass of a card in a list stays within its frame.
pub(crate) fn card_surface_material(foreground: Color, radius: f32) -> Glass {
    let dark = !foreground_is_dark(foreground);
    let tone = GlassFaceTone {
        black: if dark { 0.1255 } else { 0.533 },
        white: if dark { 1.028 } else { 1.11 },
        saturation: 0.97,
        max_luminance: if dark { 0.45 } else { 0.886 },
    };
    let mut glass = panel_material(foreground, radius, tone, if dark { 0.75 } else { 0.53 })
        .pane_blur_radius(40.0)
        .pane_image_blur_radius(14.0)
        .shadow_style(GlassShadow::new(
            Color::BLACK.with_alpha(0.12),
            32.0,
            8.0,
            0.0,
        ));
    glass.clip = true;
    if let Some(line) = &mut glass.contour_highlight {
        line.offset_dp = 0.0;
    }
    glass
}

// The line outside the edge of a glass on iOS 27.2. It is black and has its full
// opacity `amount` at the sides. Toward the top and the bottom it fades out in
// dark and to a third in light.
fn edge_line(foreground: Color, amount: f32) -> GlassContourHighlight {
    let dark = !foreground_is_dark(foreground);
    GlassContourHighlight {
        height_dp: 0.5,
        offset_dp: -0.5,
        amount,
        light_share: if dark { 1.0 } else { 0.69 },
        color_bias: -1.0,
        angle_radians: 0.0,
        spread_radians: 70.0_f32.to_radians(),
    }
}

// The light inside the edge of a glass on iOS 27.2, as fitted over flat colors.
// Its soft part ends `diffuse_height_dp` from the edge.
fn edge_light(diffuse_height_dp: f32) -> GlassSpecularHighlight {
    GlassSpecularHighlight {
        height_dp: 1.25,
        angle_radians: std::f32::consts::FRAC_PI_2,
        spread_radians: std::f32::consts::FRAC_PI_2,
        curvature: 2.6,
        diffuse_amount: 0.262,
        diffuse_height_dp,
        diffuse_spread_radians: 44.0_f32.to_radians(),
        saturation: 1.32,
        luma_gain: 0.84,
        color_bias: 0.268,
    }
}

// The glass of a button, a toolbar or a field of `height`, fitted to iOS 27.2
// over flat colors.
pub(crate) fn floating_material(foreground: Color, height: f32) -> Glass {
    let dark = !foreground_is_dark(foreground);
    let mut glass = themed_pane(control_material(foreground), 50.0)
        .pane_blur_radius(32.0)
        .refraction_depth_dp(16.0)
        .face_tone(GlassFaceTone {
            black: if dark { 0.1255 } else { 0.519 },
            white: if dark { 1.1135 } else { 1.02 },
            saturation: if dark { 1.1 } else { 0.94 },
            max_luminance: if dark { 0.61 } else { 0.971 },
        })
        .shadow_style(GlassShadow::new(
            Color::BLACK.with_alpha(0.012),
            5.333_333_5,
            8.0,
            0.0,
        ));
    glass.refraction = GlassRefraction::LayeredSurface {
        reach_dp: 0.0,
        return_reach_dp: height * 0.5,
        return_depth_dp: height * 0.25,
    };
    let line = if dark { 0.59 } else { 0.35 };
    glass.contour_highlight = Some(edge_line(foreground, line));
    glass.specular_highlight = Some(edge_light(16.0));
    glass
}

// The glass of a prominent button. In dark iOS keeps the accent at full strength.
// In light a solid line in a darker shade of the accent stands around it.
pub(crate) fn prominent_material(colors: &LiquidColors, height: f32) -> Glass {
    let glass = floating_material(colors.label, height);
    if colors.is_dark {
        return glass.transmission_tint(colors.accent, 1.0);
    }
    let mut glass = glass.transmission_tint(colors.accent, 0.6);
    glass.contour_highlight = Some(GlassContourHighlight {
        light_share: 0.0,
        color_bias: -0.22,
        // A light this wide falls on the whole edge.
        spread_radians: 64.0,
        ..edge_line(colors.label, 1.0)
    });
    glass
}

// Shows a glass with the band `line` on its way from the look of the `plain` one,
// from which it differs in its tint and its band alone.
pub(super) fn crossfade(
    dynamics: &mut GlassDynamics,
    plain: &Glass,
    line: Option<GlassContourHighlight>,
    progress: f32,
) {
    let progress = progress.clamp(0.0, 1.0);
    dynamics.tint_crossfade = Some((plain.tint.unwrap_or(Color::TRANSPARENT), progress));
    dynamics.contour_highlight = plain
        .contour_highlight
        .zip(line)
        .map(|(from, to)| from.toward(to, progress));
}

pub(crate) fn floating_dynamics(
    size: cranpose_ui_graphics::Size,
    expansion: f32,
    press: f32,
    center: (f32, f32),
) -> GlassDynamics {
    let height = size.height;
    let lift = if size.width > 0.0 {
        1.0 + 16.0 * expansion / size.width
    } else {
        1.0
    };
    GlassDynamics {
        morph: Some(crate::GlassMorph {
            node_size: (size.width, size.height),
            primary: (
                size.width * 0.5,
                size.height * 0.5,
                size.width,
                size.height,
                -1.0,
            ),
            ..Default::default()
        }),
        contact_lighting: true,
        touch: Some((center.0, center.1, press.clamp(0.0, 1.0))),
        touch_radius_dp: Some(height * 0.75),
        refraction: Some(GlassRefraction::LayeredSurface {
            reach_dp: 0.0,
            return_reach_dp: height * 0.5 / lift,
            return_depth_dp: height * 0.25 / lift,
        }),
        ring_shadow: Some((
            GlassShadow::new(Color::BLACK.with_alpha(0.06), 5.0, 8.0, 0.0),
            4.0,
        )),
        ..Default::default()
    }
}

fn control_material(foreground: Color) -> Glass {
    let mut glass = surface_material(foreground)
        .key_fill(GlassKeyFill {
            height_dp: 0.533_333_36,
            curvature: 1.0,
            angle_radians: std::f32::consts::FRAC_PI_2,
            saturation: 1.0,
            luma_gain: 1.0,
            offset: -0.3,
            scale_with_surface: false,
        })
        .highlight(0.4)
        .blur_radius(0.0);
    glass.face_response = None;
    glass
}

/// A container rendered on the Liquid Glass material: its backdrop is
/// refracted/blurred behind `content`, clipped to `glass.shape`. `modifier`
/// applies to the whole surface, glass included, as a Compose modifier does:
/// its offset moves the glass and its padding is space around it.
///
/// ```ignore
/// GlassSurface(Modifier::empty().fill_max_width(), Glass::regular(), || {
///     Text("On glass", Modifier::empty().padding(12.0), body_style);
/// });
/// ```
#[composable]
pub fn GlassSurface(modifier: Modifier, glass: Glass, content: impl FnMut() + 'static) {
    let modifier = modifier.glass_effect(glass);
    Box(
        modifier,
        BoxSpec::default().content_alignment(Alignment::CENTER),
        content,
    );
}

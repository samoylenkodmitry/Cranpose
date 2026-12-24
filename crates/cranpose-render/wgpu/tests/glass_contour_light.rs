// The band and the light on the rim of a glass: brightest where the surface
// faces one of two opposed lights, gone past their angular extent.

use cranpose_app_shell::AppShell;
use cranpose_core::location_key;
use cranpose_liquid::{
    Glass, GlassContourHighlight, GlassSpecularHighlight, LiquidModifierExt, LiquidShape,
    LiquidTheme, LiquidThemeSpec, SchemeMode,
};
use support::page::*;

use crate::support;

const SIDE: u32 = 400;
const RADIUS: f32 = 150.0;
const RIM: f32 = 20.0;
const VERTICAL: f32 = std::f32::consts::FRAC_PI_2;

fn plain_glass() -> Glass {
    Glass::regular().shape(LiquidShape::Circle).shadow(false)
}

fn band(spread_radians: f32) -> GlassContourHighlight {
    GlassContourHighlight {
        height_dp: RIM,
        offset_dp: 0.0,
        amount: 1.0,
        light_share: 0.0,
        color_bias: 0.0,
        angle_radians: VERTICAL,
        spread_radians,
    }
}

#[composable]
fn RimPage(glass: Glass) {
    LiquidTheme(LiquidThemeSpec::system(SchemeMode::Light), move || {
        let glass = glass.clone();
        FramePage(SIDE, SIDE, Color::WHITE, move || {
            let inset = SIDE as f32 / 2.0 - RADIUS;
            Box(
                rect_modifier([inset, inset, 2.0 * RADIUS, 2.0 * RADIUS])
                    .glass_effect(glass.clone()),
                BoxSpec::default(),
                || {},
            );
        });
    });
}

fn frame(glass: Glass) -> Option<Vec<u8>> {
    let (_lock, renderer) = match support::headless_renderer_parts() {
        Ok(parts) => parts,
        Err(err) => {
            eprintln!("skipping (headless WGPU init failed): {err}");
            return None;
        }
    };
    let root_key = location_key(file!(), line!(), column!());
    let mut shell = AppShell::new(renderer, root_key, move || RimPage(glass.clone()));
    shell.set_viewport(SIDE as f32, SIDE as f32);
    shell.set_buffer_size(SIDE, SIDE);
    shell.update();
    let frame = shell.renderer().capture_frame(SIDE, SIDE).expect("capture");
    Some(frame.pixels)
}

struct RimPixel {
    index: usize,
    /// Radians off the upper light.
    angle: f32,
    /// Distance from the edge, inward.
    inset: f32,
}

impl RimPixel {
    fn light(&self, spread: f32) -> f32 {
        ((self.angle / spread).min(1.0) * std::f32::consts::FRAC_PI_2).cos()
    }

    fn red(&self, pixels: &[u8]) -> f32 {
        f32::from(pixels[4 * self.index])
    }
}

fn upper_right_rim() -> impl Iterator<Item = RimPixel> {
    let (side, middle) = (SIDE as usize, SIDE as f32 / 2.0);
    (0..side * side).filter_map(move |index| {
        let right = (index % side) as f32 + 0.5 - middle;
        let up = middle - (index / side) as f32 - 0.5;
        let inset = RADIUS - right.hypot(up);
        (right >= 0.0 && up >= 0.0 && inset > 1.0 && inset < RIM - 1.0).then(|| RimPixel {
            index,
            angle: right.atan2(up),
            inset,
        })
    })
}

#[test]
fn the_light_of_a_rim_falls_with_the_cosine_of_the_angle_to_it() {
    for spread_degrees in [52.0f32, 80.0, 90.0, 150.0] {
        let spread = spread_degrees.to_radians();
        let mut glass = plain_glass();
        glass.contour_highlight = Some(band(spread));
        let Some(pixels) = frame(glass) else { return };
        let mut checked = 0;
        for pixel in upper_right_rim().filter(|pixel| (pixel.inset - RIM / 2.0).abs() < 0.5) {
            let expected = 255.0 * (0.5 + 0.5 * pixel.light(spread));
            let red = pixel.red(&pixels);
            assert!(
                (red - expected).abs() <= 3.0,
                "{} degrees off a light {spread_degrees} degrees wide: {red} instead of {expected}",
                pixel.angle.to_degrees(),
            );
            checked += 1;
        }
        assert!(checked > 60, "{checked} pixels of the rim were checked");
    }
}

#[test]
fn a_band_that_follows_its_light_leaves_the_edge_between_the_lights_bare() {
    let spread = 70.0f32.to_radians();
    let Some(bare) = frame(plain_glass()) else {
        return;
    };
    for light_share in [1.0f32, 0.6] {
        let mut glass = plain_glass();
        glass.contour_highlight = Some(GlassContourHighlight {
            light_share,
            color_bias: -1.0,
            ..band(spread)
        });
        let Some(pixels) = frame(glass) else { return };
        for pixel in upper_right_rim().filter(|pixel| (pixel.inset - RIM / 2.0).abs() < 0.5) {
            let cover = 1.0 - light_share + light_share * pixel.light(spread);
            let expected = pixel.red(&bare) * (1.0 - cover);
            let red = pixel.red(&pixels);
            assert!(
                (red - expected).abs() <= 3.0,
                "{} degrees off the light at a share of {light_share}: {red} instead of {expected}",
                pixel.angle.to_degrees(),
            );
        }
    }
}

#[test]
fn a_band_on_tinted_glass_reflects_the_tint_all_around() {
    let tint = Color::rgb(0.2, 0.5, 0.9);
    let mut glass = plain_glass().transmission_tint(tint, 1.0);
    glass.contour_highlight = Some(GlassContourHighlight {
        color_bias: -0.5,
        ..band(64.0)
    });
    let Some(pixels) = frame(glass) else { return };
    for pixel in upper_right_rim() {
        let shown = &pixels[4 * pixel.index..4 * pixel.index + 3];
        for (level, channel) in shown.iter().zip([tint.r(), tint.g(), tint.b()]) {
            let expected = 255.0 * 0.5 * channel;
            assert!(
                (f32::from(*level) - expected).abs() <= 2.0,
                "{} dp inside: {shown:?} for the tint {tint:?}",
                pixel.inset
            );
        }
    }
}

#[test]
fn the_reflection_at_an_edge_falls_in_a_line_to_its_height() {
    let Some(bare) = frame(plain_glass()) else {
        return;
    };
    let mut glass = plain_glass();
    // A reflection without a color of its own darkens the face by its opacity.
    glass.specular_highlight = Some(GlassSpecularHighlight {
        height_dp: RIM,
        angle_radians: VERTICAL,
        spread_radians: VERTICAL,
        curvature: 1.0,
        diffuse_amount: 0.0,
        diffuse_height_dp: 1.0,
        diffuse_spread_radians: 1.0,
        saturation: 0.0,
        luma_gain: 0.0,
        color_bias: 0.0,
    });
    let Some(pixels) = frame(glass) else { return };
    for pixel in upper_right_rim() {
        let opacity = (1.0 - pixel.inset / RIM) * pixel.light(VERTICAL);
        let expected = pixel.red(&bare) * (1.0 - opacity);
        let red = pixel.red(&pixels);
        assert!(
            (red - expected).abs() <= 3.0,
            "{} dp inside, {} degrees off the light: {red} instead of {expected}",
            pixel.inset,
            pixel.angle.to_degrees(),
        );
    }
}

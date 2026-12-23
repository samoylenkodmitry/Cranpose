// The light on the rim of a glass: brightest where the surface faces one of
// two opposed lights, gone past their angular extent.

use cranpose_app_shell::AppShell;
use cranpose_core::location_key;
use cranpose_liquid::{
    Glass, GlassContourHighlight, LiquidModifierExt, LiquidShape, LiquidTheme, LiquidThemeSpec,
    SchemeMode,
};
use support::page::*;

use crate::support;

const SIDE: u32 = 400;
const RADIUS: f32 = 150.0;
const RIM: f32 = 20.0;

fn rim_glass(spread_radians: f32) -> Glass {
    let mut glass = Glass::regular().shape(LiquidShape::Circle).shadow(false);
    glass.contour_highlight = Some(GlassContourHighlight {
        height_dp: RIM,
        offset_dp: 0.0,
        amount: 1.0,
        color_bias: 0.0,
        angle_radians: std::f32::consts::FRAC_PI_2,
        spread_radians,
    });
    glass
}

#[composable]
fn RimPage(spread_radians: f32) {
    LiquidTheme(LiquidThemeSpec::system(SchemeMode::Light), move || {
        FramePage(SIDE, SIDE, Color::WHITE, move || {
            let inset = SIDE as f32 / 2.0 - RADIUS;
            Box(
                rect_modifier([inset, inset, 2.0 * RADIUS, 2.0 * RADIUS])
                    .glass_effect(rim_glass(spread_radians)),
                BoxSpec::default(),
                || {},
            );
        });
    });
}

#[test]
fn the_light_of_a_rim_falls_with_the_cosine_of_the_angle_to_it() {
    for spread_degrees in [52.0f32, 80.0, 90.0, 150.0] {
        let (_lock, renderer) = match support::headless_renderer_parts() {
            Ok(parts) => parts,
            Err(err) => {
                eprintln!("skipping (headless WGPU init failed): {err}");
                return;
            }
        };
        let root_key = location_key(file!(), line!(), column!());
        let spread = spread_degrees.to_radians();
        let mut shell = AppShell::new(renderer, root_key, move || RimPage(spread));
        shell.set_viewport(SIDE as f32, SIDE as f32);
        shell.set_buffer_size(SIDE, SIDE);
        shell.update();
        let frame = shell.renderer().capture_frame(SIDE, SIDE).expect("capture");
        for degrees in (0..=90).step_by(5) {
            let angle = (degrees as f32).to_radians();
            let reach = RADIUS - RIM / 2.0;
            let x = SIDE as f32 / 2.0 + reach * angle.sin();
            let y = SIDE as f32 / 2.0 - reach * angle.cos();
            let pixel = frame.pixels[(y as usize * SIDE as usize + x as usize) * 4];
            let light = ((angle / spread).min(1.0) * std::f32::consts::FRAC_PI_2).cos();
            let expected = 255.0 * (0.5 + 0.5 * light);
            assert!(
                (f32::from(pixel) - expected).abs() <= 3.0,
                "{degrees} degrees off a light {spread_degrees} degrees wide: \
                 {pixel} instead of {expected}"
            );
        }
    }
}

// Non-8-bit background colors (fractional alpha, mid-lerp channels) keep
// their exact f32 values through `Modifier::background` and paint the same
// pixels as drawing the color directly through `draw_behind`.

use cranpose_ui_graphics::Brush;
use support::page::*;

use crate::support;

const FRAME: u32 = 160;

const COLORS: [Color; 4] = [
    Color::from_rgba_u8(28, 120, 210, 200),
    Color::rgba(0.2, 0.4, 0.8, 0.37),
    Color::rgba(
        (10.0 + 0.55 * (33.0 - 10.0)) / 255.0,
        22.5 / 255.0,
        (200.0 + 0.37 * (40.0 - 200.0)) / 255.0,
        0.55,
    ),
    Color::rgba(0.73, 0.19, 0.41, 0.37),
];

#[composable]
fn BackgroundSwatches(use_modifier_background: bool) {
    FramePage(FRAME, FRAME, Color::from_rgb_u8(240, 210, 140), move || {
        for (index, &color) in COLORS.iter().enumerate() {
            let col = (index % 2) as f32;
            let row = (index / 2) as f32;
            let rect = [12.0 + col * 72.0, 12.0 + row * 72.0, 64.0, 64.0];
            let base = rect_modifier(rect);
            let modifier = if use_modifier_background {
                base.background(color).rounded_corners(6.0)
            } else {
                base.rounded_corners(6.0).draw_behind(move |scope| {
                    scope.draw_round_rect(
                        Brush::solid(color),
                        cranpose_ui_graphics::CornerRadii::uniform(6.0),
                    );
                })
            };
            Box(modifier, BoxSpec::default(), || {});
        }
    });
}

#[composable]
fn SwatchesViaBackground() {
    BackgroundSwatches(true);
}

#[composable]
fn SwatchesViaDrawBehind() {
    BackgroundSwatches(false);
}

#[test]
fn non_srgb8_background_colors_draw_identical_pixels_to_direct_draw() {
    let Some((via_bg, _)) = support::warm_app_frame(SwatchesViaBackground, FRAME, FRAME) else {
        return;
    };
    let Some((via_draw, _)) = support::warm_app_frame(SwatchesViaDrawBehind, FRAME, FRAME) else {
        return;
    };
    let differing = support::differing_pixels(FRAME, &via_bg.pixels, &via_draw.pixels);
    assert!(
        differing.is_empty(),
        "background colors changed pixels: {}",
        support::describe_differing(&differing)
    );
}

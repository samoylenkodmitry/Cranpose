// The tail of a gradient blur is a Gaussian of its own radius along both axes,
// and the blurred levels hold it by the shares that the effect names.

use cranpose_app_shell::AppShell;
use cranpose_core::location_key;
use cranpose_ui::{
    Color, Modifier,
    widgets::{Box, BoxSpec},
};
use cranpose_ui_graphics::{
    GradientBlurDirection, GradientBlurLevels, GradientBlurProfile, GradientBlurTail, Rect,
    gradient_blur_effect,
};

use crate::support;

const SIZE: u32 = 800;
const RADIUS: f32 = 16.0;
const TAIL_RADIUS: f32 = 168.0;

// A black page whose `white` part is white, under an effect that covers all of
// it: the content blurred by `RADIUS` and the tail in its place by `share`.
fn frosted(white: Rect, share: f32, lighten: f32) -> Vec<u8> {
    let (_lock, renderer) = support::headless_renderer_parts().expect("headless renderer");
    let profile = GradientBlurProfile {
        ramp_start: 0.0,
        ramp_end: 1.0,
        levels: GradientBlurLevels::SharpAndWide {
            tail: Some(GradientBlurTail {
                radius_scale: TAIL_RADIUS / RADIUS,
                share,
                lighten,
            }),
        },
    };
    let mut shell = AppShell::new(
        renderer,
        location_key(file!(), line!(), column!()),
        move || {
            let page = Modifier::empty().fill_max_size().background(Color::BLACK);
            Box(page, BoxSpec::new(), move || {
                let part = Modifier::empty()
                    .offset(white.x, white.y)
                    .width(white.width)
                    .height(white.height)
                    .background(Color::WHITE);
                Box(part, BoxSpec::new(), || {});
                let effect = gradient_blur_effect(
                    RADIUS,
                    RADIUS,
                    GradientBlurDirection::TopToBottom,
                    profile,
                );
                let cover = Modifier::empty().fill_max_size().backdrop_effect(effect);
                Box(cover, BoxSpec::new(), || {});
            });
        },
    );
    shell.set_viewport(SIZE as f32, SIZE as f32);
    shell.set_buffer_size(SIZE, SIZE);
    shell.update();
    shell
        .renderer()
        .capture_frame(SIZE, SIZE)
        .expect("capture")
        .pixels
}

fn level(pixels: &[u8], x: u32, y: u32) -> f32 {
    f32::from(pixels[((y * SIZE + x) * 4) as usize])
}

// What a Gaussian of `sigma` that ends `reach` pixels from its middle makes of
// an edge from black to white, `past` pixels into the white.
fn edge(past: f32, sigma: f32, reach: f32) -> f32 {
    let weight = |at: f32| (-(at * at) / (2.0 * sigma * sigma)).exp();
    let steps = (-reach as i32..reach as i32).map(|step| step as f32 + 0.5);
    let (white, all) = steps.fold((0.0, 0.0), |(white, all), at| {
        let share = weight(at);
        (white + if at < past { share } else { 0.0 }, all + share)
    });
    255.0 * white / all
}

#[test]
fn the_tail_is_a_gaussian_of_its_radius_along_both_axes() {
    let half = SIZE as f32 * 0.5;
    let right = frosted(
        Rect {
            x: half,
            y: 0.0,
            width: half,
            height: SIZE as f32,
        },
        1.0,
        0.0,
    );
    let below = frosted(
        Rect {
            x: 0.0,
            y: half,
            width: SIZE as f32,
            height: half,
        },
        1.0,
        0.0,
    );
    for at in (0..SIZE).step_by(25) {
        let past = at as f32 + 0.5 - half;
        // The kernel along x ends 32 texels of 4 pixels from its middle, the bell
        // along y three rows of the picture and half a row further. The bell stands
        // for a Gaussian and strays from it by 7 levels at most at such an edge.
        let across = edge(past, TAIL_RADIUS * 0.5, 128.0);
        let down = edge(past, TAIL_RADIUS * 0.5, 252.0);
        let (x, y) = (level(&right, at, SIZE / 2), level(&below, SIZE / 2, at));
        assert!((x - across).abs() < 4.0, "{x} at x {at}, expected {across}");
        assert!((y - down).abs() < 7.5, "{y} at y {at}, expected {down}");
    }
}

#[test]
fn the_share_and_the_lightening_of_the_tail_set_the_mix() {
    let half = SIZE as f32 * 0.5;
    let right = Rect {
        x: half,
        y: 0.0,
        width: half,
        height: SIZE as f32,
    };
    let tail = frosted(right, 1.0, 0.0);
    let blur = frosted(right, 0.0, 0.0);
    let even = frosted(right, 0.4, 0.0);
    let lighter = frosted(right, 0.4, 0.5);
    // No place lies at the edge itself, where the lightening ends within a texel.
    for x in (200..600).step_by(16) {
        let [tail, blur, even, lighter] =
            [&tail, &blur, &even, &lighter].map(|pixels| level(pixels, x, SIZE / 2));
        let mix = blur + (tail - blur) * 0.4;
        assert!((even - mix).abs() < 1.5, "{even} at {x}, expected {mix}");
        let lit = mix + (mix.max(tail) - mix) * 0.5;
        assert!(
            (lighter - lit).abs() < 1.5,
            "{lighter} at {x}, expected {lit}"
        );
    }
}

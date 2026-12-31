// A glass over blue stripes, and what differs between two captures of it.

use cranpose_liquid::{
    Glass, GlassDynamics, LiquidModifierExt, LiquidShape, LiquidTheme, LiquidThemeSpec,
};
use cranpose_render_wgpu::CapturedFrame;
use cranpose_ui_graphics::{Brush, Rect, Size};

use super::{
    page::{Box, BoxSpec, Color, FramePage, Modifier, composable, rect_modifier},
    page_pair::{PageRun, capture_page_pair},
};

pub(crate) const FRAME: (u32, u32) = (360, 260);
pub(crate) const NODE: [f32; 4] = [30.0, 30.0, 300.0, 200.0];
// A compiler that folds the constants may round a product the other way.
pub(crate) const ROUNDING: u8 = 1;
const GENERAL: &str = "CRANPOSE_NO_SHADER_SPECIALIZATION";

pub(crate) fn card(glass: Glass) -> Glass {
    glass
        .shape(LiquidShape::RoundedRect(30.0))
        .shadow(false)
        .no_clip()
}

#[composable]
pub(crate) fn StripedGlassPage(glass: Glass, dynamics: GlassDynamics) {
    LiquidTheme(LiquidThemeSpec::default(), move || {
        let glass = glass.clone();
        FramePage(FRAME.0, FRAME.1, Color::WHITE, move || {
            let glass = glass.clone();
            let dynamics = dynamics.clone();
            Box(
                Modifier::empty().fill_max_size().draw_behind(|scope| {
                    let Size { width, height } = scope.size();
                    let mut x = 0.0;
                    while x < width {
                        let stripe = Rect {
                            x,
                            y: 0.0,
                            width: 4.0,
                            height,
                        };
                        scope.draw_rect_at(stripe, Brush::solid(Color::from_rgb_u8(30, 90, 200)));
                        x += 8.0;
                    }
                }),
                BoxSpec::default(),
                move || {
                    let dynamics = dynamics.clone();
                    Box(
                        rect_modifier(NODE)
                            .glass_effect_with(glass.clone(), move || dynamics.clone()),
                        BoxSpec::default(),
                        || {},
                    );
                },
            );
        });
    });
}

fn run(page: fn()) -> PageRun {
    PageRun { page, toggle: None }
}

/// The captures of two pages. `None` where no GPU draws them.
pub(crate) fn capture_both(one: fn(), other: fn()) -> Option<(CapturedFrame, CapturedFrame)> {
    capture_page_pair(FRAME, run(one), run(other)).map(|((one, _), (other, _))| (one, other))
}

/// The places where two captures differ, in pixels, and by how much the second one is brighter.
pub(crate) fn changes<'a>(
    one: &'a CapturedFrame,
    other: &'a CapturedFrame,
) -> Vec<(f32, f32, i32)> {
    let pixels = |frame: &'a CapturedFrame| frame.pixels.as_chunks::<4>().0.iter();
    pixels(one)
        .zip(pixels(other))
        .enumerate()
        .filter(|(_, (one, other))| {
            one.iter()
                .zip(other.iter())
                .any(|(one, other)| one.abs_diff(*other) > ROUNDING)
        })
        .map(|(at, (one, other))| {
            let light = |pixel: &[u8; 4]| pixel.iter().map(|&part| i32::from(part)).sum::<i32>();
            let (x, y) = (at % FRAME.0 as usize, at / FRAME.0 as usize);
            (x as f32, y as f32, light(other) - light(one))
        })
        .collect()
}

/// Checks that `page` draws the same with the pipeline of its glass and with the general one.
pub(crate) fn assert_general_pipeline_matches(page: fn(), what: &str) {
    let general = PageRun {
        page,
        toggle: Some(GENERAL),
    };
    let Some(((own, _), (general, _))) = capture_page_pair(FRAME, run(page), general) else {
        return;
    };
    super::assert_bytes_within(what, FRAME.0, &own.pixels, &general.pixels, ROUNDING);
}

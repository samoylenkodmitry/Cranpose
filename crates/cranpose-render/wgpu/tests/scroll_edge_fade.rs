// The fade of a scroll edge in pixels: black content under its outer part turns
// into the color of the page, and below its inner edge stays black.

use cranpose_liquid::{
    LiquidColors, LiquidPalette, LiquidScrollEdge, LiquidScrollEdgeEffect,
    LiquidScrollEdgeEffectStyle, LiquidTheme, LiquidThemeSpec,
};
use support::page::*;

use crate::support;

const WIDTH: u32 = 64;
const HEIGHT: u32 = 200;
const FADE: u8 = 100;
const PAGE: [u8; 3] = [200, 120, 40];

#[composable]
fn BlackUnderAFade(edge: LiquidScrollEdge) {
    let [red, green, blue] = PAGE;
    let colors = LiquidColors {
        background: Color::from_rgb_u8(red, green, blue),
        ..LiquidColors::light(Color::BLUE)
    };
    let spec = LiquidThemeSpec {
        palette: LiquidPalette::Custom(colors),
        ..LiquidThemeSpec::default()
    };
    LiquidTheme(spec, move || {
        FramePage(WIDTH, HEIGHT, Color::BLACK, move || {
            let top = match edge {
                LiquidScrollEdge::Top => 0.0,
                LiquidScrollEdge::Bottom => HEIGHT as f32 - f32::from(FADE),
            };
            LiquidScrollEdgeEffect(
                rect_modifier([0.0, top, WIDTH as f32, f32::from(FADE)]),
                edge,
                LiquidScrollEdgeEffectStyle::Fade,
            );
        });
    });
}

fn column(content: fn()) -> Option<Vec<[u8; 3]>> {
    let (frame, _) = support::warm_app_frame(content, WIDTH, HEIGHT)?;
    let row = WIDTH as usize * 4;
    Some(
        (0..HEIGHT as usize)
            .map(|y| {
                let at = y * row + row / 2;
                [frame.pixels[at], frame.pixels[at + 1], frame.pixels[at + 2]]
            })
            .collect(),
    )
}

fn assert_fades_inward(from_edge: &[[u8; 3]]) {
    for (channel, page) in PAGE.into_iter().enumerate() {
        let level = |y: usize| i32::from(from_edge[y][channel]);
        assert!(
            level(2) * 10 >= i32::from(page) * 8,
            "the edge shows the page: {} of {page}",
            level(2)
        );
        for y in 1..usize::from(FADE) {
            assert!(level(y) <= level(y - 1) + 1, "it only falls, at {y}");
        }
        assert_eq!(
            level(usize::from(FADE) + 2),
            0,
            "the content past it is bare"
        );
    }
}

#[test]
fn content_fades_into_the_page_toward_either_edge() {
    let Some(top) = column(|| BlackUnderAFade(LiquidScrollEdge::Top)) else {
        return;
    };
    assert_fades_inward(&top);
    let mut bottom = column(|| BlackUnderAFade(LiquidScrollEdge::Bottom)).expect("a GPU");
    bottom.reverse();
    assert_fades_inward(&bottom);
}

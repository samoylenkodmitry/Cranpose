// A popover's glass tail: it covers the point it reaches, leaves the backdrop
// beside and past it, and draws the same bytes with its own folded pipeline
// as with the general one, and where materials do not fold, whose general
// pipeline leaves the tail out.

use cranpose_liquid::{
    Glass, GlassDynamics, GlassMorph, GlassRefraction, GlassTail, GlassTailEdge, LiquidModifierExt,
    LiquidShape, LiquidTheme, LiquidThemeSpec,
};
use cranpose_render_wgpu::CapturedFrame;
use cranpose_ui_graphics::{Brush, DrawScope, Rect};
use support::{
    page::*,
    page_pair::{PageRun, capture_page_pair},
};

use crate::support;

const FRAME_WIDTH: u32 = 360;
const FRAME_HEIGHT: u32 = 240;
// The popover node: a 240 by 172 card over a 13 dp tail.
const NODE: [f32; 4] = [60.0, 20.0, 240.0, 185.0];
const CARD_HEIGHT: f32 = 172.0;
const TAIL_HEIGHT: f32 = 13.0;
const GENERAL: &str = "CRANPOSE_NO_SHADER_SPECIALIZATION";
// A compiler that folds the constants may round a product the other way.
const ROUNDING: u8 = 1;

fn card_glass() -> Glass {
    Glass::regular()
        .shape(LiquidShape::RoundedRect(34.0))
        .transmission_refraction(1.0)
        .shadow(false)
        .no_clip()
}

fn popover_dynamics(tail: Option<GlassTail>) -> GlassDynamics {
    GlassDynamics {
        activity: Some(1.0),
        // The lens of a menu.
        refraction: Some(GlassRefraction::LayeredSurface {
            reach_dp: 0.0,
            return_reach_dp: 31.0,
            return_depth_dp: 20.0,
        }),
        morph: Some(GlassMorph {
            node_size: (NODE[2], NODE[3]),
            primary: (NODE[2] * 0.5, CARD_HEIGHT * 0.5, NODE[2], CARD_HEIGHT, 34.0),
            tail,
            ..GlassMorph::default()
        }),
        ..Default::default()
    }
}

fn bottom_tail() -> Option<GlassTail> {
    Some(GlassTail {
        tip: (NODE[2] * 0.5, CARD_HEIGHT + TAIL_HEIGHT),
        edge: GlassTailEdge::Bottom,
        height: TAIL_HEIGHT,
        tip_radius: 2.0,
        base_radius: 2.0,
    })
}

fn draw_stripes(scope: &mut dyn DrawScope) {
    let size = scope.size();
    let mut x = 0.0;
    while x < size.width {
        scope.draw_rect_at(
            Rect {
                x,
                y: 0.0,
                width: 4.0,
                height: size.height,
            },
            Brush::solid(Color::from_rgb_u8(30, 90, 200)),
        );
        x += 8.0;
    }
}

// Black left of the tail and white right of it.
fn draw_ramp(scope: &mut dyn DrawScope) {
    scope.draw_rect(Brush::horizontal_gradient(
        vec![Color::BLACK, Color::WHITE],
        CENTER_X as f32 - 40.0,
        CENTER_X as f32 + 40.0,
    ));
}

#[composable]
fn PopoverPage(tailed: bool, backdrop: fn(&mut dyn DrawScope)) {
    LiquidTheme(LiquidThemeSpec::default(), move || {
        FramePage(FRAME_WIDTH, FRAME_HEIGHT, Color::WHITE, move || {
            Box(
                Modifier::empty().fill_max_size().draw_behind(backdrop),
                BoxSpec::default(),
                move || {
                    let dynamics = move || popover_dynamics(tailed.then(bottom_tail).flatten());
                    Box(
                        rect_modifier(NODE).glass_effect_with(card_glass(), dynamics),
                        BoxSpec::default(),
                        || {},
                    );
                },
            );
        });
    });
}

#[composable]
fn TailedPage() {
    PopoverPage(true, draw_stripes);
}

#[composable]
fn PlainCardPage() {
    PopoverPage(false, draw_stripes);
}

#[composable]
fn TailedPageOnRamp() {
    PopoverPage(true, draw_ramp);
}

// The tail's centre line and the card's bottom edge in whole pixels of the
// capture, which draws one pixel a dp.
const CENTER_X: usize = 180;
const EDGE_Y: usize = 192;

fn pixel(frame: &CapturedFrame, x: usize, y: usize) -> [u8; 4] {
    let index = (y * FRAME_WIDTH as usize + x) * 4;
    frame.pixels[index..index + 4]
        .try_into()
        .expect("four channels")
}

#[test]
fn a_glass_tail_covers_its_point_and_leaves_the_backdrop_beside_and_past_it() {
    let Some(((tailed, _), (plain, _))) = capture_page_pair(
        (FRAME_WIDTH, FRAME_HEIGHT),
        PageRun {
            page: TailedPage,
            toggle: None,
        },
        PageRun {
            page: PlainCardPage,
            toggle: None,
        },
    ) else {
        return;
    };
    for depth in [3, 6, 9] {
        let y = EDGE_Y + depth;
        assert_ne!(
            pixel(&tailed, CENTER_X, y),
            pixel(&plain, CENTER_X, y),
            "the tail covers its centre line {depth} dp past the card"
        );
        // The slope stands 13.83 dp from the centre at the edge; 3 dp beyond it.
        let beside = 14 - depth + 3;
        for x in [CENTER_X - beside, CENTER_X + beside] {
            assert_eq!(
                pixel(&tailed, x, y),
                pixel(&plain, x, y),
                "the tail leaves the backdrop 3 dp beside its slope, {depth} dp past the card"
            );
        }
    }
    for past in [2, 6] {
        let y = EDGE_Y + 13 + past;
        assert_eq!(
            pixel(&tailed, CENTER_X, y),
            pixel(&plain, CENTER_X, y),
            "the tail ends at its tip"
        );
    }
}

#[test]
fn a_tail_changes_nothing_at_the_far_half_of_its_card() {
    let page = |page| PageRun {
        page,
        toggle: None,
    };
    let Some(((tailed, _), (plain, _))) = capture_page_pair(
        (FRAME_WIDTH, FRAME_HEIGHT),
        page(TailedPage),
        page(PlainCardPage),
    ) else {
        return;
    };
    // The card and the backdrop round it, from the top to the card's middle.
    let half = 4 * FRAME_WIDTH as usize * (EDGE_Y - 86);
    support::assert_bytes_within(
        "the far half of a card with a tail and without one",
        FRAME_WIDTH,
        &tailed.pixels[..half],
        &plain.pixels[..half],
        ROUNDING,
    );
}

#[test]
fn the_lens_of_a_card_has_no_crease_over_its_tail() {
    let run = || PageRun {
        page: TailedPageOnRamp,
        toggle: None,
    };
    let Some(((frame, _), _)) = capture_page_pair((FRAME_WIDTH, FRAME_HEIGHT), run(), run()) else {
        return;
    };
    // The ramp climbs by about three levels a pixel. A lens that takes the tail
    // for a shape of its own jumps where the nearest side changes.
    let row = EDGE_Y - 4;
    let reds: Vec<u8> = (CENTER_X + 2..CENTER_X + 30)
        .map(|x| pixel(&frame, x, row)[0])
        .collect();
    let steepest = reds
        .windows(2)
        .map(|pair| pair[0].abs_diff(pair[1]))
        .max()
        .expect("many pixels");
    assert!(
        steepest <= 8,
        "the row above the tail climbs evenly: {reds:?}"
    );
}

#[test]
fn a_tailed_glass_draws_the_same_with_its_own_pipeline_and_the_general_one() {
    let Some(((own, own_stats), (general, _))) = capture_page_pair(
        (FRAME_WIDTH, FRAME_HEIGHT),
        PageRun {
            page: TailedPage,
            toggle: None,
        },
        PageRun {
            page: TailedPage,
            toggle: Some(GENERAL),
        },
    ) else {
        return;
    };
    assert!(own_stats.shader_specialized_draws > 0);
    support::assert_bytes_within(
        "a tailed glass with its own pipeline and with the general one",
        FRAME_WIDTH,
        &own.pixels,
        &general.pixels,
        ROUNDING,
    );
}

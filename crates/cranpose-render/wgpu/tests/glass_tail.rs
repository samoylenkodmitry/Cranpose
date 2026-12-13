// A popover's glass tail: it covers the point it reaches, leaves the backdrop
// beside and past it, and draws the same bytes with its own folded pipeline
// as with the general one, and where materials do not fold, whose general
// pipeline leaves the tail out.

use cranpose_liquid::{
    Glass, GlassDynamics, GlassMorph, GlassTail, GlassTailEdge, LiquidModifierExt, LiquidShape,
    LiquidTheme, LiquidThemeSpec,
};
use cranpose_render_wgpu::{CapturedFrame, RenderStatsSnapshot};
use cranpose_ui_graphics::Brush;
use support::page::*;

use crate::support;

const FRAME_WIDTH: u32 = 360;
const FRAME_HEIGHT: u32 = 240;
// The popover node: a 240 by 172 card over a 13 dp tail.
const NODE: [f32; 4] = [60.0, 20.0, 240.0, 185.0];
const CARD_HEIGHT: f32 = 172.0;
const TAIL_HEIGHT: f32 = 13.0;
const GENERAL: &str = "CRANPOSE_NO_SHADER_SPECIALIZATION";

fn card_glass() -> Glass {
    Glass::regular()
        .shape(LiquidShape::RoundedRect(34.0))
        .shadow(false)
        .no_clip()
}

fn popover_dynamics(tail: Option<GlassTail>) -> GlassDynamics {
    GlassDynamics {
        activity: Some(1.0),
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
        glue: 2.0,
    })
}

#[composable]
fn PopoverPage(tailed: bool) {
    LiquidTheme(LiquidThemeSpec::default(), move || {
        FramePage(FRAME_WIDTH, FRAME_HEIGHT, Color::WHITE, move || {
            Box(
                Modifier::empty().fill_max_size().draw_behind(|scope| {
                    let size = scope.size();
                    let mut x = 0.0;
                    while x < size.width {
                        scope.draw_rect_at(
                            cranpose_ui_graphics::Rect {
                                x,
                                y: 0.0,
                                width: 4.0,
                                height: size.height,
                            },
                            Brush::solid(Color::from_rgb_u8(30, 90, 200)),
                        );
                        x += 8.0;
                    }
                }),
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
    PopoverPage(true);
}

#[composable]
fn PlainCardPage() {
    PopoverPage(false);
}

type FrameSample = (CapturedFrame, RenderStatsSnapshot);

struct TailCapture {
    page: fn(),
    toggle: Option<&'static str>,
    folds: Option<bool>,
}

fn capture_pair(first: TailCapture, second: TailCapture) -> Option<(FrameSample, FrameSample)> {
    let (_lock, first_renderer, second_renderer) =
        match support::headless_renderer_pair_on_shared_device(wgpu::TextureFormat::Rgba8UnormSrgb)
        {
            Ok(parts) => parts,
            Err(err) => {
                eprintln!("skipping (headless WGPU init failed): {err}");
                return None;
            }
        };
    let run = |renderer, spec: TailCapture| {
        let _folds = spec.folds.map(support::glass_page::GlassFolds::set);
        if let Some(toggle) = spec.toggle {
            cranpose_core::debug_toggles::set_debug_toggle(toggle, Some("1"));
        }
        let root_key = cranpose_core::location_key(file!(), line!(), column!());
        let mut shell = cranpose_app_shell::AppShell::new(renderer, root_key, spec.page);
        shell.set_viewport(FRAME_WIDTH as f32, FRAME_HEIGHT as f32);
        shell.set_buffer_size(FRAME_WIDTH, FRAME_HEIGHT);
        shell.update();
        shell.update();
        let frame = support::settle(|| {
            let (frame, stats) = support::warm_shell_frame(&mut shell, FRAME_WIDTH, FRAME_HEIGHT);
            (stats, (frame, stats))
        });
        if let Some(toggle) = spec.toggle {
            cranpose_core::debug_toggles::set_debug_toggle(toggle, None);
        }
        frame
    };
    Some((run(first_renderer, first), run(second_renderer, second)))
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
    let Some(((tailed, _), (plain, _))) = capture_pair(
        TailCapture {
            page: TailedPage,
            toggle: None,
            folds: None,
        },
        TailCapture {
            page: PlainCardPage,
            toggle: None,
            folds: None,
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
fn a_tailed_glass_draws_the_same_with_its_own_pipeline_and_the_general_one() {
    let Some(((own, own_stats), (general, _))) = capture_pair(
        TailCapture {
            page: TailedPage,
            toggle: None,
            folds: None,
        },
        TailCapture {
            page: TailedPage,
            toggle: Some(GENERAL),
            folds: None,
        },
    ) else {
        return;
    };
    assert!(own_stats.shader_specialized_draws > 0);
    support::assert_same_bytes(
        "a tailed glass with its own pipeline and with the general one",
        FRAME_WIDTH,
        &own.pixels,
        &general.pixels,
    );
}

#[test]
fn a_tailed_glass_draws_its_tail_where_materials_do_not_fold() {
    let Some(((folded, _), (unfolded, _))) = capture_pair(
        TailCapture {
            page: TailedPage,
            toggle: None,
            folds: None,
        },
        TailCapture {
            page: TailedPage,
            toggle: None,
            folds: Some(false),
        },
    ) else {
        return;
    };
    support::assert_same_bytes(
        "a tailed glass with folding off and on",
        FRAME_WIDTH,
        &folded.pixels,
        &unfolded.pixels,
    );
}

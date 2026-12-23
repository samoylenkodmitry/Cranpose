// The glass of a panel, whose pane blurs its image: the wide blur stays in
// place under it, so the color beside the panel tints its edge the most. It
// draws the same bytes with its own pipeline, with the general one and where
// materials do not fold.

use cranpose_liquid::{
    Glass, GlassTintAmount, LiquidModifierExt, LiquidShape, LiquidTheme, LiquidThemeSpec,
    SchemeMode,
};
use cranpose_render_wgpu::CapturedFrame;
use cranpose_ui_graphics::{Brush, Rect};
use support::{
    page::*,
    page_pair::{PageRun, capture_page_pair},
};

use crate::support;

const FRAME: (u32, u32) = (360, 320);
// A tile of one color ends 8 dp above the panel.
const TILE: Rect = Rect {
    x: 40.0,
    y: 0.0,
    width: 280.0,
    height: 92.0,
};
const PANEL: [f32; 4] = [40.0, 100.0, 280.0, 200.0];

fn panel_glass() -> Glass {
    Glass::regular()
        .shape(LiquidShape::RoundedRect(34.0))
        .tint_amount(GlassTintAmount::from_percent(50.0).expect("a valid amount"))
        .pane_blur_radius(56.0)
        .pane_image_blur_radius(12.0)
        .surface_refraction(31.0)
        .refraction_depth_dp(15.5)
        .transmission_refraction(1.0)
        .highlight(0.0)
        .shadow(false)
        .no_clip()
}

#[composable]
fn PanelPage() {
    LiquidTheme(LiquidThemeSpec::system(SchemeMode::Light), move || {
        FramePage(FRAME.0, FRAME.1, Color::WHITE, move || {
            Box(
                Modifier::empty().fill_max_size().draw_behind(|scope| {
                    let tile = Brush::solid(Color::from_rgb_u8(0, 120, 255));
                    scope.draw_rect_at(TILE, tile);
                }),
                BoxSpec::default(),
                move || {
                    Box(
                        rect_modifier(PANEL).glass_effect(panel_glass()),
                        BoxSpec::default(),
                        || {},
                    );
                },
            );
        });
    });
}

// How much more blue than red the panel's centre column has `depth` dp below
// its top edge.
fn tint(frame: &CapturedFrame, depth: usize) -> i32 {
    let (x, y) = (FRAME.0 as usize / 2, PANEL[1] as usize + depth);
    let index = (y * FRAME.0 as usize + x) * 4;
    i32::from(frame.pixels[index + 2]) - i32::from(frame.pixels[index])
}

fn panel_run(toggle: Option<&'static str>, folds: Option<bool>) -> PageRun {
    PageRun {
        page: PanelPage,
        toggle,
        folds,
    }
}

#[test]
fn the_color_beside_a_panel_tints_its_edge_the_most() {
    let runs = capture_page_pair(FRAME, panel_run(None, None), panel_run(None, Some(false)));
    let Some(((folded, _), (unfolded, _))) = runs else {
        return;
    };
    support::assert_same_bytes(
        "a panel with folding off and on",
        FRAME.0,
        &folded.pixels,
        &unfolded.pixels,
    );
    let tints = [3, 8, 16, 32, 56].map(|depth| tint(&folded, depth));
    println!("tints {tints:?}");
    assert!(
        tints.is_sorted_by(|near, far| near > far),
        "the tint falls from the edge inwards: {tints:?}"
    );
}

#[test]
fn a_panel_draws_the_same_with_its_own_pipeline_and_the_general_one() {
    let general = panel_run(Some("CRANPOSE_NO_SHADER_SPECIALIZATION"), None);
    let Some(((own, stats), (general, _))) =
        capture_page_pair(FRAME, panel_run(None, None), general)
    else {
        return;
    };
    assert!(stats.shader_specialized_draws > 0);
    support::assert_same_bytes(
        "a panel with its own pipeline and with the general one",
        FRAME.0,
        &own.pixels,
        &general.pixels,
    );
}

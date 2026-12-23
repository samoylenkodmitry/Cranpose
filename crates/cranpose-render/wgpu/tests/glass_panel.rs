// The glass of a panel, whose pane blurs its image: the wide blur stays in
// place under it, so the color beside the panel tints its edge the most. It
// draws the same with its own pipeline, with the general one and where
// materials do not fold.

use cranpose_app_shell::AppShell;
use cranpose_core::location_key;
use cranpose_liquid::{
    Glass, GlassFaceTone, GlassTintAmount, LiquidModifierExt, LiquidShape, LiquidTheme,
    LiquidThemeSpec, SchemeMode,
};
use cranpose_render_wgpu::{CapturedFrame, RenderStatsSnapshot};
use cranpose_ui_graphics::{Brush, Rect};
use support::{
    page::*,
    page_pair::{PageRun, assert_specialization_parity, capture_page_pair},
};

use crate::support;

const FRAME: (u32, u32) = (360, 320);
const PHONE_FRAME: (u32, u32) = (3 * FRAME.0, 3 * FRAME.1);
// A tile of one color ends 8 dp above the panel.
const TILE: Rect = Rect {
    x: 40.0,
    y: 0.0,
    width: 280.0,
    height: 92.0,
};
const PANEL: [f32; 4] = [40.0, 100.0, 280.0, 200.0];

fn panel_glass(pane_blur_radius: f32) -> Glass {
    Glass::regular()
        .shape(LiquidShape::RoundedRect(34.0))
        .tint_amount(GlassTintAmount::from_percent(50.0).expect("a valid amount"))
        .pane_blur_radius(pane_blur_radius)
        .pane_image_blur_radius(12.0)
        .surface_refraction(31.0)
        .refraction_depth_dp(15.5)
        .transmission_refraction(1.0)
        .face_tone(GlassFaceTone {
            black: 0.51,
            white: 1.16,
            saturation: 1.11,
            max_luminance: 0.84,
        })
        .adaptive_frost(Color::BLACK, 0.0)
        .highlight(0.0)
        .shadow(false)
        .no_clip()
}

#[composable]
fn PanelPage() {
    Panel(56.0);
}

#[composable]
fn Panel(pane_blur_radius: f32) {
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
                        rect_modifier(PANEL).glass_effect(panel_glass(pane_blur_radius)),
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
    assert_specialization_parity(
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
    assert_specialization_parity(
        "a panel with its own pipeline and with the general one",
        FRAME.0,
        &own.pixels,
        &general.pixels,
    );
}

// The first frame of a page with one panel, which blurs everything it draws,
// at the density of a phone.
fn first_frame(pane_blur_radius: f32) -> Option<(CapturedFrame, RenderStatsSnapshot)> {
    let (_lock, renderer) = match support::headless_renderer_parts() {
        Ok(parts) => parts,
        Err(err) => {
            eprintln!("skipping (headless WGPU init failed): {err}");
            return None;
        }
    };
    let root_key = location_key(file!(), line!(), column!());
    let (width, height) = PHONE_FRAME;
    let mut shell = AppShell::new_with_size_and_density(
        renderer,
        root_key,
        move || Panel(pane_blur_radius),
        PHONE_FRAME,
        (FRAME.0 as f32, FRAME.1 as f32),
        3.0,
    );
    shell.update();
    let frame = shell.renderer().capture_frame(width, height);
    let stats = shell.renderer().last_frame_stats();
    Some((frame.expect("capture"), stats.expect("frame stats")))
}

// The renderer blurs the page again for a pane under four times the image's
// radius, and makes a wider blur from the average that it has for the image.
#[test]
fn a_panels_wide_blur_reads_the_average_of_its_image() {
    let Some((shared, shared_stats)) = first_frame(48.0) else {
        return;
    };
    let (own, own_stats) = first_frame(47.9).expect("headless WGPU init failed mid-suite");
    support::assert_bytes_within(
        "a wide blur from the average and one from the page",
        PHONE_FRAME.0,
        &shared.pixels,
        &own.pixels,
        2,
    );
    assert_eq!(shared_stats.pass_count, own_stats.pass_count);
    assert!(
        shared_stats.blur_pixels * 4 < own_stats.blur_pixels * 3,
        "the average saves a quarter of the blurred pixels: {} against {}",
        shared_stats.blur_pixels,
        own_stats.blur_pixels
    );
}

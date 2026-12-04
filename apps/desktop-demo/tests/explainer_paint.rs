use std::time::Duration;

use cranpose_app_shell::{AppShell, PointerSource};
use cranpose_render_wgpu::{RenderStatsSnapshot, WgpuRenderer};
use desktop_app::app::{self, DemoTab, StartupSelection};

use crate::liquid_page_support::headless_renderer;

const LOGICAL: (u32, u32) = (1200, 800);
const FRAME_STEP: Duration = Duration::from_millis(16);

fn explainer() -> Option<AppShell<WgpuRenderer>> {
    let renderer = headless_renderer("Explainer Paint Test Device")?;
    let root_key = cranpose_core::location_key(file!(), line!(), column!());
    let mut shell = AppShell::new_with_size_and_density(
        renderer,
        root_key,
        || {
            app::combined_app_with_startup(StartupSelection {
                initial_tab: Some(DemoTab::Explainer),
                initial_shader_section: None,
            });
        },
        LOGICAL,
        (LOGICAL.0 as f32, LOGICAL.1 as f32),
        1.0,
    );
    shell.update();
    Some(shell)
}

fn frame(shell: &mut AppShell<WgpuRenderer>) -> (Vec<u8>, RenderStatsSnapshot) {
    shell.update();
    let pixels = shell
        .renderer()
        .capture_frame_with_scale(LOGICAL.0, LOGICAL.1, 1.0)
        .expect("the explainer draws a frame")
        .pixels;
    let stats = shell
        .renderer()
        .last_frame_stats()
        .expect("the renderer publishes frame statistics");
    (pixels, stats)
}

// The title page is an oil painting whose strokes are worked out from the
// page: a frame in which only the lamp leans after the pointer lights the
// painting again and paints none of it.
#[test]
fn a_leaning_lamp_lights_the_painting_without_painting_it_again() {
    let Some(mut shell) = explainer() else {
        eprintln!("skipping the explainer's lamp test: no headless GPU");
        return;
    };
    let mut rest = Vec::new();
    for _ in 0..12 {
        rest = frame(&mut shell).0;
    }
    let window = u64::from(LOGICAL.0 * LOGICAL.1);
    let mut leaned = Vec::new();
    for step in 0..12 {
        let x = 700.0 + 30.0 * step as f32;
        shell.set_cursor(x, 200.0 + 10.0 * step as f32);
        #[expect(
            clippy::disallowed_methods,
            reason = "the shell takes its frame time from the wall clock, so a pointer move needs time before its frame"
        )]
        std::thread::sleep(Duration::from_millis(30));
        let (pixels, stats) = frame(&mut shell);
        leaned = pixels;
        eprintln!(
            "[lamp] step {step}: shader px {} of {window}, isolated {}, effects {}, cache hits {} misses {}",
            stats.shader_pixels,
            stats.isolated_layer_renders,
            stats.effect_applies,
            stats.layer_cache_hits,
            stats.layer_cache_misses,
        );
        for layer in stats.top_isolated_layers() {
            eprintln!(
                "[lamp]   isolated {:?} {}x{} at {:?}",
                layer.node_id, layer.width, layer.height, layer.logical_rect
            );
        }
        if step >= 3 {
            assert_eq!(
                stats.isolated_layer_renders, 0,
                "step {step}: the lamp's move drew the painted page again"
            );
            assert!(
                stats.shader_pixels <= window,
                "step {step}: the lamp's move ran the strokes again"
            );
        }
    }
    let relit = rest
        .as_chunks::<4>()
        .0
        .iter()
        .zip(leaned.as_chunks::<4>().0)
        .filter(|(a, b)| a.iter().zip(b.iter()).any(|(a, b)| a.abs_diff(*b) > 12))
        .count();
    eprintln!("[lamp] the lean relit {relit} pixels");
    assert!(relit > 20_000, "the lamp did not lean after the pointer");
}

fn controlled_frame(shell: &mut AppShell<WgpuRenderer>) -> (Vec<u8>, RenderStatsSnapshot) {
    shell.update_after_exact_interval(FRAME_STEP);
    let pixels = shell
        .renderer()
        .capture_frame_with_scale(LOGICAL.0, LOGICAL.1, 1.0)
        .expect("the explainer draws a frame")
        .pixels;
    let stats = shell
        .renderer()
        .last_frame_stats()
        .expect("the renderer publishes frame statistics");
    (pixels, stats)
}

fn drag_vertical(
    shell: &mut AppShell<WgpuRenderer>,
    clock_ms: &mut i64,
    start_y: f32,
    end_y: f32,
    drags: usize,
    steps: usize,
    settle: usize,
) {
    let x = LOGICAL.0 as f32 * 0.5;
    shell.set_pointer_source(PointerSource::Touch);
    for _ in 0..drags {
        shell.set_cursor_at_time(x, start_y, Some(*clock_ms));
        shell.pointer_pressed_at_time(Some(*clock_ms));
        for step in 1..=steps {
            *clock_ms += 16;
            let y = start_y + (end_y - start_y) * (step as f32 / steps as f32);
            shell.set_cursor_at_time(x, y, Some(*clock_ms));
            shell.update_after_exact_interval(FRAME_STEP);
        }
        // Hold stationary before release so fling velocity settles to zero.
        for _ in 0..settle {
            *clock_ms += 16;
            shell.set_cursor_at_time(x, end_y, Some(*clock_ms));
            shell.update_after_exact_interval(FRAME_STEP);
        }
        shell.pointer_released_at_time(Some(*clock_ms));
        shell.update_after_exact_interval(FRAME_STEP);
    }
    shell.set_pointer_source(PointerSource::Mouse);
}

fn click_at(shell: &mut AppShell<WgpuRenderer>, clock_ms: &mut i64, x: f32, y: f32) {
    shell.set_cursor_at_time(x, y, Some(*clock_ms));
    shell.pointer_pressed_at_time(Some(*clock_ms));
    *clock_ms += 16;
    shell.update_after_exact_interval(FRAME_STEP);
    shell.pointer_released_at_time(Some(*clock_ms));
    *clock_ms += 16;
    shell.update_after_exact_interval(FRAME_STEP);
}

fn count_pixels(pixels: &[u8], predicate: impl Fn([u8; 4]) -> bool) -> usize {
    pixels
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|&&px| predicate(px))
        .count()
}

fn diff_pixels(a: &[u8], b: &[u8], threshold: u8) -> usize {
    a.as_chunks::<4>()
        .0
        .iter()
        .zip(b.as_chunks::<4>().0)
        .filter(|(p, q)| {
            p.iter()
                .zip(q.iter())
                .any(|(x, y)| x.abs_diff(*y) > threshold)
        })
        .count()
}

fn find_gold_button_center(pixels: &[u8]) -> Option<(f32, f32, usize)> {
    let mut sum_x = 0u64;
    let mut sum_y = 0u64;
    let mut count = 0usize;
    for y in 60..(LOGICAL.1 - 70) {
        for x in 40..(LOGICAL.0 - 40) {
            let idx = ((y * LOGICAL.0 + x) * 4) as usize;
            let [r, g, b, _] = [
                pixels[idx],
                pixels[idx + 1],
                pixels[idx + 2],
                pixels[idx + 3],
            ];
            if r > 190 && g > 140 && b < 120 {
                sum_x += u64::from(x);
                sum_y += u64::from(y);
                count += 1;
            }
        }
    }
    (count > 0).then(|| {
        (
            sum_x as f32 / count as f32,
            sum_y as f32 / count as f32,
            count,
        )
    })
}

fn drag_explainer_to_silk(
    shell: &mut AppShell<WgpuRenderer>,
) -> (Vec<u8>, Vec<u8>, RenderStatsSnapshot) {
    let mut clock_ms: i64 = 16;
    for _ in 0..4 {
        shell.update_after_exact_interval(FRAME_STEP);
        clock_ms += 16;
    }
    // Five vertical drags bring the Explainer down to full-screen Silk
    // (past Paint 1.0 + Stamps 1.0 + Silk walk ~1.4 pages = ~2720 px).
    drag_vertical(
        shell,
        &mut clock_ms,
        LOGICAL.1 as f32 * 0.85,
        LOGICAL.1 as f32 * 0.15,
        5,
        10,
        6,
    );
    let (before, _) = controlled_frame(shell);
    let mut after = Vec::new();
    let mut last_stats = None;
    for _ in 0..20 {
        let (pixels, stats) = controlled_frame(shell);
        after = pixels;
        last_stats = Some(stats);
    }
    (before, after, last_stats.expect("cloth frames rendered"))
}

#[test]
fn scrolling_to_the_silk_cloth_animates_it_deterministically_under_a_controlled_clock() {
    let Some(mut first) = explainer() else {
        eprintln!("skipping the explainer's cloth test: no headless GPU");
        return;
    };
    let (before, after_first, stats) = drag_explainer_to_silk(&mut first);

    let silk_pixels = count_pixels(&after_first, |px| px[0] > 120 && px[1] < 60 && px[2] < 60);
    let moved_pixels = diff_pixels(&before, &after_first, 4);
    eprintln!(
        "[cloth] silk_pixels={silk_pixels}, moved_pixels={moved_pixels}, upload_bytes={}",
        stats.upload_bytes
    );
    assert!(
        silk_pixels > 100_000,
        "dragging to Silk should show the red cloth across the frame: {silk_pixels} px"
    );
    assert!(
        moved_pixels > 2_000,
        "advancing the controlled clock should animate the cloth folds: {moved_pixels} px"
    );
    assert!(
        stats.upload_bytes < 300_000,
        "deforming cloth should reuse its GPU index buffer instead of uploading indices every frame: {} B",
        stats.upload_bytes
    );

    let Some(mut second) = explainer() else {
        return;
    };
    let (_, after_second, _) = drag_explainer_to_silk(&mut second);
    assert_eq!(
        after_first, after_second,
        "the cloth solver must produce identical pixels under the same controlled frame clock"
    );
}

fn is_marigold(px: [u8; 4]) -> bool {
    px[0] > 180 && px[1] > 130 && px[2] < 90
}

fn is_silk_red(px: [u8; 4]) -> bool {
    px[0] > 120 && px[1] < 60 && px[2] < 60
}

fn drive_to_returned_silk(
    shell: &mut AppShell<WgpuRenderer>,
    clock_ms: &mut i64,
    check_transitions: bool,
) -> Vec<u8> {
    for _ in 0..4 {
        shell.update_after_exact_interval(FRAME_STEP);
        *clock_ms += 16;
    }
    let (paint_frame, _) = controlled_frame(shell);
    *clock_ms += 16;

    // Click the bottom-center Scroll pill to transition from Paint to Stamps.
    click_at(
        shell,
        clock_ms,
        LOGICAL.0 as f32 * 0.5,
        LOGICAL.1 as f32 - 34.0,
    );
    for _ in 0..45 {
        shell.update_after_exact_interval(FRAME_STEP);
        *clock_ms += 16;
    }
    let (stamps_frame, _) = controlled_frame(shell);
    *clock_ms += 16;
    if check_transitions {
        let stamps_marigold = count_pixels(&stamps_frame, is_marigold);
        assert!(
            diff_pixels(&paint_frame, &stamps_frame, 12) > 200_000 && stamps_marigold > 50_000,
            "clicking Scroll should land on Stamps: marigold={stamps_marigold}"
        );
    }

    let low_y = LOGICAL.1 as f32 * 0.85;
    let high_y = LOGICAL.1 as f32 * 0.15;
    drag_vertical(shell, clock_ms, low_y, high_y, 3, 10, 6);
    drag_vertical(
        shell,
        clock_ms,
        LOGICAL.1 as f32 * 0.75,
        LOGICAL.1 as f32 * 0.30,
        1,
        10,
        6,
    );
    let (silk_frame, _) = controlled_frame(shell);
    *clock_ms += 16;
    if check_transitions {
        let silk_red = count_pixels(&silk_frame, is_silk_red);
        assert!(
            silk_red > 100_000,
            "dragging down from Stamps should show Silk: red={silk_red}"
        );
    }
    drag_vertical(shell, clock_ms, low_y, high_y, 3, 10, 6);
    let (after_silk_frame, _) = controlled_frame(shell);
    *clock_ms += 16;
    if check_transitions {
        let after_silk_red = count_pixels(&after_silk_frame, is_silk_red);
        assert!(
            after_silk_red < 30_000 && diff_pixels(&silk_frame, &after_silk_frame, 12) > 200_000,
            "dragging past Silk should transition to the following section: red={after_silk_red}"
        );
    }

    drag_vertical(shell, clock_ms, high_y, low_y, 3, 10, 6);
    let (returned_silk, _) = controlled_frame(shell);
    *clock_ms += 16;
    returned_silk
}

fn verify_stamps_return_click(shell: &mut AppShell<WgpuRenderer>, clock_ms: &mut i64) {
    let low_y = LOGICAL.1 as f32 * 0.85;
    let high_y = LOGICAL.1 as f32 * 0.15;
    drag_vertical(shell, clock_ms, high_y, low_y, 3, 10, 6);
    drag_vertical(
        shell,
        clock_ms,
        LOGICAL.1 as f32 * 0.30,
        LOGICAL.1 as f32 * 0.75,
        1,
        10,
        6,
    );
    let (returned_stamps, _) = controlled_frame(shell);
    *clock_ms += 16;
    let returned_marigold = count_pixels(&returned_stamps, is_marigold);
    assert!(
        returned_marigold > 50_000,
        "dragging back up to Stamps should show the marigold sheet: marigold={returned_marigold}"
    );
    click_at(
        shell,
        clock_ms,
        LOGICAL.0 as f32 * 0.5,
        LOGICAL.1 as f32 * 0.5,
    );
    for _ in 0..6 {
        shell.update_after_exact_interval(FRAME_STEP);
    }
    let (opened_tab, _) = controlled_frame(shell);
    let opened_marigold = count_pixels(&opened_tab, is_marigold);
    assert!(
        opened_marigold < 10_000 && diff_pixels(&returned_stamps, &opened_tab, 12) > 200_000,
        "clicking a stamp after returning should open its demo tab: marigold={opened_marigold}"
    );
}

#[test]
fn scrolling_across_explainer_sections_renders_transitions_and_keeps_interaction_working() {
    let Some(mut clicked_shell) = explainer() else {
        eprintln!("skipping the explainer's section transition test: no headless GPU");
        return;
    };
    let mut clock_ms: i64 = 16;
    let returned_silk = drive_to_returned_silk(&mut clicked_shell, &mut clock_ms, true);
    let returned_red = count_pixels(&returned_silk, is_silk_red);
    assert!(
        returned_red > 100_000,
        "dragging back up should show Silk again: red={returned_red}"
    );
    let (button_x, button_y, gold_px) = find_gold_button_center(&returned_silk)
        .expect("Send a gust button should be visible on full-screen Silk");
    assert!(gold_px > 200, "gold button too small: {gold_px} px");
    click_at(&mut clicked_shell, &mut clock_ms, button_x, button_y);
    // Place both shells' pointers at the same neutral spot off the button so
    // hover state matches and the comparison isolates the cloth gust.
    clicked_shell.set_cursor_at_time(4.0, 4.0, Some(clock_ms));
    let mut with_gust = Vec::new();
    for _ in 0..16 {
        with_gust = controlled_frame(&mut clicked_shell).0;
        clock_ms += 16;
    }

    // Run a second shell along the exact same controlled clock without clicking
    // Send a gust so the comparison isolates the button click from the breeze.
    let Some(mut breeze_shell) = explainer() else {
        return;
    };
    let mut breeze_clock: i64 = 16;
    drop(drive_to_returned_silk(
        &mut breeze_shell,
        &mut breeze_clock,
        false,
    ));
    for _ in 0..2 {
        breeze_shell.update_after_exact_interval(FRAME_STEP);
        breeze_clock += 16;
    }
    breeze_shell.set_cursor_at_time(4.0, 4.0, Some(breeze_clock));
    let mut breeze_only = Vec::new();
    for _ in 0..16 {
        breeze_only = controlled_frame(&mut breeze_shell).0;
        breeze_clock += 16;
    }
    assert_eq!(clock_ms, breeze_clock);
    let gust_delta = diff_pixels(&breeze_only, &with_gust, 12);
    assert!(
        gust_delta > 5_000,
        "clicking Send a gust must change the cloth beyond the steady breeze: diff={gust_delta}"
    );

    verify_stamps_return_click(&mut clicked_shell, &mut clock_ms);
}

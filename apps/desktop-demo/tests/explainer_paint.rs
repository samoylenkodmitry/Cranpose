use std::time::Duration;

use cranpose_app_shell::AppShell;
use cranpose_render_common::scene_store::{LayerRef, RecordFlags};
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

fn find_scroll_column(layer: LayerRef<'_>) -> Option<LayerRef<'_>> {
    if layer.flags().contains(RecordFlags::TRANSLATED_CONTENT) && layer.children().count() == 8 {
        return Some(layer);
    }
    for child in layer.children() {
        if let Some(found) = find_scroll_column(child) {
            return Some(found);
        }
    }
    None
}

fn drag_vertical(
    shell: &mut AppShell<WgpuRenderer>,
    clock_ms: &mut i64,
    drags: usize,
    steps: usize,
    settle: usize,
) {
    let x = LOGICAL.0 as f32 * 0.5;
    let start_y = LOGICAL.1 as f32 * 0.85;
    let end_y = LOGICAL.1 as f32 * 0.15;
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
    drag_vertical(shell, &mut clock_ms, 5, 10, 6);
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

    let silk_pixels = after_first
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|px| px[0] > 120 && px[1] < 60 && px[2] < 60)
        .count();
    let moved_pixels = before
        .as_chunks::<4>()
        .0
        .iter()
        .zip(after_first.as_chunks::<4>().0)
        .filter(|(a, b)| a.iter().zip(b.iter()).any(|(x, y)| x.abs_diff(*y) > 4))
        .count();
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

#[test]
fn scrolling_the_explainer_leaves_off_screen_sections_untouched() {
    let Some(mut shell) = explainer() else {
        eprintln!("skipping the explainer's scroll isolation test: no headless GPU");
        return;
    };
    let mut clock_ms: i64 = 16;
    for _ in 0..4 {
        shell.update_after_exact_interval(FRAME_STEP);
        clock_ms += 16;
    }

    let x = LOGICAL.0 as f32 * 0.5;
    let mut y = LOGICAL.1 as f32 * 0.85;
    shell.set_cursor_at_time(x, y, Some(clock_ms));
    shell.pointer_pressed_at_time(Some(clock_ms));

    // Step 1 starts the scroll motion context across the scrolled subtree;
    // steady drag steps 2..=6 move within the title page (scroll = 40..240)
    // and must neither recompose nor touch any off-screen section subtree
    // (Stamps, Silk, How, Melt, Lamp, Pool, Page).
    for step in 1..=6 {
        let recomps_before = shell.fps_stats().recompositions;
        let sections_before: Vec<_> = {
            let root = shell.scene().root_layer().expect("explainer root layer");
            let scroll_col = find_scroll_column(root).expect("explainer scroll column");
            scroll_col.children().map(LayerRef::changes).collect()
        };
        assert_eq!(sections_before.len(), 8);

        clock_ms += 16;
        y -= 40.0;
        shell.set_cursor_at_time(x, y, Some(clock_ms));
        shell.update_after_exact_interval(FRAME_STEP);

        if step >= 2 {
            assert_eq!(
                shell.fps_stats().recompositions,
                recomps_before,
                "step {step}: scrolling within Paint must not recompose"
            );
            let root = shell.scene().root_layer().expect("explainer root layer");
            let scroll_col = find_scroll_column(root).expect("explainer scroll column");
            for (index, (before, after)) in sections_before
                .into_iter()
                .zip(scroll_col.children())
                .enumerate()
            {
                if index >= 1 {
                    assert!(
                        after.changes().same_subtree(before),
                        "step {step}: off-screen Explainer section {index} changed while scrolling inside Paint"
                    );
                }
            }
        }
    }
    shell.pointer_released_at_time(Some(clock_ms));
    shell.update_after_exact_interval(FRAME_STEP);

    // Drag down into the middle of Silk (past Paint and Stamps, before How enters).
    drag_vertical(&mut shell, &mut clock_ms, 3, 8, 4);

    // Steady drag steps inside Silk must leave Paint (0), Stamps (1), and
    // How/Melt/Lamp/Pool/Page (3..8) completely untouched.
    let mut silk_y = LOGICAL.1 as f32 * 0.8;
    shell.set_cursor_at_time(x, silk_y, Some(clock_ms));
    shell.pointer_pressed_at_time(Some(clock_ms));
    for step in 1..=5 {
        let sections_before: Vec<_> = {
            let root = shell.scene().root_layer().expect("explainer root layer");
            let scroll_col = find_scroll_column(root).expect("explainer scroll column");
            scroll_col.children().map(LayerRef::changes).collect()
        };
        clock_ms += 16;
        silk_y -= 40.0;
        shell.set_cursor_at_time(x, silk_y, Some(clock_ms));
        shell.update_after_exact_interval(FRAME_STEP);
        if step >= 2 {
            let root = shell.scene().root_layer().expect("explainer root layer");
            let scroll_col = find_scroll_column(root).expect("explainer scroll column");
            for (index, (before, after)) in sections_before
                .into_iter()
                .zip(scroll_col.children())
                .enumerate()
            {
                if index != 2 {
                    assert!(
                        after.changes().same_subtree(before),
                        "silk step {step}: off-screen Explainer section {index} changed while scrolling inside Silk"
                    );
                }
            }
        }
    }
    shell.pointer_released_at_time(Some(clock_ms));
}

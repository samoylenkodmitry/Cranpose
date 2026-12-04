// Measures recomposition and CPU time while touch-scrolling the real Explainer
// tab inside Paint and inside Silk (#2682).

#![allow(clippy::print_stdout, reason = "a benchmark prints its numbers")]

use std::time::{Duration, Instant};

use cranpose_app_shell::{AppShell, PointerSource};
use cranpose_core::location_key;
use cranpose_render_pixels::PixelsRenderer;
use desktop_app::app::{self, DemoTab, StartupSelection};

const VIEW_W: u32 = 1200;
const VIEW_H: u32 = 800;
const FRAME_STEP: Duration = Duration::from_millis(16);
const DEFAULT_FRAMES: usize = 20;

fn parse_frames() -> usize {
    std::env::args()
        .find_map(|item| item.strip_prefix("--frames=").and_then(|v| v.parse().ok()))
        .unwrap_or(DEFAULT_FRAMES)
}

fn mount_explainer() -> AppShell<PixelsRenderer> {
    let startup = StartupSelection {
        initial_tab: Some(DemoTab::Explainer),
        initial_shader_section: None,
    };
    let mut shell = AppShell::new(
        PixelsRenderer::new(),
        location_key(file!(), line!(), column!()),
        move || app::combined_app_with_startup(startup),
    );
    shell.set_buffer_size(VIEW_W, VIEW_H);
    shell.set_viewport(VIEW_W as f32, VIEW_H as f32);
    shell.set_pointer_source(PointerSource::Touch);
    shell.update();
    shell
}

fn swipe_up(shell: &mut AppShell<PixelsRenderer>, clock_ms: &mut i64, swipes: usize) {
    let x = VIEW_W as f32 * 0.5;
    let top_y = VIEW_H as f32 * 0.15;
    let bottom_y = VIEW_H as f32 * 0.85;
    for _ in 0..swipes {
        shell.set_cursor_at_time(x, bottom_y, Some(*clock_ms));
        shell.pointer_pressed_at_time(Some(*clock_ms));
        for step in 1..=10 {
            *clock_ms += 16;
            let frac = step as f32 * 0.1;
            shell.set_cursor_at_time(x, bottom_y + (top_y - bottom_y) * frac, Some(*clock_ms));
            shell.update_after_exact_interval(FRAME_STEP);
        }
        for _ in 0..6 {
            *clock_ms += 16;
            shell.set_cursor_at_time(x, top_y, Some(*clock_ms));
            shell.update_after_exact_interval(FRAME_STEP);
        }
        shell.pointer_released_at_time(Some(*clock_ms));
        shell.update_after_exact_interval(FRAME_STEP);
    }
}

fn measure_drag(
    shell: &mut AppShell<PixelsRenderer>,
    clock_ms: &mut i64,
    phase: &str,
    frames: usize,
) {
    let x = VIEW_W as f32 * 0.5;
    let mut y = VIEW_H as f32 * 0.85;
    shell.set_cursor_at_time(x, y, Some(*clock_ms));
    shell.pointer_pressed_at_time(Some(*clock_ms));
    // First drag step crosses touch slop and enters scroll motion.
    *clock_ms += 16;
    y -= 24.0;
    shell.set_cursor_at_time(x, y, Some(*clock_ms));
    shell.update_after_exact_interval(FRAME_STEP);

    let recomps_before = shell.fps_stats().recompositions;
    let step_dy = 360.0 / frames.max(1) as f32;
    let started = Instant::now();
    for _ in 0..frames {
        *clock_ms += 16;
        y -= step_dy;
        shell.set_cursor_at_time(x, y, Some(*clock_ms));
        shell.update_after_exact_interval(FRAME_STEP);
    }
    let elapsed = started.elapsed().as_nanos();
    let recomps = shell
        .fps_stats()
        .recompositions
        .saturating_sub(recomps_before);

    shell.pointer_released_at_time(Some(*clock_ms));
    shell.update_after_exact_interval(FRAME_STEP);

    println!(
        "{{\"benchmark\":\"explainer_scroll\",\"phase\":\"{phase}\",\"frames\":{frames},\"recompositions\":{recomps},\"ns_per_frame\":{}}}",
        elapsed / frames.max(1) as u128,
    );
}

fn main() {
    let frames = parse_frames();
    let mut shell = mount_explainer();
    let mut clock_ms = 16i64;
    for _ in 0..4 {
        shell.update_after_exact_interval(FRAME_STEP);
        clock_ms += 16;
    }

    measure_drag(&mut shell, &mut clock_ms, "paint_scroll", frames);

    // Drag down into Silk and settle before measuring steady Silk scroll.
    swipe_up(&mut shell, &mut clock_ms, 4);
    for _ in 0..4 {
        shell.update_after_exact_interval(FRAME_STEP);
        clock_ms += 16;
    }
    measure_drag(&mut shell, &mut clock_ms, "silk_scroll", frames);
}

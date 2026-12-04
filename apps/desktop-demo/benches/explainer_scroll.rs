// Measures recomposition and CPU time while touch-scrolling the real Explainer
// tab inside Paint and inside Silk (#2682).

#![allow(clippy::print_stdout, reason = "a benchmark prints its numbers")]

use std::time::{Duration, Instant};

use cranpose_app_shell::{AppShell, PointerSource};
use cranpose_core::location_key;
use cranpose_render_pixels::PixelsRenderer;
use cranpose_ui::{SemanticsNode, SemanticsRole};
use desktop_app::app::{self, DemoTab, StartupSelection};

const VIEW_W: u32 = 1200;
const VIEW_H: u32 = 800;
const FRAME_STEP: Duration = Duration::from_millis(16);
const DEFAULT_FRAMES: usize = 20;
const PAINT_ANCHOR: &str = "See it in action";
const SILK_ANCHOR: &str = "Send a gust";
const HOW_ANCHOR: &str = "How it works";

fn parse_frames() -> usize {
    std::env::args()
        .find_map(|item| item.strip_prefix("--frames=").and_then(|v| v.parse().ok()))
        .unwrap_or(DEFAULT_FRAMES)
}

fn find_text_y(node: &SemanticsNode, label: &str) -> Option<f32> {
    let matches = match &node.role {
        SemanticsRole::Text { value } => value.as_str() == label,
        _ => node.description.as_deref() == Some(label),
    };
    if matches {
        return Some(node.bounds.y);
    }
    node.children
        .iter()
        .find_map(|child| find_text_y(child, label))
}

fn text_y(shell: &mut AppShell<PixelsRenderer>, label: &str) -> Option<f32> {
    shell.set_semantics_enabled(true);
    let y = shell
        .semantics_tree()
        .and_then(|tree| find_text_y(tree.root(), label));
    shell.set_semantics_enabled(false);
    y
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

fn swipe_up(
    shell: &mut AppShell<PixelsRenderer>,
    clock_ms: &mut i64,
    swipes: usize,
    distance: f32,
) {
    let x = VIEW_W as f32 * 0.5;
    let bottom_y = VIEW_H as f32 * 0.85;
    let top_y = bottom_y - distance;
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
    distance: f32,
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

    let y_before = text_y(shell, PAINT_ANCHOR)
        .unwrap_or_else(|| panic!("{phase}: missing `{PAINT_ANCHOR}` before drag"));
    let recomps_before = shell.fps_stats().recompositions;
    let step_dy = distance / frames.max(1) as f32;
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
    let y_after = text_y(shell, PAINT_ANCHOR)
        .unwrap_or_else(|| panic!("{phase}: missing `{PAINT_ANCHOR}` after drag"));
    let scroll_delta = y_before - y_after;
    assert!(
        scroll_delta > distance * 0.75,
        "{phase}: drag did not scroll content (y_before={y_before:.1}, y_after={y_after:.1}, delta={scroll_delta:.1})"
    );
    assert_eq!(
        recomps, 0,
        "{phase}: steady scroll inside one Explainer section must not recompose (got {recomps})"
    );

    println!(
        "{{\"benchmark\":\"explainer_scroll\",\"phase\":\"{phase}\",\"frames\":{frames},\"scroll_delta\":{scroll_delta:.1},\"recompositions\":{recomps},\"ns_per_frame\":{}}}",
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

    let paint_y = text_y(&mut shell, PAINT_ANCHOR).expect("Paint anchor must be visible at start");
    assert!(
        paint_y > 0.0 && paint_y < VIEW_H as f32,
        "Paint anchor outside initial viewport: y={paint_y:.1}"
    );
    assert!(
        text_y(&mut shell, SILK_ANCHOR).is_none(),
        "Silk must not be mounted during paint_scroll"
    );
    measure_drag(&mut shell, &mut clock_ms, "paint_scroll", frames, 360.0);
    assert!(
        text_y(&mut shell, SILK_ANCHOR).is_none(),
        "paint_scroll should stay inside Paint without mounting Silk"
    );

    // Drag down into Silk past printed curtain mount and settle before timing.
    swipe_up(&mut shell, &mut clock_ms, 3, 560.0);
    swipe_up(&mut shell, &mut clock_ms, 1, 220.0);
    for _ in 0..4 {
        shell.update_after_exact_interval(FRAME_STEP);
        clock_ms += 16;
    }
    assert!(
        text_y(&mut shell, SILK_ANCHOR).is_some(),
        "Silk anchor must be mounted before silk_scroll"
    );
    let how_before = text_y(&mut shell, HOW_ANCHOR).expect("How anchor exists in article");
    assert!(
        how_before >= VIEW_H as f32,
        "How section must still be below viewport before silk_scroll: y={how_before:.1}"
    );
    measure_drag(&mut shell, &mut clock_ms, "silk_scroll", frames, 200.0);
    assert!(
        text_y(&mut shell, SILK_ANCHOR).is_some(),
        "silk_scroll should stay inside Silk"
    );
    let how_after = text_y(&mut shell, HOW_ANCHOR).expect("How anchor exists in article");
    assert!(
        how_after >= VIEW_H as f32,
        "silk_scroll should stay above How section: y={how_after:.1}"
    );
}

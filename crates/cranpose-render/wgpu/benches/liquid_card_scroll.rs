//! Scroll benchmark for stacked Liquid Glass cards and a keyboard snippet panel
//! sitting over thirty static glass key tiles under a 14 MiB memory budget.

#![allow(
    clippy::print_stderr,
    clippy::print_stdout,
    reason = "a benchmark prints its measurements"
)]

use cranpose_render_wgpu::{GpuTarget, WgpuRenderer};

#[path = "support/headless.rs"]
mod headless;

#[path = "../tests/support/liquid_scroll_scene.rs"]
mod liquid_scroll_scene;

use liquid_scroll_scene::{
    GlassUnderlay, KEYBOARD_BUDGET_BYTES, LiquidBackdrop, RowControl, ScrollScene, SnippetsFrame,
    run_scroll_scene,
};

const DEFAULT_WARMUP: u32 = 6;
const DEFAULT_FRAMES: u32 = 15;

fn arg_or(name: &str, default: u32) -> u32 {
    let prefix = format!("--{name}=");
    std::env::args()
        .find_map(|arg| {
            arg.strip_prefix(&prefix)
                .and_then(|value| value.parse().ok())
        })
        .unwrap_or(default)
}

fn create_renderer() -> Option<WgpuRenderer> {
    let (adapter, device, queue) = headless::create_device(
        "liquid_card_scroll",
        headless::DeviceLimits::Adapter,
        wgpu::PowerPreference::HighPerformance,
    )?;
    let mut renderer = WgpuRenderer::new(&[]);
    renderer.init_gpu_compiling_inline_for_tests(GpuTarget::on_adapter(
        &adapter,
        device,
        queue,
        wgpu::TextureFormat::Rgba8Unorm,
    ));
    Some(renderer)
}

fn main() {
    let warmup = arg_or("warmup", DEFAULT_WARMUP);
    let frames = arg_or("frames", DEFAULT_FRAMES);
    let cases = [
        (
            "liquid_16_solid_light",
            ScrollScene::LiquidCards(LiquidBackdrop::Solid, RowControl::Plain),
        ),
        (
            "liquid_16_aurora_edge",
            ScrollScene::LiquidCards(LiquidBackdrop::AuroraWithEdge, RowControl::Plain),
        ),
        (
            "liquid_16_aurora_edge_toggles",
            ScrollScene::LiquidCards(LiquidBackdrop::AuroraWithEdge, RowControl::WithToggle),
        ),
        (
            "snippets_bare_14mb",
            ScrollScene::Snippets {
                underlay: GlassUnderlay::None,
                frame: SnippetsFrame::Full,
                alpha_u8: 250,
                budget_bytes: Some(KEYBOARD_BUDGET_BYTES),
            },
        ),
        (
            "snippets_over_30_glass_14mb",
            ScrollScene::Snippets {
                underlay: GlassUnderlay::ThirtyKeys,
                frame: SnippetsFrame::Full,
                alpha_u8: 250,
                budget_bytes: Some(KEYBOARD_BUDGET_BYTES),
            },
        ),
        (
            "snippets_opaque_over_30_glass_14mb",
            ScrollScene::Snippets {
                underlay: GlassUnderlay::ThirtyKeys,
                frame: SnippetsFrame::Full,
                alpha_u8: 255,
                budget_bytes: Some(KEYBOARD_BUDGET_BYTES),
            },
        ),
        (
            "snippets_partial_opaque_over_30_glass_14mb",
            ScrollScene::Snippets {
                underlay: GlassUnderlay::ThirtyKeys,
                frame: SnippetsFrame::Partial,
                alpha_u8: 255,
                budget_bytes: Some(KEYBOARD_BUDGET_BYTES),
            },
        ),
    ];
    for (name, scene) in cases {
        let Some(renderer) = create_renderer() else {
            eprintln!("liquid_card_scroll: no headless adapter available");
            return;
        };
        let sample = run_scroll_scene(renderer, scene, warmup, frames, |_, _, _| {});
        let stats = &sample.stats;
        println!(
            "case={name} med_ms={:.2} passes={} pass_mp={:.2} copy={} stages={} iso={} blur_passes={} blur_mp={:.2} backdrop_hits={} backdrop_misses={} shadow_hits={} shadow_misses={} shadow_mb={:.1} offscreen_news={} draw_calls={}",
            sample.median_ms,
            stats.pass_count,
            stats.pass_pixels as f64 / 1e6,
            stats.copy_count,
            stats.stages,
            stats.isolated_layer_renders,
            stats.blur_passes,
            stats.blur_pixels as f64 / 1e6,
            stats.layer_cache_hits_by_kind[1],
            stats.layer_cache_misses_by_kind[1],
            stats.shadow_shape_cache_hits,
            stats.shadow_shape_cache_misses,
            stats.shadow_surface_bytes as f64 / (1024.0 * 1024.0),
            stats.offscreen_news,
            stats.draw_calls,
        );
    }
}

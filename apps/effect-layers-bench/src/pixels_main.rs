#![forbid(unsafe_code)]
#![allow(
    clippy::print_stderr,
    clippy::print_stdout,
    reason = "a benchmark prints its measurements"
)]

use std::io::{self, Read as _, Write as _};

use cranpose::{SystemTheme, framebuffer::Framebuffer};
use effect_layers_bench::{
    DEFAULT_DENSITY, DEFAULT_LAYERS, DEFAULT_SHADER_VARIANTS, EffectLayersScreen, EffectLayersSpec,
    FrameSample, LaunchMetadata, LaunchTracker, WATCH_LOGICAL_HEIGHT, WATCH_LOGICAL_WIDTH,
    distinct_rgba_samples, has_flag, parse_arg, proc_status_footprint, str_arg,
};

const FRAME_NANOS: u64 = 16_666_667;

fn main() {
    let platform = str_arg("platform").unwrap_or_else(|| "watchos-sim-pixels".to_owned());
    let start = str_arg("start").unwrap_or_else(|| "first".to_owned());
    let layers = parse_arg("layers", DEFAULT_LAYERS);
    let shader_variants = parse_arg("shader-variants", DEFAULT_SHADER_VARIANTS);
    let rest_frames = parse_arg("rest-frames", 6).max(3);
    let hold_for_stdin = has_flag("hold-for-stdin");
    let verify_pixels = has_flag("verify-pixels");

    let scale = DEFAULT_DENSITY as u32;
    let width = WATCH_LOGICAL_WIDTH * scale;
    let height = WATCH_LOGICAL_HEIGHT * scale;
    let mut pixels = vec![0u8; (width as usize) * (height as usize) * 4];
    let spec = EffectLayersSpec {
        layers,
        shader_variants,
    };

    let mut framebuffer = Framebuffer::new(
        width,
        height,
        DEFAULT_DENSITY,
        SystemTheme::Dark,
        &[],
        move || EffectLayersScreen(spec),
    )
    .expect("create CPU framebuffer");
    framebuffer.set_active(true);

    let tracker = run_pixels_frames(&mut framebuffer, &mut pixels, width, rest_frames);
    let (resting_fp, peak_fp, source) = match proc_status_footprint() {
        Some((rss, hwm)) => (Some(rss), Some(hwm), "proc_status_rss_hwm"),
        None => (None, None, "external"),
    };
    let report = tracker.finish(
        LaunchMetadata {
            platform,
            start,
            adapter: "cranpose-render-pixels (Cpu)".to_owned(),
            backend: "Pixels".to_owned(),
            width,
            height,
            density: DEFAULT_DENSITY,
            layers,
            shader_variants,
            rest_frames,
            pid: std::process::id(),
        },
        resting_fp,
        peak_fp,
        source,
        Some(0),
    );
    println!("{}", report.to_json_line());
    let _ = io::stdout().flush();

    if hold_for_stdin {
        let mut buf = [0u8; 1];
        let _ = io::stdin().read(&mut buf);
    }

    if verify_pixels {
        let colors = distinct_rgba_samples(&pixels, width, height, (width as usize) * 4);
        assert!(
            colors >= 8,
            "effect-layers-launch-pixels rendered too few distinct colors ({colors})"
        );
        eprintln!("pixel_verify distinct_sample_colors={colors}");
    }
}

fn run_pixels_frames(
    framebuffer: &mut Framebuffer,
    pixels: &mut [u8],
    width: u32,
    rest_frames: usize,
) -> LaunchTracker {
    let mut scratch = vec![0u8; pixels.len()];
    let mut areas = Vec::new();
    let mut tracker = LaunchTracker::new();
    let total_frames = 3 + rest_frames;
    for frame in 0..total_frames {
        let mut passes = 0u32;
        if framebuffer.tick((frame as u64) * FRAME_NANOS) {
            framebuffer.changed_areas(&mut areas);
            for area in &areas {
                let area_bytes = (area.width as usize) * (area.height as usize) * 4;
                framebuffer.draw_area(*area, &mut scratch[..area_bytes]);
                blit_area(pixels, width as usize, *area, &scratch[..area_bytes]);
                passes = passes.saturating_add(1);
            }
        }
        framebuffer.run_pending_tasks();
        if let Some((rss, hwm)) = proc_status_footprint() {
            tracker.note_footprint_sample(rss.max(hwm));
        }
        if frame == 0 {
            tracker.settled_frame = Some(0);
        }
        tracker.record(
            FrameSample {
                pass_count: passes,
                layer_cache_misses: 0,
                layer_cache_hits: 0,
                pipelines_created: 0,
                retained_texture_bytes: 0,
                transient_texture_bytes: 0,
                layer_cache_bytes: 0,
                layer_cache_size: 0,
                offscreen_pool_bytes: 0,
                gpu_allocated_bytes: 0,
                wasm_memory_bytes: 0,
            },
            if frame >= 3 {
                effect_layers_bench::FramePhase::Resting
            } else {
                effect_layers_bench::FramePhase::Settling
            },
        );
    }
    tracker
}

fn blit_area(dst: &mut [u8], dst_width: usize, area: cranpose::framebuffer::PixelRect, src: &[u8]) {
    let row_bytes = (area.width as usize) * 4;
    for row in 0..(area.height as usize) {
        let dst_y = (area.y as usize) + row;
        let dst_at = (dst_y * dst_width + (area.x as usize)) * 4;
        let src_at = row * row_bytes;
        if let (Some(dst_slice), Some(src_slice)) = (
            dst.get_mut(dst_at..dst_at + row_bytes),
            src.get(src_at..src_at + row_bytes),
        ) {
            dst_slice.copy_from_slice(src_slice);
        }
    }
}

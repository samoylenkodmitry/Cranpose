#![forbid(unsafe_code)]
#![allow(
    clippy::print_stderr,
    clippy::print_stdout,
    reason = "a benchmark prints its measurements"
)]

use std::{
    io::{self, Read as _, Write as _},
    time::{Duration, Instant},
};

use cranpose::{SystemTheme, framebuffer::Framebuffer};
use effect_layers_bench::{
    DEFAULT_DENSITY, DEFAULT_DENSITY_SCALE, DEFAULT_LAYERS, DEFAULT_SHADER_VARIANTS,
    DEFAULT_SPAN_SECS, EffectLayersScreen, EffectLayersSpec, FootprintSnapshot, FramePhase,
    FrameSample, LaunchMetadata, LaunchTracker, StepOutcome, WATCH_LOGICAL_HEIGHT,
    WATCH_LOGICAL_WIDTH, distinct_rgba_samples, elapsed_ms_u64, has_flag, parse_arg,
    proc_status_footprint, str_arg,
};

const STARTUP_FRAMES: usize = 3;
const MEMORY_POLL_INTERVAL_MS: u64 = 100;

fn main() {
    let process_start = Instant::now();
    let platform = str_arg("platform").unwrap_or_else(|| "watchos-sim-pixels".to_owned());
    let start = str_arg("start").unwrap_or_else(|| "first".to_owned());
    let layers = parse_arg("layers", DEFAULT_LAYERS);
    let shader_variants = parse_arg("shader-variants", DEFAULT_SHADER_VARIANTS);
    let rest_frames = parse_arg("rest-frames", 6).max(STARTUP_FRAMES);
    let span_secs = parse_arg("span-secs", DEFAULT_SPAN_SECS);
    assert!(span_secs >= 1, "span-secs must be at least 1");
    let hold_for_stdin = has_flag("hold-for-stdin");
    let verify_pixels = has_flag("verify-pixels");

    let width = WATCH_LOGICAL_WIDTH * DEFAULT_DENSITY_SCALE;
    let height = WATCH_LOGICAL_HEIGHT * DEFAULT_DENSITY_SCALE;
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

    let (tracker, span_elapsed_ms) = run_pixels_span(
        process_start,
        &mut framebuffer,
        &mut pixels,
        width,
        span_secs,
        rest_frames,
    );
    let (resting_fp, peak_fp, source) = match proc_status_footprint() {
        Some((rss, hwm)) => (Some(rss), Some(hwm), "proc_status_rss_hwm"),
        None => (None, None, "external"),
    };
    let inline_colors = if verify_pixels && !hold_for_stdin {
        Some(check_distinct_colors(&pixels, width, height))
    } else {
        None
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
            span_secs,
            pid: std::process::id(),
        },
        span_elapsed_ms,
        &FootprintSnapshot {
            resting_bytes: resting_fp,
            kernel_peak_bytes: peak_fp,
            source,
            gpu_resting_override: Some(0),
        },
        inline_colors,
    );
    println!("{}", report.to_json_line());
    drop(io::stdout().flush());

    if hold_for_stdin {
        let mut buf = [0u8; 1];
        drop(io::stdin().read(&mut buf));
        if verify_pixels {
            let colors = check_distinct_colors(&pixels, width, height);
            eprintln!("pixel_verify distinct_sample_colors={colors}");
        }
    }
}

fn check_distinct_colors(pixels: &[u8], width: u32, height: u32) -> usize {
    let colors = distinct_rgba_samples(pixels, width, height, (width as usize) * 4);
    assert!(
        colors >= 8,
        "effect-layers-launch-pixels rendered too few distinct colors ({colors})"
    );
    colors
}

fn run_pixels_span(
    process_start: Instant,
    framebuffer: &mut Framebuffer,
    pixels: &mut [u8],
    width: u32,
    span_secs: u32,
    rest_frames: usize,
) -> (LaunchTracker, u64) {
    let span = Duration::from_secs(u64::from(span_secs));
    let span_ms = u64::from(span_secs) * 1000;
    let mut scratch = vec![0u8; pixels.len()];
    let mut areas = Vec::new();
    let mut tracker = LaunchTracker::new(span_secs, rest_frames);
    let mut iterations = 0usize;
    let mut last_mem_poll_ms = 0u64;

    while process_start.elapsed() < span {
        let tick_ns = u64::try_from(process_start.elapsed().as_nanos()).unwrap_or(u64::MAX);
        let mut passes = 0u32;
        if framebuffer.tick(tick_ns) {
            framebuffer.changed_areas(&mut areas);
            for area in &areas {
                let area_bytes = (area.width as usize) * (area.height as usize) * 4;
                framebuffer.draw_area(*area, &mut scratch[..area_bytes]);
                blit_area(pixels, width as usize, *area, &scratch[..area_bytes]);
                passes = passes.saturating_add(1);
            }
        }
        framebuffer.run_pending_tasks();
        let elapsed_ms = elapsed_ms_u64(process_start.elapsed());
        if elapsed_ms >= span_ms {
            break;
        }
        let outcome = if passes > 0 {
            StepOutcome::Presented
        } else {
            StepOutcome::IdlePoll
        };
        let phase = if iterations >= STARTUP_FRAMES && tracker.total_frames > 0 {
            FramePhase::Resting
        } else {
            FramePhase::Settling
        };
        if iterations == 0
            || (phase == FramePhase::Settling && outcome == StepOutcome::Presented)
            || (phase == FramePhase::Resting && tracker.resting_checks() < rest_frames as u64)
            || elapsed_ms.saturating_sub(last_mem_poll_ms) >= MEMORY_POLL_INTERVAL_MS
        {
            last_mem_poll_ms = elapsed_ms;
            if let Some((rss, hwm)) = proc_status_footprint() {
                tracker.note_footprint_sample(rss.max(hwm));
            }
        }
        tracker.record(
            &FrameSample {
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
            phase,
            outcome,
            elapsed_ms,
        );
        if outcome == StepOutcome::Presented && tracker.settled_frame.is_none() {
            tracker.mark_settled_candidate(0, elapsed_ms);
        }
        if outcome == StepOutcome::IdlePoll {
            std::thread::yield_now();
        }
        iterations += 1;
    }

    let span_elapsed_ms = elapsed_ms_u64(process_start.elapsed()).max(span_ms);
    assert!(
        tracker.settled_frame.is_some(),
        "effect-layers-launch-pixels drew no frames within {span_secs}s"
    );
    assert!(
        tracker.resting_checks() >= rest_frames as u64,
        "effect-layers-launch-pixels recorded only {} resting checks within {span_secs}s (need {rest_frames})",
        tracker.resting_checks()
    );
    (tracker, span_elapsed_ms)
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

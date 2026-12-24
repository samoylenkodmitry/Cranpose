#![forbid(unsafe_code)]

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use cranpose_app_shell::AppShell;
use cranpose_render_wgpu::{
    CancelReason, GpuTarget, PresentOutcome, RenderStatsSnapshot, WgpuRenderer,
    optional_device_features, texture_2d_descriptor,
};
use effect_layers_bench::{
    EffectLayersSpec, FirstFrameMode, FootprintSnapshot, FramePhase, LaunchMetadata, LaunchTracker,
    ReuseState, SettleState, StepMemory, StepOutcome, init_effect_shell, record_wgpu_step,
    step_outcome,
};

fn stale_drawn_stats(
    pass_count: u32,
    misses: u32,
    hits: u32,
    pipelines_created: u64,
) -> RenderStatsSnapshot {
    RenderStatsSnapshot {
        submits: 1,
        submit_count: 1,
        pass_count,
        copy_count: 2,
        layer_cache_misses: misses,
        layer_cache_hits: hits,
        pipelines_created,
        retained_texture_bytes: 2_816_000,
        transient_texture_bytes: 512_000,
        layer_cache_bytes: 1_024_000,
        layer_cache_size: 8,
        offscreen_pool_bytes: 256_000,
        ..RenderStatsSnapshot::default()
    }
}

fn sample_metadata(rest_frames: usize, span_secs: u32) -> LaunchMetadata {
    LaunchMetadata {
        platform: "web-webgpu".to_owned(),
        start: "first".to_owned(),
        adapter: "test".to_owned(),
        backend: "BrowserWebGpu".to_owned(),
        width: 800,
        height: 880,
        density: 2.0,
        layers: 64,
        shader_variants: 16,
        rest_frames,
        span_secs,
        pid: 42,
    }
}

fn step_and_advance(
    tracker: &mut LaunchTracker,
    settle: &mut SettleState,
    present: PresentOutcome,
    stats: Option<&RenderStatsSnapshot>,
    mem: StepMemory,
    elapsed_ms: u64,
) -> (StepOutcome, bool) {
    let outcome = record_wgpu_step(tracker, present, stats, mem, settle.phase, elapsed_ms);
    let settled = settle
        .advance(tracker, outcome, None, stats, elapsed_ms)
        .expect("advance succeeds");
    (outcome, settled)
}

fn drive_settling_with_cancellations(
    tracker: &mut LaunchTracker,
    settle: &mut SettleState,
    mem: StepMemory,
    stale_high: &RenderStatsSnapshot,
) {
    // Frame 0 cancelled before any frame drew produces no stats and no presentation.
    assert_eq!(
        step_and_advance(
            tracker,
            settle,
            PresentOutcome::Cancelled(CancelReason::SubmitQueueFull),
            None,
            mem,
            10,
        ),
        (StepOutcome::Cancelled, false)
    );
    assert_eq!(tracker.total_frames, 0);
    assert_eq!(tracker.first_frame_ms, None);
    assert_eq!(tracker.idle_polls, 1);

    let mut warmup = stale_drawn_stats(4, 12, 3, 5);
    warmup.placeholder_draws = 1;
    assert_eq!(
        step_and_advance(
            tracker,
            settle,
            PresentOutcome::Presented,
            Some(&warmup),
            mem,
            40
        ),
        (StepOutcome::Presented, false)
    );
    // Queue-full cancellation leaves the prior frame's non-zero counters behind.
    assert_eq!(
        step_and_advance(
            tracker,
            settle,
            PresentOutcome::Cancelled(CancelReason::SubmitQueueFull),
            Some(stale_high),
            mem,
            55,
        ),
        (StepOutcome::Cancelled, false)
    );
    assert_eq!(tracker.total_frames, 1);
    assert_eq!(tracker.peak_passes, 4);
    assert_eq!(tracker.total_layer_cache_misses, 12);
    assert_eq!(tracker.total_layer_cache_hits, 3);
    assert_eq!(tracker.pipelines_created, 5);

    let settled = stale_drawn_stats(10, 6, 15, 11);
    assert_eq!(
        step_and_advance(
            tracker,
            settle,
            PresentOutcome::Presented,
            Some(&settled),
            mem,
            120
        ),
        (StepOutcome::Presented, true)
    );
    assert_eq!(settle.current_images(), 1);
    assert_eq!(
        step_and_advance(
            tracker,
            settle,
            PresentOutcome::NotRun,
            Some(stale_high),
            mem,
            140
        ),
        (StepOutcome::Cancelled, false)
    );
    assert_eq!(settle.phase, FramePhase::Settling);
    assert_eq!(settle.current_images(), 1);

    // Unchanged idle turn completes the settle streak without presenting.
    assert_eq!(
        step_and_advance(
            tracker,
            settle,
            PresentOutcome::Unchanged,
            Some(stale_high),
            mem,
            160,
        ),
        (StepOutcome::IdlePoll, true)
    );
    assert_eq!(settle.phase, FramePhase::Resting);
}

fn drive_resting_with_cancellations(
    tracker: &mut LaunchTracker,
    settle: &mut SettleState,
    mem: StepMemory,
    stale_high: &RenderStatsSnapshot,
) {
    // Resting cancellations do not satisfy resting checks or add stale passes.
    for reason in [CancelReason::SubmitQueueFull, CancelReason::DeviceLost] {
        assert_eq!(
            step_and_advance(
                tracker,
                settle,
                PresentOutcome::Cancelled(reason),
                Some(stale_high),
                mem,
                1_100,
            ),
            (StepOutcome::Cancelled, false)
        );
    }
    assert_eq!(tracker.resting_checks(), 0);
    assert_eq!(tracker.resting_frame_count, 0);
    assert_eq!(tracker.resting_idle_polls, 0);

    for tick in [1_200, 2_200, 3_200] {
        assert_eq!(
            step_and_advance(
                tracker,
                settle,
                PresentOutcome::Unchanged,
                Some(stale_high),
                mem,
                tick,
            ),
            (StepOutcome::IdlePoll, true)
        );
    }
    // Missing stats on cancellation preserve prior sampled texture bytes.
    let cancel_none = record_wgpu_step(
        tracker,
        PresentOutcome::Cancelled(CancelReason::SurfaceUnavailable),
        None,
        mem,
        settle.phase,
        3_500,
    );
    assert_eq!(cancel_none, StepOutcome::Cancelled);
}

#[test]
fn cancelled_and_idle_turns_ignore_stale_stats_and_do_not_count_as_presented() {
    let mut tracker = LaunchTracker::new(4, 3);
    let mut settle = SettleState::new(2);
    let mem = StepMemory {
        gpu_allocated_bytes: 3_328_000,
        wasm_memory_bytes: 4_194_304,
    };
    let stale_high = stale_drawn_stats(36, 99, 77, 99);

    drive_settling_with_cancellations(&mut tracker, &mut settle, mem, &stale_high);
    drive_resting_with_cancellations(&mut tracker, &mut settle, mem, &stale_high);

    let report = tracker.finish(
        sample_metadata(3, 4),
        4_000,
        &FootprintSnapshot {
            resting_bytes: Some(10_000_000),
            kernel_peak_bytes: Some(12_000_000),
            source: "test",
            gpu_resting_override: None,
        },
        Some(16),
    );
    assert_eq!(report.total_frames, 2);
    assert_eq!(report.fps_by_second, vec![2, 0, 0, 0]);
    assert_eq!(report.first_frame_ms, 40);
    assert_eq!(report.launch_duration_ms, 120);
    assert_eq!(report.settled_frame, 1);
    assert_eq!(report.resting_trace_start, 2);
    assert_eq!(report.first_frame_passes, vec![4, 10, 0, 0, 0]);
    assert_eq!(report.peak_passes, 10);
    assert_eq!(report.resting_passes, 0);
    assert_eq!(report.resting_frame_count, 0);
    assert_eq!(report.resting_idle_polls, 3);
    assert_eq!(report.idle_polls, 10);
    assert_eq!(report.total_layer_cache_misses, 18);
    assert_eq!(report.total_layer_cache_hits, 18);
    assert_eq!(report.pipelines_created, 11);
    assert_eq!(report.memory.resting_retained_texture_bytes, 2_816_000);

    let line = report.to_json_line();
    assert!(line.contains("\"total_frames\":2"));
    assert!(line.contains("\"fps_by_second\":[2,0,0,0]"));
    assert!(line.contains("\"first_frame_passes\":[4,10,0,0,0]"));
    assert!(line.contains("\"resting_passes\":0"));
    assert!(line.contains("\"peak_passes\":10"));
}

#[test]
fn step_outcome_only_presents_for_presented_variant() {
    let drawn = stale_drawn_stats(4, 1, 2, 3);
    let empty = RenderStatsSnapshot::default();
    assert_eq!(
        step_outcome(PresentOutcome::Presented, Some(&drawn)),
        StepOutcome::Presented
    );
    assert_eq!(
        step_outcome(PresentOutcome::Presented, Some(&empty)),
        StepOutcome::IdlePoll
    );
    assert_eq!(
        step_outcome(PresentOutcome::Presented, None),
        StepOutcome::IdlePoll
    );
    assert_eq!(
        step_outcome(PresentOutcome::Unchanged, Some(&drawn)),
        StepOutcome::IdlePoll
    );
    assert_eq!(
        step_outcome(PresentOutcome::NotRun, Some(&drawn)),
        StepOutcome::Cancelled
    );
    for reason in [
        CancelReason::RendererEpoch,
        CancelReason::SurfaceEpoch,
        CancelReason::Viewport,
        CancelReason::SurfaceUnavailable,
        CancelReason::DeviceError,
        CancelReason::NeedsWhole,
        CancelReason::DeviceLost,
        CancelReason::SubmitQueueFull,
    ] {
        assert_eq!(
            step_outcome(PresentOutcome::Cancelled(reason), Some(&drawn)),
            StepOutcome::Cancelled
        );
    }
}

#[test]
fn resting_pipeline_regression_errors_only_on_non_cancelled_steps() {
    let mut tracker = LaunchTracker::new(2, 2);
    let mut settle = SettleState::new(1);
    let settled = stale_drawn_stats(4, 1, 0, 2);
    let out = record_wgpu_step(
        &mut tracker,
        PresentOutcome::Presented,
        Some(&settled),
        StepMemory::default(),
        settle.phase,
        10,
    );
    assert_eq!(
        settle.advance(&mut tracker, out, None, Some(&settled), 10),
        Ok(true)
    );
    assert_eq!(settle.phase, FramePhase::Resting);

    let mut unsettled = stale_drawn_stats(4, 1, 0, 2);
    unsettled.placeholder_draws = 1;
    assert_eq!(
        settle.advance(
            &mut tracker,
            StepOutcome::Cancelled,
            None,
            Some(&unsettled),
            20
        ),
        Ok(false)
    );
    assert!(
        settle
            .advance(
                &mut tracker,
                StepOutcome::Presented,
                None,
                Some(&unsettled),
                30
            )
            .is_err()
    );
}

// The traced Windows second start: the settled frame lands in image 1, an
// idle poll finds image 1 current, and the frames after it catch images 2
// and 0 up. The launch rests only once image 0 was drawn too, so the
// catch-ups count as settling.
#[test]
fn a_launch_rests_once_each_swapchain_image_caught_up() {
    let mut tracker = LaunchTracker::new(2, 2);
    let mut settle = SettleState::new(3);
    let drawn = stale_drawn_stats(7, 4, 16, 29);
    let steps = [
        (1, PresentOutcome::Presented, FramePhase::Settling),
        (1, PresentOutcome::Unchanged, FramePhase::Settling),
        (2, PresentOutcome::Presented, FramePhase::Settling),
        (0, PresentOutcome::Presented, FramePhase::Resting),
    ];
    for (time, (image, present, phase)) in (10..).step_by(10).zip(steps) {
        let outcome = record_wgpu_step(
            &mut tracker,
            present,
            Some(&drawn),
            StepMemory::default(),
            settle.phase,
            time,
        );
        assert_eq!(
            settle.advance(&mut tracker, outcome, Some(image), Some(&drawn), time),
            Ok(true)
        );
        assert_eq!(settle.phase, phase, "after the step on image {image}");
    }
}

struct LiveTestHarness {
    device: Arc<wgpu::Device>,
    shell: AppShell<WgpuRenderer>,
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    phys_size: (u32, u32),
}

// Draws `frames`, each settled or not and with its hits of kept layers.
fn reuse_over(frames: &[(bool, u32)]) -> (ReuseState, Result<(), &'static str>) {
    let mut reuse = ReuseState::default();
    let result = frames.iter().try_for_each(|&(settled, hits)| {
        let mut stats = stale_drawn_stats(14, 0, hits, 28);
        stats.shape_pipeline_fallback_draws = u32::from(!settled);
        reuse.advance(StepOutcome::Presented, Some(&stats))
    });
    (reuse, result)
}

#[test]
fn reuse_frames_wait_for_the_pipelines_that_a_final_picture_still_compiles() {
    let landing = [(false, 42), (false, 42), (true, 0), (true, 42), (true, 42)];
    let (reuse, result) = reuse_over(&landing);
    assert_eq!((reuse.is_done(), result), (false, Ok(())));
    let (reuse, result) = reuse_over(&[&landing[..], &[(true, 42)]].concat());
    assert_eq!((reuse.is_done(), result), (true, Ok(())));
}

#[test]
fn reuse_frames_fail_when_a_pipeline_never_lands() {
    let frames = vec![(false, 42); ReuseState::MAX_FRAMES as usize];
    assert_eq!(reuse_over(&frames[1..]).1, Ok(()));
    assert_eq!(reuse_over(&frames).1, Err("reuse frames did not settle"));
}

#[test]
fn reuse_frames_fail_when_a_settled_one_loses_its_pipelines_or_its_layers() {
    assert_eq!(
        reuse_over(&[(true, 42), (false, 42)]).1,
        Err("settled reuse frames lost pipeline readiness")
    );
    assert_eq!(
        reuse_over(&[(true, 0), (true, 42), (true, 0)]).1,
        Err("settled reuse frames read no kept layer")
    );
}

fn open_live_test_harness() -> Option<LiveTestHarness> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::LowPower,
        compatible_surface: None,
        force_fallback_adapter: false,
        ..Default::default()
    }))
    .ok()?;
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("launch-counting-test"),
        required_features: optional_device_features(&adapter),
        required_limits: wgpu::Limits::default().using_resolution(adapter.limits()),
        ..Default::default()
    }))
    .expect("request headless device");
    let device = Arc::new(device);
    let queue = Arc::new(queue);
    let format = if cfg!(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "windows"
    )) {
        wgpu::TextureFormat::Bgra8Unorm
    } else {
        wgpu::TextureFormat::Rgba8Unorm
    };
    let phys_size = (256, 256);
    let shell = init_effect_shell(
        GpuTarget::on_adapter(&adapter, Arc::clone(&device), Arc::clone(&queue), format),
        EffectLayersSpec {
            layers: 4,
            shader_variants: 1,
        },
        phys_size,
        FirstFrameMode::Standard,
    );
    let texture = device.create_texture(&texture_2d_descriptor(
        Some("launch-counting-swapchain"),
        phys_size,
        format,
        wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST
            | wgpu::TextureUsages::TEXTURE_BINDING,
    ));
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    Some(LiveTestHarness {
        device,
        shell,
        texture,
        view,
        phys_size,
    })
}

fn settle_and_verify_idle_poll(
    harness: &mut LiveTestHarness,
    tracker: &mut LaunchTracker,
    settle: &mut SettleState,
    start: Instant,
) {
    let mut drawn = false;
    while settle.phase != FramePhase::Resting && start.elapsed() < Duration::from_secs(10) {
        harness.shell.update();
        let present = harness
            .shell
            .renderer()
            .render_swapchain_image_for_tests(&harness.texture, &harness.view, 0, 1, drawn)
            .expect("settling render succeeds");
        drop(harness.device.poll(wgpu::PollType::Poll));
        let stats = harness.shell.renderer().last_frame_stats();
        let (outcome, _) = step_and_advance(
            tracker,
            settle,
            present,
            stats.as_ref(),
            StepMemory::default(),
            100,
        );
        if outcome == StepOutcome::Presented {
            drawn = true;
        } else {
            std::thread::yield_now();
        }
    }
    assert_eq!(settle.phase, FramePhase::Resting, "shell should settle");
    assert!(tracker.total_frames >= 1);

    let mut saw_idle = false;
    while start.elapsed() < Duration::from_secs(10) {
        let presented_before = tracker.total_frames;
        let idle_before = tracker.idle_polls;
        let resting_idle_before = tracker.resting_idle_polls;
        harness.shell.update();
        let present = harness
            .shell
            .renderer()
            .render_swapchain_image_for_tests(&harness.texture, &harness.view, 0, 1, true)
            .expect("idle poll render succeeds");
        drop(harness.device.poll(wgpu::PollType::Poll));
        let stats = harness.shell.renderer().last_frame_stats();
        let outcome = record_wgpu_step(
            tracker,
            present,
            stats.as_ref(),
            StepMemory::default(),
            settle.phase,
            1_100,
        );
        if outcome == StepOutcome::IdlePoll {
            assert_eq!(tracker.total_frames, presented_before);
            assert_eq!(tracker.idle_polls, idle_before + 1);
            assert_eq!(tracker.resting_idle_polls, resting_idle_before + 1);
            saw_idle = true;
            break;
        }
        std::thread::yield_now();
    }
    assert!(saw_idle, "kept still scene should reach an idle poll");
    assert!(
        harness
            .shell
            .renderer()
            .shows_scene(harness.phys_size.0, harness.phys_size.1),
        "settled kept surface should report shows_scene"
    );
}

fn destroy_and_cancel(
    harness: &mut LiveTestHarness,
    forced_stats: RenderStatsSnapshot,
) -> (PresentOutcome, RenderStatsSnapshot) {
    harness.device.destroy();
    drop(harness.device.poll(wgpu::PollType::Poll));
    harness.shell.update();
    match harness.shell.renderer().render_swapchain_image_for_tests(
        &harness.texture,
        &harness.view,
        0,
        1,
        false,
    ) {
        Ok(outcome) => (outcome, forced_stats),
        Err(_) => {
            // Backends that withhold the destroy callback until a submit fails cancel the next draw.
            let prior = harness
                .shell
                .renderer()
                .last_frame_stats()
                .expect("stats remain after failed submission");
            harness.shell.update();
            let outcome = harness
                .shell
                .renderer()
                .render_swapchain_image_for_tests(&harness.texture, &harness.view, 0, 1, false)
                .expect("follow-up render after device loss cancels cleanly");
            (outcome, prior)
        }
    }
}

fn verify_device_lost_cancel(
    harness: &mut LiveTestHarness,
    tracker: &mut LaunchTracker,
    phase: FramePhase,
) {
    harness.shell.update();
    let forced = harness
        .shell
        .renderer()
        .render_swapchain_image_for_tests(&harness.texture, &harness.view, 0, 1, false)
        .expect("unkept redraw succeeds");
    assert_eq!(forced, PresentOutcome::Presented);
    let forced_stats = harness
        .shell
        .renderer()
        .last_frame_stats()
        .expect("stats after redraw");
    assert!(forced_stats.submits > 0 || forced_stats.pass_count > 0);
    assert_eq!(
        record_wgpu_step(
            tracker,
            forced,
            Some(&forced_stats),
            StepMemory::default(),
            phase,
            2_100,
        ),
        StepOutcome::Presented
    );

    let before = (
        tracker.total_frames,
        tracker.fps_by_second.clone(),
        tracker.peak_passes,
        tracker.resting_passes,
        tracker.total_layer_cache_misses,
        tracker.total_layer_cache_hits,
        tracker.resting_frame_count,
        tracker.resting_idle_polls,
        tracker.idle_polls,
    );
    let (cancel_present, stats_before_cancel) = destroy_and_cancel(harness, forced_stats);
    assert_eq!(
        cancel_present,
        PresentOutcome::Cancelled(CancelReason::DeviceLost)
    );
    let stale_stats = harness
        .shell
        .renderer()
        .last_frame_stats()
        .expect("stale stats remain present after cancellation");
    assert_eq!(stale_stats, stats_before_cancel);
    assert!(
        stale_stats.submits > 0
            || stale_stats.pass_count > 0
            || stale_stats.layer_cache_hits > 0
            || stale_stats.draw_calls > 0
    );
    assert_eq!(
        record_wgpu_step(
            tracker,
            cancel_present,
            Some(&stale_stats),
            StepMemory::default(),
            phase,
            3_100,
        ),
        StepOutcome::Cancelled
    );
    assert_eq!(tracker.total_frames, before.0);
    assert_eq!(tracker.fps_by_second, before.1);
    assert_eq!(tracker.peak_passes, before.2);
    assert_eq!(tracker.resting_passes, before.3);
    assert_eq!(tracker.total_layer_cache_misses, before.4);
    assert_eq!(tracker.total_layer_cache_hits, before.5);
    assert_eq!(tracker.resting_frame_count, before.6);
    assert_eq!(tracker.resting_idle_polls, before.7);
    assert_eq!(tracker.idle_polls, before.8 + 1);
}

#[test]
fn live_renderer_idle_and_device_lost_draws_do_not_increment_presentations() {
    let Some(mut harness) = open_live_test_harness() else {
        return;
    };
    let mut tracker = LaunchTracker::new(4, 3);
    let mut settle = SettleState::new(1);
    settle_and_verify_idle_poll(&mut harness, &mut tracker, &mut settle, Instant::now());
    verify_device_lost_cancel(&mut harness, &mut tracker, settle.phase);
}

#[cfg(target_os = "macos")]
fn read_gate_adjusted_resting_bytes(gpu_allocated: u64) -> u64 {
    let gate_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("scripts")
        .join("perf");
    let pid = std::process::id().to_string();
    let gpu = gpu_allocated.to_string();
    let script = "\
import sys
sys.path.insert(0, sys.argv[1])
import effect_launch_gate as gate
resting, _, source, _, _ = gate.read_darwin_footprint_excl_driver_gfx(int(sys.argv[2]), int(sys.argv[3]))
assert source == 'footprint_excl_driver_gfx', source
print(resting)
";
    let output = std::process::Command::new("python3")
        .arg("-c")
        .arg(script)
        .arg(&gate_dir)
        .arg(&pid)
        .arg(&gpu)
        .output()
        .expect("invoke python3 effect_launch_gate footprint helper");
    assert!(
        output.status.success(),
        "read_darwin_footprint_excl_driver_gfx failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout)
        .trim()
        .parse::<u64>()
        .expect("parse adjusted resting bytes")
}

#[cfg(target_os = "macos")]
fn fill_incompressible_chunk(chunk: &mut [u8], seed: u32) {
    let mut state = seed.wrapping_add(0x9e37_79b9);
    for word in chunk.as_chunks_mut::<4>().0 {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        *word = state.to_le_bytes();
    }
}

#[cfg(target_os = "macos")]
#[test]
fn metal_device_allocated_bytes_tracks_real_allocations_and_footprint_catches_leak() {
    const LEAK_BYTES: usize = 24 * 1024 * 1024;
    const MIN_OBSERVED_DELTA: u64 = 18 * 1024 * 1024;
    const CHUNK_BYTES: usize = 1024 * 1024;

    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::METAL,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    let adapters = pollster::block_on(instance.enumerate_adapters(wgpu::Backends::METAL));
    assert!(
        !adapters.is_empty(),
        "expected at least one Metal adapter on macOS"
    );
    for (idx, adapter) in adapters.iter().enumerate() {
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("metal-leak-regression"),
            ..Default::default()
        }))
        .expect("request Metal device");

        let base_anchor = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("baseline-anchor"),
            size: 64 * 1024,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        queue.write_buffer(&base_anchor, 0, &[1u8; 64 * 1024]);
        let _: Option<wgpu::SubmissionIndex> = queue.submit([]);
        drop(device.poll(wgpu::PollType::wait_indefinitely()));

        let base_gpu = device
            .current_allocated_bytes()
            .expect("Metal currentAllocatedSize available on renderer device");
        assert!(base_gpu > 0, "baseline Metal allocation must be positive");
        let base_resting = read_gate_adjusted_resting_bytes(base_gpu);

        // Allocate a real 24 MiB private GPU buffer populated via staged writes so
        // physical Metal memory is committed and cannot be zero-compressed away.
        let leaked = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("real-gpu-leak"),
            size: LEAK_BYTES as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        {
            let mut chunk = vec![0u8; CHUNK_BYTES];
            let mut offset = 0usize;
            while offset < LEAK_BYTES {
                let seed = u32::try_from(offset / CHUNK_BYTES).unwrap_or(0);
                fill_incompressible_chunk(&mut chunk, seed);
                queue.write_buffer(&leaked, offset as u64, &chunk);
                offset += CHUNK_BYTES;
            }
            let _: Option<wgpu::SubmissionIndex> = queue.submit([]);
        }
        drop(device.poll(wgpu::PollType::wait_indefinitely()));

        let leaked_gpu = device
            .current_allocated_bytes()
            .expect("Metal currentAllocatedSize available after allocation");
        let gpu_delta = leaked_gpu.saturating_sub(base_gpu);
        assert!(
            gpu_delta >= MIN_OBSERVED_DELTA,
            "adapter {idx} ({:?}): expected GPU allocation delta >= {MIN_OBSERVED_DELTA}, got {gpu_delta} (base={base_gpu}, leaked={leaked_gpu})",
            adapter.get_info().name
        );

        let leaked_resting = read_gate_adjusted_resting_bytes(leaked_gpu);
        let resting_delta = leaked_resting.saturating_sub(base_resting);
        assert!(
            resting_delta >= MIN_OBSERVED_DELTA,
            "adapter {idx} ({:?}): footprint_excl_driver_gfx hid a real GPU leak (delta={resting_delta}, base={base_resting}, leaked={leaked_resting}, gpu_delta={gpu_delta})",
            adapter.get_info().name
        );

        drop(leaked);
        let _: Option<wgpu::SubmissionIndex> = queue.submit([]);
        drop(device.poll(wgpu::PollType::wait_indefinitely()));
        let after_drop_gpu = device
            .current_allocated_bytes()
            .expect("Metal currentAllocatedSize available after drop");
        assert!(
            leaked_gpu.saturating_sub(after_drop_gpu) >= MIN_OBSERVED_DELTA,
            "adapter {idx}: expected GPU allocation to drop after releasing buffer (leaked={leaked_gpu}, after={after_drop_gpu})"
        );
        drop(base_anchor);
    }
}

#[cfg(not(any(target_os = "macos", target_os = "ios")))]
#[test]
fn metal_device_allocated_bytes_is_none_on_non_apple_backends() {
    let Some(harness) = open_live_test_harness() else {
        return;
    };
    assert_eq!(
        harness.device.current_allocated_bytes(),
        None,
        "non-Apple backends must report Metal device memory as unavailable"
    );
}

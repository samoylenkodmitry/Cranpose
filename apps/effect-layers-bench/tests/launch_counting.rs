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
    SettleState, StepMemory, StepOutcome, init_effect_shell, record_wgpu_step, step_outcome,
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
        .advance(tracker, outcome, stats, elapsed_ms)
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
    assert_eq!(settle.streak, 1);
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
    assert_eq!(settle.streak, 1);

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
        settle.advance(&mut tracker, out, Some(&settled), 10),
        Ok(true)
    );
    assert_eq!(settle.phase, FramePhase::Resting);

    let mut unsettled = stale_drawn_stats(4, 1, 0, 2);
    unsettled.placeholder_draws = 1;
    assert_eq!(
        settle.advance(&mut tracker, StepOutcome::Cancelled, Some(&unsettled), 20),
        Ok(false)
    );
    assert!(
        settle
            .advance(&mut tracker, StepOutcome::Presented, Some(&unsettled), 30)
            .is_err()
    );
}

struct LiveTestHarness {
    device: Arc<wgpu::Device>,
    shell: AppShell<WgpuRenderer>,
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    phys_size: (u32, u32),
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

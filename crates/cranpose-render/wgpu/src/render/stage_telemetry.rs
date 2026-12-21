use web_time::Instant;

const DEFAULT_WGPU_RENDER_STAGE_TELEMETRY_THRESHOLD_MS: f64 = 4.0;

fn wgpu_render_stage_telemetry_threshold_ms() -> Option<f64> {
    let diagnostics = &cranpose_core::DIAGNOSTICS;
    diagnostics
        .wgpu_render_stage_telemetry_ms
        .threshold_ms()
        .or_else(|| {
            diagnostics
                .wgpu_render_stage_telemetry
                .is_set()
                .then_some(DEFAULT_WGPU_RENDER_STAGE_TELEMETRY_THRESHOLD_MS)
        })
}

pub(crate) fn instant_ms(start: Instant, end: Instant) -> f64 {
    end.duration_since(start).as_secs_f64() * 1000.0
}

// The start of a stage that runs many times a frame: `None` while stage
// telemetry is off, so the stage reads no clock.
pub(crate) fn timed_stage_start() -> Option<Instant> {
    wgpu_render_stage_telemetry_threshold_ms().map(|_| Instant::now())
}

// The milliseconds of a stage that `timed_stage_start` began, when it took
// long enough to log.
pub(crate) fn timed_stage_ms(start: Option<Instant>) -> Option<f64> {
    should_log_wgpu_render_stage(start?, Instant::now())
}

pub(crate) fn should_log_wgpu_render_stage(start: Instant, end: Instant) -> Option<f64> {
    let threshold_ms = wgpu_render_stage_telemetry_threshold_ms()?;
    let total_ms = instant_ms(start, end);
    (total_ms >= threshold_ms).then_some(total_ms)
}

pub(super) fn log_render_stage(render_start: Option<Instant>, after_graph: Option<Instant>) {
    if let (Some(render_start), Some(after_graph)) = (render_start, after_graph) {
        let after_stats = Instant::now();
        if let Some(total_ms) = should_log_wgpu_render_stage(render_start, after_stats) {
            log::warn!(
                "[wgpu-render-stage:render] total_ms={total_ms:.2} graph_ms={:.2} cleanup_stats_ms={:.2}",
                instant_ms(render_start, after_graph),
                instant_ms(after_graph, after_stats),
            );
        }
    }
}

pub(super) fn log_gpu_init_ready(
    backend: wgpu::Backend,
    started: Instant,
    effects: std::time::Duration,
) {
    let ready = started.elapsed().as_micros().saturating_add(50) / 100;
    let effects = effects.as_micros().saturating_add(50) / 100;
    log::info!(
        "[gpu-init] {backend:?} renderer ready in {}.{} ms (effects {}.{} ms)",
        ready / 10,
        ready % 10,
        effects / 10,
        effects % 10,
    );
}

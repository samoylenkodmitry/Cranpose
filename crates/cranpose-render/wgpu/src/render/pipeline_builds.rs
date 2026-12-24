use std::fmt::Display;

use web_time::Instant;

use super::instant_ms;

pub(crate) fn create_render_pipeline_logged<'a>(
    device: &wgpu::Device,
    cache: Option<&'a wgpu::PipelineCache>,
    tag: impl Display,
    mut descriptor: wgpu::RenderPipelineDescriptor<'a>,
) -> wgpu::RenderPipeline {
    descriptor.cache = cache;
    build_pipeline_logged(tag, || device.create_render_pipeline(&descriptor))
}

// `tag` is written only where a debug log shows it.
pub(crate) fn build_pipeline_logged<T>(tag: impl Display, build: impl FnOnce() -> T) -> T {
    let started = Instant::now();
    let pipeline = build();
    log::debug!(
        "[pipeline-create] {tag} {:.1}ms on {}",
        instant_ms(started, Instant::now()),
        std::thread::current().name().unwrap_or("unnamed thread"),
    );
    crate::thread_state::with(|state| {
        if state.off_frame_builds.get() || state.capture_builds.get() {
            PIPELINES_CREATED_OFF_FRAME.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        } else {
            PIPELINES_CREATED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            state.thread_builds.set(state.thread_builds.get() + 1);
        }
    });
    #[cfg(not(target_arch = "wasm32"))]
    crate::pipeline_disk_cache::note_change();
    pipeline
}

/// Pipelines this process has built on a thread that draws.
///
/// A build runs the backend's shader compiler, and whoever asks for one while
/// drawing waits for it there. A count that grows across an interaction names
/// work a person waited on, whatever the driver's own caches made a compile
/// cost on this machine. Builds handed to [`crate::pipeline_compiler`] are
/// counted apart, by [`pipelines_created_off_frame`]: they cost a frame
/// nothing.
static PIPELINES_CREATED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static PIPELINES_CREATED_OFF_FRAME: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);
static RUNTIME_MODULE_FALLBACKS: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);
static FIXED_WGSL_MODULES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Separate process-wide shader precompilation coverage counters.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ShaderCoverageStats {
    /// `RuntimeShader` modules compiled from WGSL source instead of a precompiled bundle or WebGL template.
    pub runtime_module_fallbacks: u64,
    /// Built-in fixed shader modules built from raw WGSL source instead of precompiled output.
    pub fixed_wgsl_modules: u64,
    /// Passthrough pipelines matched in a prebuilt Metal binary archive.
    pub binary_archive_hits: u64,
    /// Passthrough pipelines that missed registered prebuilt Metal binary archives.
    pub binary_archive_misses: u64,
    /// Driver pipelines built synchronously on a frame thread.
    pub driver_pipelines_on_frame: u64,
    /// Driver pipelines built asynchronously off the frame thread.
    pub driver_pipelines_off_frame: u64,
}

pub(crate) fn record_runtime_module_fallback() {
    RUNTIME_MODULE_FALLBACKS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
}

pub(crate) fn record_fixed_wgsl_module() {
    FIXED_WGSL_MODULES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
}

/// Returns split runtime shader-fallback, prebuilt-archive, and driver pipeline creation counts.
pub fn shader_coverage_stats() -> ShaderCoverageStats {
    let (binary_archive_hits, binary_archive_misses) =
        crate::precompiled_shaders::metal_archive_stats();
    ShaderCoverageStats {
        runtime_module_fallbacks: RUNTIME_MODULE_FALLBACKS
            .load(std::sync::atomic::Ordering::Relaxed),
        fixed_wgsl_modules: FIXED_WGSL_MODULES.load(std::sync::atomic::Ordering::Relaxed),
        binary_archive_hits,
        binary_archive_misses,
        driver_pipelines_on_frame: pipelines_created(),
        driver_pipelines_off_frame: pipelines_created_off_frame(),
    }
}

/// Declares that pipelines built on this thread are built away from any
/// frame. The compiler thread says so once, when it starts.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn mark_thread_off_frame() {
    crate::thread_state::with(|state| state.off_frame_builds.set(true));
}

// Runs `build`, whose pipeline a capture needs beside those of its frame. A
// capture blocks until its pixels are read, so no frame waits for the build.
pub(crate) fn build_for_capture<T>(build: impl FnOnce() -> T) -> T {
    crate::thread_state::with(|state| state.capture_builds.set(true));
    let built = build();
    crate::thread_state::with(|state| state.capture_builds.set(false));
    built
}

/// The pipelines this process has built on a thread that draws, since it started. A count
/// that grows during an interaction names a shader compile a frame waited for.
pub fn pipelines_created() -> u64 {
    PIPELINES_CREATED.load(std::sync::atomic::Ordering::Relaxed)
}

/// Pipelines built away from every frame: on the compiler thread, or ahead of
/// a captured frame for the capture alone.
pub fn pipelines_created_off_frame() -> u64 {
    PIPELINES_CREATED_OFF_FRAME.load(std::sync::atomic::Ordering::Relaxed)
}

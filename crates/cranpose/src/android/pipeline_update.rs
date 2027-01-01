#![expect(unsafe_code, reason = "JNI and NDK calls into the Android system")]
//! Android tells an updated app so (`MY_PACKAGE_REPLACED`), and its
//! receiver, `CranposePipelines`, runs here: the pipelines the app's last
//! launches drew are built for this build in the background, so its first
//! launch after the update finds them in the driver cache.

use std::{
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

use cranpose_render_wgpu::WgpuRenderer;
use jni::{
    EnvUnowned, Outcome,
    objects::{JClass, JString},
};
use web_time::Instant;

/// How long the receiver builds pipelines: Android ends a background
/// broadcast after a minute.
const PREPARE_TIMEOUT: Duration = Duration::from_secs(50);

/// Whether the app launched in this process: its own first frames then
/// build what is left, and the receiver's builds would only hold them, since
/// a Mali driver compiles largely one pipeline at a time.
static APP_LAUNCHED: AtomicBool = AtomicBool::new(false);

/// Stops the pipelines being prepared after an update: the app launched.
pub(crate) fn note_app_launched() {
    APP_LAUNCHED.store(true, Ordering::Release);
}

#[doc(hidden)]
#[unsafe(no_mangle)]
pub(crate) extern "system" fn Java_dev_cranpose_android_CranposePipelines_nativePrepareAfterUpdate<
    'local,
>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    data_dir: JString<'local>,
) {
    super::init_logging(super::DEFAULT_LOG_TAG);
    match env
        .with_env(|env| data_dir.try_to_string(env))
        .into_outcome()
    {
        Outcome::Ok(data_dir) => prepare_after_update(Path::new(&data_dir)),
        Outcome::Err(_) | Outcome::Panic(_) => {
            log::warn!("[pipeline-cache] the app's data directory did not decode");
        }
    }
}

/// Builds the pipelines the cache file in `data_dir` records on the device
/// the app draws with, and writes them back for this build.
fn prepare_after_update(data_dir: &Path) {
    let started = Instant::now();
    super::keep_pipeline_cache_in(data_dir);
    let gpu = match super::device::shared_gpu(crate::app_launcher::AndroidGpuBackend::Vulkan) {
        Ok(gpu) => gpu,
        Err(error) => {
            log::warn!("[pipeline-cache] no device to prepare pipelines on: {error}");
            return;
        }
    };
    let info = gpu.adapter.get_info();
    if info.backend != wgpu::Backend::Vulkan {
        log::info!(
            "[pipeline-cache] {:?} keeps no pipelines to prepare",
            info.backend
        );
        return;
    }
    let mut renderer = crate::gpu_memory_budget::apply(WgpuRenderer::default());
    renderer.init_gpu(cranpose_render_wgpu::GpuTarget {
        device: gpu.device,
        queue: gpu.queue,
        surface_format: wgpu::TextureFormat::Rgba8Unorm,
        adapter_backend: info.backend,
        adapter_downlevel: gpu.adapter.get_downlevel_capabilities().flags,
    });
    let built = renderer
        .prepare_recorded_pipelines(PREPARE_TIMEOUT, &|| APP_LAUNCHED.load(Ordering::Acquire));
    drop(renderer);
    log::info!(
        "[pipeline-cache] prepared the pipelines after an update in {:.0} ms{}",
        started.elapsed().as_secs_f64() * 1000.0,
        if built { "" } else { ", unfinished" },
    );
}

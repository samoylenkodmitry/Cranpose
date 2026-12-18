#[cfg(not(target_arch = "wasm32"))]
use std::cell::Cell;

#[cfg(not(target_arch = "wasm32"))]
use crate::present_handle::PresentHandle;
use crate::{
    DebugCpuAllocationStats, WgpuRendererError,
    render::{FrameSubmit, GpuRenderer},
};

// A renderer that draws on the calling thread, and the executor its frames go
// through.
pub(crate) struct SyncPresenter {
    pub(crate) renderer: GpuRenderer,
    pub(crate) submit: FrameSubmit,
}

trait ErasedSyncPresenter {
    fn as_sync(&self) -> &SyncPresenter;
    fn as_sync_mut(&mut self) -> &mut SyncPresenter;
}

impl ErasedSyncPresenter for SyncPresenter {
    fn as_sync(&self) -> &SyncPresenter {
        self
    }

    fn as_sync_mut(&mut self) -> &mut SyncPresenter {
        self
    }
}

// Holds `SyncPresenter` behind a crate-local trait object so downstream crates
// owning `WgpuRenderer` share one drop implementation for `GpuRenderer`.
pub(crate) struct SyncPresenterBox(Box<dyn ErasedSyncPresenter>);

impl SyncPresenterBox {
    pub(crate) fn new(sync: SyncPresenter) -> Self {
        Self(Box::new(sync))
    }
}

impl std::ops::Deref for SyncPresenterBox {
    type Target = SyncPresenter;

    #[inline]
    fn deref(&self) -> &Self::Target {
        self.0.as_sync()
    }
}

impl std::ops::DerefMut for SyncPresenterBox {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.0.as_sync_mut()
    }
}

pub(crate) enum PresentBackend {
    None,
    Sync(SyncPresenterBox),
    #[cfg(not(target_arch = "wasm32"))]
    Threaded(PresentHandle),
}

impl PresentBackend {
    pub(crate) fn debug_cpu_allocation_stats(&self) -> DebugCpuAllocationStats {
        match self {
            Self::Sync(sync) => sync
                .renderer
                .debug_cpu_allocation_stats(&sync.submit.scratch),
            _ => DebugCpuAllocationStats::default(),
        }
    }

    // The synchronous renderer, or the error a call that needs one reports.
    pub(crate) fn sync_mut(&mut self) -> Result<&mut SyncPresenter, WgpuRendererError> {
        match self {
            Self::Sync(sync) => Ok(sync),
            _ => Err(WgpuRendererError::Wgpu(
                "GPU renderer not initialized for synchronous rendering. Call init_gpu() first."
                    .to_string(),
            )),
        }
    }

    // Starts the sole first compiler worker or dormant cache watcher once
    // outside frame recording (and strictly on the UI thread in threaded mode).
    #[cfg(not(target_arch = "wasm32"))]
    #[inline]
    pub(crate) fn service_pending_background_work(&self, pending: &Cell<bool>) {
        match self {
            Self::Sync(sync) => {
                if pending.replace(false) {
                    sync.renderer.start_pending_background_work();
                }
            }
            Self::Threaded(handle) => {
                if pending.replace(false) || handle.status().has_pending_background_work() {
                    handle.status().start_pending_background_work();
                }
            }
            Self::None => pending.set(false),
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn wait_for_background_pipelines(&self, timeout: std::time::Duration) -> bool {
        match self {
            Self::Sync(sync) => sync.renderer.pipelines.compiler.wait_until_idle(timeout),
            Self::Threaded(handle) => handle
                .status()
                .compiler
                .get()
                .is_none_or(|compiler| compiler.wait_until_idle(timeout)),
            Self::None => true,
        }
    }

    // Asks the idle compiler threads to let go once no job is left.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn release_idle_compiler(&self) {
        match self {
            Self::Sync(sync) => sync.renderer.pipelines.compiler.release_when_idle(),
            Self::Threaded(handle) => {
                if let Some(compiler) = handle.status().compiler.get() {
                    compiler.release_when_idle();
                }
            }
            Self::None => {}
        }
    }
}

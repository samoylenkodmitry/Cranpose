#[cfg(not(target_arch = "wasm32"))]
use std::cell::Cell;

#[cfg(not(target_arch = "wasm32"))]
use crate::present_handle::PresentHandle;
use crate::{
    WgpuRendererError,
    render::{FrameSubmit, GpuRenderer},
};

// A renderer that draws on the calling thread, and the executor its frames go
// through.
pub(crate) struct SyncPresenter {
    pub(crate) renderer: GpuRenderer,
    pub(crate) submit: FrameSubmit,
}

pub(crate) enum PresentBackend {
    None,
    Sync(Box<SyncPresenter>),
    #[cfg(not(target_arch = "wasm32"))]
    Threaded(PresentHandle),
}

impl PresentBackend {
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
}

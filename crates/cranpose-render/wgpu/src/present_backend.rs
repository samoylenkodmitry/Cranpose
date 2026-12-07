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
}

#[cfg(feature = "test-support")]
use std::sync::{
    atomic::Ordering,
    mpsc::{Receiver, SyncSender},
};
use std::{sync::mpsc::RecvTimeoutError, time::Duration};

#[cfg(feature = "test-support")]
use crate::TestImages;
use crate::{present_handle::PresentHandle, present_runtime::PresentControl};

/// The thread a [`WgpuRenderer`](crate::WgpuRenderer) hands its frames to,
/// from [`WgpuRenderer::present_thread`](crate::WgpuRenderer::present_thread).
/// The thread takes the surface's images, draws the frames into them and
/// presents them. Every change of the surface counts a new surface epoch, so
/// a frame built for the surface as it was is refused instead of drawn.
pub struct PresentThread<'a> {
    pub(crate) handle: &'a mut PresentHandle,
    pub(crate) surface_epoch: &'a mut u64,
}

/// The present thread did not drop the surface in the time that
/// [`PresentThread::free_window`] gave it, so the surface still holds its
/// window.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("the present thread still holds the surface after {0:?}")]
pub struct SurfaceHeld(pub Duration);

/// Where [`PresentThread::hold_next_frame_for_tests`] holds the thread.
#[cfg(feature = "test-support")]
#[doc(hidden)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HoldPoint {
    /// Right after the frame took its image, as a frame the GPU or the
    /// platform keeps for long.
    AfterAcquire,
    /// Inside the present of the frame's image.
    InPresent,
}

/// Holds the present thread inside a frame, from
/// [`PresentThread::hold_next_frame_for_tests`], until it is dropped.
#[cfg(feature = "test-support")]
#[doc(hidden)]
pub struct FrameHold {
    held: Receiver<()>,
    _release: SyncSender<()>,
}

#[cfg(feature = "test-support")]
impl FrameHold {
    /// Whether the thread reached the held frame within `timeout`.
    pub fn wait_until_held(&self, timeout: Duration) -> bool {
        self.held.recv_timeout(timeout).is_ok()
    }
}

impl PresentThread<'_> {
    fn next_surface_epoch(&mut self) -> u64 {
        *self.surface_epoch = self.surface_epoch.wrapping_add(1);
        *self.surface_epoch
    }

    /// Gives the thread a (re)created surface, configured as `config`,
    /// which first shows the default background. Nothing waits for the
    /// thread to set it up: frames published afterwards queue behind it.
    /// False when the thread is gone.
    pub fn replace_surface(
        mut self,
        surface: wgpu::Surface<'static>,
        config: wgpu::SurfaceConfiguration,
    ) -> bool {
        let surface_epoch = self.next_surface_epoch();
        let sent = self.handle.send_control(PresentControl::ReplaceSurface {
            surface,
            config,
            surface_epoch,
        });
        if !sent {
            log::error!("[present-runtime] replace surface: runtime is gone");
        }
        sent
    }

    /// Gives the thread a surface that is configured as `config` already and
    /// keeps what it shows until the next frame. False when the thread is gone.
    pub fn adopt_surface(
        mut self,
        surface: wgpu::Surface<'static>,
        config: wgpu::SurfaceConfiguration,
    ) -> bool {
        let surface_epoch = self.next_surface_epoch();
        self.handle.send_control(PresentControl::AdoptSurface {
            surface,
            config,
            surface_epoch,
        })
    }

    /// Configures the thread's surface as `config` behind the frames
    /// published so far, waiting for nothing: frames published afterwards
    /// draw into the surface so configured. False when the thread is gone.
    pub fn configure(mut self, config: wgpu::SurfaceConfiguration) -> bool {
        let surface_epoch = self.next_surface_epoch();
        self.handle.send_control(PresentControl::Reconfigure {
            config,
            surface_epoch,
            ack: None,
        })
    }

    /// Takes the thread's surface back, as when the window that showed it
    /// is gone. From this call on the thread uses the window for nothing,
    /// not even for a frame it draws or one published before. The call
    /// waits only for a present or configuration of the window already in
    /// flight, one call at most, never for a frame; the thread lets the
    /// surface go on its own time. The renderer stays for the next surface.
    /// False when the thread is gone.
    pub fn drop_surface(mut self) -> bool {
        let surface_epoch = self.next_surface_epoch();
        self.handle
            .status()
            .terminate_surfaces_before(surface_epoch);
        let sent = self
            .handle
            .send_control(PresentControl::DropSurface { dropped: None });
        if !sent {
            log::error!("[present-runtime] drop surface: runtime is gone");
        }
        sent
    }

    /// Waits until the thread has dropped its surface, as before a surface of
    /// another device opens on the same window: a window takes one surface at
    /// a time. The thread ends the frame it draws first. The renderer stays
    /// for the next surface. A thread that is gone holds no window.
    ///
    /// # Errors
    ///
    /// [`SurfaceHeld`] when the thread has not dropped the surface within
    /// `limit`. It still drops the surface once it is free, so the caller can
    /// ask again.
    pub fn free_window(mut self, limit: Duration) -> Result<(), SurfaceHeld> {
        self.next_surface_epoch();
        let (dropped, wait) = std::sync::mpsc::sync_channel(1);
        self.handle.send_control(PresentControl::DropSurface {
            dropped: Some(dropped),
        });
        match wait.recv_timeout(limit) {
            Ok(()) | Err(RecvTimeoutError::Disconnected) => Ok(()),
            Err(RecvTimeoutError::Timeout) => Err(SurfaceHeld(limit)),
        }
    }

    /// Takes back the thread's surface, configured as it is, and waits until
    /// the thread hands it over: the thread draws nothing more into it, and
    /// the renderer stays for the next surface. `None` when the thread holds
    /// no surface or does not answer.
    pub fn return_surface(mut self) -> Option<wgpu::Surface<'static>> {
        self.next_surface_epoch();
        let (reply, answer) = std::sync::mpsc::sync_channel(1);
        if !self
            .handle
            .send_control(PresentControl::ReturnSurface { reply })
        {
            log::error!("[present-runtime] return surface: runtime is gone");
            return None;
        }
        answer
            .recv_timeout(crate::present_runtime::CONTROL_ACK_TIMEOUT)
            .ok()
            .flatten()
    }

    #[cfg(feature = "test-support")]
    #[doc(hidden)]
    pub fn attach_offscreen_for_tests(
        mut self,
        width: u32,
        height: u32,
        images: TestImages,
    ) -> bool {
        let surface_epoch = self.next_surface_epoch();
        self.handle.send_control_and_wait(
            move |ack| PresentControl::AttachOffscreenTargetForTests {
                width,
                height,
                images,
                surface_epoch,
                ack,
            },
            "attach offscreen target",
        )
    }

    /// Holds the thread at `point` of the next frame it draws into an
    /// image, until the returned hold is dropped.
    #[cfg(feature = "test-support")]
    #[doc(hidden)]
    pub fn hold_next_frame_for_tests(self, point: HoldPoint) -> Option<FrameHold> {
        let (held_tx, held) = std::sync::mpsc::sync_channel(1);
        let (release, release_rx) = std::sync::mpsc::sync_channel(1);
        self.handle
            .send_control(PresentControl::HoldNextFrameForTests {
                point,
                held: held_tx,
                release: release_rx,
            })
            .then_some(FrameHold {
                held,
                _release: release,
            })
    }

    #[cfg(feature = "test-support")]
    #[doc(hidden)]
    pub fn send_attach_offscreen_unacked_for_tests(
        mut self,
        width: u32,
        height: u32,
        images: TestImages,
    ) -> Option<Receiver<()>> {
        let surface_epoch = self.next_surface_epoch();
        self.handle
            .send_control_unacked(move |ack| PresentControl::AttachOffscreenTargetForTests {
                width,
                height,
                images,
                surface_epoch,
                ack,
            })
    }

    #[cfg(feature = "test-support")]
    #[doc(hidden)]
    pub fn send_reconfigure_unacked_for_tests(
        self,
        config: wgpu::SurfaceConfiguration,
    ) -> Option<Receiver<()>> {
        let surface_epoch = *self.surface_epoch;
        self.handle
            .send_control_unacked(move |ack| PresentControl::Reconfigure {
                config,
                surface_epoch,
                ack: Some(ack),
            })
    }

    #[cfg(feature = "test-support")]
    #[doc(hidden)]
    pub fn status_snapshot_for_tests(&self) -> (bool, u64, u64) {
        let status = self.handle.status();
        (
            status.warmup_due(),
            status.presented_frames.load(Ordering::Relaxed),
            status.placeholder_frames.load(Ordering::Relaxed),
        )
    }
}

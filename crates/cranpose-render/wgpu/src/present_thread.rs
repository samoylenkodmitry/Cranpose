#[cfg(feature = "test-support")]
use std::{
    sync::{
        atomic::Ordering,
        mpsc::{Receiver, SyncSender},
    },
    time::Duration,
};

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

/// How the present thread answered a control the caller waits for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[must_use]
pub enum ThreadAnswer {
    /// The thread did what the control asked.
    Done,
    /// The thread did not answer within the wait. It does what the control
    /// asked once the frame it is busy with is over.
    Late,
    /// The thread is gone, and the surface it held went with it.
    Gone,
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

    /// Configures the thread's surface as `config` and waits until the
    /// thread has done it, as a surface the platform hands over anew needs.
    pub fn reconfigure(mut self, config: wgpu::SurfaceConfiguration) -> bool {
        let surface_epoch = self.next_surface_epoch();
        self.handle.send_control_and_wait(
            move |ack| PresentControl::Reconfigure {
                config,
                surface_epoch,
                ack: Some(ack),
            },
            "reconfigure surface",
        ) == ThreadAnswer::Done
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

    /// Drops the thread's surface, as when the window that showed it is
    /// gone, and waits a bounded time until the thread has done it. From
    /// this call on the thread presents nothing more into the surface, not
    /// even a frame it is drawing or one published before; a late thread
    /// lets the surface go once that frame is over. The renderer stays for
    /// the next surface.
    pub fn drop_surface(mut self) -> ThreadAnswer {
        let surface_epoch = self.next_surface_epoch();
        self.handle
            .status()
            .terminate_surfaces_before(surface_epoch);
        self.handle
            .send_control_and_wait(|ack| PresentControl::DropSurface { ack }, "drop surface")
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
        ) == ThreadAnswer::Done
    }

    /// Holds the thread in the next frame it draws into an image, right
    /// after it takes the image, as a frame the GPU or the platform keeps
    /// for long: until the returned hold is dropped or
    /// [`drop_surface`](Self::drop_surface) takes the surface back.
    #[cfg(feature = "test-support")]
    #[doc(hidden)]
    pub fn hold_next_frame_for_tests(self) -> Option<FrameHold> {
        let (held_tx, held) = std::sync::mpsc::sync_channel(1);
        let (release, release_rx) = std::sync::mpsc::sync_channel(1);
        self.handle
            .send_control(PresentControl::HoldNextFrameForTests {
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
    pub fn send_drop_surface_unacked_for_tests(self) -> Option<Receiver<()>> {
        self.handle
            .send_control_unacked(|ack| PresentControl::DropSurface { ack })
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

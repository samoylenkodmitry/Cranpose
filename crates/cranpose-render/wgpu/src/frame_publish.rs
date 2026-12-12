//! Frames published to the present thread in threaded mode, and the
//! returns it hands back.

use crate::WgpuRenderer;
#[cfg(not(target_arch = "wasm32"))]
use crate::{
    CancelReason, PresentOutcome, PresentThread, PresentTimings, frame_packet::RenderReturns,
    present_backend::PresentBackend, render::GpuRenderer,
};

/// What [`WgpuRenderer::publish_frame`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PublishOutcome {
    /// No scene graph exists; nothing to lower.
    NoGraph,
    /// The depth-one slot is occupied (or the renderer is not in threaded
    /// mode): NO packet was built — backpressure lands before lowering.
    NoCredit,
    /// A packet was built and handed to the present runtime.
    Published,
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "the threaded present's side of the renderer in its own file"
)]
impl WgpuRenderer {
    /// Threaded mode: whether the present thread takes a packet now. Two
    /// packets go in flight at most.
    /// The Android loop checks this BEFORE `shell.update()` so
    /// backpressure lands before the expensive update/lowering work.
    /// Always `true` on the sync path, which has no slot to fill.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn has_frame_credit(&self) -> bool {
        match &self.backend {
            PresentBackend::Threaded(handle) => handle.has_credit(),
            PresentBackend::Sync(_) | PresentBackend::None => true,
        }
    }

    /// Threaded mode: whether the present thread has handed back a frame
    /// that [`drain_present_returns`][Self::drain_present_returns] has not
    /// folded back yet, so draining it would free a publish credit. A loop
    /// out of credit can work on other things until this turns true.
    /// Always `false` outside threaded mode.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn frame_credit_returned(&self) -> bool {
        match &self.backend {
            PresentBackend::Threaded(handle) => handle.has_undrained_return(),
            PresentBackend::Sync(_) | PresentBackend::None => false,
        }
    }

    /// Threaded mode: lower the current scene into a packet and hand it to
    /// the present runtime. Credit is checked FIRST — a `NoCredit` return
    /// means no packet was built at all (`frame_sequence` does not
    /// advance). Returns `NoCredit` (with an error log) when the renderer
    /// is not in threaded mode.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn publish_frame(&mut self, width: u32, height: u32) -> PublishOutcome {
        self.frontend.landings = self.landings();
        let PresentBackend::Threaded(handle) = &mut self.backend else {
            log::error!("publish_frame called without a threaded present runtime");
            return PublishOutcome::NoCredit;
        };
        if !handle.has_credit() {
            return PublishOutcome::NoCredit;
        }
        let Some(packet) = self.frontend.build_frame_packet(
            width,
            height,
            self.renderer_epoch,
            self.surface_epoch,
        ) else {
            return PublishOutcome::NoGraph;
        };
        match handle.publish(packet) {
            Ok(()) => PublishOutcome::Published,
            Err(packet) => {
                let mut returns = RenderReturns::default();
                GpuRenderer::cancel_packet(*packet, CancelReason::SurfaceUnavailable, &mut returns);
                self.frontend.apply_returns(returns);
                log::error!("present runtime unavailable; frame recovered, not published");
                PublishOutcome::NoCredit
            }
        }
    }

    /// Threaded mode: fold every pending `RenderReturns` back into
    /// producer state and free the publish credit. Returns how many were
    /// drained. No-op outside threaded mode.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn drain_present_returns(&mut self) -> usize {
        self.drain_present_returns_with(&mut |_, _, _| {})
    }

    /// [`drain_present_returns`][Self::drain_present_returns], reporting
    /// each drained frame's id, outcome and present-thread timings — the
    /// Android loop feeds its frame telemetry from this.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn drain_present_returns_with(
        &mut self,
        on_return: &mut dyn FnMut(u64, PresentOutcome, PresentTimings),
    ) -> usize {
        let mut drained = 0;
        loop {
            let returns = {
                let PresentBackend::Threaded(handle) = &mut self.backend else {
                    break;
                };
                match handle.try_drain() {
                    Some(returns) => returns,
                    None => break,
                }
            };
            drained += 1;
            let frame_id = returns.frame_id;
            let outcome = returns.outcome;
            let timings = returns.timings;
            self.frontend.apply_returns(returns);
            on_return(frame_id, outcome, timings);
        }
        self.service_pending_background_work();
        drained
    }

    /// The thread this renderer hands its frames to, when it presents on one
    /// ([`init_gpu_threaded`][Self::init_gpu_threaded]); `None` when it
    /// draws on the calling thread.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn present_thread(&mut self) -> Option<PresentThread<'_>> {
        let PresentBackend::Threaded(handle) = &mut self.backend else {
            return None;
        };
        Some(PresentThread {
            handle,
            surface_epoch: &mut self.surface_epoch,
        })
    }

    /// Threaded mode: drain outstanding returns and stop the present thread
    /// without waiting for the frame it draws, as a window that is gone
    /// needs. A thread of its own waits for the present thread and the ones
    /// retired before it. The renderer returns to the uninitialized state.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn shutdown_present_runtime(&mut self) {
        if matches!(self.backend, PresentBackend::Threaded(_)) {
            self.retire_live_backend();
            self.wait_for_retired_elsewhere();
        }
    }

    /// The OS id of the thread that presents frames, once that thread has
    /// started, on systems whose scheduler hints name threads by one.
    /// `None` when frames present on the calling thread.
    pub fn present_thread_id(&self) -> Option<i32> {
        match &self.backend {
            #[cfg(not(target_arch = "wasm32"))]
            PresentBackend::Threaded(handle) => {
                let id = handle
                    .status()
                    .thread_id
                    .load(std::sync::atomic::Ordering::Relaxed);
                (id != 0).then_some(id)
            }
            _ => None,
        }
    }

    /// The producer's monotone packet sequence: the `frame_id` stamped on
    /// the most recently lowered packet. After a `Published` outcome this
    /// is the published frame's id (the Android loop keys its telemetry on
    /// it); it also proves a `NoCredit` publish never lowered a frame.
    pub fn last_published_frame_id(&self) -> u64 {
        self.frontend.frame_sequence
    }
}

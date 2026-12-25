// The producer's end of a present thread: it starts the thread, hands it
// packets and controls, and takes back the frames the thread returns.

#[cfg(feature = "test-support")]
use std::sync::mpsc::{Receiver, sync_channel};
use std::sync::{Arc, atomic::Ordering};

use crate::{
    frame_packet::{FramePacket, MAX_FRAMES_IN_FLIGHT, RenderReturns},
    present_queue::{PresentReceiver, PresentSender, bounded, unbounded},
    present_runtime::{
        PresentControl, PresentMsg, PresentRuntimeInit, PresentState, PresentStatus, PresentWaker,
        WarmFrame,
    },
};

pub(crate) struct PresentHandle {
    msg_tx: PresentSender<PresentMsg>,
    returns_rx: PresentReceiver<RenderReturns>,
    status: Arc<PresentStatus>,
    thread: Option<std::thread::JoinHandle<()>>,
    outstanding: usize,
    drained: u64,
}

const PRESENT_THREAD_STACK_BYTES: usize = 8 * 1024 * 1024;

impl PresentHandle {
    // Runs `init` on the new thread, which ends at once where that returns
    // nothing.
    pub(crate) fn spawn(
        init: impl FnOnce() -> Option<PresentRuntimeInit> + Send + 'static,
        waker: PresentWaker,
    ) -> Result<Self, String> {
        let (msg_tx, msg_rx) = unbounded::<PresentMsg>(4);
        let (returns_tx, returns_rx) = bounded::<RenderReturns>(MAX_FRAMES_IN_FLIGHT);
        let status = Arc::new(PresentStatus::default());
        let thread_status = Arc::clone(&status);
        let thread = std::thread::Builder::new()
            .name("cranpose-present".to_string())
            .stack_size(PRESENT_THREAD_STACK_BYTES)
            .spawn(move || {
                crate::fast_cores::pin_current_thread_to_fast_cores("present");
                if let Some(id) = crate::fast_cores::current_thread_id() {
                    thread_status.thread_id.store(id, Ordering::Relaxed);
                }
                if let Some(init) = init() {
                    PresentState::new(init, returns_tx, thread_status, waker).run(msg_rx);
                }
            })
            .map_err(|error| format!("failed to spawn present thread: {error}"))?;
        Ok(Self {
            msg_tx,
            returns_rx,
            status,
            thread: Some(thread),
            outstanding: 0,
            drained: 0,
        })
    }

    #[cfg(feature = "test-support")]
    pub(crate) fn new_inline(
        init: PresentRuntimeInit,
        waker: PresentWaker,
    ) -> (Self, PresentState, PresentReceiver<PresentMsg>) {
        let (msg_tx, msg_rx) = unbounded::<PresentMsg>(4);
        let (returns_tx, returns_rx) = bounded::<RenderReturns>(MAX_FRAMES_IN_FLIGHT);
        let status = Arc::new(PresentStatus::default());
        let state = PresentState::new(init, returns_tx, Arc::clone(&status), waker);
        (
            Self {
                msg_tx,
                returns_rx,
                status,
                thread: None,
                outstanding: 0,
                drained: 0,
            },
            state,
            msg_rx,
        )
    }

    pub(crate) fn status(&self) -> &PresentStatus {
        &self.status
    }

    pub(crate) fn render_damage_allocations(&self) -> u64 {
        self.status
            .render_damage_allocations
            .load(Ordering::Relaxed)
    }

    pub(crate) fn has_credit(&self) -> bool {
        self.outstanding < MAX_FRAMES_IN_FLIGHT
    }

    // Whether the present thread has handed back a frame that
    // [`Self::try_drain`] has not taken yet, which frees a credit.
    pub(crate) fn has_undrained_return(&self) -> bool {
        self.status.returned_frames.load(Ordering::Acquire) > self.drained
    }

    pub(crate) fn publish(&mut self, packet: FramePacket) -> Result<(), Box<FramePacket>> {
        debug_assert!(self.has_credit(), "publish without credit");
        match self.msg_tx.send(PresentMsg::Packet(packet)) {
            Ok(()) => {
                self.outstanding += 1;
                Ok(())
            }
            Err(msg) => {
                let PresentMsg::Packet(packet) = msg else {
                    unreachable!("publish only sends packets");
                };
                Err(Box::new(packet))
            }
        }
    }

    // Whether every frame sent to the thread came back.
    pub(crate) fn is_idle(&self) -> bool {
        self.outstanding == 0
    }

    // Sends a warm frame, which takes a credit as a published one does.
    pub(crate) fn warm(&mut self, frame: WarmFrame) -> Result<(), Box<WarmFrame>> {
        debug_assert!(self.has_credit(), "warm frame without credit");
        match self.msg_tx.send(PresentMsg::Warm(frame)) {
            Ok(()) => {
                self.outstanding += 1;
                Ok(())
            }
            Err(msg) => {
                let PresentMsg::Warm(frame) = msg else {
                    unreachable!("warm only sends warm frames");
                };
                Err(Box::new(frame))
            }
        }
    }

    pub(crate) fn try_drain(&mut self) -> Option<RenderReturns> {
        match self.returns_rx.try_recv() {
            Ok(returns) => {
                self.outstanding = self.outstanding.saturating_sub(1);
                self.drained += 1;
                Some(returns)
            }
            Err(_) => None,
        }
    }

    // Sends the control `build` makes and waits for the thread's ack of
    // it; false when no ack came.
    #[cfg(feature = "test-support")]
    pub(crate) fn send_control_and_wait(
        &self,
        build: impl FnOnce(std::sync::mpsc::SyncSender<()>) -> PresentControl,
        what: &str,
    ) -> bool {
        use std::sync::mpsc::RecvTimeoutError;

        use crate::present_runtime::CONTROL_ACK_TIMEOUT;

        let Some(ack_rx) = self.send_control_unacked(build) else {
            log::error!("[present-runtime] {what}: runtime is gone");
            return false;
        };
        match ack_rx.recv_timeout(CONTROL_ACK_TIMEOUT) {
            Ok(()) => true,
            Err(RecvTimeoutError::Timeout) => {
                log::error!(
                    "[present-runtime] {what}: no ack within {CONTROL_ACK_TIMEOUT:?}; \
                     present thread wedged?"
                );
                false
            }
            Err(RecvTimeoutError::Disconnected) => {
                log::error!("[present-runtime] {what}: runtime exited before ack");
                false
            }
        }
    }

    // Sends `control` behind the packets already sent, waiting for
    // nothing. False when the runtime is gone.
    pub(crate) fn send_control(&self, control: PresentControl) -> bool {
        self.msg_tx.send(PresentMsg::Control(control)).is_ok()
    }

    #[cfg(feature = "test-support")]
    pub(crate) fn send_control_unacked(
        &self,
        build: impl FnOnce(std::sync::mpsc::SyncSender<()>) -> PresentControl,
    ) -> Option<Receiver<()>> {
        let (ack_tx, ack_rx) = sync_channel::<()>(1);
        self.msg_tx
            .send(PresentMsg::Control(build(ack_tx)))
            .ok()
            .map(|()| ack_rx)
    }

    // Asks the thread to stop and hands back its handle without waiting
    // for it: the thread drops its renderer on its own time.
    pub(crate) fn retire(mut self) -> Option<std::thread::JoinHandle<()>> {
        if self
            .msg_tx
            .send(PresentMsg::Control(PresentControl::Shutdown))
            .is_err()
        {
            log::debug!("[present-runtime] retire: the thread is gone");
        }
        self.thread.take()
    }

    pub(crate) fn shutdown(&mut self) {
        let _ = self
            .msg_tx
            .send(PresentMsg::Control(PresentControl::Shutdown));
        if let Some(thread) = self.thread.take()
            && thread.join().is_err()
        {
            log::error!("[present-runtime] present thread panicked");
        }
    }
}

impl Drop for PresentHandle {
    fn drop(&mut self) {
        self.shutdown();
    }
}

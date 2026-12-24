//! The device loss drill of Android, which loses the device within a frame.
//!
//! A driver reports its loss to the present thread, in the middle of a frame,
//! and keeps that thread a while longer. The event loop hears of the loss at
//! once, so it opens the next device while the old surface still holds the
//! window. A loss between two frames never gets there.

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use cranpose_render_wgpu::{DeviceLostHandler, PresentObserver};

// How long the drill waits for a frame to lose the device in. An app that
// draws none by then loses it between frames.
const FRAME_WAIT: Duration = Duration::from_millis(500);

// How long the driver keeps the present thread after the loss.
const DRIVER_TIME: Duration = Duration::from_millis(200);

pub(super) struct FrameLoss {
    lose: DeviceLostHandler,
    due: AtomicBool,
}

impl FrameLoss {
    pub(super) fn new(lose: DeviceLostHandler) -> Self {
        Self {
            lose,
            due: AtomicBool::new(false),
        }
    }

    // Loses the device in the next frame. Runs on the drill's own thread.
    pub(super) fn lose_in_a_frame(&self) {
        self.due.store(true, Ordering::Release);
        std::thread::sleep(FRAME_WAIT);
        if self.lose_if_due() {
            log::warn!("[gpu-device] the drill found no frame to lose the device in");
        }
    }

    fn lose_if_due(&self) -> bool {
        let due = self.due.swap(false, Ordering::AcqRel);
        if due {
            (self.lose)();
        }
        due
    }
}

// Runs the drill's loss within a frame of the present thread, and `observer`
// as without the drill.
pub(super) struct FrameLossObserver {
    pub(super) loss: Arc<FrameLoss>,
    pub(super) observer: Option<Box<dyn PresentObserver>>,
}

impl PresentObserver for FrameLossObserver {
    fn before_present(&mut self, surface: &wgpu::Surface<'static>) {
        if self.loss.lose_if_due() {
            log::warn!("[gpu-device] the drill lost the device within a frame");
            std::thread::sleep(DRIVER_TIME);
        }
        if let Some(observer) = &mut self.observer {
            observer.before_present(surface);
        }
    }

    fn after_present(&mut self, surface: &wgpu::Surface<'static>) {
        if let Some(observer) = &mut self.observer {
            observer.after_present(surface);
        }
    }

    fn before_reconfigure(&mut self, surface: &wgpu::Surface<'static>) {
        if let Some(observer) = &mut self.observer {
            observer.before_reconfigure(surface);
        }
    }
}

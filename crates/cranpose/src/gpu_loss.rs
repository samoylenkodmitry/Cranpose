//! Whether a host's GPU device was lost, for the host to open another.
//!
//! The renderer's loss callback marks the generation of the device it ran
//! on, so the loss that a replaced device reports as it is dropped is told
//! apart from the loss of the device in use. A host gives up after
//! [`MAX_RECOVERIES`] recoveries in a row without a presented frame.

use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

use cranpose_render_wgpu::DeviceLostHandler;

/// Recoveries in a row, without a frame presented between them, after which
/// a host stops replacing its device.
pub(crate) const MAX_RECOVERIES: u32 = 3;

/// The losses of one host's devices.
pub(crate) struct LossSignal {
    /// The generation of the device whose loss is pending; 0 for none.
    lost: Arc<AtomicU64>,
    generation: u64,
    recoveries: u32,
}

// Whether an asynchronous present completed on the current device before the
// loop checks for device loss. Passed into `LossSignal::begin_recovery` so a
// drained frame is always credited to the device that drew it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum DrainedPresent {
    #[default]
    None,
    Presented,
}

impl DrainedPresent {
    #[cfg(all(feature = "android", target_os = "android"))]
    pub(crate) fn of<T>(frame: Option<&T>) -> Self {
        match frame {
            Some(_) => Self::Presented,
            None => Self::None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RecoveryStep {
    Healthy,
    Recover,
    Exhausted,
}

// A debuggable build launched with `cranpose_withhold_gpu_loss_callback`
// ignores wgpu's asynchronous loss callback so drills can prove synchronous
// draw paths start recovery on their own.
fn withhold_loss_callback() -> bool {
    cranpose_services::is_debuggable()
        && cranpose_services::launch_args()
            .boolean("cranpose_withhold_gpu_loss_callback")
            .unwrap_or(false)
}

// A debuggable build launched with `cranpose_lose_initial_gpu_device` destroys
// its first device right before the primary surface's initial configuration so
// integration tests can cover startup recovery without private hooks.
#[cfg(all(
    not(target_arch = "wasm32"),
    any(feature = "desktop-shell", all(feature = "ios", target_os = "ios"))
))]
pub(crate) fn lose_initial_device_if_requested(device: &wgpu::Device) {
    static LOST_ONCE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if cranpose_services::is_debuggable()
        && cranpose_services::launch_args()
            .boolean("cranpose_lose_initial_gpu_device")
            .unwrap_or(false)
        && !LOST_ONCE.swap(true, Ordering::AcqRel)
    {
        device.destroy();
        drop(device.poll(wgpu::PollType::wait_indefinitely()));
    }
}

impl Default for LossSignal {
    fn default() -> Self {
        Self {
            lost: Arc::default(),
            generation: 1,
            recoveries: 0,
        }
    }
}

impl LossSignal {
    /// What a renderer of the current device runs when that device is lost:
    /// marks the loss and calls `wake`, from whatever thread wgpu reports it
    /// on.
    pub(crate) fn handler(&self, wake: impl Fn() + Send + Sync + 'static) -> DeviceLostHandler {
        if withhold_loss_callback() {
            return Arc::new(|| {});
        }
        let (lost, generation) = (Arc::clone(&self.lost), self.generation);
        Arc::new(move || {
            lost.store(generation, Ordering::SeqCst);
            wake();
        })
    }

    /// A frame reached the screen, so the device works.
    pub(crate) fn presented(&mut self) {
        self.recoveries = 0;
    }

    // Whether the current device was lost since the last call.
    fn take_loss(&self) -> bool {
        if self.lost.load(Ordering::Acquire) == 0 {
            return false;
        }
        self.lost.swap(0, Ordering::SeqCst) == self.generation
    }

    // Called on surface acquire or render failure paths so a destroyed device
    // with queued submissions still triggers recovery without blocking or
    // adding an extra load to healthy checks.
    #[cfg(all(
        not(target_arch = "wasm32"),
        any(
            feature = "desktop-shell",
            all(feature = "android", target_os = "android"),
            all(feature = "ios", target_os = "ios"),
            test
        )
    ))]
    pub(crate) fn note_if_device_invalid(&self, device: Option<&wgpu::Device>) -> bool {
        if !poll_if_device_invalid(device) {
            return false;
        }
        self.report_loss();
        true
    }

    /// Marks the current device lost, as its loss callback does.
    #[cfg(any(
        feature = "desktop-shell",
        all(feature = "android", target_os = "android"),
        all(feature = "ios", target_os = "ios"),
        all(feature = "web-shell", target_arch = "wasm32"),
        test
    ))]
    pub(crate) fn report_loss(&self) {
        self.lost.store(self.generation, Ordering::SeqCst);
    }

    // Credits any frame drained from the current device before checking for
    // loss, then advances to the next generation when recovery starts. Returns
    // `RecoveryStep::Exhausted` once `MAX_RECOVERIES` in a row brought no frame.
    pub(crate) fn begin_recovery(&mut self, drained: DrainedPresent) -> RecoveryStep {
        if drained == DrainedPresent::Presented {
            self.presented();
        }
        if !self.take_loss() {
            return RecoveryStep::Healthy;
        }
        if self.recoveries >= MAX_RECOVERIES {
            return RecoveryStep::Exhausted;
        }
        self.recoveries += 1;
        self.generation += 1;
        RecoveryStep::Recover
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[cfg(any(
    feature = "desktop-shell",
    all(feature = "android", target_os = "android"),
    all(feature = "ios", target_os = "ios"),
    test
))]
pub(crate) fn poll_if_device_invalid(device: Option<&wgpu::Device>) -> bool {
    let Some(device) = device else {
        return false;
    };
    if device.is_valid() {
        return false;
    }
    drop(device.poll(wgpu::PollType::Poll));
    true
}

/// How long after its first presented frame a drill reports its device lost.
#[cfg(any(
    all(feature = "android", target_os = "android"),
    all(feature = "ios", target_os = "ios")
))]
const DRILL_DELAY: std::time::Duration = std::time::Duration::from_secs(2);

/// A debuggable build launched with `cranpose_lose_gpu_device` (an Android
/// extra or a `--cranpose_lose_gpu_device` argument) reports its GPU device
/// lost once, [`DRILL_DELAY`] after its first presented frame, to try the
/// recovery on a device. A timer rather than a frame count fires it, so an
/// app that draws no frames while idle runs the drill too. It reports the
/// loss as the device's loss callback does rather than destroying the
/// device: a destroy while the present thread draws freezes some drivers,
/// where a driver reset reports a loss without that.
#[cfg(any(
    all(feature = "android", target_os = "android"),
    all(feature = "ios", target_os = "ios")
))]
pub(crate) struct LossDrill {
    /// The loss callback of the first device, until the drill starts.
    lose: Option<DeviceLostHandler>,
}

#[cfg(any(
    all(feature = "android", target_os = "android"),
    all(feature = "ios", target_os = "ios")
))]
impl LossDrill {
    /// The drill the launch asks for, which reports its loss through
    /// `signal` and then calls `wake`.
    pub(crate) fn from_launch_args(
        signal: &LossSignal,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        let asked = cranpose_services::is_debuggable()
            && cranpose_services::launch_args()
                .boolean("cranpose_lose_gpu_device")
                .unwrap_or(false);
        Self {
            lose: asked.then(|| signal.handler(wake)),
        }
    }

    #[cfg(all(feature = "android", target_os = "android"))]
    pub(crate) fn note_drained(&mut self, drained: DrainedPresent) -> DrainedPresent {
        if drained == DrainedPresent::Presented {
            self.presented();
        }
        drained
    }

    /// A frame presented; the first one starts the drill's timer.
    pub(crate) fn presented(&mut self) {
        let Some(lose) = self.lose.take() else {
            return;
        };
        let timer = std::thread::Builder::new()
            .name("cranpose-loss-drill".into())
            .spawn(move || {
                std::thread::sleep(DRILL_DELAY);
                log::warn!(
                    "[gpu-device] reporting a device loss, as cranpose_lose_gpu_device asks"
                );
                lose();
            });
        if let Err(error) = timer {
            log::warn!("[gpu-device] the device loss drill could not start: {error}");
        }
    }
}

/// Destroys `device`, as a driver reset would lose it, for a robot test of
/// the recovery.
#[cfg(feature = "robot")]
pub(crate) fn lose_device(device: &wgpu::Device) {
    device.destroy();
    // `Device::destroy` withholds its loss callback until queued submissions
    // complete, so a non-blocking poll misses the loss while a frame is in
    // flight.
    let _ = device.poll(wgpu::PollType::wait_indefinitely());
}

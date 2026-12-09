use std::sync::{
    Arc, Condvar, Mutex, PoisonError, Weak,
    atomic::{AtomicU64, Ordering},
};

type InstallWaiter = Arc<(Mutex<Option<Weak<DeviceErrorSentry>>>, Condvar)>;

enum SentrySlot {
    Installing(InstallWaiter),
    Ready(Weak<DeviceErrorSentry>),
}

// The sentry of each device: wgpu keeps one error handler and one loss
// callback per device, so the renderers of one device share its sentry.
static SENTRIES: Mutex<Vec<(Weak<wgpu::Device>, SentrySlot)>> = Mutex::new(Vec::new());

struct InstallAbortGuard<'a> {
    device: &'a Arc<wgpu::Device>,
    waiter: Option<InstallWaiter>,
}

impl Drop for InstallAbortGuard<'_> {
    fn drop(&mut self) {
        let Some(waiter) = self.waiter.take() else {
            return;
        };
        let mut sentries = SENTRIES.lock().unwrap_or_else(PoisonError::into_inner);
        sentries.retain(|(known, slot)| {
            !(known.as_ptr() == Arc::as_ptr(self.device)
                && matches!(slot, SentrySlot::Installing(existing) if Arc::ptr_eq(existing, &waiter)))
        });
        drop(sentries);
        let (lock, cvar) = &*waiter;
        let mut ready = lock.lock().unwrap_or_else(PoisonError::into_inner);
        *ready = Some(Weak::new());
        drop(ready);
        cvar.notify_all();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SubmitDeviceFailure {
    Error,
    Lost,
}

impl SubmitDeviceFailure {
    pub(crate) fn message(self) -> &'static str {
        match self {
            Self::Error => "GPU device reported an error during frame submission",
            Self::Lost => "GPU device was lost during frame submission",
        }
    }
}

// Bit 63 marks device loss (monotonic), bit 62 marks unconsumed uncaptured-error
// poison, and bits 0..62 count total device errors. Packing all three into one
// atomic turns the per-frame health check and post-submit check into one Acquire
// load each with no atomic read-modify-write on healthy frames.
const LOST_BIT: u64 = 1 << 63;
const POISON_BIT: u64 = 1 << 62;
const ERROR_COUNT_MASK: u64 = POISON_BIT - 1;

#[derive(Default)]
pub(crate) struct DeviceErrorSentry {
    state: AtomicU64,
    #[cfg(target_arch = "wasm32")]
    uncaptured_errors: AtomicU64,
    // What each renderer of the device, while it lives, asked to hear of
    // its loss: the renderer holds the handler.
    on_device_lost: Mutex<Vec<Weak<dyn Fn() + Send + Sync>>>,
}

impl DeviceErrorSentry {
    // The sentry that hears the uncaptured errors of `device` and its loss,
    // which it reports to `on_device_lost` too. It hears them from now on:
    // a loss before a present thread builds the renderer still counts.
    pub(crate) fn watching(
        device: &Arc<wgpu::Device>,
        on_device_lost: Option<crate::DeviceLostHandler>,
    ) -> Arc<Self> {
        let sentry = loop {
            let mut sentries = SENTRIES.lock().unwrap_or_else(PoisonError::into_inner);
            sentries.retain(|(device, slot)| {
                device.strong_count() > 0
                    && match slot {
                        SentrySlot::Installing(_) => true,
                        SentrySlot::Ready(sentry) => sentry.strong_count() > 0,
                    }
            });
            let existing = sentries
                .iter()
                .find(|(known, _)| known.as_ptr() == Arc::as_ptr(device));
            match existing {
                Some((_, SentrySlot::Ready(sentry))) => {
                    if let Some(sentry) = sentry.upgrade() {
                        drop(sentries);
                        break sentry;
                    }
                }
                Some((_, SentrySlot::Installing(waiter))) => {
                    let waiter = Arc::clone(waiter);
                    drop(sentries);
                    let (lock, cvar) = &*waiter;
                    let mut ready = lock.lock().unwrap_or_else(PoisonError::into_inner);
                    while ready.is_none() {
                        ready = cvar.wait(ready).unwrap_or_else(PoisonError::into_inner);
                    }
                    let installed = ready.as_ref().and_then(Weak::upgrade);
                    drop(ready);
                    if let Some(sentry) = installed {
                        break sentry;
                    }
                    continue;
                }
                None => {}
            }
            let waiter: InstallWaiter = Arc::new((Mutex::new(None), Condvar::new()));
            sentries.retain(|(known, _)| known.as_ptr() != Arc::as_ptr(device));
            sentries.push((
                Arc::downgrade(device),
                SentrySlot::Installing(Arc::clone(&waiter)),
            ));
            drop(sentries);

            let mut abort_guard = InstallAbortGuard {
                device,
                waiter: Some(Arc::clone(&waiter)),
            };
            let sentry = Arc::new(Self::default());
            sentry.install_callbacks(device);
            abort_guard.waiter = None;

            let mut sentries = SENTRIES.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some((_, slot)) = sentries.iter_mut().find(|(known, slot)| {
                known.as_ptr() == Arc::as_ptr(device)
                    && matches!(slot, SentrySlot::Installing(existing) if Arc::ptr_eq(existing, &waiter))
            }) {
                *slot = SentrySlot::Ready(Arc::downgrade(&sentry));
            }
            drop(sentries);

            let (lock, cvar) = &*waiter;
            let mut ready = lock.lock().unwrap_or_else(PoisonError::into_inner);
            *ready = Some(Arc::downgrade(&sentry));
            drop(ready);
            cvar.notify_all();
            break sentry;
        };
        if let Some(on_device_lost) = on_device_lost {
            let mut handlers = sentry
                .on_device_lost
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            handlers.retain(|handler| handler.strong_count() > 0);
            handlers.push(Arc::downgrade(&on_device_lost));
        }
        sentry
    }

    fn install_callbacks(self: &Arc<Self>, device: &wgpu::Device) {
        if survive_gpu_errors_enabled() {
            let errors = Arc::downgrade(self);
            device.on_uncaptured_error(Arc::new(move |error| {
                if let Some(errors) = errors.upgrade() {
                    errors.record(&error);
                }
            }));
        }
        let loss = Arc::downgrade(self);
        device.set_device_lost_callback(move |reason, message| {
            log::error!("[gpu-device] device lost ({reason:?}): {message}");
            if let Some(loss) = loss.upgrade() {
                loss.notify_lost();
            }
        });
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[cold]
    #[inline(never)]
    pub(crate) fn mark_lost(&self) {
        if self.notify_lost() {
            log::error!("[gpu-device] device is invalid with queued work still in flight");
        }
    }

    fn notify_lost(&self) -> bool {
        if self.state.fetch_or(LOST_BIT, Ordering::AcqRel) & LOST_BIT != 0 {
            return false;
        }
        let handlers = self
            .on_device_lost
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        for on_device_lost in handlers.iter().filter_map(Weak::upgrade) {
            on_device_lost();
        }
        true
    }

    fn record(&self, error: &wgpu::Error) {
        #[cfg(target_arch = "wasm32")]
        self.uncaptured_errors.fetch_add(1, Ordering::Release);
        let prev = self
            .state
            .try_update(Ordering::AcqRel, Ordering::Acquire, |cur| {
                let next_count = (cur & ERROR_COUNT_MASK).wrapping_add(1) & ERROR_COUNT_MASK;
                Some((cur & LOST_BIT) | POISON_BIT | next_count)
            })
            .unwrap_or(0);
        let count = (prev & ERROR_COUNT_MASK).wrapping_add(1) & ERROR_COUNT_MASK;
        if count.is_power_of_two() {
            log::error!("[gpu-device] uncaptured wgpu error #{count}: {error}");
        }
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) fn record_captured(&self, error: &wgpu::Error) {
        let prev = self
            .state
            .try_update(Ordering::AcqRel, Ordering::Acquire, |cur| {
                let next_count = (cur & ERROR_COUNT_MASK).wrapping_add(1) & ERROR_COUNT_MASK;
                Some((cur & (LOST_BIT | POISON_BIT)) | next_count)
            })
            .unwrap_or(0);
        let count = (prev & ERROR_COUNT_MASK).wrapping_add(1) & ERROR_COUNT_MASK;
        if count.is_power_of_two() {
            log::error!("[gpu-device] submitted wgpu error #{count}: {error}");
        }
    }

    #[inline]
    pub(crate) fn lost(&self) -> bool {
        self.state.load(Ordering::Acquire) & LOST_BIT != 0
    }

    #[inline]
    pub(crate) fn error_count(&self) -> u64 {
        self.state.load(Ordering::Acquire) & ERROR_COUNT_MASK
    }

    #[cfg(target_arch = "wasm32")]
    #[inline]
    pub(crate) fn uncaptured_error_count(&self) -> u64 {
        self.uncaptured_errors.load(Ordering::Acquire)
    }

    #[inline]
    pub(crate) fn begin_frame(&self) -> Result<u64, SubmitDeviceFailure> {
        let state = self.state.load(Ordering::Acquire);
        if state < POISON_BIT {
            return Ok(state);
        }
        Err(self.decode_and_clear_failure(state))
    }

    #[inline]
    pub(crate) fn verify_since(&self, state_before: u64) -> Result<(), SubmitDeviceFailure> {
        let state_after = self.state.load(Ordering::Acquire);
        if state_after == state_before {
            return Ok(());
        }
        Err(self.decode_and_clear_failure(state_after))
    }

    #[cold]
    #[inline(never)]
    fn decode_and_clear_failure(&self, state: u64) -> SubmitDeviceFailure {
        if state & LOST_BIT != 0 {
            return SubmitDeviceFailure::Lost;
        }
        let prev = self.state.fetch_and(!POISON_BIT, Ordering::AcqRel);
        if prev & LOST_BIT != 0 {
            return SubmitDeviceFailure::Lost;
        }
        SubmitDeviceFailure::Error
    }
}

fn survive_gpu_errors_enabled() -> bool {
    !cranpose_core::DIAGNOSTICS.survive_gpu_errors.equals("0")
}

// What `create` made on `device`, or the validation error wgpu reported for
// it, which the sentry then never hears; `Err(None)` when the device has not
// reported yet. A native device reports the error as it creates, so the
// scope's result is ready when popped.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn validated<T>(
    device: &wgpu::Device,
    create: impl FnOnce() -> T,
) -> Result<T, Option<wgpu::Error>> {
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let made = create();
    let mut popped = std::pin::pin!(scope.pop());
    let mut context = std::task::Context::from_waker(std::task::Waker::noop());
    match popped.as_mut().poll(&mut context) {
        std::task::Poll::Ready(None) => Ok(made),
        std::task::Poll::Ready(Some(error)) => Err(Some(error)),
        std::task::Poll::Pending => Err(None),
    }
}

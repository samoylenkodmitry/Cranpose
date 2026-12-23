use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use parking_lot::{Mutex, RwLock};
use web_time::{Duration, Instant};

pub(crate) struct ServiceRegistry<T: ?Sized> {
    value: RwLock<Backend<Arc<T>>>,
    warned: AtomicBool,
}

// What serves a service: nothing yet, nothing because it was removed, or the
// backend that a platform installed or a page had.
pub(crate) enum Backend<P> {
    Unasked,
    Absent,
    Installed(P),
}

impl<P: Clone> Backend<P> {
    pub(crate) fn get(&self) -> Option<P> {
        match self {
            Self::Installed(backend) => Some(backend.clone()),
            Self::Unasked | Self::Absent => None,
        }
    }
}

impl<T: ?Sized> ServiceRegistry<T> {
    pub(crate) const fn new() -> Self {
        Self {
            value: RwLock::new(Backend::Unasked),
            warned: AtomicBool::new(false),
        }
    }

    // Installs what a page has for this service, unless a platform installed
    // or removed a backend before, and says whether it did.
    #[cfg(all(target_arch = "wasm32", feature = "web-services"))]
    pub(crate) fn adopt(&self, page: impl FnOnce() -> Option<Arc<T>>) -> bool {
        if !matches!(*self.value.read(), Backend::Unasked) {
            return false;
        }
        let page = page();
        let adopted = page.is_some();
        *self.value.write() = page.map_or(Backend::Absent, Backend::Installed);
        adopted
    }

    pub(crate) fn set(&self, value: Arc<T>) {
        *self.value.write() = Backend::Installed(value);
        self.warned.store(false, Ordering::Release);
    }

    pub(crate) fn clear(&self) {
        *self.value.write() = Backend::Absent;
        self.warned.store(false, Ordering::Release);
    }

    pub(crate) fn get(&self) -> Option<Arc<T>> {
        self.value.read().get()
    }

    pub(crate) fn get_or_warn(&self, name: &str) -> Option<Arc<T>> {
        let value = self.get();
        if value.is_none() && !self.warned.swap(true, Ordering::AcqRel) {
            log::warn!("{name} platform backend is not registered");
        }
        value
    }
}

struct RecoveryState {
    next_attempt: Instant,
    delay: Duration,
}

pub(crate) struct RecoveryGate {
    state: Mutex<Option<RecoveryState>>,
    healthy: AtomicBool,
}

#[cfg(test)]
pub(crate) struct TestServiceGuard {
    _guard: parking_lot::MutexGuard<'static, ()>,
}

#[cfg(test)]
impl Drop for TestServiceGuard {
    fn drop(&mut self) {
        crate::audio::clear_platform_audio();
        crate::camera::clear_platform_camera();
        crate::device_auth::set_platform_device_authenticator(None);
        crate::haptics::clear_platform_haptics();
        crate::image_picker::clear_platform_image_picker();
        crate::media::clear_platform_media_player();
        crate::network_request::clear_platform_network_requester();
        crate::network_status::clear_platform_network_monitor();
        crate::notifier::clear_platform_notifier();
        crate::purchases::clear_platform_purchases();
        crate::video_decoder::set_platform_decoder_capabilities(None);
    }
}

#[cfg(test)]
pub(crate) fn test_service_guard() -> TestServiceGuard {
    static TEST_SERVICE_LOCK: Mutex<()> = Mutex::new(());
    TestServiceGuard {
        _guard: TEST_SERVICE_LOCK.lock(),
    }
}

impl RecoveryGate {
    pub(crate) const fn new() -> Self {
        Self {
            state: Mutex::new(None),
            healthy: AtomicBool::new(true),
        }
    }

    pub(crate) fn try_start(&self) -> bool {
        self.healthy.store(false, Ordering::Release);
        let now = Instant::now();
        let mut state = self.state.lock();
        let state = state.get_or_insert(RecoveryState {
            next_attempt: now,
            delay: Duration::ZERO,
        });
        if now < state.next_attempt {
            return false;
        }
        let delay = state.delay.max(Duration::from_millis(16));
        state.next_attempt = now + delay;
        state.delay = (delay * 2).min(Duration::from_secs(2));
        true
    }

    pub(crate) fn succeeded(&self) {
        if self.healthy.swap(true, Ordering::AcqRel) {
            return;
        }
        let mut state = self.state.lock();
        *state = None;
    }
}

#[cfg(test)]
#[path = "tests/registry_tests.rs"]
mod tests;

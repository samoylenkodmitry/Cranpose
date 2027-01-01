use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use parking_lot::{Mutex, RwLock};
use portable_atomic::AtomicU64;
use web_time::{Duration, Instant};

type StateObserver<T> = Arc<dyn Fn(T) + Send + Sync>;

pub(crate) struct ObserverHub<T> {
    observers: Mutex<Vec<(u64, StateObserver<T>)>>,
    next_id: AtomicU64,
}

impl<T: Clone> ObserverHub<T> {
    pub(crate) const fn new() -> Self {
        Self {
            observers: Mutex::new(Vec::new()),
            next_id: AtomicU64::new(1),
        }
    }

    pub(crate) fn subscribe(&self, observer: impl Fn(T) + Send + Sync + 'static) -> u64 {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        self.observers.lock().push((id, Arc::new(observer)));
        id
    }

    pub(crate) fn unsubscribe(&self, id: u64) {
        self.observers.lock().retain(|(entry, _)| *entry != id);
    }

    pub(crate) fn clear(&self) {
        self.observers.lock().clear();
    }

    pub(crate) fn notify(&self, snapshot: impl FnOnce() -> T) {
        let listeners: Vec<StateObserver<T>> = self
            .observers
            .lock()
            .iter()
            .map(|(_, observer)| Arc::clone(observer))
            .collect();
        if listeners.is_empty() {
            return;
        }
        let value = snapshot();
        for observer in listeners {
            observer(value.clone());
        }
    }
}

pub(crate) struct ServiceRegistry<T: ?Sized> {
    value: RwLock<Backend<Arc<T>>>,
    warned: AtomicBool,
    declaration: Option<Declaration>,
}

// The line of the build script that gives an application a service. Android and
// the Apple platforms build in no service without it.
pub(crate) struct Declaration {
    line: &'static str,
    named: AtomicBool,
}

impl Declaration {
    pub(crate) const fn new(line: &'static str) -> Self {
        Self {
            line,
            named: AtomicBool::new(false),
        }
    }

    // Names the line in the log, once, for a call that found no backend.
    pub(crate) fn name_missing(&self) {
        if cfg!(any(target_os = "android", target_vendor = "apple"))
            && !self.named.swap(true, Ordering::AcqRel)
        {
            log::warn!(
                "this call does nothing: declare {} in the build script and hand CAPABILITIES to the \
                 launcher; where both are there, this platform does not have the service",
                self.line
            );
        }
    }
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
        Self::with_declaration(None)
    }

    // The registry of a service that the build script declares with `line`.
    pub(crate) const fn declared(line: &'static str) -> Self {
        Self::with_declaration(Some(Declaration::new(line)))
    }

    const fn with_declaration(declaration: Option<Declaration>) -> Self {
        Self {
            value: RwLock::new(Backend::Unasked),
            warned: AtomicBool::new(false),
            declaration,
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
        let backend = self.value.read().get();
        if backend.is_none()
            && let Some(declaration) = &self.declaration
        {
            declaration.name_missing();
        }
        backend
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
        crate::app_badge::clear_platform_app_badge();
        crate::app_icon::clear_platform_app_icon();
        crate::audio::clear_platform_audio();
        crate::camera::clear_platform_camera();
        crate::clipboard::clear_platform_clipboard_service();
        crate::device_auth::set_platform_device_authenticator(None);
        crate::drag_and_drop::clear_platform_drag_and_drop();
        crate::drag_and_drop::clear_drag_and_drop_events();
        crate::haptics::clear_platform_haptics();
        crate::home_shortcut::clear_platform_home_shortcut();
        crate::image_picker::clear_platform_image_picker();
        crate::media::clear_platform_media_player();
        crate::media_route::clear_platform_media_route();
        crate::network_request::clear_platform_network_requester();
        crate::network_status::clear_platform_network_monitor();
        crate::notifier::clear_platform_notifier();
        crate::purchases::clear_platform_purchases();
        crate::screen_privacy::clear_platform_screen_privacy();
        crate::speech::clear_platform_speech();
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

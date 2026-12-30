use std::sync::{
    Arc,
    atomic::{AtomicU8, Ordering},
};

use cranpose_services::{ScreenPrivacyBackend, set_platform_screen_privacy};

type Wake = Arc<dyn Fn() + Send + Sync>;

const PENDING_NONE: u8 = 0;
const PENDING_UNPROTECTED: u8 = 1;
const PENDING_PROTECTED: u8 = 2;

static PENDING_PROTECTION: AtomicU8 = AtomicU8::new(PENDING_NONE);

struct DesktopScreenPrivacy {
    wake: Wake,
}

impl ScreenPrivacyBackend for DesktopScreenPrivacy {
    fn set_capture_protected(&self, protected: bool) {
        let state = if protected {
            PENDING_PROTECTED
        } else {
            PENDING_UNPROTECTED
        };
        PENDING_PROTECTION.store(state, Ordering::Release);
        (self.wake)();
    }

    fn supports_capture_protection(&self) -> bool {
        cfg!(any(target_os = "macos", target_os = "windows"))
    }
}

pub(crate) fn install(wake: impl Fn() + Send + Sync + 'static) {
    set_platform_screen_privacy(Arc::new(DesktopScreenPrivacy {
        wake: Arc::new(wake),
    }));
}

pub(crate) fn take_pending_protection() -> Option<bool> {
    match PENDING_PROTECTION.swap(PENDING_NONE, Ordering::AcqRel) {
        PENDING_PROTECTED => Some(true),
        PENDING_UNPROTECTED => Some(false),
        _ => None,
    }
}

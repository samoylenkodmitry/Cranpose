use std::sync::OnceLock;

static HEAP_RELEASE: OnceLock<fn()> = OnceLock::new();

/// Sets the call with which the app gives the free pages of its heap back to
/// the system; the first one set stays. Pipeline compiles leave many such
/// pages. A compiler thread makes the call once after the start and after each
/// later batch of background compiles, when 300 frames in a row brought no new
/// one or the app rests.
pub fn set_heap_release(release: fn()) {
    HEAP_RELEASE.get_or_init(|| release);
}

pub(super) fn releases_heap() -> bool {
    HEAP_RELEASE.get().is_some()
}

pub(super) fn release_heap() {
    if let Some(release) = HEAP_RELEASE.get() {
        release();
    }
}

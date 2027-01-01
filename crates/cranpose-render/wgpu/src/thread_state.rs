use std::cell::{Cell, RefCell};

#[cfg(not(target_arch = "wasm32"))]
use crate::frame_graph::fence_profile::Profile;

pub(crate) struct WgpuThreadState {
    pub(crate) off_frame_builds: Cell<bool>,
    // Whether the thread builds for a capture, ahead of the captured frame.
    pub(crate) capture_builds: Cell<bool>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) background_frame: Cell<bool>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) frame_needs_start: Cell<bool>,
    pub(crate) thread_builds: Cell<u64>,
    // The frame scenes this thread built, each with a bank on the heap.
    pub(crate) frame_scenes_built: Cell<u64>,
    pub(crate) upload_write_calls: Cell<u32>,
    pub(crate) render_pass_pixels: Cell<u64>,
    pub(crate) render_pass_labels: RefCell<Vec<(String, u32)>>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fence_profile: RefCell<Profile>,
    #[cfg(any(all(target_arch = "wasm32", target_os = "unknown"), test))]
    pub(crate) retired: RefCell<Vec<crate::retired::Retired>>,
}

impl WgpuThreadState {
    const fn new() -> Self {
        Self {
            off_frame_builds: Cell::new(false),
            capture_builds: Cell::new(false),
            #[cfg(not(target_arch = "wasm32"))]
            background_frame: Cell::new(false),
            #[cfg(not(target_arch = "wasm32"))]
            frame_needs_start: Cell::new(false),
            thread_builds: Cell::new(0),
            frame_scenes_built: Cell::new(0),
            upload_write_calls: Cell::new(0),
            render_pass_pixels: Cell::new(0),
            render_pass_labels: RefCell::new(Vec::new()),
            #[cfg(not(target_arch = "wasm32"))]
            fence_profile: RefCell::new(Profile::new()),
            #[cfg(any(all(target_arch = "wasm32", target_os = "unknown"), test))]
            retired: RefCell::new(Vec::new()),
        }
    }
}

thread_local! {
    static STATE: WgpuThreadState = const { WgpuThreadState::new() };
}

pub(crate) fn with<R>(f: impl FnOnce(&WgpuThreadState) -> R) -> R {
    cranpose_core::with_or_fresh(&STATE, WgpuThreadState::new, f)
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn try_with<R>(f: impl FnOnce(&WgpuThreadState) -> R) -> Option<R> {
    STATE.try_with(f).ok()
}

#[cfg(not(target_arch = "wasm32"))]
#[inline]
pub(crate) fn note_frame_needs_start() {
    with(|state| state.frame_needs_start.set(true));
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) struct FrameStartExit<'a> {
    prev: bool,
    pub(crate) returns: &'a mut crate::frame_packet::RenderReturns,
}

#[cfg(not(target_arch = "wasm32"))]
impl<'a> FrameStartExit<'a> {
    #[inline]
    pub(crate) fn enter(returns: &'a mut crate::frame_packet::RenderReturns) -> Self {
        Self {
            prev: with(|state| state.frame_needs_start.replace(false)),
            returns,
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for FrameStartExit<'_> {
    #[inline]
    fn drop(&mut self) {
        let prev = self.prev;
        if try_with(|state| state.frame_needs_start.replace(prev)).unwrap_or(false) {
            self.returns.needs_background_start = true;
        }
    }
}

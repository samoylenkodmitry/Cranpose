#![expect(
    unsafe_code,
    reason = "Objective-C messages to QuartzCore and UIKit display links"
)]

use std::cell::Cell;

use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, rc::Retained, sel,
};
use objc2_foundation::{NSObject, NSObjectProtocol, NSRunLoop, NSRunLoopCommonModes};
use objc2_quartz_core::{CADisplayLink, CAFrameRateRange};
use objc2_ui_kit::{UIScreen, UIView};

const FALLBACK_MAX_FPS: f32 = 60.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FrameRateMode {
    Idle,
    DisplayMax,
}

struct TargetIvars {
    on_tick: Box<dyn Fn()>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "CranposeDisplayLinkTarget"]
    #[ivars = TargetIvars]
    struct DisplayLinkTarget;

    unsafe impl NSObjectProtocol for DisplayLinkTarget {}

    impl DisplayLinkTarget {
        #[unsafe(method(tick:))]
        fn tick(&self, _link: &CADisplayLink) {
            (self.ivars().on_tick)();
        }
    }
);

impl DisplayLinkTarget {
    fn new(mtm: MainThreadMarker, on_tick: Box<dyn Fn()>) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(TargetIvars { on_tick });
        unsafe { msg_send![super(this), init] }
    }
}

pub(crate) fn frame_rate_range(max_fps: f32, mode: FrameRateMode) -> CAFrameRateRange {
    match mode {
        FrameRateMode::Idle => CAFrameRateRange {
            minimum: 0.0,
            maximum: 0.0,
            preferred: 0.0,
        },
        FrameRateMode::DisplayMax => {
            let rate = if max_fps.is_finite() && max_fps > 0.0 {
                max_fps
            } else {
                FALLBACK_MAX_FPS
            };
            CAFrameRateRange {
                minimum: rate,
                maximum: rate,
                preferred: rate,
            }
        }
    }
}

#[expect(
    deprecated,
    reason = "a keyboard extension view can lack a window scene before it appears"
)]
pub(crate) fn main_screen(mtm: MainThreadMarker) -> Retained<UIScreen> {
    UIScreen::mainScreen(mtm)
}

pub(crate) fn screen_max_fps(screen: Option<&UIScreen>, mtm: MainThreadMarker) -> f32 {
    let fallback;
    let active = match screen {
        Some(screen) => screen,
        None => {
            fallback = main_screen(mtm);
            &fallback
        }
    };
    active.maximumFramesPerSecond() as f32
}

pub(crate) fn apply_frame_rate(link: &CADisplayLink, max_fps: f32, mode: FrameRateMode) {
    let supported: bool =
        unsafe { msg_send![link, respondsToSelector: sel!(setPreferredFrameRateRange:)] };
    if supported {
        link.setPreferredFrameRateRange(frame_rate_range(max_fps, mode));
    }
}

// Main-thread CADisplayLink asking ProMotion panels for their maximum rate only
// during active animation or scrolling.
pub(crate) struct FramePacer {
    link: Retained<CADisplayLink>,
    mode: Cell<FrameRateMode>,
    max_fps: Cell<f32>,
    invalidated: Cell<bool>,
}

impl FramePacer {
    pub(crate) fn new(mtm: MainThreadMarker, on_tick: Box<dyn Fn()>) -> Self {
        let target = DisplayLinkTarget::new(mtm, on_tick);
        let link = unsafe { CADisplayLink::displayLinkWithTarget_selector(&target, sel!(tick:)) };
        apply_frame_rate(&link, 0.0, FrameRateMode::Idle);
        link.setPaused(true);
        // SAFETY: `Drop` invalidates the link before this pacer leaves scope.
        unsafe { link.addToRunLoop_forMode(&NSRunLoop::mainRunLoop(), NSRunLoopCommonModes) };
        Self {
            link,
            mode: Cell::new(FrameRateMode::Idle),
            max_fps: Cell::new(0.0),
            invalidated: Cell::new(false),
        }
    }

    pub(crate) fn set_for_view(
        &self,
        view: Option<&UIView>,
        mtm: MainThreadMarker,
        mode: FrameRateMode,
    ) {
        let screen = view.and_then(|view| view.window()).map(|w| w.screen());
        self.set_mode(screen.as_deref(), mtm, mode);
    }

    pub(crate) fn set_mode(
        &self,
        screen: Option<&UIScreen>,
        mtm: MainThreadMarker,
        mode: FrameRateMode,
    ) {
        if self.invalidated.get() {
            return;
        }
        let max_fps = match mode {
            FrameRateMode::DisplayMax => screen_max_fps(screen, mtm),
            FrameRateMode::Idle => 0.0,
        };
        self.apply_mode(max_fps, mode);
    }

    fn apply_mode(&self, max_fps: f32, mode: FrameRateMode) {
        if self.mode.get() == mode && self.max_fps.get().to_bits() == max_fps.to_bits() {
            return;
        }
        self.mode.set(mode);
        self.max_fps.set(max_fps);
        apply_frame_rate(&self.link, max_fps, mode);
        self.link.setPaused(mode == FrameRateMode::Idle);
    }

    pub(crate) fn invalidate(&self) {
        if self.invalidated.replace(true) {
            return;
        }
        self.mode.set(FrameRateMode::Idle);
        self.max_fps.set(0.0);
        apply_frame_rate(&self.link, 0.0, FrameRateMode::Idle);
        self.link.setPaused(true);
        self.link.invalidate();
    }
}

impl Drop for FramePacer {
    fn drop(&mut self) {
        self.invalidate();
    }
}

#[cfg(test)]
fn detached_pacer() -> FramePacer {
    let target = NSObject::new();
    let link = unsafe { CADisplayLink::displayLinkWithTarget_selector(&target, sel!(description)) };
    apply_frame_rate(&link, 0.0, FrameRateMode::Idle);
    link.setPaused(true);
    FramePacer {
        link,
        mode: Cell::new(FrameRateMode::Idle),
        max_fps: Cell::new(0.0),
        invalidated: Cell::new(false),
    }
}

#[cfg(test)]
#[path = "tests/display_link_tests.rs"]
mod tests;

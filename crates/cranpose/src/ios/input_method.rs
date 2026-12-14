//! The system keyboard on iOS: a keyboard extension whose principal class is
//! `CranposeInputViewController`. Its view holds a `CAMetalLayer`, and the
//! board draws into it on the GPU on the frames of a `CADisplayLink` while the
//! board asks for frames.
//!
//! Everything runs on the extension's main thread. Only the frame waker may
//! run elsewhere; it wakes the display link through the main queue.
#![expect(
    unsafe_code,
    reason = "Objective-C messages to UIKit and NSExtensionMain"
)]

use std::{
    ffi::{CString, c_char, c_int, c_void},
    num::NonZeroU32,
    rc::Rc,
    time::{Duration, Instant},
};

use cranpose_render_wgpu::FreshFillLimit;
use cranpose_services::{HapticsRef, default_haptics};
use cranpose_ui::{Size, clipboard_session::PlatformClipboard};
use dispatch2::{DispatchQueue, DispatchTime};
use objc2::{
    ClassType, MainThreadMarker, MainThreadOnly, define_class, msg_send,
    rc::{Retained, Weak},
    runtime::{AnyClass, ProtocolObject},
    sel,
};
use objc2_core_foundation::CGRect;
use objc2_foundation::{NSObjectProtocol, NSSet, NSString, NSUUID};
use objc2_quartz_core::CAMetalLayer;
use objc2_ui_kit::{
    NSLayoutConstraint, UIEvent, UIInputViewController, UIKeyInput, UIResponder,
    UITextDocumentProxy, UITextInput, UITextInputDelegate, UITextInputTraits, UITouch, UIView,
    UIViewController,
};

use super::{
    display_link::{FramePacer, FrameRateMode, main_screen},
    input_method_uikit::{
        ProxyCursor, adjust_proxy_cursor, delete_surrounding_proxy, dispatch_special_key,
        effective_backing_scale, field_line_mode,
    },
};
use crate::{
    AppSettings, GpuContext, LaunchError,
    keyboard_host::{FrameRequest, KeyboardState, KeyboardWindow, TouchPhase},
    uikit_editor_info::{TextTraits, editor_info},
};
#[link(name = "Foundation", kind = "framework")]
unsafe extern "C" {
    fn NSExtensionMain(argc: c_int, argv: *const *const c_char) -> c_int;
}

// The layer of the board's view.
pub(crate) struct KeyboardLayer(Retained<CAMetalLayer>);

#[derive(Debug, thiserror::Error)]
pub(crate) enum KeyboardSurfaceError {
    #[error("the keyboard's surface: {0}")]
    Surface(#[from] wgpu::CreateSurfaceError),
    #[error("no GPU device for the keyboard: {0}")]
    Device(#[from] wgpu::RequestDeviceError),
    #[error("the keyboard's surface configuration: {0}")]
    Config(#[from] LaunchError),
}

impl KeyboardWindow for KeyboardLayer {
    type Error = KeyboardSurfaceError;

    // iOS ends a keyboard extension past ~177 MB (and as low as ~113 MB under
    // heavy host apps). Cold shader compiles remain strictly capped at 4 per
    // span inside `FillBudget::compile_deferral`, while allowing 128 warm or
    // prebuilt offscreen fill slots per 200 ms lets rapid back-to-back material
    // switches (each ~45 layers batched into a shared atlas pass) land on Frame
    // 0 with zero blinking waves; the 48 MB idle floor is clamped to the
    // renderer's shared `GpuMemoryBudget` derived from the process limit.
    const FRESH_FILL_LIMIT: Option<FreshFillLimit> = Some(FreshFillLimit {
        fills: NonZeroU32::new(128).unwrap(),
        span: Duration::from_millis(200),
        idle_bytes: 48 * 1024 * 1024,
    });

    fn same(&self, other: &Self) -> bool {
        Retained::as_ptr(&self.0) == Retained::as_ptr(&other.0)
    }

    fn instance(_settings: &AppSettings) -> wgpu::Instance {
        crate::wgpu_surface::new_instance()
    }

    fn device(
        adapter: &wgpu::Adapter,
    ) -> Result<(wgpu::Device, wgpu::Queue), KeyboardSurfaceError> {
        cranpose_render_wgpu::precompiled_shaders::register_bundled_metal_archives();
        Ok(pollster::block_on(adapter.request_device(
            &super::event_loop::ios_device_descriptor(adapter),
        ))?)
    }

    fn surface(
        &self,
        gpu: &GpuContext,
        (width, height): (u32, u32),
    ) -> Result<(wgpu::Surface<'static>, wgpu::SurfaceConfiguration), KeyboardSurfaceError> {
        let layer = Retained::as_ptr(&self.0).cast_mut().cast::<c_void>();
        // SAFETY: the layer outlives the surface: the host keeps both in one
        // target and drops the surface first.
        let surface = unsafe {
            gpu.instance
                .create_surface_unsafe(wgpu::SurfaceTargetUnsafe::CoreAnimationLayer(layer))
        }?;
        // Each image comes back with the frame it presented, so a frame draws
        // only what changed since.
        surface.keep_presented_images(true);
        // Double-buffer the extension swapchain (`maximumDrawableCount = 2`):
        // a Tall 3x board image is ~7.3 MB, so avoiding a third drawable cuts
        // permanent swapchain GPU memory by a full frame (~7.3 MB).
        let config = super::event_loop::ios_surface_config_with_latency(
            &surface,
            &gpu.adapter,
            width,
            height,
            1,
        )?;
        surface.configure(&gpu.device, &config);
        Ok((surface, config))
    }

    fn request_frame() {
        DispatchQueue::main().exec_async(wake);
    }

    // UIKit plays feedback in a keyboard extension only with Full Access:
    // the extension asks for it with `RequestsOpenAccess`, and the person
    // grants it in Settings. Without it the generators play nothing.
    fn haptics() -> HapticsRef {
        default_haptics()
    }

    fn clipboard() -> Rc<dyn PlatformClipboard> {
        super::clipboard::platform()
    }
}

// Maximum time to skip UIKit's transient pre-self-sizing default height
// (~224 pt) while waiting for our `allowsSelfSizing` height constraint to
// land; if a host genuinely clamps height, we draw after this window.
const HEIGHT_SETTLE_GRACE: Duration = Duration::from_millis(160);
const HEIGHT_SETTLE_TOLERANCE_PT: f64 = 16.0;

// The controller on screen and what it shows the board with.
pub(crate) struct KeyboardSession {
    controller: Weak<KeyboardController>,
    view: Retained<KeyboardView>,
    link: Option<FramePacer>,
    touch_moved: bool,
    height: Option<Retained<NSLayoutConstraint>>,
    // The document of the focused field, which changes with the field.
    document: Option<Retained<NSUUID>>,
    // True only while the view controller is appeared with a live host link.
    appeared: bool,
    // Grace window while waiting for UIInputView self-sizing to apply `height`.
    settle_deadline: Option<Instant>,
    settle_gen: u64,
    settle_timer_gen: u64,
    cursor_nav: crate::cursor_move::CursorNavigator,
}

impl KeyboardSession {
    fn set_link_mode(&self, mtm: MainThreadMarker, mode: FrameRateMode) {
        if let Some(link) = &self.link {
            link.set_for_view(Some(&self.view), mtm, mode);
        }
    }
}

fn with_keyboard<R>(f: impl FnOnce(&KeyboardState<KeyboardLayer>) -> R) -> R {
    crate::thread_state::with(|thread| f(&thread.input_method))
}

fn with_session<R>(f: impl FnOnce(&mut KeyboardSession) -> R) -> Option<R> {
    crate::thread_state::with(|thread| thread.ios.keyboard_session.borrow_mut().as_mut().map(f))
}

// The session of `controller`, and none for a controller UIKit replaced.
fn with_own_session<R>(
    controller: &KeyboardController,
    f: impl FnOnce(&mut KeyboardSession) -> R,
) -> Option<R> {
    with_session(|session| {
        let own = session
            .controller
            .load()
            .is_some_and(|current| std::ptr::eq(&*current, controller));
        own.then(|| f(session))
    })
    .flatten()
}

fn current_controller() -> Option<Retained<KeyboardController>> {
    with_session(|session| session.controller.load()).flatten()
}

// Runs the board in `settings` as the system keyboard, from the extension's
// main function.
pub(crate) fn run(settings: AppSettings) -> ! {
    crate::apple::mobile::init_logging();
    super::host::register();
    super::app_info::register();
    super::device_info::register();
    super::haptics::register();
    #[cfg(feature = "device-motion")]
    crate::apple::device_motion::register();
    crate::process_info::install();
    settings.start_process();
    with_keyboard(|keyboard| keyboard.install(settings));
    // NSExtensionMain finds the principal class by name.
    let _ = KeyboardController::class();
    let arguments: Vec<CString> = std::env::args()
        .filter_map(|argument| CString::new(argument).ok())
        .collect();
    let pointers: Vec<*const c_char> = arguments.iter().map(|argument| argument.as_ptr()).collect();
    let count = c_int::try_from(pointers.len()).unwrap_or(c_int::MAX);
    // SAFETY: the arguments live until the process ends, which
    // NSExtensionMain does not return before.
    let code = unsafe { NSExtensionMain(count, pointers.as_ptr()) };
    std::process::exit(code)
}

define_class!(
    #[unsafe(super(UIView, UIResponder, objc2_foundation::NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "CranposeKeyboardView"]
    #[ivars = ()]
    pub(crate) struct KeyboardView;

    unsafe impl NSObjectProtocol for KeyboardView {}

    impl KeyboardView {
        #[unsafe(method(layerClass))]
        fn layer_class() -> &'static AnyClass {
            CAMetalLayer::class()
        }

        #[unsafe(method(layoutSubviews))]
        fn layout_subviews(&self) {
            let _: () = unsafe { msg_send![super(self), layoutSubviews] };
            self.surface_changed();
        }

        #[unsafe(method(didMoveToWindow))]
        fn did_move_to_window(&self) {
            let _: () = unsafe { msg_send![super(self), didMoveToWindow] };
            if self.window().is_some() {
                self.surface_changed();
            }
        }

        #[unsafe(method(touchesBegan:withEvent:))]
        fn touches_began(&self, touches: &NSSet<UITouch>, _event: Option<&UIEvent>) {
            self.touch(touches, TouchPhase::Down);
        }

        #[unsafe(method(touchesMoved:withEvent:))]
        fn touches_moved(&self, touches: &NSSet<UITouch>, _event: Option<&UIEvent>) {
            self.touch(touches, TouchPhase::Move);
        }

        #[unsafe(method(touchesEnded:withEvent:))]
        fn touches_ended(&self, touches: &NSSet<UITouch>, _event: Option<&UIEvent>) {
            self.touch(touches, TouchPhase::Up);
        }

        #[unsafe(method(touchesCancelled:withEvent:))]
        fn touches_cancelled(&self, touches: &NSSet<UITouch>, _event: Option<&UIEvent>) {
            self.touch(touches, TouchPhase::Cancel);
        }
    }
);

impl KeyboardView {
    fn new(mtm: MainThreadMarker, frame: CGRect) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(());
        let view: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: frame] };
        view.setTranslatesAutoresizingMaskIntoConstraints(false);
        view.setMultipleTouchEnabled(true);
        // A view backed by a CAMetalLayer starts at one pixel per point.
        view.setContentScaleFactor(main_screen(mtm).scale());
        view
    }

    fn pin_to(&self, root: &UIView) {
        self.leadingAnchor()
            .constraintEqualToAnchor(&root.leadingAnchor())
            .setActive(true);
        self.trailingAnchor()
            .constraintEqualToAnchor(&root.trailingAnchor())
            .setActive(true);
        self.topAnchor()
            .constraintEqualToAnchor(&root.topAnchor())
            .setActive(true);
        self.bottomAnchor()
            .constraintEqualToAnchor(&root.bottomAnchor())
            .setActive(true);
    }

    fn surface_changed(&self) {
        // Ignore pre-presentation layout passes while detached from a window
        // so Metal never allocates a swapchain or bakes textures at a transient
        // pre-constraint size before UIInputView self-sizing settles.
        if self.window().is_none() {
            return;
        }
        let bounds = self.bounds();
        // UIKit lays the view out at the whole screen before the board's
        // height constraint takes hold; a frame drawn then lays out and
        // draws the board at the screen's size, only to draw it again.
        let screen = main_screen(self.mtm());
        if bounds.size.height >= screen.bounds().size.height {
            return;
        }
        if self.should_defer_transient_height(bounds.size.height) {
            return;
        }
        let scale = effective_backing_scale(bounds.size.width, bounds.size.height, screen.scale());
        if (self.contentScaleFactor() - scale).abs() > 0.01 {
            self.setContentScaleFactor(scale);
        }
        let pixels = |points: f64| (points * scale).round().max(0.0) as u32;
        let size = (pixels(bounds.size.width), pixels(bounds.size.height));
        let Ok(layer) = self.layer().downcast::<CAMetalLayer>() else {
            log::error!("the keyboard's view has no CAMetalLayer");
            return;
        };
        if size.0 == 0 || size.1 == 0 {
            return;
        }
        let changed = with_keyboard(|keyboard| {
            keyboard.surface_changed(KeyboardLayer(layer), size, scale as f32)
        });
        match changed {
            Ok(()) => wake(),
            Err(error) => log::error!("the keyboard cannot draw: {error}"),
        }
    }

    // Defers UIKit's transient ~224 pt pre-self-sizing layout pass for up to
    // `HEIGHT_SETTLE_GRACE` so Tall boards do not allocate a throwaway
    // swapchain or trigger a cache-miss shader compile before the requested
    // height constraint lands.
    fn should_defer_transient_height(&self, height: f64) -> bool {
        let mut schedule: Option<(Duration, u64)> = None;
        let deferred = with_session(|session| {
            if !std::ptr::eq(&*session.view, self) {
                return false;
            }
            let Some(deadline) = session.settle_deadline else {
                return false;
            };
            let Some(target_height) = session.height.as_ref().map(|c| c.constant()) else {
                return false;
            };
            let now = Instant::now();
            if (height - target_height).abs() <= HEIGHT_SETTLE_TOLERANCE_PT || now >= deadline {
                session.settle_deadline = None;
                return false;
            }
            let epoch = session.settle_gen;
            if session.settle_timer_gen != epoch {
                session.settle_timer_gen = epoch;
                schedule = Some((deadline.saturating_duration_since(now), epoch));
            }
            true
        })
        .unwrap_or(false);
        if let Some((wait, epoch)) = schedule
            && let Ok(when) = DispatchTime::try_from(wait)
        {
            let _ = DispatchQueue::main().after(when, move || {
                let view = with_session(|session| {
                    if session.settle_gen == epoch && session.settle_deadline.is_some() {
                        session.settle_deadline = None;
                        Some(session.view.clone())
                    } else {
                        None
                    }
                })
                .flatten();
                if let Some(view) = view {
                    view.surface_changed();
                }
            });
        }
        deferred
    }

    fn touch(&self, touches: &NSSet<UITouch>, phase: TouchPhase) {
        let scale = self.contentScaleFactor();
        for touch in touches {
            let point = touch.locationInView(Some(self));
            // A touch is the same object from its start to its end.
            let pointer = Retained::as_ptr(&touch) as u64;
            with_keyboard(|keyboard| {
                keyboard.touch(
                    pointer,
                    phase,
                    (point.x * scale) as f32,
                    (point.y * scale) as f32,
                );
            });
        }
        with_session(|session| match phase {
            TouchPhase::Move => session.touch_moved = true,
            TouchPhase::Up | TouchPhase::Cancel => session.touch_moved = false,
            TouchPhase::Down => {}
        });
        wake();
    }
}

define_class!(
    #[unsafe(super(UIInputViewController, UIViewController, UIResponder, objc2_foundation::NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "CranposeInputViewController"]
    #[ivars = ()]
    pub(crate) struct KeyboardController;

    unsafe impl NSObjectProtocol for KeyboardController {}

    unsafe impl UITextInputDelegate for KeyboardController {
        #[unsafe(method(textDidChange:))]
        fn text_did_change(&self, text_input: Option<&ProtocolObject<dyn UITextInput>>) {
            let _: () = unsafe { msg_send![super(self), textDidChange: text_input] };
            // UIKit fires textDidChange both before host connection setup and
            // during view-service teardown; ignore proxy queries while detached.
            let active = with_own_session(self, |session| session.appeared).unwrap_or(false)
                && self.view().and_then(|root| root.window()).is_some();
            if !active {
                return;
            }
            self.read_field();
            self.on_proxy_updated();
        }
    }

    impl KeyboardController {
        #[unsafe(method(viewDidLoad))]
        fn view_did_load(&self) {
            let _: () = unsafe { msg_send![super(self), viewDidLoad] };
            let Some(root) = self.view() else {
                return;
            };
            let view = KeyboardView::new(self.mtm(), root.bounds());
            root.addSubview(&view);
            view.pin_to(&root);
            let replaced = crate::thread_state::with(|thread| {
                let mut slot = thread.ios.keyboard_session.borrow_mut();
                // Dropping the replaced session invalidates its old display link.
                let had_previous = slot.is_some();
                *slot = Some(KeyboardSession {
                    controller: Weak::new(self),
                    view,
                    link: None,
                    touch_moved: false,
                    height: None,
                    document: None,
                    appeared: false,
                    settle_deadline: Some(Instant::now() + HEIGHT_SETTLE_GRACE),
                    settle_gen: 1,
                    settle_timer_gen: 0,
                    cursor_nav: crate::cursor_move::CursorNavigator::default(),
                });
                had_previous
            });
            if replaced {
                with_keyboard(KeyboardState::surface_destroyed);
            }
            self.hold_height();
        }

        #[unsafe(method(viewWillAppear:))]
        fn view_will_appear(&self, animated: bool) {
            let _: () = unsafe { msg_send![super(self), viewWillAppear: animated] };
            with_own_session(self, |session| {
                session.document = None;
                session.appeared = false;
                session.touch_moved = false;
                session.settle_deadline = Some(Instant::now() + HEIGHT_SETTLE_GRACE);
                session.settle_gen = session.settle_gen.wrapping_add(1);
                session.cursor_nav.reset_session();
                // The board's view left the root when the board hid.
                if session.view.superview().is_none()
                    && let Some(root) = self.view()
                {
                    root.addSubview(&session.view);
                    session.view.pin_to(&root);
                }
                // The board left its surface when it hid; the layout makes one again.
                session.view.setNeedsLayout();
            });
            #[cfg(feature = "device-motion")]
            crate::apple::device_motion::set_suspended(false);
            self.hold_height();
            self.start_frames();
            with_keyboard(|keyboard| keyboard.set_visible(true));
        }

        #[unsafe(method(updateViewConstraints))]
        fn update_view_constraints(&self) {
            let _: () = unsafe { msg_send![super(self), updateViewConstraints] };
            self.hold_height();
        }

        #[unsafe(method(didReceiveMemoryWarning))]
        fn did_receive_memory_warning(&self) {
            let _: () = unsafe { msg_send![super(self), didReceiveMemoryWarning] };
            with_keyboard(KeyboardState::did_receive_memory_warning);
        }

        // The text proxy can read freed state in viewWillAppear when UIKit
        // shows the board again soon after it hid: an iPhone 17 Pro Max
        // crashed within ten shows two seconds apart. Deferring the initial
        // proxy read to the next main-queue turn after viewDidAppear lets
        // UIKit finish establishing the remote view-service host connection.
        #[unsafe(method(viewDidAppear:))]
        fn view_did_appear(&self, animated: bool) {
            let _: () = unsafe { msg_send![super(self), viewDidAppear: animated] };
            with_own_session(self, |session| {
                session.appeared = true;
            });
            DispatchQueue::main().exec_async(|| {
                let Some(controller) = current_controller() else {
                    return;
                };
                let ready = with_own_session(&controller, |session| session.appeared)
                    .unwrap_or(false)
                    && controller.view().and_then(|root| root.window()).is_some();
                if ready {
                    controller.read_field();
                }
            });
        }

        #[unsafe(method(viewWillDisappear:))]
        fn view_will_disappear(&self, animated: bool) {
            let _: () = unsafe { msg_send![super(self), viewWillDisappear: animated] };
            let own = with_own_session(self, |s| {
                s.settle_deadline = None;
                (s.appeared, s.touch_moved, s.link) = (false, false, None);
            });
            if own.is_some() {
                #[cfg(feature = "device-motion")]
                crate::apple::device_motion::set_suspended(true);
            }
        }

        #[unsafe(method(viewDidDisappear:))]
        fn view_did_disappear(&self, animated: bool) {
            let _: () = unsafe { msg_send![super(self), viewDidDisappear: animated] };
            let own = with_own_session(self, |s| (s.appeared, s.touch_moved, s.link) = (false, false, None));
            if own.is_some() {
                #[cfg(feature = "device-motion")]
                crate::apple::device_motion::set_suspended(true);
                // A hidden board keeps no surface images or pooled GPU targets.
                with_keyboard(KeyboardState::surface_destroyed);
            }
            // UIKit keeps the root view of a controller it let go, and the
            // board's view in it would keep its layer's images: on an iPhone
            // 17 Pro Max ten shows held about 55 MB more GPU memory. The
            // board's view leaves the root.
            if let Some(root) = self.view() {
                for view in root.subviews() {
                    if view.isKindOfClass(KeyboardView::class()) {
                        view.removeFromSuperview();
                    }
                }
            }
        }
    }
);

impl KeyboardController {
    fn step_frame(&self) {
        // Drain Metal drawables, encoders and UIKit temporaries at the end
        // of every display-link tick before returning to the run loop.
        objc2::rc::autoreleasepool(|_| {
            let request = with_keyboard(KeyboardState::frame);
            with_own_session(self, |session| {
                let mode =
                    if request == FrameRequest::Next || std::mem::take(&mut session.touch_moved) {
                        FrameRateMode::DisplayMax
                    } else {
                        FrameRateMode::Idle
                    };
                session.set_link_mode(self.mtm(), mode);
            });
            if let FrameRequest::After(wait) = request
                && let Ok(when) = DispatchTime::try_from(wait)
            {
                let _ = DispatchQueue::main().after(when, wake);
            }
        });
    }
    // Keeps the board at the height the application names for this screen.
    fn hold_height(&self) {
        let Some(root) = self.view() else {
            return;
        };
        let screen = main_screen(self.mtm()).bounds().size;
        let Some(requested) = with_keyboard(|keyboard| {
            keyboard.height(Size {
                width: screen.width as f32,
                height: screen.height as f32,
            })
        }) else {
            return;
        };
        let max_ios = (screen.height as f32 * 0.50).max(210.0);
        let height = requested.clamp(170.0, max_ios);
        let allows_self_sizing: bool =
            unsafe { msg_send![&*root, respondsToSelector: sel!(setAllowsSelfSizing:)] };
        if allows_self_sizing {
            let _: () = unsafe { msg_send![&*root, setAllowsSelfSizing: true] };
        }
        with_own_session(self, |session| {
            if let Some(existing) = session.height.as_ref() {
                if (existing.constant() - f64::from(height)).abs() < 0.5 && existing.isActive() {
                    return;
                }
                existing.setConstant(f64::from(height));
                existing.setActive(true);
                session.view.setNeedsLayout();
                root.setNeedsLayout();
                if let Some(superview) = root.superview() {
                    superview.setNeedsLayout();
                }
                return;
            }
            let constraint = session
                .view
                .heightAnchor()
                .constraintEqualToConstant(f64::from(height));
            // Just below UILayoutPriorityRequired (1000) so UIKit honours our
            // height through UIInputView self-sizing without asserting during
            // host transition animations.
            constraint.setPriority(999.0);
            constraint.setActive(true);
            session.height = Some(constraint);
            session.view.setNeedsLayout();
            root.setNeedsLayout();
        });
    }

    fn start_frames(&self) {
        let mtm = self.mtm();
        let weak = Weak::new(self);
        let link = FramePacer::new(
            mtm,
            Box::new(move || {
                if let Some(controller) = weak.load() {
                    controller.step_frame();
                }
            }),
        );
        with_own_session(self, |session| {
            link.set_for_view(Some(&session.view), mtm, FrameRateMode::DisplayMax);
            session.link = Some(link);
        });
    }

    // Drains any queued cursor steps or deferred column alignment now
    // that UIKit delivered updated context from the host app.
    fn on_proxy_updated(&self) {
        let proxy = self.textDocumentProxy();
        let mode = field_line_mode(&proxy);
        let cursor = ProxyCursor(&proxy);
        let next_flight = with_own_session(self, |session| {
            crate::cursor_move::on_proxy_context_updated(&cursor, &mut session.cursor_nav, mode)
        })
        .flatten();
        if let Some(flight_id) = next_flight {
            schedule_flight_timeout(flight_id);
        }
    }

    // Reads the focused field from the text proxy. A new document means a
    // new field took the keyboard.
    fn read_field(&self) {
        let proxy = self.textDocumentProxy();
        let traits = TextTraits {
            keyboard_type: proxy.keyboardType().0,
            return_key_type: proxy.returnKeyType().0,
            autocapitalization: proxy.autocapitalizationType().0,
            secure: proxy.isSecureTextEntry(),
            needs_switch_key: self.needsInputModeSwitchKey(),
        };
        let before = proxy
            .documentContextBeforeInput()
            .map_or_else(String::new, |text| text.to_string());
        let after = proxy
            .documentContextAfterInput()
            .map_or_else(String::new, |text| text.to_string());
        let editor = editor_info(traits, &before);
        // The proxy names no document while its field is still coming up:
        // the field stays the one the board last saw, or a new one when it
        // saw none.
        let document: Option<Retained<NSUUID>> = unsafe { msg_send![&*proxy, documentIdentifier] };
        let started = with_own_session(self, |session| {
            let changed = match document {
                Some(document) => {
                    let same = session
                        .document
                        .as_ref()
                        .is_some_and(|current| current.isEqual(Some(&document)));
                    session.document = Some(document);
                    !same
                }
                None => session.document.is_none(),
            };
            if changed {
                session.cursor_nav.reset_session();
            }
            session.cursor_nav.note_context(&before, &after);
            changed
        });
        with_keyboard(|keyboard| match started {
            Some(true) => keyboard.start_input(editor),
            _ => keyboard.update_editor(editor),
        });
        wake();
    }
}

// Lets the display link draw the next frame at the screen maximum rate.
fn wake() {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    with_session(|session| session.set_link_mode(mtm, FrameRateMode::DisplayMax));
}

fn with_proxy(f: impl FnOnce(&ProtocolObject<dyn UITextDocumentProxy>)) {
    match current_controller() {
        Some(controller) => f(&controller.textDocumentProxy()),
        None => log::warn!("the keyboard has no field to type into"),
    }
}

fn schedule_flight_timeout(flight_id: u64) {
    if let Ok(when) = DispatchTime::try_from(crate::cursor_move::XPC_SYNC_TIMEOUT) {
        let _ = DispatchQueue::main().after(when, move || {
            let Some(controller) = current_controller() else {
                return;
            };
            let proxy = controller.textDocumentProxy();
            let mode = field_line_mode(&proxy);
            let cursor = ProxyCursor(&proxy);
            let next_flight = with_own_session(&controller, |session| {
                crate::cursor_move::on_proxy_timeout(
                    &cursor,
                    &mut session.cursor_nav,
                    mode,
                    flight_id,
                )
            })
            .flatten();
            if let Some(next_id) = next_flight {
                schedule_flight_timeout(next_id);
            }
        });
    }
}

pub(super) fn reset_cursor_navigation() {
    with_session(|session| session.cursor_nav.reset_navigation());
}

pub(crate) fn commit_text(text: &str) {
    reset_cursor_navigation();
    with_proxy(|proxy| proxy.insertText(&NSString::from_str(text)));
}

pub(crate) fn delete_backward() {
    reset_cursor_navigation();
    with_proxy(UIKeyInput::deleteBackward);
}

// A field runs its return key's action when it receives a new line.
pub(crate) fn perform_ime_action() {
    commit_text("\n");
}

pub(crate) fn switch_to_next_keyboard() {
    if let Some(controller) = current_controller() {
        controller.advanceToNextInputMode();
    }
}

pub(crate) fn text_before_cursor(max: usize) -> Option<String> {
    let controller = current_controller()?;
    let text = controller
        .textDocumentProxy()
        .documentContextBeforeInput()?
        .to_string();
    let skip = text.chars().count().saturating_sub(max);
    Some(text.chars().skip(skip).collect())
}

pub(crate) fn text_after_cursor(max: usize) -> Option<String> {
    let controller = current_controller()?;
    let text = controller
        .textDocumentProxy()
        .documentContextAfterInput()?
        .to_string();
    Some(text.chars().take(max).collect())
}

pub(crate) fn selected_text() -> Option<String> {
    let controller = current_controller()?;
    let text = controller.textDocumentProxy().selectedText()?.to_string();
    (!text.is_empty()).then_some(text)
}

pub(crate) fn delete_surrounding_text(before: usize, after: usize) {
    reset_cursor_navigation();
    with_proxy(|proxy| delete_surrounding_proxy(proxy, before, after));
}

pub(super) fn adjust_cursor(
    compute: impl FnOnce(&str, &str, crate::cursor_move::CursorSelection) -> isize,
) {
    with_proxy(|proxy| adjust_proxy_cursor(proxy, compute));
}

fn run_cursor_step(
    step: impl Fn(
        &ProxyCursor<'_>,
        &mut crate::cursor_move::CursorNavigator,
        crate::cursor_move::FieldLineMode,
    ) -> Option<u64>,
) {
    let Some(controller) = current_controller() else {
        log::warn!("the keyboard has no field to type into");
        return;
    };
    let proxy = controller.textDocumentProxy();
    let mode = field_line_mode(&proxy);
    let cursor = ProxyCursor(&proxy);
    let mut flight_id = None;
    let handled = with_session(|session| {
        flight_id = step(&cursor, &mut session.cursor_nav, mode);
    });
    if handled.is_none() {
        let mut nav = crate::cursor_move::CursorNavigator::default();
        let _ = step(&cursor, &mut nav, mode);
    } else if let Some(id) = flight_id {
        schedule_flight_timeout(id);
    }
}

// Serializes horizontal cursor moves through the async-XPC navigator so moves
// cross `\n` boundaries cleanly on multiline views without spamming out-of-bounds
// offsets on single-line fields or desynchronizing rapid bursts.
pub(crate) fn move_cursor(offset: i32) {
    if offset == 0 {
        return;
    }
    run_cursor_step(|cursor, nav, mode| {
        crate::cursor_move::step_horizontal_proxy(cursor, nav, mode, offset)
    });
}

pub(crate) fn move_cursor_lines(lines: i32) {
    if lines == 0 {
        return;
    }
    run_cursor_step(|cursor, nav, mode| {
        crate::cursor_move::step_vertical_proxy(cursor, nav, mode, lines)
    });
}

pub(crate) fn extend_selection(offset: i32) {
    // UIKit's UITextDocumentProxy does not expose programmatic range selection;
    // keep caret navigation graceful while `selected_text()` exposes native selections.
    move_cursor(offset);
}

pub(crate) fn extend_selection_lines(lines: i32) {
    move_cursor_lines(lines);
}

pub(crate) fn select_all() {
    // UIKit's UITextDocumentProxy has no select-all selector.
}

pub(crate) fn send_special_key(
    key: crate::input_method::SpecialKey,
    modifiers: crate::input_method::KeyModifiers,
) {
    dispatch_special_key(key, modifiers);
}

pub(crate) fn send_modified_char(ch: char, modifiers: crate::input_method::KeyModifiers) {
    let seq = crate::cursor_move::modified_char_sequence(ch, modifiers);
    commit_text(&seq);
}

pub(crate) fn hide() {
    if let Some(controller) = current_controller() {
        controller.dismissKeyboard();
    }
}

pub(crate) fn request_height_update() {
    // Dispatch asynchronously on the main queue: `request_height_update` is
    // commonly triggered from a `LaunchedEffect` inside `KeyboardState::frame()`
    // while `self.host` is mutably borrowed, and updating Auto Layout constraints
    // synchronously can re-enter `layoutSubviews` -> `surface_changed()`.
    DispatchQueue::main().exec_async(|| {
        if let Some(controller) = current_controller() {
            controller.hold_height();
        }
    });
}

pub(crate) fn open_url(url: &str) -> bool {
    let Some(controller) = current_controller() else {
        return false;
    };
    let ns_str = NSString::from_str(url);
    let Some(ns_url) = objc2_foundation::NSURL::URLWithString(&ns_str) else {
        return false;
    };
    // Walk the UIResponder chain from the keyboard view controller to reach
    // UIApplication (or, on iOS 18+, UIScene). Both respond to
    // `openURL:options:completionHandler:`, but UIApplication expects an
    // NSDictionary while UIScene expects UISceneOpenExternalURLOptions (or nil);
    // passing an NSDictionary to UIScene throws an ObjC unrecognized-selector
    // exception and aborts the keyboard extension. Prefer UIApplication if
    // present in the responder chain, otherwise fall back to UIScene with `nil`.
    let options = objc2_foundation::NSDictionary::<NSString, objc2_foundation::NSObject>::new();
    let app_class = AnyClass::get(c"UIApplication");
    let mut scene_fallback: Option<Retained<UIResponder>> = None;
    let mut responder: Option<Retained<UIResponder>> = Some(Retained::into_super(
        Retained::into_super(Retained::into_super(controller)),
    ));
    while let Some(current) = responder {
        let responds: bool = unsafe {
            msg_send![&*current, respondsToSelector: sel!(openURL:options:completionHandler:)]
        };
        if responds {
            let is_app =
                app_class.is_some_and(|cls| unsafe { msg_send![&*current, isKindOfClass: cls] });
            if is_app {
                unsafe {
                    let (): () = msg_send![
                        &*current,
                        openURL: &*ns_url,
                        options: &*options,
                        completionHandler: std::ptr::null::<objc2::runtime::AnyObject>()
                    ];
                }
                return true;
            }
            if scene_fallback.is_none() {
                scene_fallback = Some(current.clone());
            }
        }
        responder = current.nextResponder();
    }
    if let Some(scene) = scene_fallback {
        unsafe {
            let (): () = msg_send![
                &*scene,
                openURL: &*ns_url,
                options: std::ptr::null::<objc2::runtime::AnyObject>(),
                completionHandler: std::ptr::null::<objc2::runtime::AnyObject>()
            ];
        }
        return true;
    }
    false
}

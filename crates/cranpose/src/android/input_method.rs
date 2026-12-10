//! The system keyboard on Android: `CranposeInputMethodService` hands its
//! input view's surface here, and the board draws into it on the GPU.
//!
//! Everything runs on the main thread, where the service lives: the surface
//! callbacks, the `Choreographer` frames, the touches and the calls back into
//! the service. Only the frame waker may run elsewhere; it posts to the main
//! thread through the service.
#![expect(unsafe_code, reason = "JNI and NDK calls into the Android system")]

use std::{rc::Rc, sync::Arc};

use cranpose_render_wgpu::FreshFillLimit;
use cranpose_services::{HapticFeedback, Haptics, HapticsRef, set_platform_haptics};
use cranpose_ui::{EdgeInsets, Size, clipboard_session::PlatformClipboard};
use jni::{
    EnvUnowned, Outcome, jni_sig, jni_str,
    objects::{JClass, JObject, JString, JValue},
    sys::{jboolean, jfloat, jint, jlong},
};
use ndk::native_window::NativeWindow;

use super::{
    jni::{CachedClass, CachedStaticMethod, map_jni_error},
    surface::{AndroidSurfaceError, create_android_wgpu_surface},
};
use crate::{
    AppSettings, GpuContext,
    input_method::{EditorInfo, KeyModifiers, SpecialKey},
    keyboard_host::{FrameRequest, KeyboardState, KeyboardWindow, TouchPhase},
};

static SERVICE_CLASS: CachedClass =
    CachedClass::new("dev/cranpose/android/CranposeInputMethodService");

const fn service_method(
    name: &'static jni::strings::JNIStr,
    signature: jni::signature::MethodSignature<'static, 'static>,
) -> CachedStaticMethod {
    CachedStaticMethod::new(&SERVICE_CLASS, name, signature)
}

static REQUEST_FRAME: CachedStaticMethod =
    service_method(jni_str!("requestFrame"), jni_sig!("()V"));
static HAPTIC: CachedStaticMethod = service_method(jni_str!("haptic"), jni_sig!("(I)V"));
static SET_CLIPBOARD_TEXT: CachedStaticMethod = service_method(
    jni_str!("setClipboardText"),
    jni_sig!("(Ljava/lang/String;)V"),
);
static CLIPBOARD_TEXT: CachedStaticMethod =
    service_method(jni_str!("clipboardText"), jni_sig!("()Ljava/lang/String;"));
static COMMIT_TEXT: CachedStaticMethod =
    service_method(jni_str!("commitText"), jni_sig!("(Ljava/lang/String;)V"));
static DELETE_BACKWARD: CachedStaticMethod =
    service_method(jni_str!("deleteBackward"), jni_sig!("()V"));
static PERFORM_IME_ACTION: CachedStaticMethod =
    service_method(jni_str!("performImeAction"), jni_sig!("()V"));
static SWITCH_TO_NEXT_KEYBOARD: CachedStaticMethod =
    service_method(jni_str!("switchToNextKeyboard"), jni_sig!("()V"));
static TEXT_BEFORE_CURSOR: CachedStaticMethod = service_method(
    jni_str!("textBeforeCursor"),
    jni_sig!("(I)Ljava/lang/String;"),
);
static TEXT_AFTER_CURSOR: CachedStaticMethod = service_method(
    jni_str!("textAfterCursor"),
    jni_sig!("(I)Ljava/lang/String;"),
);
static SELECTED_TEXT: CachedStaticMethod =
    service_method(jni_str!("selectedText"), jni_sig!("()Ljava/lang/String;"));
static DELETE_SURROUNDING_TEXT: CachedStaticMethod =
    service_method(jni_str!("deleteSurroundingText"), jni_sig!("(II)V"));
static MOVE_CURSOR: CachedStaticMethod = service_method(jni_str!("moveCursor"), jni_sig!("(I)V"));
static MOVE_CURSOR_LINES: CachedStaticMethod =
    service_method(jni_str!("moveCursorLines"), jni_sig!("(I)V"));
static EXTEND_SELECTION: CachedStaticMethod =
    service_method(jni_str!("extendSelection"), jni_sig!("(I)V"));
static EXTEND_SELECTION_LINES: CachedStaticMethod =
    service_method(jni_str!("extendSelectionLines"), jni_sig!("(I)V"));
static SELECT_ALL: CachedStaticMethod = service_method(jni_str!("selectAll"), jni_sig!("()V"));
static SEND_SPECIAL_KEY: CachedStaticMethod =
    service_method(jni_str!("sendSpecialKey"), jni_sig!("(II)V"));
static SEND_MODIFIED_CHAR: CachedStaticMethod =
    service_method(jni_str!("sendModifiedChar"), jni_sig!("(II)V"));
static HIDE: CachedStaticMethod = service_method(jni_str!("hide"), jni_sig!("()V"));
static REFRESH_HEIGHT: CachedStaticMethod =
    service_method(jni_str!("refreshHeight"), jni_sig!("()V"));
static OPEN_URL: CachedStaticMethod =
    service_method(jni_str!("openUrl"), jni_sig!("(Ljava/lang/String;)Z"));

// The service's input view surface.
pub(crate) struct AndroidWindow(NativeWindow);

impl KeyboardWindow for AndroidWindow {
    type Error = AndroidSurfaceError;

    const FRESH_FILL_LIMIT: Option<FreshFillLimit> =
        super::shell_creation::ANDROID_FRESH_FILL_LIMIT;

    fn same(&self, other: &Self) -> bool {
        self.0.ptr() == other.0.ptr()
    }

    fn instance(settings: &AppSettings) -> wgpu::Instance {
        let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
        descriptor.backends = settings.android_gpu_backend.wgpu_backends();
        descriptor.flags = wgpu::InstanceFlags::empty();
        wgpu::Instance::new(descriptor)
    }

    fn gpu(
        settings: &AppSettings,
    ) -> Result<GpuContext, crate::keyboard_host::KeyboardError<Self::Error>> {
        super::device::shared_gpu(settings.android_gpu_backend)
            .map_err(crate::keyboard_host::KeyboardError::Platform)
    }

    fn invalidate_gpu(device: &Arc<wgpu::Device>) {
        super::device::invalidate_shared_gpu(device);
    }

    fn device(adapter: &wgpu::Adapter) -> Result<(wgpu::Device, wgpu::Queue), AndroidSurfaceError> {
        Ok(super::device::request_device(adapter)?)
    }

    fn surface(
        &self,
        gpu: &GpuContext,
        (width, height): (u32, u32),
    ) -> Result<(wgpu::Surface<'static>, wgpu::SurfaceConfiguration), AndroidSurfaceError> {
        let surface = create_android_wgpu_surface(&gpu.instance, self.0.ptr().cast())?;
        let config = super::event_loop::create_android_surface_config(
            &surface,
            &gpu.adapter,
            width,
            height,
        )?;
        surface.configure(&gpu.device, &config);
        Ok((surface, config))
    }

    fn request_frame() {
        call_service_void(&REQUEST_FRAME, []);
    }

    fn haptics() -> HapticsRef {
        Arc::new(InputViewHaptics)
    }

    fn clipboard() -> Rc<dyn PlatformClipboard> {
        Rc::new(ServiceClipboard)
    }
}

// Haptic feedback on the service's input view. A view needs no VIBRATE
// permission, so the trait's other methods fall back to `perform`.
struct InputViewHaptics;

impl Haptics for InputViewHaptics {
    fn perform(&self, feedback: HapticFeedback) {
        let kind = super::services::haptic_feedback_kind(feedback);
        call_service_void(&HAPTIC, [JValue::Int(kind)]);
    }
}

// The system clipboard, through the service. Android lets the default
// keyboard read it.
struct ServiceClipboard;

impl PlatformClipboard for ServiceClipboard {
    fn write_text(&self, text: &str) {
        call_service_with_string(&SET_CLIPBOARD_TEXT, text);
    }

    fn read_text(&self) -> Option<String> {
        call_service_string(&CLIPBOARD_TEXT, [])
    }
}

fn with_keyboard<R>(f: impl FnOnce(&KeyboardState<AndroidWindow>) -> R) -> R {
    crate::thread_state::with(|thread| f(&thread.input_method))
}

// Keeps the settings of a process that has a keyboard, for the service.
pub(crate) fn install(settings: AppSettings) {
    with_keyboard(|keyboard| keyboard.install(settings));
}

// Plays `default_haptics` on the keyboard's view when `settings` name a
// keyboard.
pub(crate) fn serve_platform_haptics(settings: &AppSettings) {
    if settings.input_method.is_some() {
        set_platform_haptics(Arc::new(InputViewHaptics));
    }
}

pub(crate) fn commit_text(text: &str) {
    call_service_with_string(&COMMIT_TEXT, text);
}

pub(crate) fn delete_backward() {
    call_service_void(&DELETE_BACKWARD, []);
}

pub(crate) fn perform_ime_action() {
    call_service_void(&PERFORM_IME_ACTION, []);
}

pub(crate) fn switch_to_next_keyboard() {
    call_service_void(&SWITCH_TO_NEXT_KEYBOARD, []);
}

fn text_around_cursor(method: &'static CachedStaticMethod, max: usize) -> Option<String> {
    let max = jint::try_from(max).unwrap_or(jint::MAX);
    call_service_string(method, [JValue::Int(max)])
}

pub(crate) fn text_before_cursor(max: usize) -> Option<String> {
    text_around_cursor(&TEXT_BEFORE_CURSOR, max)
}

pub(crate) fn text_after_cursor(max: usize) -> Option<String> {
    text_around_cursor(&TEXT_AFTER_CURSOR, max)
}

pub(crate) fn selected_text() -> Option<String> {
    call_service_string(&SELECTED_TEXT, []).filter(|s| !s.is_empty())
}

// The text of `value`, a `String` the service returned, or none for null.
fn nullable_string<'local>(
    env: &mut jni::Env<'local>,
    value: JObject<'local>,
) -> jni::errors::Result<Option<String>> {
    if value.is_null() {
        return Ok(None);
    }
    JString::cast_local(env, value)?
        .try_to_string(env)
        .map(Some)
}

pub(crate) fn delete_surrounding_text(before: usize, after: usize) {
    let before = jint::try_from(before).unwrap_or(jint::MAX);
    let after = jint::try_from(after).unwrap_or(jint::MAX);
    call_service_void(
        &DELETE_SURROUNDING_TEXT,
        [JValue::Int(before), JValue::Int(after)],
    );
}

fn call_cursor_move(method: &'static CachedStaticMethod, delta: i32) {
    call_service_void(method, [JValue::Int(delta)]);
}

pub(crate) fn move_cursor(offset: i32) {
    call_cursor_move(&MOVE_CURSOR, offset);
}

pub(crate) fn move_cursor_lines(lines: i32) {
    call_cursor_move(&MOVE_CURSOR_LINES, lines);
}

pub(crate) fn extend_selection(offset: i32) {
    call_cursor_move(&EXTEND_SELECTION, offset);
}

pub(crate) fn extend_selection_lines(lines: i32) {
    call_cursor_move(&EXTEND_SELECTION_LINES, lines);
}

pub(crate) fn select_all() {
    call_service_void(&SELECT_ALL, []);
}

fn call_key_dispatch(method: &'static CachedStaticMethod, code: jint, modifiers: KeyModifiers) {
    call_service_void(method, [JValue::Int(code), JValue::Int(modifiers.bits())]);
}

pub(crate) fn send_special_key(key: SpecialKey, modifiers: KeyModifiers) {
    call_key_dispatch(&SEND_SPECIAL_KEY, key as jint, modifiers);
}

pub(crate) fn send_modified_char(ch: char, modifiers: KeyModifiers) {
    call_key_dispatch(&SEND_MODIFIED_CHAR, ch as jint, modifiers);
}

pub(crate) fn hide() {
    call_service_void(&HIDE, []);
}

pub(crate) fn request_height_update() {
    call_service_void(&REFRESH_HEIGHT, []);
}

pub(crate) fn open_url(url: &str) -> bool {
    call_service(|env, context| {
        let jurl = env.new_string(url).map_err(|err| map_jni_error(env, err))?;
        OPEN_URL
            .call(env, context, [JValue::Object(jurl.as_ref())])?
            .z()
            .map_err(|err| map_jni_error(env, err))
    })
    .unwrap_or(false)
}

fn call_service_void<const N: usize>(method: &'static CachedStaticMethod, args: [JValue<'_>; N]) {
    let _ = call_service(|env, context| method.call(env, context, args).map(|_| ()));
}

fn call_service_with_string(method: &'static CachedStaticMethod, text: &str) {
    let _ = call_service(|env, context| {
        let jtext = env
            .new_string(text)
            .map_err(|err| map_jni_error(env, err))?;
        method
            .call(env, context, [JValue::Object(jtext.as_ref())])
            .map(|_| ())
    });
}

fn call_service_string<const N: usize>(
    method: &'static CachedStaticMethod,
    args: [JValue<'_>; N],
) -> Option<String> {
    call_service(|env, context| {
        let value = method
            .call(env, context, args)?
            .l()
            .map_err(|err| map_jni_error(env, err))?;
        nullable_string(env, value).map_err(|err| map_jni_error(env, err))
    })
    .flatten()
}

fn call_service<T>(
    run: impl for<'local> FnOnce(&mut jni::Env<'local>, &JObject<'local>) -> Result<T, String>,
) -> Option<T> {
    let Some(context) = super::process::context() else {
        log::warn!("the keyboard has no application context");
        return None;
    };
    match context.with_env(run) {
        Ok(value) => Some(value),
        Err(error) => {
            log::warn!("the keyboard's service did not answer: {error}");
            None
        }
    }
}

#[doc(hidden)]
#[unsafe(no_mangle)]
pub(crate) extern "system" fn Java_dev_cranpose_android_CranposeInputMethodService_nativeSurfaceChanged<
    'local,
>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    surface: JObject<'local>,
    width: jint,
    height: jint,
    density: jfloat,
) {
    let window = env
        .with_env(|env| -> jni::errors::Result<Result<NativeWindow, String>> {
            Ok(super::jni::native_window_from_surface(env, surface))
        })
        .into_outcome();
    let Outcome::Ok(Ok(window)) = window else {
        log::error!("the keyboard's surface has no native window");
        return;
    };
    let (Ok(width), Ok(height)) = (u32::try_from(width), u32::try_from(height)) else {
        return;
    };
    if width == 0 || height == 0 {
        return;
    }
    let changed = with_keyboard(|keyboard| {
        keyboard.surface_changed(AndroidWindow(window), (width, height), density)
    });
    if let Err(error) = changed {
        log::error!("the keyboard cannot draw: {error}");
    }
}

#[doc(hidden)]
#[unsafe(no_mangle)]
pub(crate) extern "system" fn Java_dev_cranpose_android_CranposeInputMethodService_nativeSurfaceDestroyed(
    _env: EnvUnowned<'_>,
    _class: JClass<'_>,
) {
    with_keyboard(KeyboardState::surface_destroyed);
}

#[doc(hidden)]
#[unsafe(no_mangle)]
pub(crate) extern "system" fn Java_dev_cranpose_android_CranposeInputMethodService_nativeSurfaceRedrawNeeded(
    _env: EnvUnowned<'_>,
    _class: JClass<'_>,
) -> jboolean {
    with_keyboard(KeyboardState::redraw_needed)
}

#[doc(hidden)]
#[unsafe(no_mangle)]
pub(crate) extern "system" fn Java_dev_cranpose_android_CranposeInputMethodService_nativeFrame(
    _env: EnvUnowned<'_>,
    _class: JClass<'_>,
    _frame_time_nanos: jlong,
) -> jlong {
    // `0` asks for the next display frame, a positive count of milliseconds
    // for a frame after that long, and `-1` for none until input comes.
    match with_keyboard(KeyboardState::frame) {
        FrameRequest::Next => 0,
        FrameRequest::After(wait) => i64::try_from(wait.as_millis()).unwrap_or(i64::MAX).max(1),
        FrameRequest::Idle => -1,
    }
}

#[doc(hidden)]
#[unsafe(no_mangle)]
pub(crate) extern "system" fn Java_dev_cranpose_android_CranposeInputMethodService_nativeTouch(
    _env: EnvUnowned<'_>,
    _class: JClass<'_>,
    pointer: jint,
    phase: jint,
    x: jfloat,
    y: jfloat,
) {
    let phase = match phase {
        0 => TouchPhase::Down,
        1 => TouchPhase::Move,
        2 => TouchPhase::Up,
        _ => TouchPhase::Cancel,
    };
    // Android reuses a pointer id once its finger lifts.
    let pointer = u64::from(pointer.cast_unsigned());
    with_keyboard(|keyboard| keyboard.touch(pointer, phase, x, y));
}

#[doc(hidden)]
#[unsafe(no_mangle)]
pub(crate) extern "system" fn Java_dev_cranpose_android_CranposeInputMethodService_nativeEditor(
    _env: EnvUnowned<'_>,
    _class: JClass<'_>,
    input_type: jint,
    ime_options: jint,
    capitalize_next: jboolean,
    next_keyboard_key: jboolean,
    start: jboolean,
) {
    let editor = EditorInfo {
        capitalize_next,
        next_keyboard_key,
        ..super::editor_info_wire::editor_info(input_type, ime_options)
    };
    with_keyboard(|keyboard| {
        if start {
            keyboard.start_input(editor);
        } else {
            keyboard.update_editor(editor);
        }
    });
}

#[doc(hidden)]
#[unsafe(no_mangle)]
pub(crate) extern "system" fn Java_dev_cranpose_android_CranposeInputMethodService_nativeInsets(
    _env: EnvUnowned<'_>,
    _class: JClass<'_>,
    left: jint,
    top: jint,
    right: jint,
    bottom: jint,
    density: jfloat,
) {
    let logical = |pixels: jint| pixels as f32 / density;
    with_keyboard(|keyboard| {
        keyboard.set_insets(EdgeInsets {
            left: logical(left),
            top: logical(top),
            right: logical(right),
            bottom: logical(bottom),
        });
    });
}

#[doc(hidden)]
#[unsafe(no_mangle)]
pub(crate) extern "system" fn Java_dev_cranpose_android_CranposeInputMethodService_nativeVisible(
    _env: EnvUnowned<'_>,
    _class: JClass<'_>,
    visible: jboolean,
) {
    with_keyboard(|keyboard| keyboard.set_visible(visible));
}

#[doc(hidden)]
#[unsafe(no_mangle)]
pub(crate) extern "system" fn Java_dev_cranpose_android_CranposeInputMethodService_nativePreferredHeight(
    _env: EnvUnowned<'_>,
    _class: JClass<'_>,
    screen_width: jfloat,
    screen_height: jfloat,
) -> jfloat {
    with_keyboard(|keyboard| {
        keyboard.height(Size {
            width: screen_width,
            height: screen_height,
        })
    })
    .unwrap_or(260.0)
}

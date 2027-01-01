#![expect(unsafe_code, reason = "JNI and NDK calls into the Android system")]

use std::sync::{
    Mutex, PoisonError,
    atomic::{AtomicBool, AtomicU8, Ordering},
};

use cranpose_app_shell::AppShell;
use cranpose_platform_android::AndroidPlatform;
use cranpose_render_wgpu::WgpuRenderer;
use jni::{
    EnvUnowned, Outcome, jni_sig, jni_str,
    objects::{JByteArray, JClass, JObject, JString, JValue},
    sys::{jboolean, jfloat, jint},
};

use super::{
    accessibility_wire::{AccessibilityUpdate, WindowPixels},
    jni::{clear_pending_android_jni_exception, with_android_activity_env},
    pending::Pending,
    reader_requests::ReaderRequests,
    reader_tree::{HostNews, Reach, Reader, ReaderTree},
    tree_request::TreeRequest,
};
use crate::accessibility;

static READER_REQUESTS: Pending<ReaderRequests> = Pending::new(ReaderRequests::new());
static LOOP_WAKER: Mutex<Option<android_activity::AndroidAppWaker>> = Mutex::new(None);
static PLATFORM_ACCESSIBILITY_ENABLED: AtomicBool = AtomicBool::new(false);
static HOST_TREE_LOST: AtomicBool = AtomicBool::new(false);
static PLATFORM_SCREEN_READER_ON: AtomicBool = AtomicBool::new(false);
/// Set when the host reports that a reader read the published tree.
static PLATFORM_TREE_READ: AtomicBool = AtomicBool::new(false);
/// The wait of a reader's first read for the tree that the app builds.
static TREE_REQUEST: TreeRequest = TreeRequest::new();
static OPTION_BITS: AtomicU8 = AtomicU8::new(0);
const REDUCE_MOTION_BIT: u8 = 1;
const INCREASE_CONTRAST_BIT: u8 = 2;
const BOLD_TEXT_BIT: u8 = 4;

/// What the person set under Settings, Accessibility, as the activity last
/// reported it, with the font size the configuration carries.
pub(super) fn system_options() -> cranpose_services::AccessibilityOptions {
    let bits = OPTION_BITS.load(Ordering::Relaxed);
    cranpose_services::AccessibilityOptions {
        font_scale: super::font_scale::font_scale_curve().scale(),
        reduce_motion: bits & REDUCE_MOTION_BIT != 0,
        increase_contrast: bits & INCREASE_CONTRAST_BIT != 0,
        bold_text: bits & BOLD_TEXT_BIT != 0,
        ..cranpose_services::AccessibilityOptions::default()
    }
}

fn accessibility_sync_override() -> Option<bool> {
    cranpose_core::DIAGNOSTICS
        .a11y_sync
        .with(|value| match value {
            Some("0" | "false" | "off") => Some(false),
            Some("1" | "true" | "on") => Some(true),
            _ => None,
        })
}

fn bridge_enabled() -> bool {
    accessibility_sync_override()
        .unwrap_or_else(|| PLATFORM_ACCESSIBILITY_ENABLED.load(Ordering::Relaxed))
}

fn screen_reader_running() -> bool {
    accessibility_sync_override()
        .unwrap_or_else(|| PLATFORM_SCREEN_READER_ON.load(Ordering::Relaxed))
}

/// The app's loop, which answers readers while it runs.
pub(crate) struct ReaderBridge;

impl ReaderBridge {
    pub(crate) fn open(waker: android_activity::AndroidAppWaker) -> Self {
        *LOOP_WAKER.lock().unwrap_or_else(PoisonError::into_inner) = Some(waker);
        TREE_REQUEST.set_answers(true);
        Self
    }
}

impl Drop for ReaderBridge {
    fn drop(&mut self) {
        TREE_REQUEST.set_answers(false);
    }
}

/// Runs `call`, in which the app's thread waits for the host's UI thread.
pub(crate) fn while_app_waits<R>(call: impl FnOnce() -> R) -> R {
    TREE_REQUEST.while_app_waits(call)
}

fn wake_loop() {
    let waker = LOOP_WAKER
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    if let Some(waker) = waker {
        waker.wake();
    }
}

// Swaps what the screen reader asked for since the last take into `taken`
// and says whether it asked for anything; with nothing asked, it takes no lock.
pub(crate) fn take_reader_requests(taken: &mut ReaderRequests) -> bool {
    READER_REQUESTS.take_into(taken)
}

/// Hands TalkBack text to read out at once, with no control to move to.
/// Android reads a live region set on a virtual view only through its host, so
/// a live region change reaches the user the same way an app announcement
/// does: as one spoken line.
fn speak(
    app: &android_activity::AndroidApp,
    announcements: Vec<cranpose_ui::Announcement>,
) -> Result<(), String> {
    if announcements.is_empty() {
        return Ok(());
    }
    let text = announcements
        .into_iter()
        .map(|announcement| announcement.text)
        .collect::<Vec<_>>()
        .join(". ");
    with_android_activity_env(app, |env, activity| {
        let text = env.new_string(text).map_err(|error| {
            clear_pending_android_jni_exception(env);
            format!("failed to encode an accessibility announcement: {error}")
        })?;
        let text = JObject::from(text);
        env.call_method(
            &activity,
            jni_str!("cranposeAnnounceForAccessibility"),
            jni_sig!("(Ljava/lang/String;)V"),
            &[JValue::Object(&text)],
        )
        .map_err(|error| {
            clear_pending_android_jni_exception(env);
            format!("failed to read out an accessibility announcement: {error}")
        })?;
        Ok(())
    })
}

fn reader() -> Reader {
    if !bridge_enabled() {
        Reader::None
    } else if screen_reader_running() {
        Reader::TouchExplorer
    } else {
        Reader::Service
    }
}

/// Answers a reader that waits on the UI thread, before the next frame and
/// also while the app has no surface to draw to.
pub(crate) fn answer_waiting_reader(
    app: &android_activity::AndroidApp,
    shell: Option<&mut AppShell<WgpuRenderer>>,
    platform: &AndroidPlatform,
    tree: &mut ReaderTree,
) {
    if !TREE_REQUEST.is_pending() {
        return;
    }
    match shell {
        Some(shell) => sync(app, shell, platform, tree),
        None => TREE_REQUEST.answer(),
    }
}

/// Hands the host what its readers have to learn.
pub(crate) fn sync(
    app: &android_activity::AndroidApp,
    shell: &mut AppShell<WgpuRenderer>,
    platform: &AndroidPlatform,
    tree: &mut ReaderTree,
) {
    let news = HostNews {
        read: PLATFORM_TREE_READ.swap(false, Ordering::Relaxed),
        asked: TREE_REQUEST.is_pending(),
        lost: HOST_TREE_LOST.swap(false, Ordering::Relaxed),
    };
    if let Err(error) = sync_news(app, shell, platform, tree, news) {
        log::warn!("{error}");
    }
    if news.asked {
        TREE_REQUEST.answer();
    }
}

fn sync_news(
    app: &android_activity::AndroidApp,
    shell: &mut AppShell<WgpuRenderer>,
    platform: &AndroidPlatform,
    tree: &mut ReaderTree,
    news: HostNews,
) -> Result<(), String> {
    let state = cranpose_services::AccessibilityState {
        screen_reader_on: screen_reader_running(),
    };
    if cranpose_services::set_platform_accessibility_state(state) {
        shell.request_root_render();
    }
    accessibility::apply_accessibility_options(shell, system_options());
    let (left, top) = platform.input_surface_offset_px();
    let window = WindowPixels {
        density: platform.scale_factor(),
        left: left as f32,
        top: top as f32,
    };
    let due = tree
        .due(shell, window, std::time::Instant::now(), reader(), news)
        .map_err(|error| error.to_string())?;
    let mut announcements = accessibility::drain_app_announcements();
    announcements.extend(due.announcements);
    speak(app, announcements)?;
    match due.update {
        Some((reach, update)) => publish(app, reach, &update),
        None => Ok(()),
    }
}

/// Hands the host the virtual ids in order, the records of the controls it
/// does not hold as they are now, and the new bounds of those that moved, as
/// one message written into an array the host keeps for the next update: a
/// fresh array for each update was garbage its Java heap kept resident.
fn publish(
    app: &android_activity::AndroidApp,
    reach: Reach,
    update: &AccessibilityUpdate,
) -> Result<(), String> {
    let length = i32::try_from(update.message_len())
        .map_err(|_| format!("an accessibility update of {} bytes", update.message_len()))?;
    with_android_activity_env(app, |env, activity| {
        let buffer = env
            .call_method(
                &activity,
                jni_str!("cranposeAccessibilityBuffer"),
                jni_sig!("(I)[B"),
                &[JValue::Int(length)],
            )
            .and_then(jni::JValueOwned::l)
            .and_then(|buffer| env.cast_local::<JByteArray>(buffer))
            .map_err(|error| {
                clear_pending_android_jni_exception(env);
                format!("failed to take the Android accessibility buffer: {error}")
            })?;
        write_message(env, &buffer, update).map_err(|error| {
            clear_pending_android_jni_exception(env);
            format!("failed to write the Android accessibility update: {error}")
        })?;
        let buffer: &JObject = buffer.as_ref();
        env.call_method(
            &activity,
            jni_str!("cranposeUpdateAccessibilityElements"),
            jni_sig!("([BIZ)V"),
            &[
                JValue::Object(buffer),
                JValue::Int(length),
                JValue::Bool(reach == Reach::Whole),
            ],
        )
        .map_err(|error| {
            clear_pending_android_jni_exception(env);
            format!("failed to publish Android accessibility update: {error}")
        })?;
        Ok(())
    })
}

/// Copies the update's message into the host's array through a stack chunk,
/// as JNI takes signed bytes.
fn write_message(
    env: &jni::Env<'_>,
    buffer: &JByteArray<'_>,
    update: &AccessibilityUpdate,
) -> jni::errors::Result<()> {
    let mut chunk = [0i8; 4096];
    let mut filled = 0;
    let mut at: jint = 0;
    for byte in update.message() {
        chunk[filled] = byte as i8;
        filled += 1;
        if filled == chunk.len() {
            buffer.set_region(env, at, &chunk)?;
            at += filled as jint;
            filled = 0;
        }
    }
    buffer.set_region(env, at, &chunk[..filled])
}

#[doc(hidden)]
#[unsafe(no_mangle)]
pub(crate) extern "system" fn Java_dev_cranpose_android_CranposeActivity_nativeOnAccessibilityTreeLost(
    _env: EnvUnowned<'_>,
    _class: JClass<'_>,
) {
    HOST_TREE_LOST.store(true, Ordering::Relaxed);
    wake_loop();
}

#[doc(hidden)]
#[unsafe(no_mangle)]
pub(crate) extern "system" fn Java_dev_cranpose_android_CranposeActivity_nativeOnAccessibilityActivate(
    _env: EnvUnowned<'_>,
    _class: JClass<'_>,
    virtual_id: jint,
) {
    READER_REQUESTS.update(|requests| requests.activations.push(virtual_id));
    wake_loop();
}

#[doc(hidden)]
#[unsafe(no_mangle)]
pub(crate) extern "system" fn Java_dev_cranpose_android_CranposeActivity_nativeOnAccessibilityRead(
    _env: EnvUnowned<'_>,
    _class: JClass<'_>,
) {
    if !PLATFORM_TREE_READ.swap(true, Ordering::Relaxed) {
        wake_loop();
    }
}

/// A service reads while the host holds the focused control alone: waits
/// until the app queued its whole tree, for `bound_ms` at most.
#[doc(hidden)]
#[unsafe(no_mangle)]
pub(crate) extern "system" fn Java_dev_cranpose_android_CranposeActivity_nativeAwaitAccessibilityTree(
    _env: EnvUnowned<'_>,
    _class: JClass<'_>,
    bound_ms: jint,
) {
    let bound = std::time::Duration::from_millis(u64::try_from(bound_ms).unwrap_or(0));
    TREE_REQUEST.wait(bound, wake_loop);
}

#[doc(hidden)]
#[unsafe(no_mangle)]
pub(crate) extern "system" fn Java_dev_cranpose_android_CranposeActivity_nativeOnAccessibilityStateChanged(
    _env: EnvUnowned<'_>,
    _class: JClass<'_>,
    enabled: jboolean,
) {
    let previous = PLATFORM_ACCESSIBILITY_ENABLED.swap(enabled, Ordering::Relaxed);
    if previous != enabled {
        wake_loop();
    }
}

#[doc(hidden)]
#[unsafe(no_mangle)]
pub(crate) extern "system" fn Java_dev_cranpose_android_CranposeActivity_nativeOnScreenReaderStateChanged(
    _env: EnvUnowned<'_>,
    _class: JClass<'_>,
    running: jboolean,
) {
    let previous = PLATFORM_SCREEN_READER_ON.swap(running, Ordering::Relaxed);
    if previous != running {
        wake_loop();
    }
}

#[doc(hidden)]
#[unsafe(no_mangle)]
pub(crate) extern "system" fn Java_dev_cranpose_android_CranposeActivity_nativeOnAccessibilityOptions(
    _env: EnvUnowned<'_>,
    _class: JClass<'_>,
    reduce_motion: jboolean,
    increase_contrast: jboolean,
    bold_text: jboolean,
) {
    let bits = (u8::from(reduce_motion) * REDUCE_MOTION_BIT)
        | (u8::from(increase_contrast) * INCREASE_CONTRAST_BIT)
        | (u8::from(bold_text) * BOLD_TEXT_BIT);
    if OPTION_BITS.swap(bits, Ordering::Relaxed) != bits {
        wake_loop();
    }
}

#[doc(hidden)]
#[unsafe(no_mangle)]
pub(crate) extern "system" fn Java_dev_cranpose_android_CranposeActivity_nativeOnAccessibilityFocus(
    _env: EnvUnowned<'_>,
    _class: JClass<'_>,
    virtual_id: jint,
) {
    READER_REQUESTS.update(|requests| requests.focus.push(virtual_id));
    wake_loop();
}

#[doc(hidden)]
#[unsafe(no_mangle)]
pub(crate) extern "system" fn Java_dev_cranpose_android_CranposeActivity_nativeOnAccessibilityCustomAction(
    _env: EnvUnowned<'_>,
    _class: JClass<'_>,
    virtual_id: jint,
    action_index: jint,
) {
    if action_index < 0 {
        return;
    }
    READER_REQUESTS.update(|requests| {
        requests
            .custom_actions
            .push((virtual_id, action_index as usize));
    });
    wake_loop();
}

#[doc(hidden)]
#[unsafe(no_mangle)]
pub(crate) extern "system" fn Java_dev_cranpose_android_CranposeActivity_nativeOnAccessibilitySetProgress(
    _env: EnvUnowned<'_>,
    _class: JClass<'_>,
    virtual_id: jint,
    value: jfloat,
) {
    READER_REQUESTS.update(|requests| requests.values.push((virtual_id, value)));
    wake_loop();
}

#[doc(hidden)]
#[unsafe(no_mangle)]
pub(crate) extern "system" fn Java_dev_cranpose_android_CranposeActivity_nativeOnAccessibilitySetText(
    mut env: EnvUnowned<'_>,
    _class: JClass<'_>,
    virtual_id: jint,
    text: JString<'_>,
) {
    let Outcome::Ok(text) = env
        .with_env(|env| -> jni::errors::Result<String> { text.try_to_string(env) })
        .into_outcome()
    else {
        return;
    };
    READER_REQUESTS.update(|requests| requests.texts.push((virtual_id, text)));
    wake_loop();
}

#[doc(hidden)]
#[unsafe(no_mangle)]
pub(crate) extern "system" fn Java_dev_cranpose_android_CranposeActivity_nativeOnAccessibilitySetSelection(
    _env: EnvUnowned<'_>,
    _class: JClass<'_>,
    virtual_id: jint,
    start: jint,
    end: jint,
) {
    let end_of_text = usize::MAX;
    let start = usize::try_from(start).unwrap_or(end_of_text);
    let end = usize::try_from(end).unwrap_or(end_of_text);
    READER_REQUESTS.update(|requests| requests.selections.push((virtual_id, start, end)));
    wake_loop();
}

#[doc(hidden)]
#[unsafe(no_mangle)]
pub(crate) extern "system" fn Java_dev_cranpose_android_CranposeActivity_nativeOnAccessibilityScroll(
    _env: EnvUnowned<'_>,
    _class: JClass<'_>,
    virtual_id: jint,
    forward: jboolean,
) {
    READER_REQUESTS.update(|requests| requests.scrolls.push((virtual_id, forward)));
    wake_loop();
}

#[doc(hidden)]
#[unsafe(no_mangle)]
pub(crate) extern "system" fn Java_dev_cranpose_android_CranposeActivity_nativeOnAccessibilityScrollToIndex(
    _env: EnvUnowned<'_>,
    _class: JClass<'_>,
    virtual_id: jint,
    index: jint,
) {
    if index < 0 {
        return;
    }
    READER_REQUESTS.update(|requests| requests.jumps.push((virtual_id, index as usize)));
    wake_loop();
}

#[doc(hidden)]
#[unsafe(no_mangle)]
pub(crate) extern "system" fn Java_dev_cranpose_android_CranposeActivity_nativeOnAccessibilityExpand(
    _env: EnvUnowned<'_>,
    _class: JClass<'_>,
    virtual_id: jint,
    open: jboolean,
) {
    READER_REQUESTS.update(|requests| requests.expansions.push((virtual_id, open)));
    wake_loop();
}

#[doc(hidden)]
#[unsafe(no_mangle)]
pub(crate) extern "system" fn Java_dev_cranpose_android_CranposeActivity_nativeOnAccessibilityLongClick(
    _env: EnvUnowned<'_>,
    _class: JClass<'_>,
    virtual_id: jint,
) {
    READER_REQUESTS.update(|requests| requests.long_clicks.push(virtual_id));
    wake_loop();
}

#[doc(hidden)]
#[unsafe(no_mangle)]
pub(crate) extern "system" fn Java_dev_cranpose_android_CranposeActivity_nativeOnAccessibilityDismiss(
    _env: EnvUnowned<'_>,
    _class: JClass<'_>,
    virtual_id: jint,
) {
    READER_REQUESTS.update(|requests| requests.dismissals.push(virtual_id));
    wake_loop();
}

#![expect(unsafe_code, reason = "Objective-C messages to UIKit")]

use std::sync::{Arc, OnceLock};

use objc2::{
    ClassType, MainThreadMarker, MainThreadOnly, Message, define_class, msg_send, rc::Retained,
    runtime::AnyClass, sel,
};
use objc2_core_foundation::CGRect;
use objc2_foundation::{
    NSNotification, NSNotificationCenter, NSObject, NSObjectProtocol, NSSet, NSString, NSURL,
    NSUserActivity,
};
use objc2_ui_kit::{
    UIOpenURLContext, UIScene, UISceneConnectionOptions, UISceneDelegate, UISceneSession, UIView,
    UIWindowScene, UIWindowSceneDelegate,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::Window;

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "CranposeSceneDelegate"]
    #[ivars = ()]
    struct SceneDelegate;

    unsafe impl NSObjectProtocol for SceneDelegate {}

    unsafe impl UISceneDelegate for SceneDelegate {
        #[unsafe(method(scene:willConnectToSession:options:))]
        fn scene_will_connect(
            &self,
            scene: &UIScene,
            _session: &UISceneSession,
            options: &UISceneConnectionOptions,
        ) {
            if let Some(window_scene) = scene.downcast_ref::<UIWindowScene>() {
                crate::thread_state::with(|state| {
                    *state.ios.window_scene.borrow_mut() = Some(window_scene.retain());
                });
                link();
            }
            // iOS 27 answers nil, not an empty set, for a launch with no URL
            // or activity, where the generated getters panic.
            let contexts: Option<Retained<NSSet<UIOpenURLContext>>> =
                unsafe { msg_send![options, URLContexts] };
            if let Some(contexts) = contexts {
                publish_url_contexts(&contexts);
            }
            let activities: Option<Retained<NSSet<NSUserActivity>>> =
                unsafe { msg_send![options, userActivities] };
            for activity in activities.iter().flat_map(|activities| activities.iter()) {
                publish_web_link(&activity);
            }
        }

        #[unsafe(method(scene:openURLContexts:))]
        fn scene_open_url_contexts(&self, _scene: &UIScene, contexts: &NSSet<UIOpenURLContext>) {
            publish_url_contexts(contexts);
        }

        #[unsafe(method(scene:continueUserActivity:))]
        fn scene_continue_user_activity(&self, _scene: &UIScene, activity: &NSUserActivity) {
            publish_web_link(activity);
        }
    }

    unsafe impl UIWindowSceneDelegate for SceneDelegate {}
);

/// Publishes what the scene was asked to open: a document from Files or
/// another app as incoming content, and a URL in one of the app's schemes as
/// an opened link.
fn publish_url_contexts(contexts: &NSSet<UIOpenURLContext>) {
    for context in contexts {
        let url = context.URL();
        match url.path().filter(|_| url.isFileURL()) {
            Some(path) => cranpose_services::publish_incoming_content(
                cranpose_services::IncomingContent::from_file(std::path::Path::new(
                    &path.to_string(),
                )),
            ),
            None => publish_url(&url),
        }
    }
}

/// Publishes the web page of a universal link the scene continues.
fn publish_web_link(activity: &NSUserActivity) {
    if let Some(url) = activity.webpageURL() {
        publish_url(&url);
    }
}

fn publish_url(url: &NSURL) {
    if let Some(text) = url.absoluteString() {
        cranpose_services::publish_opened_link(text.to_string());
    }
}

impl SceneDelegate {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(());
        unsafe { msg_send![super(this), init] }
    }
}

pub(crate) fn register_class() {
    let _: &AnyClass = SceneDelegate::class();
    if let Some(mtm) = MainThreadMarker::new() {
        let _ = SceneDelegate::new(mtm);
    }
}

pub(crate) fn winit_view(window: &dyn Window) -> Option<Retained<UIView>> {
    let handle = window.window_handle().ok()?;
    let RawWindowHandle::UiKit(uikit) = handle.as_raw() else {
        return None;
    };
    unsafe { Retained::retain(uikit.ui_view.as_ptr().cast::<UIView>()) }
}

pub(crate) fn hold_window(window: Arc<dyn Window>) {
    if let Some(ui_window) = winit_view(&*window).and_then(|view| view.window()) {
        crate::thread_state::with(|state| *state.ios.window.borrow_mut() = Some(ui_window));
        link();
    }
    super::host::hold_window(window);
}

pub(crate) fn root_view(view: &UIView) -> Option<Retained<UIView>> {
    view.window()?.rootViewController().and_then(|vc| vc.view())
}

pub(crate) fn install_keyboard_frame_observer(mtm: MainThreadMarker) {
    static OBSERVER: OnceLock<SendObserver> = OnceLock::new();
    if OBSERVER.get().is_some() {
        return;
    }
    let observer = OBSERVER.get_or_init(|| {
        let this = KeyboardFrameObserver::alloc(mtm).set_ivars(());
        SendObserver(unsafe { msg_send![super(this), init] })
    });
    let center = NSNotificationCenter::defaultCenter();
    for (name, sel) in [
        (
            "UIKeyboardWillShowNotification",
            sel!(keyboardFrameChanged:),
        ),
        (
            "UIKeyboardWillChangeFrameNotification",
            sel!(keyboardFrameChanged:),
        ),
        (
            "UIKeyboardDidChangeFrameNotification",
            sel!(keyboardFrameChanged:),
        ),
        ("UIKeyboardWillHideNotification", sel!(keyboardWillHide:)),
    ] {
        let ns_name = NSString::from_str(name);
        unsafe { center.addObserver_selector_name_object(&observer.0, sel, Some(&ns_name), None) };
    }
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "CranposeKeyboardFrameObserver"]
    #[ivars = ()]
    struct KeyboardFrameObserver;
    unsafe impl NSObjectProtocol for KeyboardFrameObserver {}
    impl KeyboardFrameObserver {
        #[unsafe(method(keyboardFrameChanged:))]
        fn frame_changed(&self, notification: &NSNotification) {
            update_inset_from_notification(self.mtm(), notification, false);
        }
        #[unsafe(method(keyboardWillHide:))]
        fn will_hide(&self, notification: &NSNotification) {
            update_inset_from_notification(self.mtm(), notification, true);
        }
    }
);

struct SendObserver(Retained<KeyboardFrameObserver>);
unsafe impl Send for SendObserver {}
unsafe impl Sync for SendObserver {}

fn update_inset_from_notification(mtm: MainThreadMarker, note: &NSNotification, hiding: bool) {
    let overlap = if hiding {
        0.0
    } else {
        notification_keyboard_overlap(mtm, note).unwrap_or(0.0)
    };
    super::ime_mirror::store_notification_inset(overlap);
}

fn notification_keyboard_overlap(mtm: MainThreadMarker, note: &NSNotification) -> Option<f32> {
    let info = note.userInfo()?;
    let value = info.objectForKey(&NSString::from_str("UIKeyboardFrameEndUserInfoKey"))?;
    let end_rect: CGRect = unsafe { msg_send![&*value, CGRectValue] };
    let root_view = super::file_picker::root_view_controller(mtm)?.view()?;
    let view_rect = if let Some(window) = root_view.window() {
        let win_rect = window.convertRect_fromWindow(end_rect, None);
        root_view.convertRect_fromView(win_rect, None)
    } else {
        end_rect
    };
    let view_h = root_view.bounds().size.height;
    let inset = if view_rect.size.height <= 0.5 || view_rect.origin.y >= view_h - 0.5 {
        0.0
    } else {
        (view_h - view_rect.origin.y).clamp(0.0, view_h) as f32
    };
    Some(inset)
}

pub(crate) fn poll_keyboard_bottom_inset() -> Option<f32> {
    if let Some(cached) = super::ime_mirror::cached_keyboard_bottom_inset() {
        return Some(cached);
    }
    let mtm = MainThreadMarker::new()?;
    let root_view = super::file_picker::root_view_controller(mtm)?.view()?;
    let frame = root_view.keyboardLayoutGuide().layoutFrame();
    if frame.size.height <= 0.5 {
        return Some(0.0);
    }
    let view_height = root_view.bounds().size.height;
    Some((view_height - frame.origin.y).clamp(0.0, view_height) as f32)
}

// The scene and the window come in either order, so both call this.
fn link() {
    let Some((window, scene)) = crate::thread_state::with(|state| {
        let window = state.ios.window.borrow().clone()?;
        Some((window, state.ios.window_scene.borrow().clone()))
    }) else {
        return;
    };
    if let Some(scene) = scene
        && window.windowScene().is_none()
    {
        window.setWindowScene(Some(&scene));
        window.makeKeyAndVisible();
        // Winit creates and shows its UIWindow before UIKit connects the
        // UIWindowScene, so earlier status bar updates reached no scene.
        super::host::refresh_system_bar_icons();
    }
    super::hardware_keys::listen_in(&window);
}

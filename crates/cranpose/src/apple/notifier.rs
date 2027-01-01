#![expect(unsafe_code, reason = "Objective-C calls to UserNotifications")]

use std::{
    ptr::NonNull,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use block2::RcBlock;
use cranpose_services::{
    NotificationAction, NotificationCategory, NotificationInput, NotificationResponse,
    NotificationSound, Notifier, NotifyRequest, notification_categories,
    publish_notification_response, publish_opened_link, set_platform_notifier,
};
use objc2::{
    MainThreadMarker, MainThreadOnly, define_class, msg_send,
    rc::Retained,
    runtime::{Bool, ProtocolObject},
};
use objc2_foundation::{
    NSArray, NSError, NSMutableDictionary, NSObject, NSObjectProtocol, NSSet, NSString,
};
use objc2_user_notifications::{
    UNAuthorizationOptions, UNAuthorizationStatus, UNMutableNotificationContent, UNNotification,
    UNNotificationAction, UNNotificationActionOptions, UNNotificationCategory,
    UNNotificationCategoryOptions, UNNotificationDefaultActionIdentifier,
    UNNotificationDismissActionIdentifier, UNNotificationPresentationOptions,
    UNNotificationRequest, UNNotificationResponse, UNNotificationSettings, UNNotificationSound,
    UNTextInputNotificationAction, UNTextInputNotificationResponse, UNUserNotificationCenter,
    UNUserNotificationCenterDelegate,
};

const LINK_KEY: &str = "dev.cranpose.notification.link";

pub(crate) fn register() {
    #[cfg(target_os = "macos")]
    {
        // UserNotifications requires an application bundle. Keep the existing
        // desktop notifier for command-line binaries and embedded hosts.
        let bundle = objc2_foundation::NSBundle::mainBundle();
        if bundle.bundleIdentifier().is_none()
            || !bundle
                .bundleURL()
                .pathExtension()
                .is_some_and(|ext| ext.to_string().eq_ignore_ascii_case("app"))
            || UNUserNotificationCenter::currentNotificationCenter()
                .delegate()
                .is_some()
        {
            return;
        }
    }
    set_platform_notifier(Arc::new(AppleNotifier));
    install_delegate();
    refresh_allowed();
}

#[cfg(target_os = "macos")]
pub(crate) fn activated() {
    if crate::thread_state::with(|state| state.notification_delegate.borrow().is_some()) {
        refresh_allowed();
    }
}

// The system answers on a thread of its own, so a caller reads its last answer.
static ALLOWED: AtomicBool = AtomicBool::new(false);

pub(crate) fn refresh_allowed() {
    let answered = RcBlock::new(|settings: NonNull<UNNotificationSettings>| {
        // SAFETY: the system passes settings that live as long as this call.
        let status = unsafe { settings.as_ref() }.authorizationStatus();
        let allowed = matches!(
            status,
            UNAuthorizationStatus::Authorized
                | UNAuthorizationStatus::Provisional
                | UNAuthorizationStatus::Ephemeral
        );
        ALLOWED.store(allowed, Ordering::Relaxed);
        cranpose_services::publish_notification_permission();
    });
    UNUserNotificationCenter::currentNotificationCenter()
        .getNotificationSettingsWithCompletionHandler(&answered);
}

struct AppleNotifier;

impl Notifier for AppleNotifier {
    fn sound_directory(&self) -> Option<std::path::PathBuf> {
        Some(std::path::PathBuf::from(std::env::var_os("HOME")?).join("Library/Sounds"))
    }

    fn set_categories(&self, groups: &[NotificationCategory]) {
        let categories: Vec<_> = groups
            .iter()
            .map(|group| {
                let actions: Vec<_> = group.actions.iter().map(notification_action).collect();
                UNNotificationCategory::categoryWithIdentifier_actions_intentIdentifiers_options(
                    &NSString::from_str(&group.id),
                    &NSArray::from_retained_slice(&actions),
                    &NSArray::new(),
                    UNNotificationCategoryOptions::empty(),
                )
            })
            .collect();
        UNUserNotificationCenter::currentNotificationCenter()
            .setNotificationCategories(&NSSet::from_retained_slice(&categories));
    }

    fn request_permission(&self) {
        let center = UNUserNotificationCenter::currentNotificationCenter();
        let options = UNAuthorizationOptions::Alert
            | UNAuthorizationOptions::Sound
            | UNAuthorizationOptions::Badge;
        let handler = RcBlock::new(|_granted: Bool, _error: *mut NSError| refresh_allowed());
        center.requestAuthorizationWithOptions_completionHandler(options, &handler);
    }

    #[cfg(target_os = "ios")]
    fn supports_settings(&self) -> bool {
        true
    }

    #[cfg(target_os = "ios")]
    fn open_settings(&self) -> bool {
        crate::ios::uri_handler::open_settings(|| {
            // SAFETY: UIKit supplies both constants. Older systems only have
            // the general application settings page.
            if objc2::available!(ios = 16.0) {
                unsafe { objc2_ui_kit::UIApplicationOpenNotificationSettingsURLString }
            } else {
                unsafe { objc2_ui_kit::UIApplicationOpenSettingsURLString }
            }
        });
        true
    }

    fn allowed(&self) -> bool {
        ALLOWED.load(Ordering::Relaxed)
    }

    fn notify(&self, request: NotifyRequest) {
        let center = UNUserNotificationCenter::currentNotificationCenter();
        let un_request = notification_request(&request);
        center.addNotificationRequest_withCompletionHandler(&un_request, None);
    }

    fn cancel(&self, id: &str) {
        let center = UNUserNotificationCenter::currentNotificationCenter();
        let ids = NSArray::from_retained_slice(&[NSString::from_str(id)]);
        center.removePendingNotificationRequestsWithIdentifiers(&ids);
        center.removeDeliveredNotificationsWithIdentifiers(&ids);
    }
}

fn notification_action(action: &NotificationAction) -> Retained<UNNotificationAction> {
    let id = NSString::from_str(&action.id);
    let title = NSString::from_str(&action.title);
    let options = UNNotificationActionOptions::AuthenticationRequired;
    match &action.input {
        NotificationInput::Button => UNNotificationAction::actionWithIdentifier_title_options(
            &id, &title, options,
        ),
        NotificationInput::Text { send, placeholder } => {
            UNTextInputNotificationAction::actionWithIdentifier_title_options_textInputButtonTitle_textInputPlaceholder(
                &id, &title, options, &NSString::from_str(send), &NSString::from_str(placeholder),
            ).into_super()
        }
    }
}

fn deliver_response(response: &UNNotificationResponse) {
    let request = response.notification().request();
    if request.trigger().is_some() {
        return;
    }
    let id = response.actionIdentifier();
    // SAFETY: UserNotifications exports immutable identifiers for these reserved actions.
    let (open, dismissed) = unsafe {
        (
            UNNotificationDefaultActionIdentifier,
            UNNotificationDismissActionIdentifier,
        )
    };
    if *id == *open {
        if let Some(link) = notification_link(&request) {
            publish_opened_link(link);
        }
        return;
    }
    let category = request.content().categoryIdentifier().to_string();
    if *id == *dismissed || category.is_empty() {
        return;
    }
    let action_id = id.to_string();
    let text = response
        .downcast_ref::<UNTextInputNotificationResponse>()
        .map(|answer| answer.userText().to_string());
    if text.as_deref().is_some_and(|reply| reply.trim().is_empty()) {
        return;
    }
    // The system may wake the process before the application registers its categories.
    if let Some(groups) = notification_categories()
        && !groups.iter().any(|group| {
            group.id == category
                && group.actions.iter().any(|action| {
                    action.id == action_id
                        && matches!(action.input, NotificationInput::Text { .. }) == text.is_some()
                })
        })
    {
        return;
    }
    publish_notification_response(NotificationResponse {
        notification_id: request.identifier().to_string(),
        action_id,
        text,
    });
}

fn install_delegate() {
    let delegate = NotificationDelegate::new();
    let center = UNUserNotificationCenter::currentNotificationCenter();
    center.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    crate::thread_state::with(|state| {
        *state.notification_delegate.borrow_mut() = Some(delegate);
    });
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "CranposeNotificationDelegate"]
    #[ivars = ()]
    pub(crate) struct NotificationDelegate;

    unsafe impl NSObjectProtocol for NotificationDelegate {}

    unsafe impl UNUserNotificationCenterDelegate for NotificationDelegate {
        #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
        fn will_present(
            &self,
            _center: &UNUserNotificationCenter,
            _notification: &UNNotification,
            completion: &block2::DynBlock<dyn Fn(UNNotificationPresentationOptions)>,
        ) {
            let options = UNNotificationPresentationOptions::Banner
                | UNNotificationPresentationOptions::Sound;
            completion.call((options,));
        }

        #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
        fn did_receive(
            &self,
            _center: &UNUserNotificationCenter,
            response: &UNNotificationResponse,
            completion: &block2::DynBlock<dyn Fn()>,
        ) {
            deliver_response(response);
            completion.call(());
        }
    }
);

impl NotificationDelegate {
    fn new() -> Retained<Self> {
        let mtm =
            MainThreadMarker::new().expect("notification delegate is installed on the main thread");
        let this = Self::alloc(mtm).set_ivars(());
        unsafe { msg_send![super(this), init] }
    }
}

/// Builds the immediate local request that the host passes to UserNotifications.
pub fn notification_request(request: &NotifyRequest) -> Retained<UNNotificationRequest> {
    let content = UNMutableNotificationContent::new();
    content.setTitle(&NSString::from_str(&request.title));
    content.setBody(&NSString::from_str(&request.body));
    if let Some(category) = &request.category {
        content.setCategoryIdentifier(&NSString::from_str(category));
    }
    match &request.sound {
        NotificationSound::Silent => {}
        NotificationSound::Installed(clip) => {
            content.setSound(Some(&UNNotificationSound::soundNamed(&NSString::from_str(
                clip.file_name(),
            ))));
        }
        NotificationSound::Named(name) if !name.is_empty() && !name.contains(['/', '\\']) => {
            content.setSound(Some(&UNNotificationSound::soundNamed(&NSString::from_str(
                name,
            ))));
        }
        _ => content.setSound(Some(&UNNotificationSound::defaultSound())),
    }
    if let Some(link) = &request.deeplink {
        let info: Retained<NSMutableDictionary> = NSMutableDictionary::new();
        let key = NSString::from_str(LINK_KEY);
        let value = NSString::from_str(link);
        // SAFETY: Both strings are property list objects. The dictionary copies
        // the key and retains the value. UserNotifications copies the dictionary.
        unsafe {
            info.setObject_forKey(&value, ProtocolObject::from_ref(&*key));
            content.setUserInfo(&info);
        }
    }
    let id = NSString::from_str(&request.id);
    UNNotificationRequest::requestWithIdentifier_content_trigger(&id, &content, None)
}

/// Reads the launch link of a local notification from a delegate's request.
pub fn notification_link(request: &UNNotificationRequest) -> Option<String> {
    // Only immediate local requests come from this notifier. A push
    // payload cannot supply a local launch link.
    if request.trigger().is_some() {
        return None;
    }
    request
        .content()
        .userInfo()
        .objectForKey(&NSString::from_str(LINK_KEY))?
        .downcast::<NSString>()
        .ok()
        .map(|link| link.to_string())
}

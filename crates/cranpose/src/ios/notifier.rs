#![expect(unsafe_code, reason = "Objective-C messages to UIKit")]

use std::{
    ptr::NonNull,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use block2::RcBlock;
use cranpose_services::{Notifier, NotifyRequest, publish_opened_link, set_platform_notifier};
use objc2::{
    MainThreadMarker, MainThreadOnly, define_class, msg_send,
    rc::Retained,
    runtime::{Bool, ProtocolObject},
};
use objc2_foundation::{
    NSArray, NSError, NSMutableDictionary, NSObject, NSObjectProtocol, NSString,
};
use objc2_user_notifications::{
    UNAuthorizationOptions, UNAuthorizationStatus, UNMutableNotificationContent, UNNotification,
    UNNotificationDefaultActionIdentifier, UNNotificationPresentationOptions,
    UNNotificationRequest, UNNotificationResponse, UNNotificationSettings, UNNotificationSound,
    UNUserNotificationCenter, UNUserNotificationCenterDelegate,
};

const LINK_KEY: &str = "dev.cranpose.notification.link";

pub(crate) fn register() {
    set_platform_notifier(Arc::new(IosNotifier));
    install_delegate();
    refresh_allowed();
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

struct IosNotifier;

impl Notifier for IosNotifier {
    fn request_permission(&self) {
        let center = UNUserNotificationCenter::currentNotificationCenter();
        let options = UNAuthorizationOptions::Alert
            | UNAuthorizationOptions::Sound
            | UNAuthorizationOptions::Badge;
        let handler = RcBlock::new(|_granted: Bool, _error: *mut NSError| refresh_allowed());
        center.requestAuthorizationWithOptions_completionHandler(options, &handler);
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

fn install_delegate() {
    let delegate = NotificationDelegate::new();
    let center = UNUserNotificationCenter::currentNotificationCenter();
    center.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    crate::thread_state::with(|state| {
        *state.ios.notification_delegate.borrow_mut() = Some(delegate);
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
            // SAFETY: UserNotifications exports this immutable system action identifier.
            if *response.actionIdentifier() == *unsafe { UNNotificationDefaultActionIdentifier }
                && let Some(link) = notification_link(&response.notification().request())
            {
                publish_opened_link(link);
            }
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

/// Builds the immediate local request that an iOS host passes to UserNotifications.
pub fn notification_request(request: &NotifyRequest) -> Retained<UNNotificationRequest> {
    let content = UNMutableNotificationContent::new();
    content.setTitle(&NSString::from_str(&request.title));
    content.setBody(&NSString::from_str(&request.body));
    content.setSound(Some(&UNNotificationSound::defaultSound()));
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

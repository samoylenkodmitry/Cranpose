//! What the Mac asks the application to open or quit: documents from Finder,
//! links in the application's URL schemes, and termination requests from
//! Cmd-Q, the Quit menu item, the Dock, or system shutdown. AppKit hands these
//! to the application delegate, and winit leaves the delegate to the
//! application. Documents arrive as incoming content and links as opened
//! links, at launch too. Interactive quit requests exit the event loop so
//! `AppLauncher::try_run` returns cleanly; system logout, restart and shutdown
//! events proceed directly so macOS never cancels them.
#![expect(unsafe_code, reason = "Objective-C messages to AppKit")]

use std::path::Path;

use objc2::{
    DeclaredClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, rc::Retained,
    runtime::ProtocolObject,
};
use objc2_app_kit::{NSApplication, NSApplicationDelegate, NSApplicationTerminateReply};
use objc2_foundation::{
    NSAppleEventDescriptor, NSAppleEventManager, NSArray, NSObject, NSObjectProtocol, NSURL,
};
use winit::event_loop::EventLoopProxy;

// Four-character Apple Event codes from CoreServices `AERegistry.h`.
const KAE_QUIT_REASON: u32 = u32::from_be_bytes(*b"why?");
const KAE_QUIT_ALL: u32 = u32::from_be_bytes(*b"quia");
const KAE_LOG_OUT: u32 = u32::from_be_bytes(*b"logo");
const KAE_REALLY_LOG_OUT: u32 = u32::from_be_bytes(*b"rlgo");
const KAE_RESTART: u32 = u32::from_be_bytes(*b"rest");
const KAE_SHUT_DOWN: u32 = u32::from_be_bytes(*b"shut");
const KAE_SHOW_RESTART_DIALOG: u32 = u32::from_be_bytes(*b"rrst");
const KAE_SHOW_SHUTDOWN_DIALOG: u32 = u32::from_be_bytes(*b"rsdn");

pub(crate) struct DelegateIvars {
    event_proxy: EventLoopProxy,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "CranposeApplicationDelegate"]
    #[ivars = DelegateIvars]
    pub(crate) struct ApplicationDelegate;

    unsafe impl NSObjectProtocol for ApplicationDelegate {}

    unsafe impl NSApplicationDelegate for ApplicationDelegate {
        #[unsafe(method(application:openURLs:))]
        fn application_open_urls(&self, _application: &NSApplication, urls: &NSArray<NSURL>) {
            for url in urls {
                open(&url);
            }
        }

        #[unsafe(method(applicationShouldTerminate:))]
        fn application_should_terminate(
            &self,
            _application: &NSApplication,
        ) -> NSApplicationTerminateReply {
            termination_reply(current_quit_reason(), || {
                cranpose_services::request_exit();
                self.ivars().event_proxy.wake_up();
            })
        }
    }
);

impl ApplicationDelegate {
    fn new(mtm: MainThreadMarker, event_proxy: EventLoopProxy) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(DelegateIvars { event_proxy });
        unsafe { msg_send![super(this), init] }
    }
}

// Makes Cranpose's delegate the application's, after the event loop is built
// and before it runs, so the URLs that launch the application reach it. The
// application holds its delegate weakly: the caller keeps the returned one
// while the event loop runs.
pub(crate) fn install(event_proxy: EventLoopProxy) -> Option<Retained<ApplicationDelegate>> {
    let mtm = MainThreadMarker::new()?;
    let delegate = ApplicationDelegate::new(mtm, event_proxy);
    NSApplication::sharedApplication(mtm).setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    Some(delegate)
}

// System logout, restart and shutdown deliver `kAEQuitApplication` with
// `kAEQuitReason` set to one of these codes. Returning `TerminateCancel` for
// them aborts the session change, so they proceed directly.
fn is_system_quit_reason(reason: u32) -> bool {
    matches!(
        reason,
        KAE_QUIT_ALL
            | KAE_LOG_OUT
            | KAE_REALLY_LOG_OUT
            | KAE_RESTART
            | KAE_SHUT_DOWN
            | KAE_SHOW_RESTART_DIALOG
            | KAE_SHOW_SHUTDOWN_DIALOG
    )
}

fn current_quit_reason() -> Option<u32> {
    let event = NSAppleEventManager::sharedAppleEventManager().currentAppleEvent()?;
    quit_reason_of(&event)
}

fn descriptor_for_keyword(
    event: &NSAppleEventDescriptor,
    keyword: u32,
) -> Option<Retained<NSAppleEventDescriptor>> {
    // SAFETY: `attributeDescriptorForKeyword:` and `paramDescriptorForKeyword:`
    // take a 32-bit `AEKeyword` (`OSType`) and return a nullable
    // `NSAppleEventDescriptor`.
    let attribute: Option<Retained<NSAppleEventDescriptor>> =
        unsafe { msg_send![event, attributeDescriptorForKeyword: keyword] };
    attribute.or_else(|| unsafe { msg_send![event, paramDescriptorForKeyword: keyword] })
}

fn quit_reason_of(event: &NSAppleEventDescriptor) -> Option<u32> {
    let descriptor = descriptor_for_keyword(event, KAE_QUIT_REASON)?;
    // SAFETY: `enumCodeValue` and `typeCodeValue` return 32-bit `OSType` codes
    // (0 when the descriptor does not carry that type).
    let enum_code: u32 = unsafe { msg_send![&*descriptor, enumCodeValue] };
    let reason = if enum_code != 0 {
        enum_code
    } else {
        unsafe { msg_send![&*descriptor, typeCodeValue] }
    };
    (reason != 0).then_some(reason)
}

#[cfg(test)]
fn test_quit_apple_event() -> Retained<NSAppleEventDescriptor> {
    let class = u32::from_be_bytes(*b"aevt");
    let id = u32::from_be_bytes(*b"quit");
    let target: Option<&NSAppleEventDescriptor> = None;
    // SAFETY: `appleEventWithEventClass:eventID:targetDescriptor:returnID:transactionID:`
    // constructs a valid `NSAppleEventDescriptor` with the given four-character codes.
    unsafe {
        msg_send![
            objc2::class!(NSAppleEventDescriptor),
            appleEventWithEventClass: class,
            eventID: id,
            targetDescriptor: target,
            returnID: 0i16,
            transactionID: 0i32
        ]
    }
}

#[cfg(test)]
fn set_test_quit_reason_attribute(event: &NSAppleEventDescriptor, reason: u32) {
    // SAFETY: `descriptorWithEnumCode:` and `setAttributeDescriptor:forKeyword:`
    // take 32-bit `OSType`/`AEKeyword` codes.
    unsafe {
        let desc: Retained<NSAppleEventDescriptor> =
            msg_send![objc2::class!(NSAppleEventDescriptor), descriptorWithEnumCode: reason];
        let _: () = msg_send![event, setAttributeDescriptor: &*desc, forKeyword: KAE_QUIT_REASON];
    }
}

#[cfg(test)]
fn set_test_quit_reason_param_type(event: &NSAppleEventDescriptor, reason: u32) {
    // SAFETY: `descriptorWithTypeCode:` and `setParamDescriptor:forKeyword:`
    // take 32-bit `OSType`/`AEKeyword` codes.
    unsafe {
        let desc: Retained<NSAppleEventDescriptor> =
            msg_send![objc2::class!(NSAppleEventDescriptor), descriptorWithTypeCode: reason];
        let _: () = msg_send![event, setParamDescriptor: &*desc, forKeyword: KAE_QUIT_REASON];
    }
}

// Interactive quits cancel AppKit's direct `exit(0)` and ask the event loop to
// exit instead, so `AppLauncher::try_run` returns and caller cleanup runs.
fn termination_reply(
    quit_reason: Option<u32>,
    request_clean_exit: impl FnOnce(),
) -> NSApplicationTerminateReply {
    if quit_reason.is_some_and(is_system_quit_reason) {
        return NSApplicationTerminateReply::TerminateNow;
    }
    request_clean_exit();
    NSApplicationTerminateReply::TerminateCancel
}

fn open(url: &NSURL) {
    if url.isFileURL() {
        if let Some(path) = url.path() {
            cranpose_services::publish_incoming_content(
                cranpose_services::IncomingContent::from_file(Path::new(&path.to_string())),
            );
        }
    } else if let Some(link) = url.absoluteString() {
        cranpose_services::publish_opened_link(link.to_string());
    }
}

// Sends `urls` to the application's delegate, as AppKit does when the user
// opens them.
#[cfg(feature = "robot")]
pub(crate) fn deliver(urls: &[String]) -> Result<(), String> {
    let mtm = MainThreadMarker::new().ok_or("the delegate runs on the main thread")?;
    let app = NSApplication::sharedApplication(mtm);
    let delegate = app.delegate().ok_or("the application has no delegate")?;
    let urls: Vec<Retained<NSURL>> = urls
        .iter()
        .map(|url| {
            NSURL::URLWithString(&objc2_foundation::NSString::from_str(url))
                .ok_or_else(|| format!("{url} is no URL"))
        })
        .collect::<Result<_, _>>()?;
    let urls = NSArray::from_retained_slice(&urls);
    let _: () = unsafe { msg_send![&*delegate, application: &*app, openURLs: &*urls] };
    Ok(())
}

#[cfg(test)]
#[path = "tests/macos_open_tests.rs"]
mod tests;

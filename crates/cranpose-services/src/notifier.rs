//! Local notifications: ask permission and post user-visible notifications.
//!
//! The compiled-in default is a no-op; platform backends install a real
//! notifier through [`set_platform_notifier`] (iOS `UNUserNotificationCenter`,
//! Android `NotificationManager`, Linux D-Bus and the web Notifications API). Desktop has a
//! zero-dependency built-in behind the `notifier-native` feature (notify-send
//! / osascript / PowerShell toast); CI without a notification service simply
//! drops them.

use std::sync::{Arc, OnceLock};

use cranpose_core::{CompositionLocal, CompositionLocalProvider, compositionLocalOfWithPolicy};
use cranpose_macros::composable;

use crate::registry::ServiceRegistry;

/// A local notification to post.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NotifyRequest {
    /// Stable identifier: re-posting with the same id replaces the previous
    /// notification (used for progress updates).
    pub id: String,
    /// The first line of the notification.
    pub title: String,
    /// The text below the title.
    pub body: String,
    /// Whether this is an ongoing/progress notification (best-effort; platforms
    /// without ongoing notifications post a normal one).
    pub ongoing: bool,
    /// The link the app is opened with when the user taps the notification;
    /// it arrives through [`crate::rememberOpenedLinks`]. Without a link a tap
    /// only opens the app.
    pub deeplink: Option<String>,
    /// Registered action category for this notification.
    pub category: Option<String>,
    /// Sound requested from the system.
    pub sound: crate::NotificationSound,
}

impl NotifyRequest {
    /// Attaches the buttons of a registered notification category.
    #[must_use]
    pub fn with_category(mut self, id: impl Into<String>) -> Self {
        self.category = Some(id.into());
        self
    }

    /// Selects the alert sound. System and user settings have the final say.
    #[must_use]
    pub fn with_sound(mut self, sound: crate::NotificationSound) -> Self {
        self.sound = sound;
        self
    }

    /// Creates a request that posts a normal notification with the given `id`, `title` and `body`.
    pub fn new(id: impl Into<String>, title: impl Into<String>, body: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            body: body.into(),
            ongoing: false,
            deeplink: None,
            category: None,
            sound: crate::NotificationSound::Default,
        }
    }

    /// Sets whether the notification is an ongoing or progress notification.
    pub fn ongoing(mut self, ongoing: bool) -> Self {
        self.ongoing = ongoing;
        self
    }

    /// Sets the payload that the app receives when the person taps the notification.
    pub fn with_deeplink(mut self, deeplink: impl Into<String>) -> Self {
        self.deeplink = Some(deeplink.into());
        self
    }
}

/// Posts local notifications. Installed by the platform backend; the default is
/// a no-op.
pub trait Notifier: Send + Sync {
    /// Directory for installed alert clips. Hosts without custom audio return `None`.
    fn sound_directory(&self) -> Option<std::path::PathBuf> {
        None
    }
    /// Installs the complete set of native categories on hosts that need advance registration.
    fn set_categories(&self, _groups: &[crate::NotificationCategory]) {}

    /// Whether the host provides local notifications. A host may support
    /// alerts before the person grants permission to show them.
    fn supported(&self) -> bool {
        true
    }
    /// Request permission to show notifications (idempotent; safe to call more
    /// than once). Android asks only while the app has an activity: a process
    /// that the system started for a service posts, and cannot ask.
    fn request_permission(&self);
    /// Whether the host offers a shortcut to this app's notification preferences.
    fn supports_settings(&self) -> bool {
        false
    }
    /// Opens system notification preferences after a user action. A successful
    /// handoff does not grant permission. Observe [`rememberNotificationsAllowed`]
    /// for the decision when the app resumes.
    fn open_settings(&self) -> bool {
        false
    }
    /// Whether a notification posted now may reach the person: `false` until
    /// they allow it where the system asks them, and where the platform has no
    /// notifications. A desktop system asks nobody, so the answer there is
    /// `true`. On iOS it is the one the system gave at the launch, at the last
    /// return to the foreground or to the last request.
    fn allowed(&self) -> bool;
    /// Post (or replace, by id) a local notification.
    fn notify(&self, request: NotifyRequest);
    /// Remove a delivered or pending notification by id.
    fn cancel(&self, id: &str);
}

/// Shared handle to a [`Notifier`].
pub type NotifierRef = Arc<dyn Notifier>;

#[cfg(not(all(
    feature = "notifier-native",
    not(target_arch = "wasm32"),
    not(target_os = "android"),
    not(target_os = "ios")
)))]
struct NoopNotifier;

#[cfg(not(all(
    feature = "notifier-native",
    not(target_arch = "wasm32"),
    not(target_os = "android"),
    not(target_os = "ios")
)))]
impl Notifier for NoopNotifier {
    fn supported(&self) -> bool {
        false
    }

    fn request_permission(&self) {}
    fn allowed(&self) -> bool {
        false
    }
    fn notify(&self, _request: NotifyRequest) {}
    fn cancel(&self, _id: &str) {}
}

static PLATFORM_NOTIFIER: ServiceRegistry<dyn Notifier> = ServiceRegistry::new();
static DEFAULT_NOTIFIER: OnceLock<NotifierRef> = OnceLock::new();

struct PlatformNotifier;

fn registered_notifier() -> NotifierRef {
    #[cfg(all(target_arch = "wasm32", feature = "web-services"))]
    PLATFORM_NOTIFIER.adopt(|| Some(Arc::new(crate::web::notifier::WebNotifier)));
    PLATFORM_NOTIFIER
        .get_or_warn("notifier")
        .unwrap_or_else(|| {
            #[cfg(all(
                feature = "notifier-native",
                not(target_arch = "wasm32"),
                not(target_os = "android"),
                not(target_os = "ios")
            ))]
            {
                desktop_notifier()
            }
            #[cfg(not(all(
                feature = "notifier-native",
                not(target_arch = "wasm32"),
                not(target_os = "android"),
                not(target_os = "ios")
            )))]
            {
                Arc::new(NoopNotifier)
            }
        })
}

impl Notifier for PlatformNotifier {
    fn sound_directory(&self) -> Option<std::path::PathBuf> {
        registered_notifier().sound_directory()
    }
    fn set_categories(&self, groups: &[crate::NotificationCategory]) {
        registered_notifier().set_categories(groups);
    }

    fn supported(&self) -> bool {
        registered_notifier().supported()
    }

    fn request_permission(&self) {
        registered_notifier().request_permission();
    }

    fn supports_settings(&self) -> bool {
        registered_notifier().supports_settings()
    }

    fn open_settings(&self) -> bool {
        registered_notifier().open_settings()
    }

    fn allowed(&self) -> bool {
        registered_notifier().allowed()
    }

    fn notify(&self, request: NotifyRequest) {
        registered_notifier().notify(request);
    }

    fn cancel(&self, id: &str) {
        registered_notifier().cancel(id);
    }
}

/// Installs a platform notifier, replacing any previous one.
pub fn set_platform_notifier(notifier: NotifierRef) {
    PLATFORM_NOTIFIER.set(notifier);
    if let Some(groups) = crate::notification_categories() {
        registered_notifier().set_categories(&groups);
    }
    publish_notification_permission();
}

/// Removes any registered platform notifier (tests and teardown).
pub fn clear_platform_notifier() {
    PLATFORM_NOTIFIER.clear();
    publish_notification_permission();
}

/// Returns the notifier that forwards to the installed platform notifier. Without one, it uses
/// the desktop notifier when the `notifier-native` feature is on, and otherwise does nothing.
pub fn default_notifier() -> NotifierRef {
    Arc::clone(DEFAULT_NOTIFIER.get_or_init(|| Arc::new(PlatformNotifier)))
}

#[cfg(all(
    feature = "notifier-native",
    not(target_arch = "wasm32"),
    not(target_os = "android"),
    not(target_os = "ios")
))]
/// Returns the desktop command backend independently of the installed platform notifier.
/// Native shells can delegate unsupported operations without calling themselves.
#[must_use]
pub fn desktop_notifier() -> NotifierRef {
    Arc::new(desktop::DesktopNotifier)
}

#[cfg(all(
    feature = "notifier-native",
    not(target_arch = "wasm32"),
    not(target_os = "android"),
    not(target_os = "ios")
))]
mod desktop {
    use std::process::{Command, Stdio};

    use super::{Notifier, NotifyRequest};
    use crate::NotificationSound;

    pub(super) struct DesktopNotifier;

    #[cfg(target_os = "linux")]
    fn numeric_id(id: &str) -> u32 {
        let mut hash: u32 = 0x811c_9dc5;
        for byte in id.as_bytes() {
            hash ^= u32::from(*byte);
            hash = hash.wrapping_mul(0x0100_0193);
        }
        hash.max(1)
    }

    fn spawn_silent(mut command: Command) {
        let _ = command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    }

    pub(super) fn notify_command(request: &NotifyRequest) -> Command {
        #[cfg(target_os = "linux")]
        {
            let mut command = crate::windowless_command("notify-send");
            command
                .arg("--replace-id")
                .arg(numeric_id(&request.id).to_string())
                .arg("--app-name")
                .arg("cranpose");
            match &request.sound {
                NotificationSound::Silent => {
                    command.arg("--hint=boolean:suppress-sound:true");
                }
                NotificationSound::Installed(clip) => {
                    if let Some(path) = clip.path() {
                        let mut hint = std::ffi::OsString::from("--hint=string:sound-file:");
                        hint.push(path);
                        command.arg(hint);
                    }
                }
                NotificationSound::Named(name) if !name.is_empty() => {
                    command.arg(format!("--hint=string:sound-name:{name}"));
                }
                _ => {}
            }
            command.arg("--").arg(&request.title).arg(&request.body);
            command
        }
        #[cfg(target_os = "macos")]
        {
            let mut command = crate::windowless_command("osascript");
            let sound = match &request.sound {
                NotificationSound::Named(name) if !name.is_empty() => Some(name.as_str()),
                NotificationSound::Installed(clip) => clip.file_name().strip_suffix(".wav"),
                _ => None,
            };
            command
                .arg("-e")
                .arg("on run argv")
                .arg("-e")
                .arg(if sound.is_some() {
                    "display notification (item 2 of argv) with title (item 1 of argv) sound name (item 3 of argv)"
                } else {
                    "display notification (item 2 of argv) with title (item 1 of argv)"
                })
                .arg("-e")
                .arg("end run")
                .arg("--")
                .arg(&request.title)
                .arg(&request.body);
            if let Some(name) = sound {
                command.arg(name);
            }
            command
        }
        #[cfg(target_os = "windows")]
        {
            const SCRIPT: &str = "\
[Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime] > $null; \
$t = [Windows.UI.Notifications.ToastNotificationManager]::GetTemplateContent([Windows.UI.Notifications.ToastTemplateType]::ToastText02); \
$n = $t.GetElementsByTagName('text'); \
$n.Item(0).AppendChild($t.CreateTextNode([string]$env:TOAST_TITLE)) > $null; \
$n.Item(1).AppendChild($t.CreateTextNode([string]$env:TOAST_BODY)) > $null; \
if ($env:TOAST_SILENT -eq '1') { \
$a = $t.CreateElement('audio'); \
$a.SetAttribute('silent', 'true'); \
$t.DocumentElement.AppendChild($a) > $null; \
} \
[Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier('cranpose').Show([Windows.UI.Notifications.ToastNotification]::new($t))";
            let mut command = crate::windowless_command("powershell");
            command
                .arg("-NoProfile")
                .arg("-Command")
                .arg(SCRIPT)
                .env("TOAST_TITLE", &request.title)
                .env("TOAST_BODY", &request.body)
                .env(
                    "TOAST_SILENT",
                    if request.sound == NotificationSound::Silent {
                        "1"
                    } else {
                        "0"
                    },
                );
            command
        }
    }

    impl Notifier for DesktopNotifier {
        #[cfg(target_os = "linux")]
        fn sound_directory(&self) -> Option<std::path::PathBuf> {
            let base = directories::BaseDirs::new()?;
            Some(base.data_dir().join("cranpose/notification-sounds"))
        }

        #[cfg(target_os = "macos")]
        fn sound_directory(&self) -> Option<std::path::PathBuf> {
            let base = directories::BaseDirs::new()?;
            Some(base.home_dir().join("Library/Sounds"))
        }

        fn request_permission(&self) {}

        fn allowed(&self) -> bool {
            true
        }

        fn notify(&self, request: NotifyRequest) {
            spawn_silent(notify_command(&request));
        }

        #[allow(unused_variables, reason = "only Linux reads the id")]
        fn cancel(&self, id: &str) {
            #[cfg(target_os = "linux")]
            {
                let mut command = crate::windowless_command("gdbus");
                command.args([
                    "call",
                    "--session",
                    "--dest",
                    "org.freedesktop.Notifications",
                    "--object-path",
                    "/org/freedesktop/Notifications",
                    "--method",
                    "org.freedesktop.Notifications.CloseNotification",
                ]);
                command.arg(numeric_id(id).to_string());
                spawn_silent(command);
            }
        }
    }
}

/// The notifier a composable reads. It is the platform notifier unless a composition local
/// provider above it supplies another one.
pub fn local_notifier() -> CompositionLocal<NotifierRef> {
    crate::composition_locals::cached_local(
        |locals| &locals.notifier,
        || compositionLocalOfWithPolicy(default_notifier, Arc::ptr_eq),
    )
}

static PERMISSION_CHANGES: crate::inbox::Inbox<()> =
    crate::inbox::Inbox::new("notification permission");

/// Tells live compositions to read the notification permission again. Platform
/// hosts call this after the system answers a request or changes its decision.
pub fn publish_notification_permission() {
    PERMISSION_CHANGES.notify_observers(());
}

#[derive(Clone)]
struct NotifierKey(NotifierRef);

impl PartialEq for NotifierKey {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

/// Whether the notifier in this composition may deliver alerts. This reads
/// the permission when the host resumes and after a system response. Only
/// [`Notifier::request_permission`] asks the person for access.
#[expect(non_snake_case, reason = "names follow Compose's casing")]
#[track_caller]
pub fn rememberNotificationsAllowed() -> cranpose_core::State<bool> {
    let notifier = local_notifier().current();
    let allowed = cranpose_core::rememberMutableStateOf(|| notifier.allowed());
    let key = (
        NotifierKey(Arc::clone(&notifier)),
        crate::rememberLifecycleState().get(),
    );
    let updates = cranpose_core::rememberEventStream(key.clone(), move |sender| {
        let subscription = PERMISSION_CHANGES.observe({
            let sender = sender.clone();
            move |()| sender.send(())
        });
        // Cover the interval between composition and subscription.
        sender.send(());
        subscription
    });
    cranpose_core::CollectEvents(updates, key, move |()| allowed.set(notifier.allowed()));
    allowed.as_state()
}

/// Provides the platform notifier to `content` through [`local_notifier`].
#[composable]
pub fn ProvideNotifier(content: impl FnOnce()) {
    let notifier = cranpose_core::remember(default_notifier).with(|state| Arc::clone(state));
    let local = local_notifier();
    CompositionLocalProvider([local.provides(notifier)], move || {
        content();
    });
}

#[cfg(test)]
#[path = "tests/notifier_tests.rs"]
mod tests;

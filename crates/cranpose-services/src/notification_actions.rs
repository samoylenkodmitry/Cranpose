//! System notification buttons. These responses never travel through URL handlers.

use std::{fmt, sync::Arc};

use cranpose_core::{EventStream, rememberEventStream};
use parking_lot::RwLock;

use crate::inbox::{Inbox, InboxObserver};

/// Sound for a local alert. Names refer to sounds already installed by the host.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum NotificationSound {
    /// Respect the system default.
    #[default]
    Default,
    /// Request a silent alert.
    Silent,
    /// A bundled sound name, including the file extension if the platform needs it.
    Named(String),
    /// A short sound installed in this application's notification storage.
    Installed(crate::NotificationClip),
}

/// How the system collects a response.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NotificationInput {
    /// Invoke the action directly.
    Button,
    /// Open an inline editor and return the text only when the user submits it.
    Text {
        /// Label of the submit button.
        send: String,
        /// Hint for the empty field.
        placeholder: String,
    },
}

/// One control on a notification.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NotificationAction {
    /// Application identifier, independent of the translated label.
    pub id: String,
    /// Localized button label.
    pub title: String,
    /// User interaction requested from the host.
    pub input: NotificationInput,
}

/// Buttons shared by notifications of the same kind. Register the full set at app startup.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NotificationCategory {
    /// Stable category name used with [`crate::NotifyRequest::with_category`].
    pub id: String,
    /// Buttons in display order. A host can limit the number of buttons it shows.
    pub actions: Vec<NotificationAction>,
}

/// A native response to a posted notification. The identifier names the original request.
#[derive(Clone, PartialEq, Eq)]
pub struct NotificationResponse {
    /// The notification's identifier.
    pub notification_id: String,
    /// The chosen action's identifier.
    pub action_id: String,
    /// The submitted reply, absent for plain buttons.
    pub text: Option<String>,
}

impl fmt::Debug for NotificationResponse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NotificationResponse")
            .finish_non_exhaustive()
    }
}

static RESPONSES: Inbox<NotificationResponse> = Inbox::new("notification response");
static CATEGORIES: RwLock<Option<Arc<[NotificationCategory]>>> = RwLock::new(None);

/// Replaces the application's notification categories. Returns false without changing
/// registration if category or action identifiers are empty or ambiguous.
///
/// Call this on the UI thread at startup. On unpackaged Windows desktops this
/// registers the executable for per-user notification activation after exit.
/// The local route cache stores identifiers and links for pending notifications.
/// The cache excludes titles, message bodies and inline replies.
#[must_use]
pub fn set_notification_categories(categories: Vec<NotificationCategory>) -> bool {
    if categories.iter().enumerate().any(|(index, group)| {
        group.id.trim().is_empty()
            || categories[..index].iter().any(|prior| prior.id == group.id)
            || group.actions.iter().enumerate().any(|(at, action)| {
                action.id.trim().is_empty()
                    || action.title.trim().is_empty()
                    || group.actions[..at]
                        .iter()
                        .any(|prior| prior.id == action.id)
            })
    }) {
        return false;
    }
    let groups: Arc<[_]> = categories.into();
    *CATEGORIES.write() = Some(Arc::clone(&groups));
    crate::default_notifier().set_categories(&groups);
    true
}

/// Returns the current registration for platform hosts that build actions at post time.
#[must_use]
pub fn notification_categories() -> Option<Arc<[NotificationCategory]>> {
    CATEGORIES.read().as_ref().map(Arc::clone)
}

/// Publishes a native action to the application. Only trusted OS callbacks may call this.
/// Applications must recheck their lock, account and permissions before handling the action.
pub fn publish_notification_response(response: NotificationResponse) {
    if !response.notification_id.is_empty() && !response.action_id.is_empty() {
        RESPONSES.publish(response);
    }
}

/// Subscribes a process-level handler. The first observer receives pending cold-start responses.
pub fn observe_notification_responses(
    handler: impl Fn(NotificationResponse) + Send + Sync + 'static,
) -> InboxObserver {
    RESPONSES.observe(handler)
}

/// Drops any undelivered responses, for example on sign-out.
pub fn clear_notification_responses() {
    RESPONSES.clear();
}

/// Listens for system notification buttons and submitted inline text in the composition.
#[expect(non_snake_case, reason = "names follow Compose's casing")]
#[track_caller]
pub fn rememberNotificationResponses() -> EventStream<NotificationResponse> {
    rememberEventStream((), |sender| {
        observe_notification_responses(move |response| sender.send(response))
    })
}

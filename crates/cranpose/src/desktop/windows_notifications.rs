//! Native toast delivery for the desktop shell. The operating system owns the
//! reply editor and passes its value to the activation callback.
mod content;

use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{Arc, Mutex, OnceLock, PoisonError, Weak},
};

use cranpose_services::{
    Notifier, NotifyRequest, application_id, set_platform_notifier, sha256_hex,
};
use windows::{
    Foundation::TypedEventHandler,
    Storage::ApplicationData,
    UI::Notifications::{
        NotificationSetting, ToastActivatedEventArgs, ToastDismissalReason,
        ToastDismissedEventArgs, ToastFailedEventArgs, ToastNotification, ToastNotificationManager,
        ToastNotifier,
    },
    core::{HSTRING, IInspectable, Interface, Result},
};

use self::content::Actions;

type Visible = Mutex<BTreeMap<String, ToastNotification>>;

struct WindowsNotifications {
    notifier: ToastNotifier,
    explicit_id: Option<HSTRING>,
    sounds: Option<PathBuf>,
    visible: Arc<Visible>,
}

// Desktop applications that never use notifications need no registry entry.
struct WindowsHost(OnceLock<Option<WindowsNotifications>>);

pub(super) fn register() {
    set_platform_notifier(Arc::new(WindowsHost(OnceLock::new())));
}

impl WindowsHost {
    fn service(&self) -> Option<&WindowsNotifications> {
        self.0
            .get_or_init(|| match WindowsNotifications::open() {
                Ok(service) => Some(service),
                Err(error) => {
                    log::warn!("Windows notifications unavailable: {error}");
                    None
                }
            })
            .as_ref()
    }
}

fn local_folder() -> Result<PathBuf> {
    let path = ApplicationData::Current()?.LocalFolder()?.Path()?;
    Ok(PathBuf::from(path.to_os_string()))
}

fn desktop_id() -> Result<HSTRING> {
    let id = application_id()
        .filter(|id| {
            id.encode_utf16().count() <= 128
                && !id.contains(['\\', '/', '\0'])
                && !id.trim().is_empty()
        })
        .ok_or_else(|| windows::core::Error::from(windows::Win32::Foundation::E_INVALIDARG))?;
    let key = format!(r"Software\Classes\AppUserModelId\{id}");
    // Keep any display name that an installer has already registered.
    if windows_registry::CURRENT_USER
        .open(&key)
        .and_then(|k| k.get_string("DisplayName"))
        .is_err()
    {
        let executable = std::env::current_exe().ok();
        let name = executable
            .as_deref()
            .and_then(std::path::Path::file_stem)
            .and_then(std::ffi::OsStr::to_str)
            .unwrap_or(&id);
        windows_registry::CURRENT_USER
            .create(&key)?
            .set_string("DisplayName", name)?;
    }
    Ok(HSTRING::from(id.as_str()))
}

impl WindowsNotifications {
    fn open() -> Result<Self> {
        let (notifier, explicit_id) = match ToastNotificationManager::CreateToastNotifier() {
            Ok(notifier) => (notifier, None),
            Err(_) => {
                let id = desktop_id()?;
                (
                    ToastNotificationManager::CreateToastNotifierWithId(&id)?,
                    Some(id),
                )
            }
        };
        Ok(Self {
            notifier,
            explicit_id,
            sounds: local_folder().ok(),
            visible: Arc::default(),
        })
    }

    fn post(&self, request: &NotifyRequest) -> Result<()> {
        let actions = Actions::new(request);
        let document = actions.document(request, self.sounds.as_deref())?;
        let toast = ToastNotification::CreateToastNotification(&document)?;
        let key = sha256_hex(request.id.as_bytes());
        let (tag, group) = identifiers(&key);
        toast.SetTag(&tag)?;
        toast.SetGroup(&group)?;
        let pending = Pending::new(&self.visible, &key);
        toast.Activated(&TypedEventHandler::<ToastNotification, IInspectable>::new(
            move |sender, args| {
                if pending.finish(sender.as_ref()) {
                    let args = args.ok()?.cast::<ToastActivatedEventArgs>()?;
                    actions.activate(&args)?;
                }
                Ok(())
            },
        ))?;
        let pending = Pending::new(&self.visible, &key);
        toast.Dismissed(&TypedEventHandler::<
            ToastNotification,
            ToastDismissedEventArgs,
        >::new(move |sender, args| {
            // A banner timeout can leave the same actions in Notification Center.
            if args.ok()?.Reason()? != ToastDismissalReason::TimedOut {
                pending.finish(sender.as_ref());
            }
            Ok(())
        }))?;
        let pending = Pending::new(&self.visible, &key);
        toast.Failed(
            &TypedEventHandler::<ToastNotification, ToastFailedEventArgs>::new(move |sender, _| {
                if pending.finish(sender.as_ref()) {
                    log::warn!("Windows could not deliver a notification");
                }
                Ok(())
            }),
        )?;
        let previous = self
            .visible
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(key.clone(), toast.clone());
        drop(previous);
        if let Err(error) = self.notifier.Show(&toast) {
            Pending::new(&self.visible, &key).finish(Some(&toast));
            return Err(error);
        }
        Ok(())
    }

    fn remove(&self, id: &str) -> Result<()> {
        let key = sha256_hex(id.as_bytes());
        let current = self
            .visible
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&key);
        if let Some(toast) = current
            && let Err(error) = self.notifier.Hide(&toast)
        {
            log::debug!("Windows notification already hidden: {error}");
        }
        let history = ToastNotificationManager::History()?;
        let (tag, group) = identifiers(&key);
        if let Some(id) = &self.explicit_id {
            history.RemoveGroupedTagWithId(&tag, &group, id)
        } else {
            history.RemoveGroupedTag(&tag, &group)
        }
    }
}

// Windows limits both tag and group to 16 characters. Never expose chat
// identifiers or deep links in the toast's activation arguments.
fn identifiers(key: &str) -> (HSTRING, HSTRING) {
    (HSTRING::from(&key[..16]), HSTRING::from(&key[16..32]))
}

struct Pending {
    visible: Weak<Visible>,
    key: String,
}

impl Pending {
    fn new(visible: &Arc<Visible>, key: &str) -> Self {
        Self {
            visible: Arc::downgrade(visible),
            key: key.to_owned(),
        }
    }

    fn finish(&self, sender: Option<&ToastNotification>) -> bool {
        let (Some(visible), Some(sender)) = (self.visible.upgrade(), sender) else {
            return false;
        };
        let mut visible = visible.lock().unwrap_or_else(PoisonError::into_inner);
        if visible.get(&self.key) != Some(sender) {
            return false;
        }
        let removed = visible.remove(&self.key);
        drop(visible);
        removed.is_some()
    }
}

impl Notifier for WindowsHost {
    fn supported(&self) -> bool {
        self.service().is_some()
    }

    fn request_permission(&self) {
        cranpose_services::publish_notification_permission();
    }

    fn allowed(&self) -> bool {
        self.service().is_some_and(|host| {
            host.notifier
                .Setting()
                .is_ok_and(|setting| setting == NotificationSetting::Enabled)
        })
    }

    fn sound_directory(&self) -> Option<PathBuf> {
        self.service()?.sounds.clone()
    }

    fn notify(&self, request: NotifyRequest) {
        if let Some(host) = self.service()
            && let Err(error) = host.post(&request)
        {
            log::warn!("Windows notification failed: {error}");
        }
    }

    fn cancel(&self, id: &str) {
        if let Some(host) = self.service()
            && let Err(error) = host.remove(id)
        {
            log::debug!("Windows notification cancellation failed: {error}");
        }
    }
}

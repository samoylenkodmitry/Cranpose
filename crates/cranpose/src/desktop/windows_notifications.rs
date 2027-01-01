//! Native toast delivery for the desktop shell. The operating system owns the
//! reply editor and passes its value to the activation callback.
pub(crate) mod activation;
mod content;
mod routes;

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

struct VisibleToast {
    toast: ToastNotification,
    route: Option<String>,
}

type Visible = Mutex<BTreeMap<String, VisibleToast>>;

struct WindowsNotifications {
    notifier: ToastNotifier,
    explicit_id: Option<HSTRING>,
    sounds: Option<PathBuf>,
    visible: Arc<Visible>,
    activation: OnceLock<bool>,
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
        let (notifier, explicit_id) = if windows::ApplicationModel::Package::Current().is_ok()
            || application_id().is_none()
        {
            (ToastNotificationManager::CreateToastNotifier()?, None)
        } else {
            let id = desktop_id()?;
            (
                ToastNotificationManager::CreateToastNotifierWithId(&id)?,
                Some(id),
            )
        };
        Ok(Self {
            notifier,
            explicit_id,
            sounds: local_folder().ok(),
            visible: Arc::default(),
            activation: OnceLock::new(),
        })
    }

    fn post(&self, request: &NotifyRequest) -> Result<()> {
        let actions = Actions::new(request);
        let key = sha256_hex(request.id.as_bytes());
        let route = if self.activation.get() == Some(&true) {
            let route = routes::save(&key, &actions);
            if route.is_none() {
                // A live-only replacement must also retire a previous launch route.
                routes::cancel(&key);
            }
            route
        } else {
            None
        };
        let result = self.show(request, actions, &key, route.as_deref());
        if result.is_err()
            && let Some(route) = route
        {
            routes::dismiss(&route);
        }
        result
    }

    fn show(
        &self,
        request: &NotifyRequest,
        actions: Actions,
        key: &str,
        route: Option<&str>,
    ) -> Result<()> {
        let document = actions.document(request, self.sounds.as_deref(), route)?;
        let toast = ToastNotification::CreateToastNotification(&document)?;
        let (tag, group) = identifiers(key);
        toast.SetTag(&tag)?;
        toast.SetGroup(&group)?;
        self.subscribe(&toast, actions, key)?;
        let previous = self
            .visible
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(
                key.to_owned(),
                VisibleToast {
                    toast: toast.clone(),
                    route: route.map(str::to_owned),
                },
            );
        if let Some(old) = previous.and_then(|entry| entry.route) {
            routes::dismiss(&old);
        }
        if let Err(error) = self.notifier.Show(&toast) {
            Pending::new(&self.visible, key).dismiss(Some(&toast));
            return Err(error);
        }
        Ok(())
    }

    fn subscribe(&self, toast: &ToastNotification, actions: Actions, key: &str) -> Result<()> {
        let pending = Pending::new(&self.visible, key);
        toast.Activated(&TypedEventHandler::<ToastNotification, IInspectable>::new(
            move |sender, args| {
                if let Some(entry) = pending.finish(sender.as_ref()) {
                    let args = args.ok()?.cast::<ToastActivatedEventArgs>()?;
                    actions.activate(&args, entry.route.as_deref())?;
                }
                Ok(())
            },
        ))?;
        let pending = Pending::new(&self.visible, key);
        toast.Dismissed(&TypedEventHandler::<
            ToastNotification,
            ToastDismissedEventArgs,
        >::new(move |sender, args| {
            // A banner timeout can leave the same actions in Notification Center.
            if args.ok()?.Reason()? != ToastDismissalReason::TimedOut {
                pending.dismiss(sender.as_ref());
            }
            Ok(())
        }))?;
        let pending = Pending::new(&self.visible, key);
        toast.Failed(
            &TypedEventHandler::<ToastNotification, ToastFailedEventArgs>::new(move |sender, _| {
                if pending.dismiss(sender.as_ref()) {
                    log::warn!("Windows could not deliver a notification");
                }
                Ok(())
            }),
        )?;
        Ok(())
    }

    fn remove(&self, id: &str) -> Result<()> {
        let key = sha256_hex(id.as_bytes());
        routes::cancel(&key);
        let current = self
            .visible
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&key);
        if let Some(toast) = current
            && let Err(error) = self.notifier.Hide(&toast.toast)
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

    fn finish(&self, sender: Option<&ToastNotification>) -> Option<VisibleToast> {
        let visible = self.visible.upgrade()?;
        let mut entries = visible.lock().unwrap_or_else(PoisonError::into_inner);
        if &entries.get(&self.key)?.toast != sender? {
            return None;
        }
        entries.remove(&self.key)
    }

    fn dismiss(&self, sender: Option<&ToastNotification>) -> bool {
        let Some(entry) = self.finish(sender) else {
            return false;
        };
        if let Some(route) = entry.route {
            routes::dismiss(&route);
        }
        true
    }
}

impl Notifier for WindowsHost {
    fn set_categories(&self, _groups: &[cranpose_services::NotificationCategory]) {
        let Some(host) = self.service() else {
            return;
        };
        if let Some(id) = &host.explicit_id {
            host.activation.get_or_init(|| {
                match activation::register(&id.to_string(), Arc::downgrade(&host.visible)) {
                    Ok(()) => {
                        if let Err(error) = routes::prune(id) {
                            log::debug!("Windows notification history unavailable: {error}");
                        }
                        true
                    }
                    Err(error) => {
                        log::warn!("Windows notification relaunch unavailable: {error}");
                        false
                    }
                }
            });
        }
    }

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

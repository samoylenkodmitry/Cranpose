//! Device address-book reading and change observation.
//!
//! Applications read the person's saved phone contacts and receive updates
//! whenever contacts are added, edited, or removed on the device.
//!
//! Platforms: Android reads `ContactsContract.CommonDataKinds.Phone` and
//! registers a `ContentObserver` on `ContactsContract.Contacts.CONTENT_URI` in
//! builds whose build script declares `cranpose_capabilities::Use::contacts(...)`.
//! iOS, macOS and watchOS read `CNContactStore` and observe
//! `CNContactStoreDidChangeNotification` in builds with `cranpose`'s `contacts`
//! feature and the same declaration. Every other platform reports
//! [`ContactsStatus::Unavailable`] until a host registers a backend with
//! [`set_platform_contacts`].

use std::sync::{
    Arc, Mutex, OnceLock, PoisonError,
    atomic::{AtomicUsize, Ordering},
};

use cranpose_core::{ProcessIds, State, rememberEventStream};
use portable_atomic::AtomicU64;
use thiserror::Error;

use crate::registry::ServiceRegistry;

/// Whether the person has allowed the application to read device contacts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ContactsPermission {
    /// The application has not asked yet.
    NotAsked,
    /// The person allowed contact access.
    Granted,
    /// The person refused contact access or the platform does not allow it.
    Denied,
}

/// Whether an observer actively watches the device address book for updates.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ContactsWatch {
    /// Observe status passively without starting platform address-book watchers.
    #[default]
    Paused,
    /// Load contacts and watch for address-book edits while mounted.
    Active,
}

/// State of the device address-book reader.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ContactsStatus {
    /// This platform or build has no device contacts backend.
    #[default]
    Unavailable,
    /// The backend is present, and the person has not been asked yet.
    NeedsPermission,
    /// The person refused contact access.
    Denied,
    /// Contact access is granted and no active watcher is running.
    Idle,
    /// An address-book query is currently running.
    Loading,
    /// The snapshot holds the latest address-book entries from the device.
    Ready,
}

/// One person entry from the device's address book.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct DeviceContact {
    /// Platform-stable contact identifier.
    pub id: String,
    /// Given name (or display name fallback when no separate given name is set).
    pub first_name: String,
    /// Family name, empty when absent.
    pub last_name: String,
    /// Phone numbers attached to this contact.
    pub phones: Vec<String>,
}

impl DeviceContact {
    /// Whether this contact has a non-empty name and at least one phone number
    /// containing digits.
    #[must_use]
    pub fn is_valid(&self) -> bool {
        (!self.first_name.trim().is_empty() || !self.last_name.trim().is_empty())
            && self
                .phones
                .iter()
                .any(|p| p.chars().any(|ch| ch.is_ascii_digit()))
    }
}

/// Current state and entries reported by the device contacts backend.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ContactsSnapshot {
    /// Lifecycle state of the contacts backend.
    pub status: ContactsStatus,
    /// Monotonic revision bumped whenever contacts reload or change.
    pub revision: u64,
    /// Device contacts with at least one phone number when [`Self::status`] is
    /// [`ContactsStatus::Ready`].
    pub contacts: Vec<DeviceContact>,
}

impl ContactsSnapshot {
    /// Returns the contact list when the backend is [`ContactsStatus::Ready`].
    #[must_use]
    pub fn live_contacts(&self) -> Option<&[DeviceContact]> {
        (self.status == ContactsStatus::Ready).then_some(self.contacts.as_slice())
    }
}

/// Error returned when starting or refreshing the contacts backend fails.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum ContactsError {
    /// This platform or build has no contacts backend.
    #[error("device contacts access is not supported on this platform")]
    Unsupported,
    /// Contact access has not been granted.
    #[error("contacts permission has not been granted")]
    PermissionDenied,
    /// The platform failed while reading or observing contacts.
    #[error("contacts access failed: {0}")]
    Failed(String),
}

/// Platform backend behind [`rememberDeviceContacts`] and [`observe_contacts`].
pub trait ContactsProvider: Send + Sync {
    /// Whether this device supports reading the address book.
    fn available(&self) -> bool;
    /// Current contact access permission.
    fn permission(&self) -> ContactsPermission;
    /// Prompts the person for read access to device contacts.
    fn request_permission(&self);
    /// Begins reading contacts and observing address-book changes.
    fn start_watching(&self) -> Result<(), ContactsError>;
    /// Stops observing address-book changes.
    fn stop_watching(&self);
    /// Requests a fresh read of the address book.
    fn refresh(&self) -> Result<(), ContactsError> {
        self.start_watching()
    }
}

/// Shared handle to a [`ContactsProvider`] backend.
pub type ContactsProviderRef = Arc<dyn ContactsProvider>;

type Observer = Arc<dyn Fn(ContactsSnapshot) + Send + Sync>;

static PROVIDER: ServiceRegistry<dyn ContactsProvider> =
    ServiceRegistry::declared("Use::contacts(\"...\")");
static LATEST: OnceLock<Mutex<ContactsSnapshot>> = OnceLock::new();
static OBSERVERS: OnceLock<Mutex<Vec<(u64, Observer)>>> = OnceLock::new();
static NEXT_OBSERVER: ProcessIds = ProcessIds::starting_at(1);
static ACTIVE_READERS: AtomicUsize = AtomicUsize::new(0);
static REVISION: AtomicU64 = AtomicU64::new(0);

fn latest_slot() -> &'static Mutex<ContactsSnapshot> {
    LATEST.get_or_init(|| Mutex::new(ContactsSnapshot::default()))
}

fn observers() -> &'static Mutex<Vec<(u64, Observer)>> {
    OBSERVERS.get_or_init(|| Mutex::new(Vec::new()))
}

fn resting_snapshot() -> ContactsSnapshot {
    let Some(provider) = PROVIDER.get() else {
        return ContactsSnapshot::default();
    };
    if !provider.available() {
        return ContactsSnapshot::default();
    }
    let status = match provider.permission() {
        ContactsPermission::NotAsked => ContactsStatus::NeedsPermission,
        ContactsPermission::Denied => ContactsStatus::Denied,
        ContactsPermission::Granted => ContactsStatus::Idle,
    };
    ContactsSnapshot {
        status,
        revision: REVISION.load(Ordering::Acquire),
        contacts: Vec::new(),
    }
}

fn start_for_readers() {
    let Some(provider) = PROVIDER.get() else {
        publish_snapshot(ContactsSnapshot::default());
        return;
    };
    if !provider.available() {
        publish_snapshot(ContactsSnapshot::default());
        return;
    }
    match provider.permission() {
        ContactsPermission::NotAsked => {
            publish_snapshot(ContactsSnapshot {
                status: ContactsStatus::NeedsPermission,
                revision: REVISION.load(Ordering::Acquire),
                contacts: Vec::new(),
            });
        }
        ContactsPermission::Denied => {
            publish_snapshot(ContactsSnapshot {
                status: ContactsStatus::Denied,
                revision: REVISION.load(Ordering::Acquire),
                contacts: Vec::new(),
            });
        }
        ContactsPermission::Granted => {
            let current = contacts_snapshot();
            if current.status != ContactsStatus::Ready {
                publish_snapshot(ContactsSnapshot {
                    status: ContactsStatus::Loading,
                    revision: current.revision,
                    contacts: Vec::new(),
                });
            }
            if provider.start_watching().is_err() {
                publish_snapshot(resting_snapshot());
            }
        }
    }
}

fn publish_snapshot(snapshot: ContactsSnapshot) {
    {
        let mut latest = latest_slot().lock().unwrap_or_else(PoisonError::into_inner);
        if *latest == snapshot {
            return;
        }
        *latest = snapshot.clone();
    }
    let list: Vec<Observer> = observers()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .map(|(_, cb)| Arc::clone(cb))
        .collect();
    if let Some((last, rest)) = list.split_last() {
        for cb in rest {
            cb(snapshot.clone());
        }
        last(snapshot);
    }
}

/// Installs the platform [`ContactsProvider`] backend.
pub fn set_platform_contacts(provider: ContactsProviderRef) {
    PROVIDER.set(provider);
    if ACTIVE_READERS.load(Ordering::Acquire) > 0 {
        start_for_readers();
    } else {
        publish_snapshot(resting_snapshot());
    }
}

/// Removes the installed platform [`ContactsProvider`] backend.
pub fn clear_platform_contacts() {
    if let Some(provider) = PROVIDER.get() {
        provider.stop_watching();
    }
    PROVIDER.clear();
    publish_snapshot(ContactsSnapshot::default());
}

/// Whether this platform and build carry an available contacts backend.
#[must_use]
pub fn contacts_available() -> bool {
    PROVIDER.get().is_some_and(|p| p.available())
}

/// Current contact access permission reported by the platform backend.
#[must_use]
pub fn contacts_permission() -> ContactsPermission {
    PROVIDER
        .get()
        .map_or(ContactsPermission::Denied, |p| p.permission())
}

/// Prompts the person for device contacts permission.
pub fn request_contacts_permission() {
    if let Some(provider) = PROVIDER.get() {
        provider.request_permission();
    }
}

/// Requests an immediate reload from the device address book when permitted.
pub fn refresh_contacts() -> Result<(), ContactsError> {
    let provider = PROVIDER.get().ok_or(ContactsError::Unsupported)?;
    if !provider.available() {
        return Err(ContactsError::Unsupported);
    }
    if provider.permission() != ContactsPermission::Granted {
        return Err(ContactsError::PermissionDenied);
    }
    provider.refresh()
}

/// Latest [`ContactsSnapshot`] published by the contacts backend.
#[must_use]
pub fn contacts_snapshot() -> ContactsSnapshot {
    latest_slot()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

/// Publishes a fresh list of device contacts from the platform backend,
/// filtering out invalid entries without names or phone digits and bumping the
/// snapshot revision.
pub fn publish_contacts(contacts: Vec<DeviceContact>) {
    let valid: Vec<DeviceContact> = contacts
        .into_iter()
        .filter(DeviceContact::is_valid)
        .collect();
    let revision = REVISION.fetch_add(1, Ordering::AcqRel) + 1;
    publish_snapshot(ContactsSnapshot {
        status: ContactsStatus::Ready,
        revision,
        contacts: valid,
    });
}

/// Publishes a permission change from the platform backend, starting or
/// updating active watchers when access is granted.
pub fn publish_contacts_permission(permission: ContactsPermission) {
    match permission {
        ContactsPermission::Granted => {
            if ACTIVE_READERS.load(Ordering::Acquire) > 0 {
                start_for_readers();
            } else {
                publish_snapshot(resting_snapshot());
            }
        }
        ContactsPermission::NotAsked => {
            publish_snapshot(ContactsSnapshot {
                status: ContactsStatus::NeedsPermission,
                revision: REVISION.load(Ordering::Acquire),
                contacts: Vec::new(),
            });
        }
        ContactsPermission::Denied => {
            if let Some(provider) = PROVIDER.get() {
                provider.stop_watching();
            }
            publish_snapshot(ContactsSnapshot {
                status: ContactsStatus::Denied,
                revision: REVISION.load(Ordering::Acquire),
                contacts: Vec::new(),
            });
        }
    }
}

/// Active registration returned by [`observe_contacts`]. Dropping it
/// unsubscribes and stops platform address-book observation when the last
/// active reader drops.
pub struct ContactsReader {
    id: u64,
    active: bool,
}

impl Drop for ContactsReader {
    fn drop(&mut self) {
        observers()
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|(id, _)| *id != self.id);
        if !self.active {
            return;
        }
        if ACTIVE_READERS.fetch_sub(1, Ordering::AcqRel) == 1 {
            if let Some(provider) = PROVIDER.get() {
                provider.stop_watching();
            }
            publish_snapshot(resting_snapshot());
        }
    }
}

/// Registers `observer` for [`ContactsSnapshot`] updates, delivering the
/// current snapshot immediately. With [`ContactsWatch::Active`], platform
/// address-book observation runs while this reader lives if permitted; this
/// never prompts.
pub fn observe_contacts(
    watch: ContactsWatch,
    observer: impl Fn(ContactsSnapshot) + Send + Sync + 'static,
) -> ContactsReader {
    let id = NEXT_OBSERVER.next();
    let observer: Observer = Arc::new(observer);
    observers()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push((id, Arc::clone(&observer)));
    let active = watch == ContactsWatch::Active;
    if active {
        if ACTIVE_READERS.fetch_add(1, Ordering::AcqRel) == 0 {
            start_for_readers();
        }
    } else if contacts_snapshot().status == ContactsStatus::Unavailable {
        let resting = resting_snapshot();
        if resting.status != ContactsStatus::Unavailable {
            publish_snapshot(resting);
        }
    }
    observer(contacts_snapshot());
    ContactsReader { id, active }
}

/// Observes the device's address book while this call remains in composition.
/// Pass [`ContactsWatch::Active`] to load contacts and follow edits while
/// permitted, or [`ContactsWatch::Paused`] to observe status passively. This
/// never prompts — call [`request_contacts_permission`] for that.
#[expect(non_snake_case, reason = "names follow Compose's casing")]
#[track_caller]
pub fn rememberDeviceContacts(watch: ContactsWatch) -> State<ContactsSnapshot> {
    let updates = rememberEventStream(watch, move |sender| {
        observe_contacts(watch, move |snapshot| sender.send(snapshot))
    });
    cranpose_core::collectAsState(updates, (), contacts_snapshot())
}

#[cfg(test)]
#[path = "tests/contacts_tests.rs"]
mod tests;

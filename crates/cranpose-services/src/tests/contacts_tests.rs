use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};

use super::*;

static SERIAL: Mutex<()> = Mutex::new(());

struct FakeContacts {
    available: bool,
    permission: Mutex<ContactsPermission>,
    asked: AtomicUsize,
    starts: AtomicUsize,
    stops: AtomicUsize,
    refreshes: AtomicUsize,
}

impl FakeContacts {
    fn new(permission: ContactsPermission) -> Arc<Self> {
        Arc::new(Self {
            available: true,
            permission: Mutex::new(permission),
            asked: AtomicUsize::new(0),
            starts: AtomicUsize::new(0),
            stops: AtomicUsize::new(0),
            refreshes: AtomicUsize::new(0),
        })
    }
}

impl ContactsProvider for FakeContacts {
    fn available(&self) -> bool {
        self.available
    }

    fn permission(&self) -> ContactsPermission {
        *self.permission.lock().expect("permission lock")
    }

    fn request_permission(&self) {
        self.asked.fetch_add(1, Ordering::AcqRel);
    }

    fn start_watching(&self) -> Result<(), ContactsError> {
        self.starts.fetch_add(1, Ordering::AcqRel);
        Ok(())
    }

    fn stop_watching(&self) {
        self.stops.fetch_add(1, Ordering::AcqRel);
    }

    fn refresh(&self) -> Result<(), ContactsError> {
        self.refreshes.fetch_add(1, Ordering::AcqRel);
        Ok(())
    }
}

#[test]
fn contacts_lifecycle_tracks_permission_revisions_filtering_and_ref_counts() {
    let _guard = SERIAL.lock().unwrap_or_else(PoisonError::into_inner);
    clear_platform_contacts();

    assert!(!contacts_available());
    assert_eq!(contacts_permission(), ContactsPermission::Denied);
    assert_eq!(refresh_contacts(), Err(ContactsError::Unsupported));

    let provider = FakeContacts::new(ContactsPermission::NotAsked);
    set_platform_contacts(Arc::clone(&provider) as ContactsProviderRef);
    assert!(contacts_available());
    assert_eq!(contacts_permission(), ContactsPermission::NotAsked);
    assert_eq!(refresh_contacts(), Err(ContactsError::PermissionDenied));

    let seen = Arc::new(Mutex::new(Vec::new()));
    let seen_cb = Arc::clone(&seen);
    let first = observe_contacts(ContactsWatch::Active, move |snap| {
        seen_cb.lock().expect("seen").push(snap);
    });
    assert_eq!(contacts_snapshot().status, ContactsStatus::NeedsPermission);
    assert_eq!(provider.starts.load(Ordering::Acquire), 0);

    request_contacts_permission();
    assert_eq!(provider.asked.load(Ordering::Acquire), 1);
    *provider.permission.lock().expect("perm") = ContactsPermission::Granted;
    publish_contacts_permission(ContactsPermission::Granted);
    assert_eq!(contacts_snapshot().status, ContactsStatus::Loading);
    assert_eq!(provider.starts.load(Ordering::Acquire), 1);

    // Invalid entries (empty name or phone without digits) are filtered out.
    publish_contacts(vec![
        DeviceContact {
            id: "1".into(),
            first_name: "Ada".into(),
            last_name: "Lovelace".into(),
            phones: vec!["+44 20 7946 0123".into()],
        },
        DeviceContact {
            id: "2".into(),
            first_name: String::new(),
            last_name: String::new(),
            phones: vec!["+1 555 0100".into()],
        },
        DeviceContact {
            id: "3".into(),
            first_name: "NoPhone".into(),
            last_name: String::new(),
            phones: vec!["---".into()],
        },
    ]);
    let snap1 = contacts_snapshot();
    assert_eq!(snap1.status, ContactsStatus::Ready);
    assert_eq!(snap1.live_contacts().expect("ready").len(), 1);
    assert_eq!(snap1.live_contacts().expect("ready")[0].first_name, "Ada");
    let rev1 = snap1.revision;

    // A second active reader shares the running watcher without restarting it.
    let second = observe_contacts(ContactsWatch::Active, |_| {});
    assert_eq!(provider.starts.load(Ordering::Acquire), 1);
    assert_eq!(refresh_contacts(), Ok(()));
    assert_eq!(provider.refreshes.load(Ordering::Acquire), 1);

    // Publishing an address-book edit bumps revision and notifies observers.
    publish_contacts(vec![
        DeviceContact {
            id: "1".into(),
            first_name: "Ada".into(),
            last_name: "Byron".into(),
            phones: vec!["+44 20 7946 0123".into()],
        },
        DeviceContact {
            id: "4".into(),
            first_name: "Grace".into(),
            last_name: "Hopper".into(),
            phones: vec!["+1 212 555 0199".into()],
        },
    ]);
    let snap2 = contacts_snapshot();
    assert!(snap2.revision > rev1);
    assert_eq!(snap2.live_contacts().expect("ready").len(), 2);

    drop(second);
    assert_eq!(provider.stops.load(Ordering::Acquire), 0);
    drop(first);
    assert_eq!(provider.stops.load(Ordering::Acquire), 1);
    assert_eq!(contacts_snapshot().status, ContactsStatus::Idle);
    assert!(contacts_snapshot().live_contacts().is_none());

    // Revoking permission clears cached contacts and reports Denied.
    *provider.permission.lock().expect("perm") = ContactsPermission::Denied;
    publish_contacts_permission(ContactsPermission::Denied);
    assert_eq!(contacts_snapshot().status, ContactsStatus::Denied);
    assert!(
        seen.lock()
            .expect("seen")
            .iter()
            .any(|s| s.revision == snap2.revision && s.contacts.len() == 2)
    );

    clear_platform_contacts();
}

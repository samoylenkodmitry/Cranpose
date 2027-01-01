//! Device address-book reading on iOS, macOS and watchOS through the
//! Contacts framework (`CNContactStore`), behind `cranpose_services::contacts`
//! and `cranpose`'s `contacts` feature.
#![expect(
    unsafe_code,
    reason = "Objective-C messages to Apple Contacts framework"
)]

use std::{
    cell::RefCell,
    ptr::NonNull,
    sync::{Arc, Mutex, OnceLock, PoisonError},
};

use block2::{RcBlock, StackBlock};
use cranpose_services::{
    ContactsError, ContactsPermission, ContactsProvider, DeviceContact, publish_contacts,
    publish_contacts_permission, set_platform_contacts,
};
use dispatch2::DispatchQueue;
use objc2::{
    AllocAnyThread,
    rc::Retained,
    runtime::{AnyObject, Bool, ProtocolObject},
};
use objc2_contacts::{
    CNAuthorizationStatus, CNContact, CNContactFamilyNameKey, CNContactFetchRequest,
    CNContactGivenNameKey, CNContactIdentifierKey, CNContactPhoneNumbersKey, CNContactStore,
    CNContactStoreDidChangeNotification, CNEntityType, CNKeyDescriptor,
};
use objc2_foundation::{NSArray, NSError, NSNotification, NSNotificationCenter};

use crate::capabilities::Backend;

#[doc(hidden)]
pub const CONTACTS: Backend = Backend::new(|_| register());

struct ObserverToken(Retained<ProtocolObject<dyn objc2::runtime::NSObjectProtocol>>);

// SAFETY: `NSNotificationCenter` observer tokens are thread-safe opaque handles
// retained solely to pass back to `removeObserver:` on stop.
unsafe impl Send for ObserverToken {}
// SAFETY: access to the observer token is serialized by the enclosing `Mutex`.
unsafe impl Sync for ObserverToken {}

static OBSERVER: OnceLock<Mutex<Option<ObserverToken>>> = OnceLock::new();

fn observer_slot() -> &'static Mutex<Option<ObserverToken>> {
    OBSERVER.get_or_init(|| Mutex::new(None))
}

fn register() {
    set_platform_contacts(Arc::new(AppleContacts));
}

fn map_status(status: CNAuthorizationStatus) -> ContactsPermission {
    if status == CNAuthorizationStatus::Authorized {
        ContactsPermission::Granted
    } else if status == CNAuthorizationStatus::NotDetermined {
        ContactsPermission::NotAsked
    } else {
        ContactsPermission::Denied
    }
}

fn fetch_all_contacts() -> Result<Vec<DeviceContact>, String> {
    // SAFETY: `CNContactStore::new` creates an independent store handle valid
    // on a background dispatch queue.
    let store = unsafe { CNContactStore::new() };
    let keys: Vec<&ProtocolObject<dyn CNKeyDescriptor>> = unsafe {
        // SAFETY: Apple Contacts key constants are static `NSString` values
        // conforming to `CNKeyDescriptor`.
        [
            CNContactIdentifierKey,
            CNContactGivenNameKey,
            CNContactFamilyNameKey,
            CNContactPhoneNumbersKey,
        ]
        .into_iter()
        .map(ProtocolObject::from_ref)
        .collect()
    };
    let key_array = NSArray::from_slice(&keys);
    // SAFETY: `initWithKeysToFetch:` accepts an array of `CNKeyDescriptor` keys.
    let request = unsafe {
        CNContactFetchRequest::initWithKeysToFetch(CNContactFetchRequest::alloc(), &key_array)
    };
    let collected = RefCell::new(Vec::<DeviceContact>::new());
    let block = StackBlock::new(|contact_ptr: NonNull<CNContact>, _stop: NonNull<Bool>| {
        // SAFETY: `CNContactStore` guarantees `contact_ptr` is valid for the
        // duration of the enumeration callback.
        let contact = unsafe { contact_ptr.as_ref() };
        // SAFETY: all requested keys were passed in `initWithKeysToFetch:`.
        let (id, first_name, last_name, phone_values) = unsafe {
            (
                contact.identifier().to_string(),
                contact.givenName().to_string(),
                contact.familyName().to_string(),
                contact.phoneNumbers(),
            )
        };
        let mut phones = Vec::new();
        for labeled in &phone_values {
            // SAFETY: phone number entries hold `CNPhoneNumber` values.
            let raw = unsafe { labeled.value().stringValue().to_string() };
            let trimmed = raw.trim();
            if !trimmed.is_empty() && !phones.iter().any(|p| p == trimmed) {
                phones.push(trimmed.to_owned());
            }
        }
        let entry = DeviceContact {
            id,
            first_name: first_name.trim().to_owned(),
            last_name: last_name.trim().to_owned(),
            phones,
        };
        if entry.is_valid() {
            collected.borrow_mut().push(entry);
        }
    });
    let mut err: Option<Retained<NSError>> = None;
    // SAFETY: `enumerateContactsWithFetchRequest:error:usingBlock:` runs
    // synchronously on the calling thread and does not retain `block`.
    let ok = unsafe {
        store.enumerateContactsWithFetchRequest_error_usingBlock(&request, Some(&mut err), &block)
    };
    if ok {
        Ok(collected.into_inner())
    } else {
        Err(err.map_or_else(
            || "Contacts fetch failed".to_owned(),
            |e| e.localizedDescription().to_string(),
        ))
    }
}

fn trigger_async_load() {
    DispatchQueue::global_queue(dispatch2::GlobalQueueIdentifier::Priority(
        dispatch2::DispatchQueueGlobalPriority::Default,
    ))
    .exec_async(|| {
        if let Ok(contacts) = fetch_all_contacts() {
            publish_contacts(contacts);
        }
    });
}

struct AppleContacts;

impl ContactsProvider for AppleContacts {
    fn available(&self) -> bool {
        true
    }

    fn permission(&self) -> ContactsPermission {
        // SAFETY: class-level query on `CNContactStore`.
        let status =
            unsafe { CNContactStore::authorizationStatusForEntityType(CNEntityType::Contacts) };
        map_status(status)
    }

    fn request_permission(&self) {
        let handler = RcBlock::new(|granted: Bool, _err: *mut NSError| {
            let next = if granted.as_bool() {
                ContactsPermission::Granted
            } else {
                ContactsPermission::Denied
            };
            publish_contacts_permission(next);
        });
        // SAFETY: `CNContactStore` copies the completion block and invokes it
        // once the person responds to the system prompt.
        unsafe {
            let store = CNContactStore::new();
            store.requestAccessForEntityType_completionHandler(CNEntityType::Contacts, &handler);
        }
    }

    fn start_watching(&self) -> Result<(), ContactsError> {
        let mut slot = observer_slot()
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if slot.is_none() {
            let block = RcBlock::new(|_note: NonNull<NSNotification>| {
                trigger_async_load();
            });
            // SAFETY: registering for `CNContactStoreDidChangeNotification`
            // returns an opaque token kept until `stop_watching`.
            let token = unsafe {
                let center = NSNotificationCenter::defaultCenter();
                center.addObserverForName_object_queue_usingBlock(
                    Some(CNContactStoreDidChangeNotification),
                    None,
                    None,
                    &block,
                )
            };
            *slot = Some(ObserverToken(token));
        }
        drop(slot);
        trigger_async_load();
        Ok(())
    }

    fn stop_watching(&self) {
        let token = observer_slot()
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(ObserverToken(token)) = token {
            // SAFETY: `token` was created by `NSNotificationCenter::defaultCenter()`.
            unsafe {
                let center = NSNotificationCenter::defaultCenter();
                let obj: &AnyObject = token.as_ref();
                center.removeObserver(obj);
            }
        }
    }

    fn refresh(&self) -> Result<(), ContactsError> {
        trigger_async_load();
        Ok(())
    }
}

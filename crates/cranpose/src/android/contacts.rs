//! Device address-book reading on Android through `CranposeContacts`, carried
//! only when the build script declares `Use::contacts`.

use std::sync::Arc;

use cranpose_core::collections::map::HashMap;
use cranpose_services::{
    ContactsError, ContactsPermission, ContactsProvider, DeviceContact, publish_contacts,
    set_platform_contacts,
};
use jni::{
    EnvUnowned, Outcome, jni_sig, jni_str,
    objects::{JClass, JString, JValue},
};

use super::jni::{CachedClass, call_cranpose_activity_method, call_cranpose_class, natives};
use crate::capabilities::Backend;

static CONTACTS_CLASS: CachedClass = CachedClass::with_natives(
    "dev/cranpose/android/CranposeContacts",
    natives! {
        fn native_on_contacts(payload: JString);
    },
);

// Runtime contacts permission handled by `CranposeContacts`.
pub(crate) const CONTACTS_PERMISSION: &str = "android.permission.READ_CONTACTS";

#[doc(hidden)]
pub const CONTACTS: Backend = Backend::new(|host| {
    if let Some(app) = host.activity() {
        set_platform_contacts(Arc::new(AndroidContacts { app }));
    }
});

struct AndroidContacts {
    app: android_activity::AndroidApp,
}

impl ContactsProvider for AndroidContacts {
    fn available(&self) -> bool {
        call_cranpose_class(&self.app, &CONTACTS_CLASS, |env, activity, class| {
            env.call_static_method(
                class,
                jni_str!("cranposeContactsAvailable"),
                jni_sig!("(Landroid/content/Context;)Z"),
                &[JValue::Object(activity)],
            )
            .and_then(jni::JValueOwned::z)
        })
        .unwrap_or(false)
    }

    fn permission(&self) -> ContactsPermission {
        let answer = call_cranpose_class(&self.app, &CONTACTS_CLASS, |env, activity, class| {
            env.call_static_method(
                class,
                jni_str!("cranposeContactsPermission"),
                jni_sig!("(Landroid/app/Activity;)I"),
                &[JValue::Object(activity)],
            )
            .and_then(jni::JValueOwned::i)
        });
        match answer {
            Ok(1) => ContactsPermission::Granted,
            Ok(2) => ContactsPermission::Denied,
            Ok(_) => ContactsPermission::NotAsked,
            Err(_) => ContactsPermission::Denied,
        }
    }

    fn request_permission(&self) {
        let _ = call_cranpose_activity_method(
            &self.app,
            &CONTACTS_CLASS,
            jni_str!("cranposeContactsRequestPermission"),
        );
    }

    fn start_watching(&self) -> Result<(), ContactsError> {
        call_cranpose_activity_method(
            &self.app,
            &CONTACTS_CLASS,
            jni_str!("cranposeContactsStart"),
        )
        .map_err(ContactsError::Failed)
    }

    fn stop_watching(&self) {
        let _ = call_cranpose_activity_method(
            &self.app,
            &CONTACTS_CLASS,
            jni_str!("cranposeContactsStop"),
        );
    }

    fn refresh(&self) -> Result<(), ContactsError> {
        call_cranpose_activity_method(
            &self.app,
            &CONTACTS_CLASS,
            jni_str!("cranposeContactsRefresh"),
        )
        .map_err(ContactsError::Failed)
    }
}

fn native_on_contacts<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    payload: JString<'local>,
) {
    let decoded = env.with_env(|env| payload.try_to_string(env));
    let Outcome::Ok(payload) = decoded.into_outcome() else {
        return;
    };
    publish_contacts(parse_contacts_payload(&payload));
    super::services::wake_native_loop();
}

fn parse_contacts_payload(payload: &str) -> Vec<DeviceContact> {
    let mut contacts: Vec<DeviceContact> = Vec::new();
    let mut index_by_id: HashMap<&str, usize> = HashMap::default();
    for line in payload.lines() {
        let mut parts = line.split('\t');
        let (Some(id), Some(name), Some(phone)) = (parts.next(), parts.next(), parts.next()) else {
            continue;
        };
        let id = id.trim();
        let name = name.trim();
        let phone = phone.trim();
        if id.is_empty() || name.is_empty() || phone.is_empty() {
            continue;
        }
        if let Some(&idx) = index_by_id.get(id) {
            if !contacts[idx].phones.iter().any(|p| p == phone) {
                contacts[idx].phones.push(phone.to_owned());
            }
            continue;
        }
        let (first_name, last_name) = match name.split_once(' ') {
            Some((first, rest)) => (first.trim().to_owned(), rest.trim().to_owned()),
            None => (name.to_owned(), String::new()),
        };
        index_by_id.insert(id, contacts.len());
        contacts.push(DeviceContact {
            id: id.to_owned(),
            first_name,
            last_name,
            phones: vec![phone.to_owned()],
        });
    }
    contacts
}

#[cfg(test)]
#[path = "tests/contacts_tests.rs"]
mod tests;

#![expect(unsafe_code, reason = "JNI and NDK calls into the Android system")]

//! Answers to the permission requests services make. `CranposeActivity`
//! hands Rust every answer to a request it did not make itself, one
//! `permission<TAB>granted` line each, and each goes to the service that
//! asked.

use cranpose_services::{
    ContactsPermission, publish_contacts_permission, publish_heart_rate_permission,
    publish_location_permission, publish_media_captures_permission, publish_microphone_permission,
};
use jni::{
    EnvUnowned, Outcome,
    objects::{JClass, JString},
};

use super::{
    contacts::CONTACTS_PERMISSION, heart_rate::HEART_RATE_PERMISSIONS,
    location::LOCATION_PERMISSIONS, media_captures::MEDIA_CAPTURES_PERMISSIONS,
    microphone::MICROPHONE_PERMISSION,
};

#[doc(hidden)]
#[unsafe(no_mangle)]
pub(crate) extern "system" fn Java_dev_cranpose_android_CranposeActivity_nativeOnPermissionsResult<
    'local,
>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    results: JString<'local>,
) {
    let decoded = env.with_env(|env| results.try_to_string(env));
    let Outcome::Ok(results) = decoded.into_outcome() else {
        return;
    };
    if let Some(granted) = answer(&results, &HEART_RATE_PERMISSIONS) {
        publish_heart_rate_permission(granted);
    }
    if let Some(granted) = answer(&results, &[CONTACTS_PERMISSION]) {
        publish_contacts_permission(if granted {
            ContactsPermission::Granted
        } else {
            ContactsPermission::Denied
        });
    }
    if let Some(granted) = any_granted(&results, &LOCATION_PERMISSIONS) {
        publish_location_permission(granted);
    }
    if answer(&results, &["android.permission.POST_NOTIFICATIONS"]).is_some() {
        cranpose_services::publish_notification_permission();
    }
    if answer(&results, &[MICROPHONE_PERMISSION]).is_some() {
        publish_microphone_permission();
    }
    if answer(&results, &MEDIA_CAPTURES_PERMISSIONS).is_some() {
        publish_media_captures_permission();
    }
}

/// The answer among `results` to a request for one of `permissions`.
fn answer(results: &str, permissions: &[&str]) -> Option<bool> {
    results.lines().find_map(|line| {
        let (name, granted) = line.split_once('\t')?;
        permissions.contains(&name).then_some(granted == "1")
    })
}

/// Combined answer when any permission in a group (e.g. fine or coarse location) grants access.
fn any_granted(results: &str, permissions: &[&str]) -> Option<bool> {
    let mut matched = false;
    let mut allowed = false;
    for line in results.lines() {
        let Some((name, granted)) = line.split_once('\t') else {
            continue;
        };
        if permissions.contains(&name) {
            matched = true;
            if granted == "1" {
                allowed = true;
            }
        }
    }
    matched.then_some(allowed)
}

#[cfg(test)]
#[path = "tests/permissions_tests.rs"]
mod tests;

//! A toast argument is an opaque reference to an app-scoped record. Windows
//! may invoke either the live toast or the registered COM server. Both must
//! consume the same record before dispatching a single application event.

use std::{collections::BTreeSet, sync::Mutex};

use cranpose_services::{
    NotificationInput, NotificationResponse, blob_store, fill_random, notification_categories,
    publish_notification_response, publish_opened_link, sha256_hex,
};
use serde::{Deserialize, Serialize};
use windows::{
    UI::Notifications::ToastNotificationManager,
    core::{HSTRING, Result},
};

use super::content::Actions;

const STORAGE: &str = "windows_toast_routes";
static RECORDS: Mutex<()> = Mutex::new(());

#[derive(Serialize, Deserialize)]
struct Route {
    nonce: String,
    notification: String,
    link: Option<String>,
    category: Option<String>,
    buttons: Vec<Button>,
}

#[derive(Serialize, Deserialize)]
struct Button {
    id: String,
    kind: Kind,
}

#[derive(Serialize, Deserialize, PartialEq)]
enum Kind {
    Press,
    Reply,
}

impl From<&NotificationInput> for Kind {
    fn from(input: &NotificationInput) -> Self {
        match input {
            NotificationInput::Button => Self::Press,
            NotificationInput::Text { .. } => Self::Reply,
        }
    }
}

// Windows can discard an alert while the app is closed. A click can also
// remove the alert before COM has delivered its callback. Only reconcile on
// ordinary launches, when there is no launch activation in transit.
pub(super) fn prune(app: &HSTRING) -> Result<()> {
    if std::env::args_os().any(|arg| arg == super::activation::LAUNCH) {
        return Ok(());
    }
    let store = blob_store();
    let Ok(keys) = store.list_keys(STORAGE) else {
        return Ok(());
    };
    if keys.is_empty() {
        return Ok(());
    }
    let history = ToastNotificationManager::History()?.GetHistoryWithId(app)?;
    let mut live = BTreeSet::new();
    for index in 0..history.Size()? {
        let item = history.GetAt(index)?;
        live.insert(format!("{}{}", item.Tag()?, item.Group()?));
    }
    for key in keys {
        if let Some(tag) = key.get(..32)
            && !live.contains(tag)
        {
            cancel(&key);
        }
    }
    Ok(())
}

pub(super) fn save(key: &str, actions: &Actions) -> Option<String> {
    let mut random = [0; 32];
    fill_random(&mut random).ok()?;
    let nonce = sha256_hex(&random);
    let argument = format!("{key}.{nonce}");
    let route = Route {
        nonce,
        notification: actions.notification.clone(),
        link: actions.link.clone(),
        category: actions.category.clone(),
        buttons: actions
            .items
            .iter()
            .map(|item| Button {
                id: item.id.clone(),
                kind: Kind::from(&item.input),
            })
            .collect(),
    };
    let bytes = serde_json::to_vec(&route).ok()?;
    let _guard = RECORDS.lock().ok()?;
    blob_store().write_cached(STORAGE, key, &bytes).ok()?;
    Some(argument)
}

fn take(argument: &str) -> Option<Route> {
    let (key, nonce) = argument.split_once('.')?;
    if key.len() != 64 || !key.bytes().all(|ch| ch.is_ascii_hexdigit()) {
        return None;
    }
    let _guard = RECORDS.lock().ok()?;
    let store = blob_store();
    let data = store.read(STORAGE, key).ok()??;
    let record: Route = serde_json::from_slice(&data).ok()?;
    if record.nonce != nonce || sha256_hex(record.notification.as_bytes()) != key {
        return None;
    }
    store.remove(STORAGE, key).ok()?;
    Some(record)
}

pub(super) fn dismiss(argument: &str) {
    let _ = take(argument);
}

pub(super) fn cancel(key: &str) {
    if let Ok(_guard) = RECORDS.lock() {
        let _ = blob_store().remove(STORAGE, key);
    }
}

pub(super) fn activate(argument: &str, input: Option<String>) {
    let Some((route, button)) = argument.split_once(':') else {
        if let Some(record) = take(argument)
            && let Some(link) = record.link
        {
            publish_opened_link(link);
        }
        return;
    };
    let Some(index) = button.parse::<usize>().ok() else {
        return;
    };
    let Some(record) = take(route) else {
        return;
    };
    let Some(button) = record.buttons.get(index) else {
        return;
    };
    let Some(category) = record.category else {
        return;
    };
    let Some(groups) = notification_categories() else {
        return;
    };
    let Some(action) = groups
        .iter()
        .find(|group| group.id == category)
        .and_then(|group| group.actions.iter().find(|item| item.id == button.id))
        .filter(|item| Kind::from(&item.input) == button.kind)
    else {
        return;
    };
    let text = match button.kind {
        Kind::Press => None,
        Kind::Reply => {
            let Some(reply) = input.filter(|value| !value.trim().is_empty()) else {
                return;
            };
            Some(reply)
        }
    };
    publish_notification_response(NotificationResponse {
        notification_id: record.notification,
        action_id: action.id.clone(),
        text,
    });
}

//! Desktop OS registration for [`GlobalShortcut`](crate::GlobalShortcut).

use std::rc::Rc;

use global_hotkey::{GlobalHotKeyManager, hotkey::HotKey};

use super::{
    KeyShortcut,
    accelerator::{accelerator_modifiers, key_code},
};
#[cfg(feature = "robot")]
use super::{NativeEvent, queue, with_requests};
use crate::menu_host::MenuRegistry;

// The global shortcuts the desktop shell currently holds with the OS.
#[derive(Default)]
pub(super) struct DesktopShortcuts {
    registered_revision: u64,
    // Made with the first shortcut asked for: on Linux it starts a thread
    // with an X11 connection of its own.
    manager: Option<GlobalHotKeyManager>,
    registered: Vec<HotKey>,
}

impl DesktopShortcuts {
    pub(super) fn register(&mut self, requests: &MenuRegistry) {
        if self.registered_revision == requests.shortcuts_revision {
            return;
        }
        self.registered_revision = requests.shortcuts_revision;
        let wanted: Vec<HotKey> = requests
            .shortcuts
            .iter()
            .filter_map(|request| hot_key(request.shortcut))
            .collect();
        let manager = match &mut self.manager {
            Some(manager) => manager,
            None if wanted.is_empty() => return,
            None => match GlobalHotKeyManager::new() {
                Ok(manager) => self.manager.insert(manager),
                Err(error) => {
                    log::warn!("cranpose: global shortcuts are unavailable: {error}");
                    return;
                }
            },
        };
        self.registered.retain(|key| {
            let keep = wanted.contains(key);
            if !keep && let Err(error) = manager.unregister(*key) {
                log::warn!("cranpose: the global shortcut {key} stayed registered: {error}");
            }
            keep
        });
        for key in wanted {
            if self.registered.contains(&key) {
                continue;
            }
            match manager.register(key) {
                Ok(()) => self.registered.push(key),
                Err(error) => {
                    log::warn!("cranpose: the global shortcut {key} is unavailable: {error}");
                }
            }
        }
    }
}

pub(super) fn callback(requests: &MenuRegistry, id: u32) -> Option<Rc<dyn Fn()>> {
    requests
        .shortcuts
        .iter()
        .rev()
        .find(|request| hot_key(request.shortcut).is_some_and(|key| key.id() == id))
        .map(|request| Rc::clone(&request.on_press))
}

fn hot_key(shortcut: KeyShortcut) -> Option<HotKey> {
    Some(HotKey::new(
        Some(accelerator_modifiers(shortcut.modifiers)),
        key_code(shortcut.key)?,
    ))
}

/// Delivers `shortcut` as if the person pressed it, when the system holds
/// it for the application: a robot checks the path from the composition to
/// the system and back to `on_press` without the person's keyboard.
#[cfg(feature = "robot")]
#[doc(hidden)]
pub fn robot_press_global_shortcut(shortcut: KeyShortcut) -> Result<(), String> {
    let key = hot_key(shortcut)
        .ok_or_else(|| format!("the system holds no global shortcut {shortcut:?} for the app"))?;
    let held = with_requests(|requests| {
        requests
            .shortcuts
            .iter()
            .any(|req| hot_key(req.shortcut) == Some(key))
    });
    if !held {
        return Err(format!(
            "the system holds no global shortcut {shortcut:?} for the app"
        ));
    }
    queue(NativeEvent::Shortcut(key.id()));
    Ok(())
}

#[cfg(test)]
#[path = "tests/global_shortcut.rs"]
mod tests;

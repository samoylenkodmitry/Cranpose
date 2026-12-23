//! Desktop OS registration for [`GlobalShortcut`](crate::GlobalShortcut).

use std::rc::Rc;

use cranpose_app_shell::{KeyEvent, KeyEventType};
use global_hotkey::{GlobalHotKeyManager, hotkey::HotKey};

use super::{
    KeyShortcut, NativeEvent,
    accelerator::{accelerator_modifiers, key_code},
    queue, with_requests,
};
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

// The hot key of `shortcut` while the composition asks for it.
fn asked_hot_key(shortcut: KeyShortcut) -> Option<HotKey> {
    let key = hot_key(shortcut)?;
    with_requests(|requests| {
        requests
            .shortcuts
            .iter()
            .any(|request| hot_key(request.shortcut) == Some(key))
    })
    .then_some(key)
}

// Runs the global shortcut that a key press of one of the app's own windows
// asks for. Says whether one took the key. A system that holds a shortcut
// takes its key before any window sees it, so this press is no second one.
// macOS still gave such a key to an active window without a title bar, and a
// Wayland compositor holds no shortcut at all.
pub(in crate::desktop) fn run_global_shortcut_of_window_key(event: &KeyEvent) -> bool {
    if event.type_() != KeyEventType::KeyDown {
        return false;
    }
    let pressed = KeyShortcut::new(event.key(), event.modifiers());
    let Some(key) = asked_hot_key(pressed) else {
        return false;
    };
    // The system presses a held shortcut once, however long the key is down.
    if event.native_key_event().repeat_count == 0 {
        queue(NativeEvent::Shortcut(key.id()));
    }
    true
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
    let key = asked_hot_key(shortcut)
        .ok_or_else(|| format!("the system holds no global shortcut {shortcut:?} for the app"))?;
    queue(NativeEvent::Shortcut(key.id()));
    Ok(())
}

#[cfg(test)]
#[path = "tests/global_shortcut.rs"]
mod tests;

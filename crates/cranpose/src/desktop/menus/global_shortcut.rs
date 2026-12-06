//! Key combinations that reach the application while another application
//! has the keyboard focus: [`GlobalShortcut`].

use std::rc::Rc;

use cranpose_core::{DisposableEffect, SideEffect, remember};
use cranpose_ui::composable;
use global_hotkey::{GlobalHotKeyManager, hotkey::HotKey};

use super::{
    KeyShortcut,
    accelerator::{accelerator_modifiers, key_code},
    next_owner, with_requests,
};
#[cfg(feature = "robot")]
use super::{NativeEvent, queue};

/// Runs `on_press` each time the person presses `shortcut`, whichever
/// application has the keyboard focus, while this composable is in the
/// composition. The modifiers read as in [`KeyShortcut`]. While two
/// `GlobalShortcut`s ask for the same keys, the last one composed runs.
///
/// macOS, Windows and X11 deliver the keys. A Wayland compositor gives keys
/// only to the focused application, so in a Wayland session the keys arrive
/// while an X11 window has the focus. A combination another application
/// holds already is not delivered, and the log says so.
#[composable(no_skip)]
pub fn GlobalShortcut(shortcut: KeyShortcut, on_press: impl Fn() + 'static) {
    let owner = remember(next_owner).with(|owner| *owner);
    let on_press: Rc<dyn Fn()> = Rc::new(on_press);
    SideEffect(move || with_requests(|requests| requests.shortcuts.set(owner, shortcut, on_press)));
    DisposableEffect(owner, move |scope| {
        scope.on_dispose(move || with_requests(|requests| requests.shortcuts.clear(owner)))
    });
}

struct ShortcutRequest {
    owner: u64,
    shortcut: KeyShortcut,
    on_press: Rc<dyn Fn()>,
}

// The shortcuts the composition asks for, in the order composed, and the
// ones the system holds for the application.
#[derive(Default)]
pub(super) struct GlobalShortcuts {
    requests: Vec<ShortcutRequest>,
    revision: u64,
    registered_revision: u64,
    // Made with the first shortcut asked for: on Linux it starts a thread
    // with an X11 connection of its own.
    manager: Option<GlobalHotKeyManager>,
    registered: Vec<HotKey>,
}

impl GlobalShortcuts {
    fn set(&mut self, owner: u64, shortcut: KeyShortcut, on_press: Rc<dyn Fn()>) {
        match self
            .requests
            .iter_mut()
            .find(|request| request.owner == owner)
        {
            Some(request) => {
                if request.shortcut != shortcut {
                    request.shortcut = shortcut;
                    self.revision += 1;
                }
                request.on_press = on_press;
            }
            None => {
                self.requests.push(ShortcutRequest {
                    owner,
                    shortcut,
                    on_press,
                });
                self.revision += 1;
            }
        }
    }

    fn clear(&mut self, owner: u64) {
        let before = self.requests.len();
        self.requests.retain(|request| request.owner != owner);
        if self.requests.len() != before {
            self.revision += 1;
        }
    }

    // Asks the system for the shortcuts the composition added since the
    // last call and gives back the ones it dropped.
    pub(super) fn register(&mut self) {
        if self.registered_revision == self.revision {
            return;
        }
        self.registered_revision = self.revision;
        let wanted: Vec<HotKey> = self
            .requests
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

    // The callback of the shortcut the system reported as `id`: the last
    // one composed of those that ask for its keys.
    pub(super) fn callback(&self, id: u32) -> Option<Rc<dyn Fn()>> {
        self.requests
            .iter()
            .rev()
            .find(|request| hot_key(request.shortcut).is_some_and(|key| key.id() == id))
            .map(|request| Rc::clone(&request.on_press))
    }

    // The system's id for `shortcut` when the system holds it for the
    // application.
    #[cfg(feature = "robot")]
    pub(super) fn registered_id(&self, shortcut: KeyShortcut) -> Option<u32> {
        let key = hot_key(shortcut)?;
        self.registered.contains(&key).then(|| key.id())
    }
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
    let id = with_requests(|requests| requests.shortcuts.registered_id(shortcut))
        .ok_or_else(|| format!("the system holds no global shortcut {shortcut:?} for the app"))?;
    queue(NativeEvent::Shortcut(id));
    Ok(())
}

#[cfg(test)]
#[path = "tests/global_shortcut.rs"]
mod tests;

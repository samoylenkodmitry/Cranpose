use cranpose_ui::{Key, Modifiers};
use global_hotkey::hotkey::{Code, HotKey, Modifiers as HotKeyModifiers};

use super::hot_key;
use crate::desktop::menus::KeyShortcut;

#[test]
fn the_control_key_of_a_shortcut_stays_control_on_every_platform() {
    let control = KeyShortcut::new(Key::K, Modifiers::CTRL);
    assert_eq!(
        hot_key(control),
        Some(HotKey::new(Some(HotKeyModifiers::CONTROL), Code::KeyK))
    );
}

#[test]
fn the_command_modifiers_hold_the_command_key_of_the_platform() {
    let command = KeyShortcut::new(Key::K, Modifiers::COMMAND);
    let platform = if cfg!(target_os = "macos") {
        HotKeyModifiers::SUPER
    } else {
        HotKeyModifiers::CONTROL
    };
    assert_eq!(
        hot_key(command),
        Some(HotKey::new(Some(platform), Code::KeyK))
    );
}

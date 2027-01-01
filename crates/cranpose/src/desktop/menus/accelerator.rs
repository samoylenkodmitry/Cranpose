//! The native accelerator of a [`KeyShortcut`]: the keys a menu item or a
//! global shortcut hands to the system.

use cranpose_ui::{Key, Modifiers};
#[cfg(target_os = "linux")]
use global_hotkey::hotkey::{Code, Modifiers as AcceleratorModifiers};
#[cfg(not(target_os = "linux"))]
use {
    super::KeyShortcut,
    muda::accelerator::{Accelerator, Code, Modifiers as AcceleratorModifiers},
};

#[cfg(not(target_os = "linux"))]
/// The native accelerator of `shortcut`, or `None` for a key a menu cannot
/// take.
pub(super) fn accelerator(shortcut: KeyShortcut) -> Option<Accelerator> {
    Some(Accelerator::new(
        accelerator_modifiers(shortcut.modifiers),
        key_code(shortcut.key)?,
    ))
}

pub(super) fn accelerator_modifiers(modifiers: Modifiers) -> AcceleratorModifiers {
    let mut native = AcceleratorModifiers::empty();
    for (held, flag) in [
        (modifiers.ctrl, AcceleratorModifiers::CONTROL),
        (modifiers.shift, AcceleratorModifiers::SHIFT),
        (modifiers.alt, AcceleratorModifiers::ALT),
        (modifiers.meta, AcceleratorModifiers::META),
    ] {
        if held {
            native |= flag;
        }
    }
    native
}

/// The native key of each key a menu shortcut can take.
const KEY_CODES: [(Key, Code); 86] = [
    (Key::A, Code::KeyA),
    (Key::B, Code::KeyB),
    (Key::C, Code::KeyC),
    (Key::D, Code::KeyD),
    (Key::E, Code::KeyE),
    (Key::F, Code::KeyF),
    (Key::G, Code::KeyG),
    (Key::H, Code::KeyH),
    (Key::I, Code::KeyI),
    (Key::J, Code::KeyJ),
    (Key::K, Code::KeyK),
    (Key::L, Code::KeyL),
    (Key::M, Code::KeyM),
    (Key::N, Code::KeyN),
    (Key::O, Code::KeyO),
    (Key::P, Code::KeyP),
    (Key::Q, Code::KeyQ),
    (Key::R, Code::KeyR),
    (Key::S, Code::KeyS),
    (Key::T, Code::KeyT),
    (Key::U, Code::KeyU),
    (Key::V, Code::KeyV),
    (Key::W, Code::KeyW),
    (Key::X, Code::KeyX),
    (Key::Y, Code::KeyY),
    (Key::Z, Code::KeyZ),
    (Key::Zero, Code::Digit0),
    (Key::One, Code::Digit1),
    (Key::Two, Code::Digit2),
    (Key::Three, Code::Digit3),
    (Key::Four, Code::Digit4),
    (Key::Five, Code::Digit5),
    (Key::Six, Code::Digit6),
    (Key::Seven, Code::Digit7),
    (Key::Eight, Code::Digit8),
    (Key::Nine, Code::Digit9),
    (Key::F1, Code::F1),
    (Key::F2, Code::F2),
    (Key::F3, Code::F3),
    (Key::F4, Code::F4),
    (Key::F5, Code::F5),
    (Key::F6, Code::F6),
    (Key::F7, Code::F7),
    (Key::F8, Code::F8),
    (Key::F9, Code::F9),
    (Key::F10, Code::F10),
    (Key::F11, Code::F11),
    (Key::F12, Code::F12),
    (Key::F13, Code::F13),
    (Key::F14, Code::F14),
    (Key::F15, Code::F15),
    (Key::F16, Code::F16),
    (Key::F17, Code::F17),
    (Key::F18, Code::F18),
    (Key::F19, Code::F19),
    (Key::F20, Code::F20),
    (Key::F21, Code::F21),
    (Key::F22, Code::F22),
    (Key::F23, Code::F23),
    (Key::F24, Code::F24),
    (Key::PrintScreen, Code::PrintScreen),
    (Key::DirectionUp, Code::ArrowUp),
    (Key::DirectionDown, Code::ArrowDown),
    (Key::DirectionLeft, Code::ArrowLeft),
    (Key::DirectionRight, Code::ArrowRight),
    (Key::MoveHome, Code::Home),
    (Key::MoveEnd, Code::End),
    (Key::PageUp, Code::PageUp),
    (Key::PageDown, Code::PageDown),
    (Key::Backspace, Code::Backspace),
    (Key::Delete, Code::Delete),
    (Key::Enter, Code::Enter),
    (Key::Tab, Code::Tab),
    (Key::Spacebar, Code::Space),
    (Key::Escape, Code::Escape),
    (Key::Minus, Code::Minus),
    (Key::Equals, Code::Equal),
    (Key::LeftBracket, Code::BracketLeft),
    (Key::RightBracket, Code::BracketRight),
    (Key::Backslash, Code::Backslash),
    (Key::Semicolon, Code::Semicolon),
    (Key::Apostrophe, Code::Quote),
    (Key::Comma, Code::Comma),
    (Key::Period, Code::Period),
    (Key::Slash, Code::Slash),
    (Key::Grave, Code::Backquote),
];

pub(super) fn key_code(key: Key) -> Option<Code> {
    KEY_CODES
        .iter()
        .find(|(known, _)| *known == key)
        .map(|(_, code)| *code)
}

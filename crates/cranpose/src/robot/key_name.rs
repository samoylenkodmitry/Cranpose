// The keys of a robot by their names.

use cranpose_app_shell::{Key, KeyEvent, KeyEventType, Modifiers};

// The keys that `Robot::send_key` names and that are not a lowercase letter,
// with the text of each.
const NAMED_KEYS: [(&str, Key, &str); 12] = [
    ("Up", Key::DirectionUp, ""),
    ("Down", Key::DirectionDown, ""),
    ("Left", Key::DirectionLeft, ""),
    ("Right", Key::DirectionRight, ""),
    ("Home", Key::MoveHome, ""),
    ("End", Key::MoveEnd, ""),
    ("Return", Key::Enter, "\n"),
    ("BackSpace", Key::Backspace, ""),
    ("Delete", Key::Delete, ""),
    ("Tab", Key::Tab, "\t"),
    ("Escape", Key::Escape, ""),
    ("space", Key::Spacebar, " "),
];

const LETTERS: [Key; 26] = [
    Key::A,
    Key::B,
    Key::C,
    Key::D,
    Key::E,
    Key::F,
    Key::G,
    Key::H,
    Key::I,
    Key::J,
    Key::K,
    Key::L,
    Key::M,
    Key::N,
    Key::O,
    Key::P,
    Key::Q,
    Key::R,
    Key::S,
    Key::T,
    Key::U,
    Key::V,
    Key::W,
    Key::X,
    Key::Y,
    Key::Z,
];

const DIGITS: [Key; 10] = [
    Key::Zero,
    Key::One,
    Key::Two,
    Key::Three,
    Key::Four,
    Key::Five,
    Key::Six,
    Key::Seven,
    Key::Eight,
    Key::Nine,
];

const FUNCTION_KEYS: [Key; 24] = [
    Key::F1,
    Key::F2,
    Key::F3,
    Key::F4,
    Key::F5,
    Key::F6,
    Key::F7,
    Key::F8,
    Key::F9,
    Key::F10,
    Key::F11,
    Key::F12,
    Key::F13,
    Key::F14,
    Key::F15,
    Key::F16,
    Key::F17,
    Key::F18,
    Key::F19,
    Key::F20,
    Key::F21,
    Key::F22,
    Key::F23,
    Key::F24,
];

fn function_key(name: &str) -> Option<Key> {
    let number: usize = name.strip_prefix('F')?.parse().ok()?;
    FUNCTION_KEYS.get(number.checked_sub(1)?).copied()
}

pub(crate) fn named_key_event(
    key: &str,
    modifiers: Modifiers,
    event_type: KeyEventType,
) -> KeyEvent {
    let (code, text) = key_and_text(key);
    KeyEvent::new(code, text, modifiers, event_type)
}

fn key_and_text(key: &str) -> (Key, String) {
    if let Some((_, code, text)) = NAMED_KEYS.iter().find(|(name, ..)| *name == key) {
        return (*code, (*text).to_owned());
    }
    if let Some(key) = function_key(key) {
        return (key, String::new());
    }
    let mut chars = key.chars();
    match (chars.next(), chars.next()) {
        (Some(letter), None) if letter.is_ascii_lowercase() => {
            (key_of_char(letter), key.to_owned())
        }
        _ => (Key::Unknown, String::new()),
    }
}

pub(crate) fn key_of_char(ch: char) -> Key {
    let ch = ch.to_ascii_lowercase();
    match ch {
        'a'..='z' => LETTERS[ch as usize - 'a' as usize],
        '0'..='9' => DIGITS[ch as usize - '0' as usize],
        ' ' => Key::Spacebar,
        _ => Key::Unknown,
    }
}

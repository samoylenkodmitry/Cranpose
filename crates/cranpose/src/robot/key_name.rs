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

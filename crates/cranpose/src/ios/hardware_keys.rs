// The keys of a keyboard attached to the device. UIKit gives a press to the
// first responder, which passes on what it has no use for to the view that
// holds it. While a text field has the focus, the key input view comes first,
// and its text input takes the presses that nothing on their way keeps. At
// every other time this view is the first responder itself.

#![expect(unsafe_code, reason = "Objective-C messages to UIKit")]

use cranpose_ui::{Key, KeyEvent, KeyEventType, Modifiers};
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send, rc::Retained};
use objc2_foundation::{NSObjectProtocol, NSSet};
use objc2_ui_kit::{UIKey, UIKeyModifierFlags, UIPress, UIPressesEvent, UIView, UIWindow};

use super::keyboard::{ImeOp, queue_op};
use crate::numbered_keys::{DIGITS, FUNCTION_KEYS, LETTERS};

define_class!(
    #[unsafe(super(UIView))]
    #[thread_kind = MainThreadOnly]
    #[name = "CranposeHardwareKeysView"]
    pub(super) struct HardwareKeysView;

    unsafe impl NSObjectProtocol for HardwareKeysView {}

    impl HardwareKeysView {
        #[unsafe(method(canBecomeFirstResponder))]
        fn can_become_first_responder(&self) -> bool {
            true
        }

        #[unsafe(method(pressesBegan:withEvent:))]
        fn presses_began(&self, presses: &NSSet<UIPress>, event: Option<&UIPressesEvent>) {
            if !self.take(presses, KeyEventType::KeyDown) {
                let _: () = unsafe { msg_send![super(self), pressesBegan: presses, withEvent: event] };
            }
        }

        #[unsafe(method(pressesEnded:withEvent:))]
        fn presses_ended(&self, presses: &NSSet<UIPress>, event: Option<&UIPressesEvent>) {
            if !self.take(presses, KeyEventType::KeyUp) {
                let _: () = unsafe { msg_send![super(self), pressesEnded: presses, withEvent: event] };
            }
        }

        #[unsafe(method(pressesCancelled:withEvent:))]
        fn presses_cancelled(&self, presses: &NSSet<UIPress>, event: Option<&UIPressesEvent>) {
            if !self.take(presses, KeyEventType::KeyUp) {
                let _: () = unsafe { msg_send![super(self), pressesCancelled: presses, withEvent: event] };
            }
        }
    }
);

impl HardwareKeysView {
    // The view that hears the presses which `text_input` leaves.
    pub(super) fn holding(text_input: &UIView, mtm: MainThreadMarker) -> Retained<Self> {
        let view: Retained<Self> =
            unsafe { msg_send![super(Self::alloc(mtm).set_ivars(())), init] };
        view.setUserInteractionEnabled(false);
        view.addSubview(text_input);
        view
    }

    // Sends the keys of `presses` to the app and tells whether all of them
    // went there.
    fn take(&self, presses: &NSSet<UIPress>, kind: KeyEventType) -> bool {
        let over_text = !self.isFirstResponder();
        let mut all = true;
        for press in presses {
            let event = press
                .key(self.mtm())
                .filter(|key| !over_text || is_silent(key))
                .and_then(|key| key_event(&key, kind));
            match event {
                Some(event) => queue_op(ImeOp::Key(event)),
                None => all = false,
            }
        }
        all
    }
}

// Puts the key views into `window`, which hears the keys from then on.
pub(super) fn listen_in(window: &UIWindow) {
    let Some(text_input) =
        crate::thread_state::with(|state| state.ios.key_input_view.borrow().clone())
    else {
        return;
    };
    let Some(view) = text_input.superview() else {
        return;
    };
    if view.window().is_none()
        && let Some(root) = window.rootViewController().and_then(|root| root.view())
    {
        root.addSubview(&view);
    }
    if !text_input.isFirstResponder() {
        view.becomeFirstResponder();
    }
}

fn modifiers(flags: UIKeyModifierFlags) -> Modifiers {
    Modifiers {
        shift: flags.contains(UIKeyModifierFlags::Shift),
        ctrl: flags.contains(UIKeyModifierFlags::Control),
        alt: flags.contains(UIKeyModifierFlags::Alternate),
        meta: flags.contains(UIKeyModifierFlags::Command),
    }
}

fn key_event(key: &UIKey, kind: KeyEventType) -> Option<KeyEvent> {
    let named = named_key(key);
    let text = match kind {
        KeyEventType::KeyDown => written(key),
        KeyEventType::KeyUp => String::new(),
    };
    let modifiers = modifiers(key.modifierFlags());
    (named != Key::Unknown || !text.is_empty()).then(|| KeyEvent::new(named, text, modifiers, kind))
}

// UIKit names the characters of a key that writes nothing "UIKeyInputEscape"
// and the like.
fn written(key: &UIKey) -> String {
    let characters = key.characters().to_string();
    if characters.starts_with("UIKeyInput") || characters.contains(char::is_control) {
        String::new()
    } else {
        characters
    }
}

// Whether the text input of UIKit has no use for `key`: it writes nothing and
// moves no caret.
fn is_silent(key: &UIKey) -> bool {
    match key.keyCode().0 {
        // Escape, Tab, F1 to F12, Page Up, Page Down, F13 to F24.
        0x29 | 0x2B | 0x3A..=0x45 | 0x4B | 0x4E | 0x68..=0x73 => true,
        // Backspace, the arrows and the modifier keys themselves.
        0x2A | 0x4F..=0x52 | 0xE0..=0xE7 => false,
        _ => key.modifierFlags().contains(UIKeyModifierFlags::Command),
    }
}

// The key by its place on the keyboard page of the HID usage tables.
fn named_key(key: &UIKey) -> Key {
    let code = key.keyCode().0.cast_unsigned();
    match code {
        0x04..=0x1D => LETTERS[code - 0x04],
        0x1E..=0x27 => DIGITS[(code - 0x1D) % DIGITS.len()],
        0x28..=0x38 => WRITING_KEYS[code - 0x28],
        0x3A..=0x45 => FUNCTION_KEYS[code - 0x3A],
        0x46 => Key::PrintScreen,
        0x4A..=0x52 => MOVING_KEYS[code - 0x4A],
        0x58 => Key::NumPadEnter,
        0x68..=0x73 => FUNCTION_KEYS[code - 0x68 + 12],
        0xE0..=0xE7 => MODIFIER_KEYS[code - 0xE0],
        _ => Key::Unknown,
    }
}

const WRITING_KEYS: [Key; 17] = [
    Key::Enter,
    Key::Escape,
    Key::Backspace,
    Key::Tab,
    Key::Spacebar,
    Key::Minus,
    Key::Equals,
    Key::LeftBracket,
    Key::RightBracket,
    Key::Backslash,
    // The hash key beside Enter on keyboards outside the United States.
    Key::Backslash,
    Key::Semicolon,
    Key::Apostrophe,
    Key::Grave,
    Key::Comma,
    Key::Period,
    Key::Slash,
];

const MOVING_KEYS: [Key; 9] = [
    Key::MoveHome,
    Key::PageUp,
    Key::Delete,
    Key::MoveEnd,
    Key::PageDown,
    Key::DirectionRight,
    Key::DirectionLeft,
    Key::DirectionDown,
    Key::DirectionUp,
];

const MODIFIER_KEYS: [Key; 8] = [
    Key::CtrlLeft,
    Key::ShiftLeft,
    Key::AltLeft,
    Key::MetaLeft,
    Key::CtrlRight,
    Key::ShiftRight,
    Key::AltRight,
    Key::MetaRight,
];

//! Safe UIKit text-proxy helpers and backing-scale policy for the iOS keyboard
//! extension.

use cranpose_ui::{ImeAction, KeyboardCapitalization, KeyboardType};
use objc2::runtime::ProtocolObject;
use objc2_ui_kit::{
    UIKeyInput, UIKeyboardType, UIReturnKeyType, UITextAutocapitalizationType, UITextDocumentProxy,
    UITextInputTraits,
};

pub(super) fn ios_keyboard_type(keyboard_type: KeyboardType) -> UIKeyboardType {
    match keyboard_type {
        KeyboardType::Text => UIKeyboardType::Default,
        KeyboardType::Ascii | KeyboardType::Password => UIKeyboardType::ASCIICapable,
        KeyboardType::Number | KeyboardType::NumberPassword => UIKeyboardType::NumberPad,
        KeyboardType::Phone => UIKeyboardType::PhonePad,
        KeyboardType::Uri => UIKeyboardType::URL,
        KeyboardType::Email => UIKeyboardType::EmailAddress,
        KeyboardType::Decimal => UIKeyboardType::DecimalPad,
    }
}

// iOS has no return key for Previous, so it shows the default one.
pub(super) fn ios_return_key(action: ImeAction) -> UIReturnKeyType {
    match action {
        ImeAction::Go => UIReturnKeyType::Go,
        ImeAction::Search => UIReturnKeyType::Search,
        ImeAction::Send => UIReturnKeyType::Send,
        ImeAction::Next => UIReturnKeyType::Next,
        ImeAction::Done => UIReturnKeyType::Done,
        ImeAction::Default | ImeAction::None | ImeAction::Previous => UIReturnKeyType::Default,
    }
}

pub(super) fn ios_capitalization(
    capitalization: KeyboardCapitalization,
) -> UITextAutocapitalizationType {
    match capitalization {
        KeyboardCapitalization::None => UITextAutocapitalizationType::None,
        KeyboardCapitalization::Characters => UITextAutocapitalizationType::AllCharacters,
        KeyboardCapitalization::Words => UITextAutocapitalizationType::Words,
        KeyboardCapitalization::Sentences => UITextAutocapitalizationType::Sentences,
    }
}

// Cap 3x iOS keyboard surfaces to 2x Retina (~307 PPI) above 1.25M px (Tall)
// so swapchain + backdrop + key caches stay well under heavy-host Jetsam.
const MAX_3X_PIXELS: f64 = 1_250_000.0;

pub(super) fn effective_backing_scale(width_pt: f64, height_pt: f64, native_scale: f64) -> f64 {
    if native_scale > 2.0 && width_pt * height_pt * native_scale * native_scale > MAX_3X_PIXELS {
        2.0
    } else {
        native_scale
    }
}

pub(super) struct ProxyCursor<'a>(pub(super) &'a ProtocolObject<dyn UITextDocumentProxy>);

impl crate::cursor_move::TextProxyCursor for ProxyCursor<'_> {
    fn before(&self) -> String {
        self.0
            .documentContextBeforeInput()
            .map_or_default(|s| s.to_string())
    }

    fn after(&self) -> String {
        self.0
            .documentContextAfterInput()
            .map_or_default(|s| s.to_string())
    }

    fn selection(&self) -> crate::cursor_move::CursorSelection {
        if self.0.selectedText().is_some_and(|s| !s.is_empty()) {
            crate::cursor_move::CursorSelection::Range
        } else {
            crate::cursor_move::CursorSelection::Caret
        }
    }

    fn adjust(&self, offset_utf16: isize) {
        if offset_utf16 != 0 {
            self.0.adjustTextPositionByCharacterOffset(offset_utf16);
        }
    }
}

pub(super) fn field_line_mode(
    proxy: &ProtocolObject<dyn UITextDocumentProxy>,
) -> crate::cursor_move::FieldLineMode {
    // UIKeyboardType: URL(3), NumberPad(4), PhonePad(5), NamePhonePad(6),
    // EmailAddress(7), DecimalPad(8), WebSearch(10).
    match proxy.keyboardType().0 {
        3..=8 | 10 => crate::cursor_move::FieldLineMode::SingleLineHint,
        _ => crate::cursor_move::FieldLineMode::Multiline,
    }
}

// The proxy deletes one character before the cursor at a time; the characters
// after it are deleted from past their end.
pub(super) fn delete_surrounding_proxy(
    proxy: &ProtocolObject<dyn UITextDocumentProxy>,
    before: usize,
    after: usize,
) {
    if after > 0 {
        let after_text = proxy
            .documentContextAfterInput()
            .map_or_default(|s| s.to_string());
        let delta = crate::cursor_move::clamp_cursor_offset_utf16(
            "",
            &after_text,
            crate::cursor_move::CursorSelection::Caret,
            i32::try_from(after).unwrap_or(i32::MAX),
        );
        if delta > 0 {
            proxy.adjustTextPositionByCharacterOffset(delta);
        }
    }
    for _ in 0..before + after {
        proxy.deleteBackward();
    }
}

pub(super) fn adjust_proxy_cursor(
    proxy: &ProtocolObject<dyn UITextDocumentProxy>,
    compute: impl FnOnce(&str, &str, crate::cursor_move::CursorSelection) -> isize,
) {
    let before = proxy
        .documentContextBeforeInput()
        .map_or_default(|s| s.to_string());
    let after = proxy
        .documentContextAfterInput()
        .map_or_default(|s| s.to_string());
    let selection = if proxy.selectedText().is_some_and(|s| !s.is_empty()) {
        crate::cursor_move::CursorSelection::Range
    } else {
        crate::cursor_move::CursorSelection::Caret
    };
    let delta = compute(&before, &after, selection);
    if delta != 0 {
        proxy.adjustTextPositionByCharacterOffset(delta);
    }
}

pub(super) fn dispatch_special_key(
    key: crate::input_method::SpecialKey,
    modifiers: crate::input_method::KeyModifiers,
) {
    use super::input_method::{
        adjust_cursor, commit_text, delete_surrounding_text, move_cursor, move_cursor_lines,
        reset_cursor_navigation,
    };
    use crate::input_method::SpecialKey;
    match key {
        SpecialKey::Escape => commit_text("\x1b"),
        SpecialKey::Tab => commit_text(if modifiers.shift { "\x1b[Z" } else { "\t" }),
        SpecialKey::ForwardDelete => delete_surrounding_text(0, 1),
        SpecialKey::ArrowLeft => move_cursor(-1),
        SpecialKey::ArrowRight => move_cursor(1),
        SpecialKey::ArrowUp => move_cursor_lines(-1),
        SpecialKey::ArrowDown => move_cursor_lines(1),
        SpecialKey::Home => {
            reset_cursor_navigation();
            adjust_cursor(|before, _, _| crate::cursor_move::line_home_offset_utf16(before));
        }
        SpecialKey::End => {
            reset_cursor_navigation();
            adjust_cursor(|_, after, _| crate::cursor_move::line_end_offset_utf16(after));
        }
        SpecialKey::PageUp => move_cursor_lines(-8),
        SpecialKey::PageDown => move_cursor_lines(8),
        other => {
            if let Some(seq) = crate::cursor_move::special_key_sequence(other, modifiers) {
                commit_text(&seq);
            }
        }
    }
}

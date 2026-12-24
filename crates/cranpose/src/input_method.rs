//! The application as the system keyboard.
//!
//! [`AppLauncher::with_input_method`](crate::AppLauncher::with_input_method)
//! names the board. On Android it runs in an input method service (the
//! `input-method` service of the Gradle plugin) and draws into the service's
//! surface on the GPU. On iOS a keyboard extension's main function calls
//! [`AppLauncher::run_keyboard_extension`](crate::AppLauncher), and the
//! extension's `NSExtensionPrincipalClass` is `CranposeInputViewController`.
//! Set `CADisableMinimumFrameDurationOnPhone` to `true` in the extension plist
//! so ProMotion phones allow rates above 60 Hz.
//! The board reads [`local_input_connection`] to type into the focused text
//! field and to learn what that field asks for.
//!
//! The board plays haptic feedback through
//! [`local_haptics`](cranpose_services::local_haptics). On Android it plays
//! on the keyboard's own view. The view needs no `VIBRATE` permission and
//! follows the system's touch feedback setting. It plays a vibration, a
//! pattern or an effect as the closest
//! [`HapticFeedback`](cranpose_services::HapticFeedback). On iOS
//! the keyboard extension plays it only with Full Access: the extension's
//! `Info.plist` sets `RequestsOpenAccess`, and the person allows Full Access
//! in Settings. Without Full Access the calls play nothing.

use cranpose_core::{CompositionLocal, compositionLocalOf};
use cranpose_ui::{ImeAction, KeyboardCapitalization, KeyboardType, Size};

/// The board of the system keyboard.
#[derive(Clone, Copy, Debug)]
pub struct InputMethod {
    /// The root composable of the keyboard.
    pub content: fn(),
    /// The keyboard's height in logical pixels on a screen of the given
    /// logical size.
    pub height: fn(Size) -> f32,
    // The Android service of the keyboard. It comes with the board, so an
    // application without one does not carry it.
    #[cfg(all(feature = "android", feature = "renderer-wgpu", target_os = "android"))]
    pub(crate) serve: fn(
        &'static crate::android::jni::AndroidContext,
        crate::AppSettings,
        crate::android::process::ServiceStart,
    ),
}

impl InputMethod {
    /// A keyboard that draws `content` at `height` logical pixels for a screen
    /// of the given logical size.
    pub fn new(content: fn(), height: fn(Size) -> f32) -> Self {
        Self {
            content,
            height,
            #[cfg(all(feature = "android", feature = "renderer-wgpu", target_os = "android"))]
            serve: crate::android::input_method::serve,
        }
    }
}

/// The text field that has the keyboard, as the platform describes it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EditorInfo {
    /// What the field takes: text, digits, a phone number and so on.
    pub keyboard_type: KeyboardType,
    /// What the field's action key does.
    pub ime_action: ImeAction,
    /// Whether the field holds one line, so its action key does not start a
    /// new line.
    pub single_line: bool,
    /// Which letters the field wants as capitals.
    pub capitalization: KeyboardCapitalization,
    /// Whether the field wants a capital letter next, as at the start of a
    /// sentence.
    pub capitalize_next: bool,
    /// Whether the board shows its own key for the next keyboard. It is
    /// false where the system draws that key itself, as below the board on
    /// an iPhone without a home button.
    pub next_keyboard_key: bool,
}

/// A field's turn with the keyboard. It takes a new value each time a field
/// takes the keyboard, the same field again included, so a board resets its
/// shift and its page for the field.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct InputSession(u32);

impl InputSession {
    #[cfg(all(
        feature = "renderer-wgpu",
        any(
            all(feature = "android", target_os = "android"),
            all(feature = "ios", target_os = "ios")
        )
    ))]
    pub(crate) fn next(self) -> Self {
        Self(self.0.wrapping_add(1))
    }
}

/// Hardware or terminal navigation key an input method can dispatch.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(i32)]
pub enum SpecialKey {
    /// Escape key (`Esc` / `0x1b`).
    Escape = 0,
    /// Horizontal tab (`Tab` / `\t`).
    Tab = 1,
    /// Forward delete (`Del`).
    ForwardDelete = 2,
    /// Up arrow.
    ArrowUp = 3,
    /// Down arrow.
    ArrowDown = 4,
    /// Left arrow.
    ArrowLeft = 5,
    /// Right arrow.
    ArrowRight = 6,
    /// Jump to start of line (`Home`).
    Home = 7,
    /// Jump to end of line (`End`).
    End = 8,
    /// Scroll or jump one page up (`PgUp`).
    PageUp = 9,
    /// Scroll or jump one page down (`PgDn`).
    PageDown = 10,
    /// Function key `F1`.
    F1 = 11,
    /// Function key `F2`.
    F2 = 12,
    /// Function key `F3`.
    F3 = 13,
    /// Function key `F4`.
    F4 = 14,
    /// Function key `F5`.
    F5 = 15,
    /// Function key `F6`.
    F6 = 16,
    /// Function key `F7`.
    F7 = 17,
    /// Function key `F8`.
    F8 = 18,
    /// Function key `F9`.
    F9 = 19,
    /// Function key `F10`.
    F10 = 20,
    /// Function key `F11`.
    F11 = 21,
    /// Function key `F12`.
    F12 = 22,
    /// Insert key (`Ins`).
    Insert = 23,
}

/// Modifier keys combined with [`InputConnection::send_special_key`] or
/// [`InputConnection::send_modified_char`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct KeyModifiers {
    /// Control modifier (`Ctrl`).
    pub ctrl: bool,
    /// Alternate modifier (`Alt`).
    pub alt: bool,
    /// Shift modifier (`Shift`).
    pub shift: bool,
    /// Meta / Super / Windows / Command modifier (`Win`).
    pub meta: bool,
}

impl KeyModifiers {
    /// Returns true when no modifier is held.
    pub fn is_empty(self) -> bool {
        !self.ctrl && !self.alt && !self.shift && !self.meta
    }

    #[cfg(all(feature = "android", feature = "renderer-wgpu", target_os = "android"))]
    pub(crate) fn bits(self) -> i32 {
        i32::from(self.ctrl)
            | (i32::from(self.alt) << 1)
            | (i32::from(self.shift) << 2)
            | (i32::from(self.meta) << 3)
    }
}

/// The keyboard's connection to the focused text field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InputConnection {
    editor: EditorInfo,
    session: InputSession,
}

impl InputConnection {
    #[cfg(all(
        feature = "renderer-wgpu",
        any(
            all(feature = "android", target_os = "android"),
            all(feature = "ios", target_os = "ios")
        )
    ))]
    pub(crate) fn new(editor: EditorInfo, session: InputSession) -> Self {
        Self { editor, session }
    }

    /// What the focused field asks for.
    pub fn editor(self) -> EditorInfo {
        self.editor
    }

    /// The focused field's turn with the keyboard.
    pub fn session(self) -> InputSession {
        self.session
    }

    /// Inserts `text` at the cursor, in place of the selection.
    pub fn commit_text(self, text: &str) {
        platform::commit_text(text);
    }

    /// Deletes the selection, or the character before the cursor.
    pub fn delete_backward(self) {
        platform::delete_backward();
    }

    /// Runs the field's action, such as search or send, or starts a new line
    /// in a field of several lines or with no action.
    pub fn perform_ime_action(self) {
        platform::perform_ime_action();
    }

    /// Hands over to the next keyboard the person enabled.
    pub fn switch_to_next_keyboard(self) {
        platform::switch_to_next_keyboard();
    }

    /// The text before the cursor, its last `max` characters at most, or
    /// `None` when the field shows the keyboard none.
    pub fn text_before_cursor(self, max: usize) -> Option<String> {
        platform::text_before_cursor(max)
    }

    /// The text after the cursor, its first `max` characters at most, or
    /// `None` when the field shows the keyboard none.
    pub fn text_after_cursor(self, max: usize) -> Option<String> {
        platform::text_after_cursor(max)
    }

    /// The currently selected text in the focused field, or `None` when the
    /// selection is empty or unavailable.
    pub fn selected_text(self) -> Option<String> {
        platform::selected_text()
    }

    /// Deletes `before` characters before the cursor and `after` characters
    /// after it.
    pub fn delete_surrounding_text(self, before: usize, after: usize) {
        platform::delete_surrounding_text(before, after);
    }

    /// Moves the cursor by `offset` characters: back when negative.
    pub fn move_cursor(self, offset: i32) {
        platform::move_cursor(offset);
    }

    /// Moves the cursor by `lines` lines: up when negative, down when positive.
    pub fn move_cursor_lines(self, lines: i32) {
        platform::move_cursor_lines(lines);
    }

    /// Extends or shrinks the active text selection horizontally by `offset`
    /// characters while keeping the selection anchor fixed.
    pub fn extend_selection(self, offset: i32) {
        platform::extend_selection(offset);
    }

    /// Extends or shrinks the active text selection vertically by `lines`
    /// lines while keeping the selection anchor fixed.
    pub fn extend_selection_lines(self, lines: i32) {
        platform::extend_selection_lines(lines);
    }

    /// Selects all text in the focused field when supported by the host.
    pub fn select_all(self) {
        platform::select_all();
    }

    /// Dispatches a hardware or terminal special key (such as Escape, Tab,
    /// arrows, Home, End, PageUp, PageDown, or ForwardDelete) with `modifiers`.
    pub fn send_special_key(self, key: SpecialKey, modifiers: KeyModifiers) {
        platform::send_special_key(key, modifiers);
    }

    /// Dispatches a character key combined with `modifiers` (such as Ctrl+C or
    /// Alt+F) to terminal apps and text fields.
    pub fn send_modified_char(self, ch: char, modifiers: KeyModifiers) {
        platform::send_modified_char(ch, modifiers);
    }

    /// Hides the keyboard, as Compose's `SoftwareKeyboardController.hide`.
    pub fn hide(self) {
        platform::hide();
    }

    /// Asks the platform host to re-query [`InputMethod::height`] and resize
    /// the keyboard surface immediately (for example after changing keyboard
    /// height or toggling a top number row).
    pub fn request_height_update(self) {
        platform::request_height_update();
    }

    /// Opens `url` (such as a companion-app deep link like
    /// `cranboard://dictate`) from inside the keyboard extension or IME
    /// service. Returns `true` when the handoff was dispatched.
    pub fn open_url(self, url: &str) -> bool {
        platform::open_url(url)
    }
}

/// The keyboard's connection while the composition runs as the system
/// keyboard, and `None` in an ordinary window.
pub fn local_input_connection() -> CompositionLocal<Option<InputConnection>> {
    crate::thread_state::with(|state| {
        state
            .input_connection_local
            .get_or_init(|| compositionLocalOf(|| None))
            .clone()
    })
}

// Provides `connection` to `content`.
#[cfg(all(
    feature = "renderer-wgpu",
    any(
        all(feature = "android", target_os = "android"),
        all(feature = "ios", target_os = "ios")
    )
))]
pub(crate) fn provide(connection: InputConnection, content: impl FnOnce()) {
    cranpose_core::CompositionLocalProvider(
        [local_input_connection().provides(Some(connection))],
        content,
    );
}

#[cfg(all(feature = "android", feature = "renderer-wgpu", target_os = "android"))]
mod platform {
    pub(super) use crate::android::input_method::{
        commit_text, delete_backward, delete_surrounding_text, extend_selection,
        extend_selection_lines, hide, move_cursor, move_cursor_lines, open_url, perform_ime_action,
        request_height_update, select_all, selected_text, send_modified_char, send_special_key,
        switch_to_next_keyboard, text_after_cursor, text_before_cursor,
    };
}

#[cfg(all(feature = "ios", feature = "renderer-wgpu", target_os = "ios"))]
mod platform {
    pub(super) use crate::ios::input_method::{
        commit_text, delete_backward, delete_surrounding_text, extend_selection,
        extend_selection_lines, hide, move_cursor, move_cursor_lines, open_url, perform_ime_action,
        request_height_update, select_all, selected_text, send_modified_char, send_special_key,
        switch_to_next_keyboard, text_after_cursor, text_before_cursor,
    };
}

#[cfg(not(all(
    feature = "renderer-wgpu",
    any(
        all(feature = "android", target_os = "android"),
        all(feature = "ios", target_os = "ios")
    )
)))]
mod platform {
    use super::{KeyModifiers, SpecialKey};

    // A composition that is not a system keyboard has no connection to
    // reach these, so they have nothing to do.
    pub(super) fn commit_text(_text: &str) {}
    pub(super) fn delete_backward() {}
    pub(super) fn perform_ime_action() {}
    pub(super) fn switch_to_next_keyboard() {}
    pub(super) fn text_before_cursor(_max: usize) -> Option<String> {
        None
    }
    pub(super) fn text_after_cursor(_max: usize) -> Option<String> {
        None
    }
    pub(super) fn selected_text() -> Option<String> {
        None
    }
    pub(super) fn delete_surrounding_text(_before: usize, _after: usize) {}
    pub(super) fn move_cursor(_offset: i32) {}
    pub(super) fn move_cursor_lines(_lines: i32) {}
    pub(super) fn extend_selection(_offset: i32) {}
    pub(super) fn extend_selection_lines(_lines: i32) {}
    pub(super) fn select_all() {}
    pub(super) fn send_special_key(_key: SpecialKey, _modifiers: KeyModifiers) {}
    pub(super) fn send_modified_char(_ch: char, _modifiers: KeyModifiers) {}
    pub(super) fn hide() {}
    pub(super) fn request_height_update() {}
    pub(super) fn open_url(_url: &str) -> bool {
        false
    }
}

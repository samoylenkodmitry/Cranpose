//! Platform clipboard session: an OS clipboard read/write bridge for in-tree UI.
//!
//! The text selection contextual menu (Copy / Cut / Paste) lives in the widget
//! tree (`cranpose-ui`), which cannot reach the OS clipboard directly — that
//! machinery lives one layer up in `cranpose-app-shell` / platform glue
//! (`arboard` on desktop, DOM clipboard on web). Platforms install a
//! [`PlatformClipboard`] so the menu can copy/paste through the system
//! clipboard; when none is installed an in-process fallback keeps copy/paste
//! working within the app (and in headless tests).
//!
//! The session is stored per [`AppContext`](crate::render_state::AppContext),
//! like the text-input and focus sessions, so multiple app instances in one
//! process do not share a clipboard.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

/// A platform-provided OS clipboard. Installed by the platform runtime so that
/// in-tree UI (the selection menu) can read/write the system clipboard.
pub trait PlatformClipboard {
    /// Writes `text` to the OS clipboard.
    fn write_text(&self, text: &str);
    /// Reads the OS clipboard's text, or `None` when empty/unavailable.
    ///
    /// A platform whose clipboard cannot be read synchronously answers `None`
    /// here and takes the paste through [`request_paste`](Self::request_paste)
    /// instead.
    fn read_text(&self) -> Option<String>;

    /// Whether this platform can complete a paste it cannot answer
    /// synchronously, so a Paste action stays offered even though
    /// [`read_text`](Self::read_text) has nothing to show.
    fn can_request_paste(&self) -> bool {
        false
    }

    /// Asks the platform to paste the clipboard into whatever holds focus, for
    /// platforms that cannot answer [`read_text`](Self::read_text).
    ///
    /// Returns `true` when the platform has taken the request — the text lands
    /// in the focused field through the platform's own paste path, possibly
    /// after this returns. `false` means the caller should paste
    /// [`read_text`](Self::read_text) itself, which is what every clipboard
    /// with a synchronous read does.
    ///
    /// This exists because the browser's clipboard is a promise: reading it is
    /// asynchronous and permissioned, so `Some(text)` is not something a web
    /// bridge can produce on the call stack of the tap that asked for it.
    fn request_paste(&self) -> bool {
        false
    }
}

/// The moment at which a paste is offered to the app's paste observers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PasteTurn {
    /// Before the focused text field gets the text: the observers take a
    /// paste that brings files.
    BeforeField,
    /// After no text field took the text: the observers take what is left.
    AfterField,
}

/// Offers the clipboard to the app's paste observers. Answers whether they
/// took it.
pub type OfferPaste = fn(PasteTurn) -> bool;

pub(crate) struct ClipboardSessionState {
    platform: RefCell<Option<Rc<dyn PlatformClipboard>>>,
    fallback: RefCell<Option<String>>,
    offer_paste: Cell<Option<OfferPaste>>,
}

impl ClipboardSessionState {
    pub(crate) fn new() -> Self {
        Self {
            platform: RefCell::new(None),
            fallback: RefCell::new(None),
            offer_paste: Cell::new(None),
        }
    }

    fn set_platform(&self, clipboard: Option<Rc<dyn PlatformClipboard>>) {
        *self.platform.borrow_mut() = clipboard;
    }

    fn write(&self, text: &str) {
        *self.fallback.borrow_mut() = Some(text.to_string());
        if let Some(platform) = self.platform.borrow().clone() {
            platform.write_text(text);
        }
    }

    fn read(&self) -> Option<String> {
        if let Some(platform) = self.platform.borrow().clone()
            && let Some(text) = platform.read_text()
        {
            return Some(text);
        }
        self.fallback.borrow().clone()
    }

    fn has_platform(&self) -> bool {
        self.platform.borrow().is_some()
    }

    fn can_request_paste(&self) -> bool {
        self.platform
            .borrow()
            .as_ref()
            .is_some_and(|platform| platform.can_request_paste())
    }

    fn request_paste(&self) -> bool {
        self.platform
            .borrow()
            .clone()
            .is_some_and(|platform| platform.request_paste())
    }
}

/// Installs the platform OS clipboard for the current app context, replacing any
/// previously installed one. Platform runtimes call this; on desktop
/// `AppShell::use_system_clipboard` does.
pub fn set_platform_clipboard(clipboard: Rc<dyn PlatformClipboard>) {
    crate::render_state::with_clipboard_session(|state| state.set_platform(Some(clipboard)));
}

/// Removes the installed platform clipboard, falling back to the in-process one.
pub fn clear_platform_clipboard() {
    crate::render_state::with_clipboard_session(|state| state.set_platform(None));
}

/// Offers each paste of the current app context to the app's paste observers
/// through `offer` from now on. Platform runtimes call this.
pub fn set_offer_paste(offer: OfferPaste) {
    crate::render_state::with_clipboard_session(|state| state.offer_paste.set(Some(offer)));
}

/// Writes `text` to the clipboard (OS clipboard when a platform is installed,
/// otherwise the in-process fallback).
pub fn clipboard_write_text(text: &str) {
    crate::render_state::with_clipboard_session(|state| state.write(text));
}

/// Reads the clipboard's text, or `None` when empty/unavailable.
pub fn clipboard_read_text() -> Option<String> {
    crate::render_state::with_clipboard_session(ClipboardSessionState::read)
}

/// Whether a real OS clipboard is installed for the current app context (as
/// opposed to the in-process fallback used in headless tests or on platforms
/// with no clipboard backend registered).
pub fn has_platform_clipboard() -> bool {
    crate::render_state::with_clipboard_session(ClipboardSessionState::has_platform)
}

/// Whether a Paste action should be offered.
///
/// True when the clipboard has readable text, and also when the platform can
/// only answer a paste asynchronously (the browser): a clipboard nobody can
/// read on the spot is not the same as an empty one, and hiding Paste there
/// would be wrong every time the user actually has something to paste.
pub fn clipboard_can_paste() -> bool {
    crate::render_state::with_clipboard_session(|state| {
        state.read().is_some() || state.can_request_paste()
    })
}

/// Pastes the clipboard into the focused text field — the in-tree Paste action.
///
/// Every native clipboard reads synchronously and the paste lands before this
/// returns. The browser's does not: there the platform takes the request and
/// completes it through its own paste path once the clipboard promise resolves,
/// which is why this is a command rather than a read.
pub fn clipboard_paste_into_focus() {
    if crate::render_state::with_clipboard_session(ClipboardSessionState::request_paste) {
        return;
    }
    clipboard_paste(crate::text_field_focus::dispatch_paste);
}

/// Pastes the clipboard, as the paste shortcut does. Files go to the app's
/// paste observers, text goes to `field`, and the observers get what `field`
/// answers `false` to. Returns whether anything took the paste.
pub fn clipboard_paste(field: impl FnOnce(&str) -> bool) -> bool {
    let offer = crate::render_state::with_clipboard_session(|state| state.offer_paste.get());
    let offered = |turn| offer.is_some_and(|offer| offer(turn));
    offered(PasteTurn::BeforeField)
        || clipboard_read_text().is_some_and(|text| field(&text))
        || offered(PasteTurn::AfterField)
}

/// A Compose-style handle to the system clipboard — the framework analogue of
/// Jetpack Compose's `LocalClipboardManager`. Obtain it from
/// [`local_clipboard`] during composition, then read/write it (typically from an
/// event handler):
///
/// ```ignore
/// let clipboard = local_clipboard().current();
/// Button(Modifier::empty(), move || clipboard.set_text("copied!"), || Text("Copy"));
/// ```
///
/// It reads and writes through the app's clipboard session, so it targets the
/// installed platform clipboard (UIPasteboard, arboard, …) when present and an
/// in-process fallback otherwise.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub struct ClipboardManager;

impl ClipboardManager {
    /// Writes `text` to the clipboard.
    pub fn set_text(&self, text: &str) {
        clipboard_write_text(text);
    }

    /// Reads the clipboard's text, or `None` when empty/unavailable.
    pub fn text(&self) -> Option<String> {
        clipboard_read_text()
    }

    /// Whether writes reach a real OS clipboard (vs the in-process fallback).
    pub fn has_system_clipboard(&self) -> bool {
        has_platform_clipboard()
    }
}

/// CompositionLocal carrying the [`ClipboardManager`]. The same instance is
/// returned on every call (cached per thread), matching `local_uri_handler` and
/// the insets locals.
pub fn local_clipboard() -> cranpose_core::CompositionLocal<ClipboardManager> {
    crate::environment_locals::cached_local(
        |locals| &locals.clipboard,
        || cranpose_core::compositionLocalOf(ClipboardManager::default),
    )
}

#[cfg(test)]
#[path = "tests/clipboard_session_tests.rs"]
mod tests;

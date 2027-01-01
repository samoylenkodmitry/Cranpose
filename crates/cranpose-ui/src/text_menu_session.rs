//! Platform text edit menu session: the system's edit menu for text fields and
//! [`SelectionContainer`](crate::widgets::SelectionContainer).
//!
//! Cranpose draws its own text menu on every platform. When the installed
//! [`PlatformTextMenuHandler`] has a menu for the same text, the drawn menu ends
//! with a control of three dots. It opens the system's menu, which can hold what
//! Cranpose does not offer, such as a translation or a dictionary.
//!
//! The session lives inside the per-[`AppContext`](crate::AppContext)
//! text-input state so separate app instances never share handlers, and
//! applications without text fields or selection containers dead-strip it
//! completely.

use std::{cell::RefCell, rc::Rc};

use cranpose_ui_graphics::{Point, Rect};

/// An edit action offered in a text context menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TextMenuAction {
    /// Cut the current selection to the clipboard.
    Cut,
    /// Copy the current selection to the clipboard.
    Copy,
    /// Paste text from the clipboard.
    Paste,
    /// Delete the current selection without copying it.
    Delete,
    /// Select all text in the target field or container.
    SelectAll,
    /// Undo the last edit.
    Undo,
    /// Redo the last undone edit.
    Redo,
}

impl TextMenuAction {
    const ALL: [Self; 7] = [
        Self::Cut,
        Self::Copy,
        Self::Paste,
        Self::Delete,
        Self::SelectAll,
        Self::Undo,
        Self::Redo,
    ];

    const fn bit(self) -> u8 {
        match self {
            Self::Cut => 1 << 0,
            Self::Copy => 1 << 1,
            Self::Paste => 1 << 2,
            Self::Delete => 1 << 3,
            Self::SelectAll => 1 << 4,
            Self::Undo => 1 << 5,
            Self::Redo => 1 << 6,
        }
    }
}

/// The set of [`TextMenuAction`]s available on a text target right now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct TextMenuActions(u8);

impl TextMenuActions {
    /// An empty action set.
    pub const EMPTY: Self = Self(0);

    /// Returns this set with `action` included.
    #[must_use]
    pub const fn with(self, action: TextMenuAction) -> Self {
        Self(self.0 | action.bit())
    }

    /// Adds `action` to this set.
    pub fn insert(&mut self, action: TextMenuAction) {
        self.0 |= action.bit();
    }

    /// Whether `action` is in this set.
    pub const fn contains(self, action: TextMenuAction) -> bool {
        (self.0 & action.bit()) != 0
    }

    /// Whether no action is available.
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// Iterates the available actions in standard edit-menu order.
    pub fn iter(self) -> impl Iterator<Item = TextMenuAction> {
        TextMenuAction::ALL
            .into_iter()
            .filter(move |action| self.contains(*action))
    }
}

/// Whether the text target can be modified or is read-only.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TextMenuMutability {
    /// Editable text field (`BasicTextField`, `BasicSecureTextField`).
    #[default]
    Editable,
    /// Read-only selectable text (`SelectionContainer`).
    ReadOnly,
}

/// Whether the text target holds a secret such as a password.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TextMenuPrivacy {
    /// Ordinary visible text.
    #[default]
    Plain,
    /// Secret text: copy and cut are withheld.
    Secure,
}

/// Parameters describing a platform text edit menu presentation request.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextMenuRequest {
    /// Window-space rectangle to anchor against: the selection or the caret, or
    /// the point of `pointer_position`.
    pub anchor_rect: Rect,
    /// The window-space point of the menu that a secondary click or the keyboard
    /// (`Key::Menu` / `Shift+F10`) opened, or `None` for the menu over text that
    /// a finger selected.
    pub pointer_position: Option<Point>,
    /// Actions available on the target right now.
    pub actions: TextMenuActions,
    /// Whether the target is editable or read-only.
    pub mutability: TextMenuMutability,
    /// Whether the target holds secret text.
    pub privacy: TextMenuPrivacy,
}

/// Callback interface a platform installs to present the system's text edit
/// menus.
pub trait PlatformTextMenuHandler {
    /// Whether the system has a menu for `request`. The menu that Cranpose draws
    /// has the control that opens the system's menu only then.
    fn offers_text_menu(&self, request: TextMenuRequest) -> bool {
        let _: TextMenuRequest = request;
        true
    }

    /// Presents the system's text edit menu for `request`, which the person
    /// asked for by the control of the menu that Cranpose draws.
    fn present_text_menu(&self, request: TextMenuRequest);

    /// Dismisses any currently visible native text edit menu, for example when
    /// focus leaves the field or the user begins typing.
    fn dismiss_text_menu(&self) {}
}

pub(crate) struct PlatformTextMenuState {
    handler: RefCell<Option<Rc<dyn PlatformTextMenuHandler>>>,
}

impl PlatformTextMenuState {
    pub(crate) fn new() -> Self {
        Self {
            handler: RefCell::new(None),
        }
    }

    fn set_handler(&self, handler: Option<Rc<dyn PlatformTextMenuHandler>>) {
        *self.handler.borrow_mut() = handler;
    }

    fn handler(&self) -> Option<Rc<dyn PlatformTextMenuHandler>> {
        self.handler.borrow().clone()
    }

    fn has_handler(&self) -> bool {
        self.handler.borrow().is_some()
    }
}

/// Installs the platform text edit menu handler for the current app context,
/// replacing any previously installed handler.
pub fn set_platform_text_menu_handler(handler: impl PlatformTextMenuHandler + 'static) {
    let handler: Rc<dyn PlatformTextMenuHandler> = Rc::new(handler);
    crate::render_state::with_text_input_session(|state| state.menu.set_handler(Some(handler)));
}

/// Removes the installed platform text edit menu handler, if any.
pub fn clear_platform_text_menu_handler() {
    crate::render_state::with_text_input_session(|state| state.menu.set_handler(None));
}

/// Whether a platform text edit menu handler is currently installed.
pub fn has_platform_text_menu_handler() -> bool {
    crate::render_state::with_text_input_session(|state| state.menu.has_handler())
}

pub(crate) fn offers_text_menu(request: TextMenuRequest) -> bool {
    let handler = crate::render_state::with_text_input_session(|state| state.menu.handler());
    handler.is_some_and(|handler| handler.offers_text_menu(request))
}

pub(crate) fn present_text_menu(request: TextMenuRequest) {
    let handler = crate::render_state::with_text_input_session(|state| state.menu.handler());
    if let Some(handler) = handler {
        handler.present_text_menu(request);
    }
}

pub(crate) fn dismiss_text_menu() {
    let handler = crate::render_state::with_text_input_session(|state| state.menu.handler());
    if let Some(handler) = handler {
        handler.dismiss_text_menu();
    }
}

/// Executes `action` from a native text edit menu against the currently focused
/// text field or active [`SelectionContainer`](crate::widgets::SelectionContainer).
///
/// Returns `true` when a target accepted the action.
pub fn dispatch_text_menu_action(action: TextMenuAction) -> bool {
    if crate::text_field_focus::has_focused_field() {
        return match action {
            TextMenuAction::Cut => {
                if let Some(text) = crate::text_field_focus::dispatch_cut() {
                    crate::clipboard_session::clipboard_write_text(&text);
                    true
                } else {
                    false
                }
            }
            TextMenuAction::Copy => {
                if let Some(text) = crate::text_field_focus::dispatch_copy() {
                    crate::clipboard_session::clipboard_write_text(&text);
                    true
                } else {
                    false
                }
            }
            TextMenuAction::Paste => {
                if crate::clipboard_session::clipboard_can_paste() {
                    crate::clipboard_session::clipboard_paste_into_focus();
                    true
                } else {
                    false
                }
            }
            TextMenuAction::Delete => crate::text_field_focus::dispatch_delete_selection(),
            TextMenuAction::SelectAll => crate::text_field_focus::dispatch_select_all(),
            TextMenuAction::Undo => crate::text_field_focus::dispatch_undo(),
            TextMenuAction::Redo => crate::text_field_focus::dispatch_redo(),
        };
    }
    crate::selection_container::dispatch_active_selection_action(action)
}

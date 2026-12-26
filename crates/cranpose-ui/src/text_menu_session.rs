//! Platform text edit menu session: a native OS edit-menu hook for text fields
//! and [`SelectionContainer`](crate::widgets::SelectionContainer).
//!
//! When a user opens a context menu on editable or selectable text (secondary
//! click, `Key::Menu`, or `Shift+F10`), Cranpose first offers the request to an
//! installed [`PlatformTextMenuHandler`] so platforms with native menus (such
//! as macOS `NSMenu`) can present their own menu. If no handler is installed or
//! the handler declines, Cranpose falls back to its in-tree floating text menu.
//!
//! The session lives inside the per-[`AppContext`](crate::AppContext)
//! text-input state so separate app instances never share handlers, and
//! applications without text fields or selection containers dead-strip it
//! completely.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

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
    /// Window-space rectangle of the selection or caret to anchor against.
    pub anchor_rect: Rect,
    /// Window-space pointer position for a secondary click, or `None` when
    /// opened from the keyboard (`Key::Menu` / `Shift+F10`).
    pub pointer_position: Option<Point>,
    /// Actions available on the target right now.
    pub actions: TextMenuActions,
    /// Whether the target is editable or read-only.
    pub mutability: TextMenuMutability,
    /// Whether the target holds secret text.
    pub privacy: TextMenuPrivacy,
}

/// Callback interface a platform installs to present native OS text edit menus.
pub trait PlatformTextMenuHandler {
    /// Presents a native text edit menu for `request`.
    ///
    /// Return `true` when the platform presented its own menu; return `false`
    /// to fall back to Cranpose's in-tree text menu.
    fn present_text_menu(&self, request: TextMenuRequest) -> bool;

    /// Dismisses any currently visible native text edit menu, for example when
    /// focus leaves the field or the user begins typing.
    fn dismiss_text_menu(&self) {}
}

pub(crate) struct PlatformTextMenuState {
    handler: RefCell<Option<Rc<dyn PlatformTextMenuHandler>>>,
    dismiss_fn: Cell<Option<fn(&Self)>>,
}

impl PlatformTextMenuState {
    pub(crate) fn new() -> Self {
        Self {
            handler: RefCell::new(None),
            dismiss_fn: Cell::new(None),
        }
    }

    fn set_handler(&self, handler: Option<Rc<dyn PlatformTextMenuHandler>>) {
        self.dismiss_fn
            .set(handler.is_some().then_some(Self::dismiss_installed));
        *self.handler.borrow_mut() = handler;
    }

    fn dismiss_installed(&self) {
        let handler = self.handler.borrow().clone();
        if let Some(handler) = handler {
            handler.dismiss_text_menu();
        }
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

pub(crate) fn present_text_menu(request: TextMenuRequest) -> bool {
    let handler = crate::render_state::with_text_input_session(|state| state.menu.handler());
    handler.is_some_and(|handler| handler.present_text_menu(request))
}

pub(crate) fn dismiss_text_menu() {
    let context =
        crate::render_state::require_current_app_context("platform text input session access");
    if let Some(dismiss) = context.text_input_session.menu.dismiss_fn.get() {
        dismiss(&context.text_input_session.menu);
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

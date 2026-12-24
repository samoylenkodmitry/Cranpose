//! What a text field shows under its caret, and the menu of the caret.

use std::{cell::Cell, rc::Rc};

use cranpose_core::{MutableState, SideEffect, mutableStateOf, remember};
use cranpose_foundation::text::TextFieldState;

use super::{CaretActionMenu, MenuAnchor};
use crate::{
    clipboard_session::{clipboard_can_paste, clipboard_paste_into_focus},
    composable,
    text_field_focus::dispatch_select_all,
    text_field_handle_controller::TextFieldHandleController,
};

/// What a text field shows under the caret that a pointer has put there.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CaretHandle {
    /// A round handle moves the caret, as on Android. A tap on it opens the
    /// menu of the caret.
    #[default]
    Shown,
    /// No handle, as on iOS. A tap of a finger that leaves the caret in its
    /// place opens the menu of the caret or closes it.
    Hidden,
}

// The menu of a field's caret, which offers Paste, Select all, Undo and Redo.
#[derive(Clone)]
pub(super) struct CaretMenu {
    field: TextFieldState,
    open: MutableState<bool>,
    // The caret where the menu opened.
    caret: Rc<Cell<usize>>,
}

impl CaretMenu {
    pub(super) fn open(&self) {
        self.caret.set(self.field.selection().start);
        self.open.set(true);
    }

    fn toggle(&self) {
        if self.open.value() {
            self.open.set(false);
        } else {
            self.open();
        }
    }
}

// The menu of `field`. It closes once the caret leaves the place where the menu
// opened.
#[composable]
pub(super) fn rememberCaretMenu(field: TextFieldState) -> CaretMenu {
    let open = remember(|| mutableStateOf(false)).with(|open| *open);
    let caret = remember(|| Rc::new(Cell::new(0))).with(Rc::clone);
    let selection = field.selection();
    let opened_at = Rc::clone(&caret);
    SideEffect(move || {
        if open.value() && (!selection.collapsed() || selection.start != opened_at.get()) {
            open.set(false);
        }
    });
    CaretMenu { field, open, caret }
}

// Shows `menu` of the field of `controller` at `anchor` while it is open. A
// drag of the caret hides it.
#[composable(no_skip)]
pub(super) fn ShowCaretMenu(
    controller: TextFieldHandleController,
    menu: CaretMenu,
    anchor: MenuAnchor,
    visible: bool,
) {
    let CaretMenu { field, open, .. } = menu;
    if !open.value() {
        return;
    }
    CaretActionMenu(
        anchor,
        visible,
        clipboard_can_paste(),
        field.can_undo(),
        field.can_redo(),
        controller.menu_action(open, clipboard_paste_into_focus),
        controller.menu_action(open, || {
            dispatch_select_all();
        }),
        move || {
            field.undo();
            crate::request_render_invalidation();
            open.set(false);
        },
        move || {
            field.redo();
            crate::request_render_invalidation();
            open.set(false);
        },
    );
}

// Opens or closes `menu` after a tap of a finger on the focused field that left
// its caret in place.
#[composable(no_skip)]
pub(super) fn WatchCaretTaps(controller: TextFieldHandleController, menu: CaretMenu) {
    let focused = controller.metrics().is_some_and(|metrics| metrics.focused);
    let selection = menu.field.selection();
    let caret = (focused && selection.collapsed()).then_some(selection.start);
    let pressed = controller.press().is_some();
    // The taps and the caret when no finger was down last.
    let rest = remember(|| Rc::new(Cell::new((0, None)))).with(Rc::clone);
    SideEffect(move || {
        if pressed {
            return;
        }
        let taps = controller.finger_taps();
        let (seen, resting) = rest.replace((taps, caret));
        if taps != seen && caret.is_some() && caret == resting {
            menu.toggle();
        }
    });
}

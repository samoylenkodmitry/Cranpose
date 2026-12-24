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
    text_field_pointer::FieldTouch,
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

// Opens the menus of the field that `controller` shows after what a finger did on
// it. The end of its long press opens the menu of the range, `range_menu`, or
// the one of the caret, `caret_menu`. A tap that left the caret in its place
// opens or closes the menu of a caret without a handle.
#[composable(no_skip)]
pub(super) fn WatchFinger(
    controller: TextFieldHandleController,
    caret_handle: CaretHandle,
    range_menu: MutableState<bool>,
    caret_menu: CaretMenu,
) {
    let focused = controller.metrics().is_some_and(|metrics| metrics.focused);
    let selection = caret_menu.field.selection();
    let caret = (focused && selection.collapsed()).then_some(selection.start);
    let touch = controller.touch();
    let before = remember(|| Rc::new(Cell::new((FieldTouch::default(), None)))).with(Rc::clone);
    SideEffect(move || {
        let (touched, resting) = before.replace((touch, caret));
        if touched.selecting.is_some() && touch.selecting.is_none() {
            if selection.collapsed() {
                caret_menu.open();
            } else {
                range_menu.set(true);
            }
        } else if caret_handle == CaretHandle::Hidden
            && touch.taps != touched.taps
            && caret.is_some()
            && caret == resting
        {
            caret_menu.toggle();
        }
    });
}

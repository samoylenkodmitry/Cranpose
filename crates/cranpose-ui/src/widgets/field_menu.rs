//! The edit menu of a text field: over the selection or the caret of a finger,
//! or at the point of a secondary click.

use std::{cell::Cell, rc::Rc};

use cranpose_core::{MutableState, SideEffect, mutableStateOf, remember};
use cranpose_foundation::text::{TextFieldState, TextRange};

use super::{
    CaretHandle, MenuAnchor,
    text_selection_menu::{ClickedTextMenu, LiquidTextMenu, MenuPlace, TextMenuItem},
};
use crate::{
    UiString,
    clipboard_session::{clipboard_can_paste, clipboard_paste_into_focus, clipboard_write_text},
    composable,
    text_field_focus::{dispatch_copy, dispatch_cut, dispatch_select_all},
    text_field_handle_controller::TextFieldHandleController,
    text_field_pointer::FieldTouch,
};

// The menu of `field` and the place where it is open.
#[derive(Clone)]
pub(super) struct FieldMenu {
    controller: TextFieldHandleController,
    field: TextFieldState,
    place: MutableState<Option<MenuPlace>>,
}

impl FieldMenu {
    pub(super) fn open(&self) {
        self.place.set(Some(MenuPlace::Text));
    }

    fn toggle(&self) {
        let closed = self.place.value().is_none();
        self.place.set(closed.then_some(MenuPlace::Text));
    }

    // Cut, Copy, Paste and Select all, then Undo and Redo of a caret, each of
    // them only where it can act. A `secure` field gives its text to nobody.
    fn items(&self, secure: bool) -> Vec<TextMenuItem> {
        let field = self.field;
        let selection = field.selection();
        let item = |label: UiString, action: fn(TextFieldState)| {
            let action = self
                .controller
                .menu_action(self.place, move || action(field));
            TextMenuItem::new(label.resolve(), action)
        };
        let mut items = Vec::new();
        if !selection.collapsed() && !secure {
            items.push(item(UiString::Cut, |_| write(dispatch_cut())));
            items.push(item(UiString::Copy, |_| write(dispatch_copy())));
        }
        if clipboard_can_paste() {
            items.push(item(UiString::Paste, |_| clipboard_paste_into_focus()));
        }
        if selection.max() - selection.min() < field.with_text(str::len) {
            items.push(item(UiString::SelectAll, |_| {
                dispatch_select_all();
            }));
        }
        if selection.collapsed() {
            if field.can_undo() {
                items.push(item(UiString::Undo, |field| {
                    field.undo();
                    crate::request_render_invalidation();
                }));
            }
            if field.can_redo() {
                items.push(item(UiString::Redo, |field| {
                    field.redo();
                    crate::request_render_invalidation();
                }));
            }
        }
        items
    }
}

fn write(text: Option<String>) {
    if let Some(text) = text {
        clipboard_write_text(&text);
    }
}

// The menu of `field`, which `controller` shows. A new range opens it, and a
// caret that moves closes it.
#[composable(no_skip)]
pub(super) fn rememberFieldMenu(
    controller: TextFieldHandleController,
    field: TextFieldState,
) -> FieldMenu {
    let selection = field.selection();
    let place = remember(move || {
        let ranged = !selection.collapsed();
        mutableStateOf(ranged.then_some(MenuPlace::Text))
    })
    .with(|place| *place);
    let seen: Rc<Cell<TextRange>> = remember(move || Rc::new(Cell::new(selection))).with(Rc::clone);
    SideEffect(move || {
        if seen.replace(selection) != selection {
            place.set((!selection.collapsed()).then_some(MenuPlace::Text));
        }
    });
    FieldMenu {
        controller,
        field,
        place,
    }
}

// Shows `menu` while it is open: over the text at `anchor`, where a drag of a
// finger hides it, or at the click that opened it. A menu without an item closes.
#[composable(no_skip)]
pub(super) fn ShowFieldMenu(menu: FieldMenu, anchor: MenuAnchor, visible: bool, secure: bool) {
    let Some(place) = menu.place.value() else {
        return;
    };
    let items = menu.items(secure);
    if items.is_empty() {
        let place = menu.place;
        SideEffect(move || place.set(None));
        return;
    }
    match place {
        MenuPlace::Text => LiquidTextMenu(anchor, visible, items),
        MenuPlace::Click(at) => {
            let place = menu.place;
            ClickedTextMenu(at, items, move || place.set(None));
        }
    }
}

// Opens `menu` after what a pointer did on its field. A secondary click opens it
// at its point, the end of a long press opens it over the text. A tap that left
// the caret in its place opens or closes that of a caret without a handle.
#[composable(no_skip)]
pub(super) fn WatchPointer(caret_handle: CaretHandle, menu: FieldMenu) {
    let controller = &menu.controller;
    let focused = controller.metrics().is_some_and(|metrics| metrics.focused);
    let selection = menu.field.selection();
    let caret = (focused && selection.collapsed()).then_some(selection.start);
    let touch = controller.touch();
    let before = remember(move || Rc::new(Cell::new((touch, None)))).with(Rc::clone);
    SideEffect(move || {
        let (touched, resting): (FieldTouch, Option<usize>) = before.replace((touch, caret));
        if touch.clicks != touched.clicks {
            menu.place.set(Some(MenuPlace::Click(touch.clicked)));
        } else if touched.selecting.is_some() && touch.selecting.is_none() {
            menu.open();
        } else if caret_handle == CaretHandle::Hidden
            && touch.taps != touched.taps
            && caret.is_some()
            && caret == resting
        {
            menu.toggle();
        }
    });
}

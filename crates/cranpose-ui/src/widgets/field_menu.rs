//! The edit menu of a text field: over the selection or the caret of a finger,
//! or at the point of a secondary click or context-menu key.

use std::{cell::Cell, rc::Rc};

use cranpose_core::{MutableState, SideEffect, mutableStateOf, remember};
use cranpose_foundation::text::{TextFieldState, TextRange};

use super::{
    CaretHandle, MenuAnchor,
    text_selection_menu::{ClickedTextMenu, LiquidTextMenu, MenuPlace, TextMenuItem},
};
use crate::{
    Rect, UiString,
    clipboard_session::{clipboard_can_paste, clipboard_paste_into_focus, clipboard_write_text},
    composable,
    text_field_focus::{dispatch_copy, dispatch_cut, dispatch_select_all},
    text_field_handle_controller::TextFieldHandleController,
    text_field_handler::field_menu_actions,
    text_field_pointer::FieldTouch,
    text_menu_session::{
        TextMenuMutability, TextMenuPrivacy, TextMenuRequest, offers_text_menu, present_text_menu,
    },
};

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

    // The entries of this menu at `place`. `text` is the window's part that the
    // selection or the caret takes.
    fn items(&self, place: MenuPlace, text: Rect, privacy: TextMenuPrivacy) -> Vec<TextMenuItem> {
        let field = self.field;
        let selection = field.selection();
        let item = |label: UiString, action: fn(TextFieldState)| {
            let action = self
                .controller
                .menu_action(self.place, move || action(field));
            TextMenuItem::new(label.resolve(), action)
        };
        let mut items = Vec::new();
        if !selection.collapsed() && privacy == TextMenuPrivacy::Plain {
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
        let request = TextMenuRequest {
            anchor_rect: place.anchor(text),
            pointer_position: place.clicked(),
            actions: field_menu_actions(field, privacy),
            mutability: TextMenuMutability::Editable,
            privacy,
        };
        if offers_text_menu(request) {
            let open = self
                .controller
                .menu_action(self.place, move || present_text_menu(request));
            items.push(TextMenuItem::system_menu(open));
        }
        items
    }
}

fn write(text: Option<String>) {
    if let Some(text) = text {
        clipboard_write_text(&text);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct SeenFieldState {
    revision: u64,
    selection: TextRange,
    focused: bool,
    direct_manipulation: bool,
}

#[composable(no_skip)]
pub(super) fn rememberFieldMenu(
    controller: TextFieldHandleController,
    field: TextFieldState,
) -> FieldMenu {
    let selection = field.selection();
    let revision = field.text_revision();
    let metrics = controller.metrics();
    let focused = metrics.is_some_and(|metrics| metrics.focused);
    let direct_manipulation = metrics.is_some_and(|metrics| metrics.direct_manipulation);
    let place = remember(move || {
        let open = focused && direct_manipulation && !selection.collapsed();
        mutableStateOf(open.then_some(MenuPlace::Text))
    })
    .with(|place| *place);
    let seen = remember(move || {
        Rc::new(Cell::new(SeenFieldState {
            revision,
            selection,
            focused,
            direct_manipulation,
        }))
    })
    .with(Rc::clone);
    let current = SeenFieldState {
        revision,
        selection,
        focused,
        direct_manipulation,
    };
    SideEffect(move || {
        let previous = seen.replace(current);
        if !current.focused {
            place.set(None);
        } else if previous.revision != current.revision {
            place.set(None);
        } else if previous.selection != current.selection {
            place.set(
                (current.direct_manipulation && !current.selection.collapsed())
                    .then_some(MenuPlace::Text),
            );
        } else if !previous.direct_manipulation
            && current.direct_manipulation
            && !current.selection.collapsed()
        {
            place.set(Some(MenuPlace::Text));
        } else if previous.direct_manipulation
            && !current.direct_manipulation
            && place.get_non_reactive() == Some(MenuPlace::Text)
        {
            place.set(None);
        }
    });
    FieldMenu {
        controller,
        field,
        place,
    }
}

// What `menu` shows at `place`, or nothing when no entry can act. `text` is the
// window's part that the selection or the caret takes.
fn prepare_menu_items(
    menu: &FieldMenu,
    place: MenuPlace,
    text: Rect,
    secure: bool,
) -> Option<Vec<TextMenuItem>> {
    let privacy = if secure {
        TextMenuPrivacy::Secure
    } else {
        TextMenuPrivacy::Plain
    };
    let items = menu.items(place, text, privacy);
    menu.controller.set_menu_open(!items.is_empty());
    if items.is_empty() {
        let place = menu.place;
        SideEffect(move || place.set(None));
        return None;
    }
    Some(items)
}

// `text` is the window's part that the selection or the caret takes.
#[composable(no_skip)]
pub(super) fn ShowFieldMenu(
    menu: FieldMenu,
    anchor: MenuAnchor,
    text: Rect,
    visible: bool,
    secure: bool,
) {
    if menu.place.value() != Some(MenuPlace::Text) {
        ShowClickedFieldMenu(menu, secure);
        return;
    }
    if let Some(items) = prepare_menu_items(&menu, MenuPlace::Text, text, secure) {
        LiquidTextMenu(anchor, visible, items);
    }
}

#[composable(no_skip)]
pub(super) fn ShowClickedFieldMenu(menu: FieldMenu, secure: bool) {
    let Some(place @ MenuPlace::Click(at)) = menu.place.value() else {
        menu.controller.set_menu_open(false);
        return;
    };
    if let Some(items) = prepare_menu_items(&menu, place, Rect::default(), secure) {
        let place = menu.place;
        ClickedTextMenu(at, items, move || place.set(None));
    }
}

#[composable(no_skip)]
pub(super) fn WatchPointer(caret_handle: CaretHandle, menu: FieldMenu) {
    let controller = &menu.controller;
    let metrics = controller.metrics();
    let focused = metrics.is_some_and(|metrics| metrics.focused);
    let direct_manipulation = metrics.is_some_and(|metrics| metrics.direct_manipulation);
    let selection = menu.field.selection();
    let caret = (focused && selection.collapsed()).then_some(selection.start);
    let touch = controller.touch();
    let before = remember(move || Rc::new(Cell::new((touch, None)))).with(Rc::clone);
    SideEffect(move || {
        let (touched, resting): (FieldTouch, Option<usize>) = before.replace((touch, caret));
        if touch.dismissals != touched.dismissals {
            menu.place.set(None);
        } else if touch.clicks != touched.clicks {
            menu.place.set(Some(MenuPlace::Click(touch.clicked)));
        } else if direct_manipulation && touched.selecting.is_some() && touch.selecting.is_none() {
            menu.open();
        } else if direct_manipulation
            && caret_handle == CaretHandle::Hidden
            && touch.taps != touched.taps
            && caret.is_some()
            && caret == resting
        {
            menu.toggle();
        }
    });
}

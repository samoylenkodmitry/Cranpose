use std::{cell::Cell, rc::Rc};

use cranpose_ui::{
    PlatformTextMenuHandler, Rect, TextMenuAction, TextMenuActions, TextMenuRequest,
    text_field_focus::{focused_caret_geometry, focused_editor_state, focused_field_bounds},
};
use objc2::{rc::Retained, runtime::Sel, sel};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};

use super::{
    clipboard::pasteboard_has_strings,
    ime_mirror::{
        ImeMirrorState, edit_menu_anchor_point, set_caret_geometry, set_field_bounds,
        supports_ios_edit_menu, with_mirror,
    },
    keyboard::{KeyInputView, set_mirror},
};

#[derive(Clone, Default)]
pub(super) struct EditMenuPolicy {
    pub(super) menu_actions: Rc<Cell<Option<TextMenuActions>>>,
    pub(super) menu_presented: Rc<Cell<bool>>,
}

impl EditMenuPolicy {
    pub(super) fn clear(&self) {
        self.menu_actions.set(None);
        self.menu_presented.set(false);
    }

    pub(super) fn mark_presented(&self, actions: TextMenuActions) {
        self.menu_actions.set(Some(actions));
        self.menu_presented.set(true);
    }

    pub(super) fn take_presented(&self) -> bool {
        self.menu_actions.set(None);
        self.menu_presented.replace(false)
    }

    pub(super) fn allows_action(&self, action: Sel) -> Option<bool> {
        let menu_actions = self.menu_actions.get();
        if action == sel!(cut:) {
            Some(menu_actions.map_or_else(
                || with_mirror(ImeMirrorState::can_cut_or_copy),
                |actions| actions.contains(TextMenuAction::Cut),
            ))
        } else if action == sel!(copy:) {
            Some(menu_actions.map_or_else(
                || with_mirror(ImeMirrorState::can_cut_or_copy),
                |actions| actions.contains(TextMenuAction::Copy),
            ))
        } else if action == sel!(paste:) {
            Some(menu_actions.map_or_else(pasteboard_has_strings, |actions| {
                actions.contains(TextMenuAction::Paste)
            }))
        } else if action == sel!(selectAll:) {
            Some(menu_actions.map_or_else(
                || with_mirror(ImeMirrorState::can_select_all),
                |actions| actions.contains(TextMenuAction::SelectAll),
            ))
        } else if action == sel!(delete:) {
            Some(menu_actions.map_or_else(
                || with_mirror(ImeMirrorState::can_delete),
                |actions| actions.contains(TextMenuAction::Delete),
            ))
        } else {
            None
        }
    }
}

pub(super) fn native_rect(rect: Rect) -> CGRect {
    CGRect::new(
        CGPoint::new(rect.x as f64, rect.y as f64),
        CGSize::new(rect.width as f64, rect.height as f64),
    )
}

pub(super) struct IosTextMenu {
    pub(super) view: Retained<KeyInputView>,
}

impl PlatformTextMenuHandler for IosTextMenu {
    fn present_text_menu(&self, request: TextMenuRequest) -> bool {
        if !supports_ios_edit_menu(request) {
            return false;
        }
        if let Some(state) = focused_editor_state() {
            set_mirror(state);
        }
        set_caret_geometry(focused_caret_geometry());
        set_field_bounds(focused_field_bounds());
        let anchor = edit_menu_anchor_point(request);
        self.view.present_edit_menu(
            CGPoint::new(anchor.x as f64, anchor.y as f64),
            native_rect(request.anchor_rect),
            request.actions,
        )
    }

    fn dismiss_text_menu(&self) {
        self.view.dismiss_edit_menu();
    }
}

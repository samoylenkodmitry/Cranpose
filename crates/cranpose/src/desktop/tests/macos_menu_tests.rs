use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use objc2::{MainThreadMarker, sel};
use objc2_app_kit::{NSEventModifierFlags, NSMenuItemValidation};
use objc2_foundation::ns_string;

use super::{EditMenuTarget, build_default_menu_bar, build_edit_menu};
use crate::desktop::{
    macos_text_menu::{PopupMenuTarget, build_context_menu},
    text_edit_menu::{
        EditableFieldCapabilities, ReadOnlySelectionCapabilities, TextEditMenuModel, TextEditTarget,
    },
};

#[test]
fn default_menu_bar_includes_application_and_standard_edit_menu() {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let model = Rc::new(Cell::new(None));
    let pending = Rc::new(RefCell::new(Vec::new()));
    let target = EditMenuTarget::new(mtm, None, Rc::clone(&model), Rc::clone(&pending));

    let (menubar, _services) = build_default_menu_bar(mtm, &target);
    assert_eq!(
        menubar.numberOfItems(),
        2,
        "default menu bar contains App menu and Edit menu"
    );
    let edit_top = menubar
        .itemAtIndex(1)
        .expect("second top-level menu item is Edit");
    assert_eq!(
        edit_top.title().to_string(),
        "Edit",
        "second top-level menu is titled Edit"
    );
    let edit_menu = edit_top.submenu().expect("Edit menu has submenu");
    let titles: Vec<String> = edit_menu
        .itemArray()
        .iter()
        .map(|entry| entry.title().to_string())
        .collect();
    assert_eq!(
        titles,
        vec![
            "Undo",
            "Redo",
            "",
            "Cut",
            "Copy",
            "Paste",
            "Delete",
            "Select All",
            "",
            "Start Dictation\u{2026}",
            "Emoji & Symbols",
        ],
        "Edit menu lists standard macOS edit commands, dictation, and character palette"
    );

    let redo = edit_menu
        .itemWithTitle(ns_string!("Redo"))
        .expect("Redo item present");
    assert_eq!(
        redo.keyEquivalent().to_string(),
        "z",
        "Redo uses z key equivalent"
    );
    assert_eq!(
        redo.keyEquivalentModifierMask(),
        NSEventModifierFlags::Shift | NSEventModifierFlags::Command,
        "Redo uses Shift+Command"
    );

    let emoji = edit_menu
        .itemWithTitle(ns_string!("Emoji & Symbols"))
        .expect("Emoji & Symbols item present");
    assert_eq!(
        emoji.action(),
        Some(sel!(orderFrontCharacterPalette:)),
        "Emoji & Symbols uses AppKit orderFrontCharacterPalette:"
    );
    assert_eq!(
        emoji.keyEquivalentModifierMask(),
        NSEventModifierFlags::Control | NSEventModifierFlags::Command,
        "Emoji & Symbols uses Control+Command+Space"
    );

    let dictation = edit_menu
        .itemWithTitle(ns_string!("Start Dictation\u{2026}"))
        .expect("Start Dictation item present");
    assert_eq!(
        dictation.action(),
        Some(sel!(startDictation:)),
        "Start Dictation uses AppKit startDictation:"
    );
}

#[test]
fn edit_menu_validation_tracks_focus_and_password_state() {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let model = Rc::new(Cell::new(None));
    let pending = Rc::new(RefCell::new(Vec::new()));
    let target = EditMenuTarget::new(mtm, None, Rc::clone(&model), Rc::clone(&pending));
    let edit_menu = build_edit_menu(mtm, &target);

    let copy = edit_menu
        .itemWithTitle(ns_string!("Copy"))
        .expect("Copy item present");
    let undo = edit_menu
        .itemWithTitle(ns_string!("Undo"))
        .expect("Undo item present");
    let select_all = edit_menu
        .itemWithTitle(ns_string!("Select All"))
        .expect("Select All item present");

    // With no focused text or selection, items are disabled so app Cmd shortcuts pass through.
    assert!(
        !target.validateMenuItem(&copy),
        "Copy disabled without focused text"
    );
    assert!(
        !target.validateMenuItem(&undo),
        "Undo disabled without focused text"
    );

    model.set(Some(TextEditMenuModel::new(TextEditTarget::Editable(
        EditableFieldCapabilities {
            has_selection: true,
            has_text: true,
            all_selected: false,
            is_password: true,
            clipboard_has_text: false,
            can_undo: true,
            can_redo: false,
        },
    ))));
    assert!(
        !target.validateMenuItem(&copy),
        "Copy disabled on password field"
    );
    assert!(target.validateMenuItem(&undo), "Undo enabled when can_undo");
    assert!(
        target.validateMenuItem(&select_all),
        "Select All enabled when partial selection"
    );
}

#[test]
fn native_context_menu_builds_editable_and_transformations_items() {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let target = PopupMenuTarget::new(mtm);
    let editable = TextEditMenuModel::new(TextEditTarget::Editable(EditableFieldCapabilities {
        has_selection: true,
        has_text: true,
        all_selected: false,
        is_password: false,
        clipboard_has_text: true,
        can_undo: true,
        can_redo: false,
    }));
    let menu = build_context_menu(mtm, editable, &target);
    let titles: Vec<String> = menu
        .itemArray()
        .iter()
        .map(|entry| entry.title().to_string())
        .collect();
    assert_eq!(
        titles,
        vec![
            "Cut",
            "Copy",
            "Paste",
            "Delete",
            "Select All",
            "",
            "Undo",
            "Redo",
            "",
            "Transformations",
            "Emoji & Symbols",
        ],
        "editable popup menu contains expected macOS sections"
    );
    assert!(
        menu.itemWithTitle(ns_string!("Copy"))
            .expect("Copy item")
            .isEnabled(),
        "Copy enabled for non-empty normal selection"
    );
    assert!(
        !menu
            .itemWithTitle(ns_string!("Redo"))
            .expect("Redo item")
            .isEnabled(),
        "Redo disabled when can_redo=false"
    );
    let transformations = menu
        .itemWithTitle(ns_string!("Transformations"))
        .expect("Transformations item");
    assert!(
        transformations.isEnabled(),
        "Transformations enabled for non-empty normal selection"
    );
    let sub_titles: Vec<String> = transformations
        .submenu()
        .expect("Transformations has submenu")
        .itemArray()
        .iter()
        .map(|entry| entry.title().to_string())
        .collect();
    assert_eq!(
        sub_titles,
        vec!["Make Upper Case", "Make Lower Case", "Capitalize"],
        "Transformations submenu exposes Upper/Lower/Capitalize"
    );
}

#[test]
fn native_context_menu_disables_sensitive_actions_on_password_fields() {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let target = PopupMenuTarget::new(mtm);
    let password = TextEditMenuModel::new(TextEditTarget::Editable(EditableFieldCapabilities {
        has_selection: true,
        has_text: true,
        all_selected: false,
        is_password: true,
        clipboard_has_text: true,
        can_undo: false,
        can_redo: false,
    }));
    let pw_menu = build_context_menu(mtm, password, &target);
    assert!(
        !pw_menu
            .itemWithTitle(ns_string!("Cut"))
            .expect("Cut item")
            .isEnabled(),
        "Cut disabled on password popup"
    );
    assert!(
        !pw_menu
            .itemWithTitle(ns_string!("Copy"))
            .expect("Copy item")
            .isEnabled(),
        "Copy disabled on password popup"
    );
    assert!(
        !pw_menu
            .itemWithTitle(ns_string!("Transformations"))
            .expect("Transformations item")
            .isEnabled(),
        "Transformations disabled on password popup"
    );
}

#[test]
fn native_context_menu_builds_readonly_selection_items() {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let target = PopupMenuTarget::new(mtm);
    let readonly = TextEditMenuModel::new(TextEditTarget::ReadOnlySelection(
        ReadOnlySelectionCapabilities {
            has_selection: true,
            can_select_all: false,
        },
    ));
    let ro_menu = build_context_menu(mtm, readonly, &target);
    let ro_titles: Vec<String> = ro_menu
        .itemArray()
        .iter()
        .map(|entry| entry.title().to_string())
        .collect();
    assert_eq!(
        ro_titles,
        vec!["Copy", "Select All"],
        "read-only popup only lists Copy and Select All"
    );
    assert!(
        ro_menu
            .itemWithTitle(ns_string!("Copy"))
            .expect("Copy item")
            .isEnabled(),
        "read-only Copy enabled when selected"
    );
    assert!(
        !ro_menu
            .itemWithTitle(ns_string!("Select All"))
            .expect("Select All item")
            .isEnabled(),
        "read-only Select All disabled when can_select_all=false"
    );
}

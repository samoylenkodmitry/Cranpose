use super::{Win32MenuEntry, inspect_built_menu, menu_entries};
use crate::desktop::text_edit_menu::{
    EditableFieldCapabilities, ReadOnlySelectionCapabilities, TextEditMenuModel, TextEditTarget,
    TextMenuAction,
};

#[test]
fn editable_win32_popup_menu_builds_expected_items_and_grayed_flags() {
    let model = TextEditMenuModel::new(TextEditTarget::Editable(EditableFieldCapabilities {
        has_selection: true,
        has_text: true,
        all_selected: false,
        is_password: true,
        clipboard_has_text: true,
        can_undo: true,
        can_redo: false,
    }));

    let entries = menu_entries(model);
    assert_eq!(
        entries.len(),
        9,
        "editable Win32 popup has 7 actions and 2 separators"
    );
    assert_eq!(
        entries[2],
        Win32MenuEntry::Separator,
        "separator after Undo/Redo"
    );
    assert_eq!(
        entries[7],
        Win32MenuEntry::Separator,
        "separator before Select All"
    );

    let built = inspect_built_menu(model);
    assert_eq!(
        built.len(),
        9,
        "real Win32 HMENU has 9 entries matching menu_entries"
    );
    assert_eq!(
        usize::try_from(built[0].id).ok(),
        Some(TextMenuAction::Undo.command_id()),
        "first item is Undo"
    );
    assert!(!built[0].is_grayed, "Undo is enabled");
    assert!(built[1].is_grayed, "Redo is grayed when can_redo=false");
    assert!(built[2].is_separator, "index 2 is separator");
    assert!(built[3].is_grayed, "Cut is grayed on password field");
    assert!(built[4].is_grayed, "Copy is grayed on password field");
    assert!(
        !built[5].is_grayed,
        "Paste is enabled when clipboard has text"
    );
    assert!(
        !built[6].is_grayed,
        "Delete is enabled when selection non-empty"
    );
    assert!(built[7].is_separator, "index 7 is separator");
    assert!(!built[8].is_grayed, "Select All is enabled");
}

#[test]
fn readonly_win32_popup_menu_only_shows_copy_and_select_all() {
    let model = TextEditMenuModel::new(TextEditTarget::ReadOnlySelection(
        ReadOnlySelectionCapabilities {
            has_selection: false,
            can_select_all: true,
        },
    ));

    let built = inspect_built_menu(model);
    assert_eq!(
        built.len(),
        2,
        "read-only Win32 popup has Copy and Select All only"
    );
    assert_eq!(
        usize::try_from(built[0].id).ok(),
        Some(TextMenuAction::Copy.command_id()),
        "first item is Copy"
    );
    assert!(built[0].is_grayed, "Copy grayed when nothing selected");
    assert_eq!(
        usize::try_from(built[1].id).ok(),
        Some(TextMenuAction::SelectAll.command_id()),
        "second item is Select All"
    );
    assert!(!built[1].is_grayed, "Select All enabled");
}

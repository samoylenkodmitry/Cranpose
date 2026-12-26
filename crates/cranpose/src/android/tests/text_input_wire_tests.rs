use cranpose_app_shell::ImeEditorState;
use cranpose_ui::{KeyboardOptions, Rect, text_field_focus::ImeCaretGeometry};
use cranpose_ui_graphics::ProjectiveTransform;

use super::{
    AndroidActionMenuOptions, AndroidTextAction, CursorAnchorSnapshot, PasteAvailability,
    TEXT_ACTION_COPY, TEXT_ACTION_CUT, TEXT_ACTION_PASTE, TEXT_ACTION_SELECT_ALL,
    commit_cursor_byte_offset, cursor_anchor_from_geometry, delete_surrounding_code_points_bytes,
    resolve_composing_cursor_bytes, utf16_offset,
};

fn editor_state(
    text: &str,
    sel: (usize, usize),
    composition: Option<(usize, usize)>,
) -> ImeEditorState {
    ImeEditorState {
        text: text.to_owned(),
        selection_start: sel.0,
        selection_end: sel.1,
        composition,
        single_line: true,
        keyboard_options: KeyboardOptions::default(),
    }
}

#[test]
fn cursor_anchor_computes_physical_marker_and_composing_span() {
    let geom = ImeCaretGeometry {
        caret_xs: vec![10.0, 22.0, 34.0],
        top: 100.0,
        line_height: 20.0,
        local_to_window: ProjectiveTransform::identity(),
    };
    let state = editor_state("a😀", (5, 5), Some((1, 5)));
    let snapshot = cursor_anchor_from_geometry(&state, Some(&geom), None, 2.0, (4.0, 8.0))
        .expect("cursor anchor");

    // Caret after "a😀" (2 chars): x = 34 * 2 - 4 = 64, top = 100 * 2 - 8 = 192, bottom = 232.
    assert_eq!(
        snapshot,
        CursorAnchorSnapshot {
            insertion_x: 64.0,
            insertion_top: 192.0,
            insertion_baseline: 192.0 + 40.0 * 0.8,
            insertion_bottom: 232.0,
            comp_start_utf16: 1,
            comp_end_utf16: 3,
        }
    );
}

#[test]
fn cursor_anchor_falls_back_to_field_bounds_when_caret_geometry_missing() {
    let state = editor_state("line1\nline2", (2, 2), None);
    let bounds = Rect {
        x: 12.0,
        y: 40.0,
        width: 200.0,
        height: 80.0,
    };
    let snapshot = cursor_anchor_from_geometry(&state, None, Some(bounds), 1.5, (0.0, 0.0))
        .expect("fallback cursor anchor");
    assert_eq!(snapshot.insertion_x, 18.0);
    assert_eq!(snapshot.insertion_top, 60.0);
    assert_eq!(snapshot.insertion_bottom, 180.0);
    assert_eq!(snapshot.comp_start_utf16, -1);
    assert_eq!(snapshot.comp_end_utf16, -1);
}

#[test]
fn delete_surrounding_code_points_respects_surrogate_pairs() {
    // "a😀b👍c":
    // 'a': 1 byte (1 utf16)
    // '😀': 4 bytes (2 utf16)
    // 'b': 1 byte (1 utf16)
    // '👍': 4 bytes (2 utf16)
    // 'c': 1 byte (1 utf16)
    let text = "a😀b👍c";
    // Selection collapsed at 'b' -> '👍' boundary (utf16 offset 3..4 covers 'b').
    assert_eq!(
        delete_surrounding_code_points_bytes(text, 3, 4, 1, 1),
        (4, 4)
    );
    assert_eq!(
        delete_surrounding_code_points_bytes(text, 3, 4, 2, 2),
        (5, 5)
    );
    // Clamps cleanly past text ends.
    assert_eq!(
        delete_surrounding_code_points_bytes(text, 3, 4, 99, 99),
        (5, 5)
    );
}

#[test]
fn commit_cursor_uses_composition_start_and_min_selection_end() {
    let composing = editor_state("a😀b", (5, 5), Some((1, 5)));
    // Replacing active composition "😀" with "hi" -> "ahib", newCursorPosition = 1 => offset 3.
    assert_eq!(
        commit_cursor_byte_offset(Some(&composing), "hi", "ahib", 1),
        3
    );
    // newCursorPosition = 0 => at start of inserted text (after 'a').
    assert_eq!(
        commit_cursor_byte_offset(Some(&composing), "hi", "ahib", 0),
        1
    );
    // Backward selection (5, 1) without composition uses min end (1) as insertion base.
    let backward = editor_state("a😀b", (5, 1), None);
    assert_eq!(
        commit_cursor_byte_offset(Some(&backward), "hi", "ahib", 2),
        4
    );
}

#[test]
fn composing_cursor_resolution_handles_all_positions() {
    assert_eq!(
        resolve_composing_cursor_bytes("hi ", "nihao", " world", 0),
        (0, 3)
    );
    assert_eq!(
        resolve_composing_cursor_bytes("hi ", "nihao", " world", 1),
        (5, 8)
    );
    assert_eq!(
        resolve_composing_cursor_bytes("hi ", "nihao", " world", 3),
        (5, 10)
    );
    assert_eq!(
        resolve_composing_cursor_bytes("hi ", "nihao", " world", -2),
        (0, 1)
    );
    assert_eq!(utf16_offset("a😀", 5), 3);
}

#[test]
fn action_wire_codes_decode_known_actions() {
    assert_eq!(
        AndroidTextAction::from_wire(TEXT_ACTION_CUT),
        Some(AndroidTextAction::Cut)
    );
    assert_eq!(
        AndroidTextAction::from_wire(TEXT_ACTION_COPY),
        Some(AndroidTextAction::Copy)
    );
    assert_eq!(
        AndroidTextAction::from_wire(TEXT_ACTION_PASTE),
        Some(AndroidTextAction::Paste)
    );
    assert_eq!(
        AndroidTextAction::from_wire(TEXT_ACTION_SELECT_ALL),
        Some(AndroidTextAction::SelectAll)
    );
    assert_eq!(AndroidTextAction::from_wire(99), None);
}

#[test]
fn action_menu_options_gate_password_and_selection_states() {
    let normal = editor_state("hello", (1, 4), None);
    assert_eq!(
        AndroidActionMenuOptions::from_editor([1, 2, 3, 4], &normal, PasteAvailability::Available),
        AndroidActionMenuOptions {
            bounds: [1, 2, 3, 4],
            can_cut: true,
            can_copy: true,
            can_paste: true,
            can_select_all: true,
        }
    );

    let mut secure = normal;
    secure.keyboard_options.keyboard_type = cranpose_ui::KeyboardType::Password;
    assert_eq!(
        AndroidActionMenuOptions::from_editor(
            [0, 0, 10, 10],
            &secure,
            PasteAvailability::Unavailable
        ),
        AndroidActionMenuOptions {
            bounds: [0, 0, 10, 10],
            can_cut: false,
            can_copy: false,
            can_paste: false,
            can_select_all: true,
        }
    );
}

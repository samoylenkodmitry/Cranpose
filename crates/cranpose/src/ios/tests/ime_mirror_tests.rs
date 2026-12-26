use cranpose_ui::{
    ImeEditorState, KeyboardOptions, KeyboardType, Point, Rect, TextMenuAction, TextMenuActions,
    TextMenuMutability, TextMenuPrivacy, TextMenuRequest,
    text_field_focus::{ImeCaretGeometry, ImeLineGeometry},
};
use cranpose_ui_graphics::ProjectiveTransform;

use super::{
    DelegateChange, ImeMirrorState, ImeOp, caret_window_rect, edit_menu_anchor_point,
    range_window_rect, selection_window_rects, shift_utf16, supports_ios_edit_menu, utf16_offset,
};

fn state(text: &str, sel: (usize, usize), composition: Option<(usize, usize)>) -> ImeEditorState {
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
fn marked_text_tracks_cjk_composition_updates_and_commits() {
    let mut mirror = ImeMirrorState::default();
    mirror.sync(state("a b", (1, 1), None));

    // Initial Pinyin preedit at caret.
    let op = mirror.set_marked_text("ni", 2, 0, isize::MAX as usize);
    assert!(matches!(
        op,
        Some(ImeOp::SetComposition(ref text, Some((2, 2)))) if text == "ni"
    ));
    assert_eq!(mirror.text, "ani b");
    assert_eq!(mirror.marked, Some((1, 3)));
    assert_eq!(mirror.sel, (3, 3));

    // Sync from app matches mirror silently without notifying input delegate.
    let synced = mirror.sync(state("ani b", (3, 3), Some((1, 3))));
    assert_eq!(synced.notify_delegate, None);

    // Update marked text with multi-byte UTF-8 and sub-clause selection.
    let op = mirror.set_marked_text("你好", 1, 1, isize::MAX as usize);
    assert!(matches!(
        op,
        Some(ImeOp::SetComposition(ref text, Some((3, 6)))) if text == "你好"
    ));
    assert_eq!(mirror.text, "a你好 b");
    assert_eq!(mirror.marked, Some((1, 7)));
    assert_eq!(mirror.sel, (4, 7));

    // Committing text via insert_text replaces the active marked range, not just sel.
    let op = mirror.insert_text("您好");
    assert!(matches!(
        op,
        Some(ImeOp::Replace(1, 7, ref text)) if text == "您好"
    ));
    assert_eq!(mirror.text, "a您好 b");
    assert_eq!(mirror.marked, None);
    assert_eq!(mirror.sel, (7, 7));
}

#[test]
fn marked_text_empty_and_unmark_semantics() {
    let mut mirror = ImeMirrorState::default();
    mirror.sync(state("hello", (5, 5), None));

    let _ = mirror.set_marked_text("wo", 2, 0, isize::MAX as usize);
    assert_eq!(mirror.text, "hellowo");
    assert_eq!(mirror.marked, Some((5, 7)));

    // Empty marked text clears the active composition span.
    let op = mirror.set_marked_text("", 0, 0, isize::MAX as usize);
    assert!(matches!(op, Some(ImeOp::SetComposition(ref s, None)) if s.is_empty()));
    assert_eq!(mirror.text, "hello");
    assert_eq!(mirror.marked, None);
    assert_eq!(mirror.sel, (5, 5));

    // Start new composition and accept via unmark_text.
    let _ = mirror.set_marked_text("!", isize::MAX as usize, 0, isize::MAX as usize);
    assert_eq!(mirror.sel, (6, 6));
    assert!(matches!(
        mirror.unmark_text(),
        Some(ImeOp::FinishComposition)
    ));
    assert_eq!(mirror.marked, None);
    assert_eq!(mirror.text, "hello!");
    assert!(mirror.unmark_text().is_none());
}

#[test]
fn sync_notifies_delegate_when_app_changes_composition_externally() {
    let mut mirror = ImeMirrorState::default();
    mirror.sync(state("abc", (3, 3), Some((0, 3))));

    let cleared = mirror.sync(state("abc", (3, 3), None));
    assert_eq!(cleared.notify_delegate, Some(DelegateChange::Text));
}

#[test]
fn edit_action_gates_respect_selection_and_password() {
    let mut mirror = ImeMirrorState::default();
    mirror.sync(state("secret", (1, 4), None));
    assert!(mirror.can_cut_or_copy());
    assert!(mirror.can_select_all());
    assert!(mirror.can_delete());
    assert_eq!(mirror.selected_slice_for_copy(), Some("ecr"));

    // Select all disables Select All.
    mirror.sync(state("secret", (0, 6), None));
    assert!(!mirror.can_select_all());

    // Password fields keep cut/copy disabled while allowing delete and select all.
    let mut secure = state("secret", (1, 4), None);
    secure.keyboard_options.keyboard_type = KeyboardType::Password;
    mirror.sync(secure);
    assert!(!mirror.can_cut_or_copy());
    assert_eq!(mirror.selected_slice_for_copy(), None);
    assert!(mirror.can_delete());
    assert!(mirror.can_select_all());
}

#[test]
fn utf16_math_handles_surrogate_pairs_and_boundaries() {
    let text = "a😀文z";
    // Offsets: 'a'(0..1), '😀'(1..5, 2 utf16), '文'(5..8, 1 utf16), 'z'(8..9)
    assert_eq!(shift_utf16(text, 0, 1), 1);
    assert_eq!(shift_utf16(text, 1, 1), 1); // cannot split surrogate pair
    assert_eq!(shift_utf16(text, 1, 2), 5);
    assert_eq!(shift_utf16(text, 5, -2), 1);
    assert_eq!(utf16_offset(text, 1, 8), 3);
    assert_eq!(utf16_offset(text, 8, 1), -3);
}

#[test]
fn selection_rect_uses_caret_geom_and_falls_back_to_field_bounds() {
    let geom = ImeCaretGeometry::single_line(
        vec![10.0, 20.0, 34.0],
        50.0,
        22.0,
        ProjectiveTransform::identity(),
    );
    let bounds = Rect {
        x: 8.0,
        y: 48.0,
        width: 180.0,
        height: 60.0,
    };

    let sel = range_window_rect(Some(&geom), Some(bounds), "ab", 1, 2).expect("range rect");
    assert_eq!(
        sel,
        Rect {
            x: 20.0,
            y: 50.0,
            width: 14.0,
            height: 22.0,
        }
    );

    let caret = caret_window_rect(Some(&geom), Some(bounds), "ab", 1).expect("caret rect");
    assert_eq!(
        caret,
        Rect {
            x: 20.0,
            y: 50.0,
            width: 2.0,
            height: 22.0,
        }
    );

    // Multi-line fields have missing caret_geom only before layout and fall back to field_bounds.
    assert_eq!(
        range_window_rect(None, Some(bounds), "line1\nline2", 1, 8),
        Some(bounds)
    );
}

#[test]
fn selection_window_rects_split_multiline_ranges_and_gate_edit_menu_requests() {
    let geom = ImeCaretGeometry::multi_line(
        vec![10.0, 20.0, 30.0, 10.0, 24.0, 38.0],
        vec![
            ImeLineGeometry {
                char_start: 0,
                char_end: 2,
                top: 10.0,
                height: 20.0,
                left: 10.0,
                right: 30.0,
            },
            ImeLineGeometry {
                char_start: 3,
                char_end: 5,
                top: 32.0,
                height: 20.0,
                left: 10.0,
                right: 38.0,
            },
        ],
        vec![0, 0, 0, 1, 1, 1],
        10.0,
        20.0,
        ProjectiveTransform::identity(),
    );
    let rects = selection_window_rects(Some(&geom), None, "ab\ncd", 1, 4);
    assert_eq!(
        rects,
        vec![
            Rect {
                x: 20.0,
                y: 10.0,
                width: 10.0,
                height: 20.0,
            },
            Rect {
                x: 10.0,
                y: 32.0,
                width: 14.0,
                height: 20.0,
            },
        ]
    );

    let editable_request = TextMenuRequest {
        anchor_rect: rects[0],
        pointer_position: None,
        actions: TextMenuActions::EMPTY.with(TextMenuAction::Copy),
        mutability: TextMenuMutability::Editable,
        privacy: TextMenuPrivacy::Plain,
    };
    assert!(supports_ios_edit_menu(editable_request));
    assert_eq!(
        edit_menu_anchor_point(editable_request),
        Point::new(25.0, 20.0)
    );

    let readonly_request = TextMenuRequest {
        mutability: TextMenuMutability::ReadOnly,
        ..editable_request
    };
    assert!(!supports_ios_edit_menu(readonly_request));

    let undo_only = TextMenuRequest {
        actions: TextMenuActions::EMPTY.with(TextMenuAction::Undo),
        ..editable_request
    };
    assert!(!supports_ios_edit_menu(undo_only));
}

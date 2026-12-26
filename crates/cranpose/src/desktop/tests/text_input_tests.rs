use cranpose_app_shell::ImeEditorState;
use cranpose_ui::{
    KeyboardCapitalization, KeyboardOptions, KeyboardType, Rect, text_field_focus::ImeCaretGeometry,
};
use winit::window::{ImeEnableRequest, ImeHint, ImePurpose};

use super::{
    DesktopImeRect, DesktopImeState, DesktopImeTracker, FieldSensitivity, ImeFieldSnapshot,
    compute_ime_state, ime_capabilities, ime_cursor_area, ime_hint, ime_purpose,
};

fn sample_editor(text: &str, start: usize, end: usize) -> ImeEditorState {
    ImeEditorState {
        text: text.to_owned(),
        selection_start: start,
        selection_end: end,
        composition: None,
        single_line: true,
        keyboard_options: KeyboardOptions::default(),
    }
}

#[test]
fn ime_capabilities_enable_cursor_area_and_hint_and_purpose() {
    let caps = ime_capabilities();
    assert!(caps.cursor_area(), "cursor_area capability must be enabled");
    assert!(
        caps.hint_and_purpose(),
        "hint_and_purpose capability must be enabled"
    );
    let enable = ImeEnableRequest::new(caps, DesktopImeState::fallback().to_request_data());
    assert!(
        enable.is_some(),
        "fallback IME state must satisfy enabled capabilities"
    );
}

#[test]
fn ime_purpose_maps_password_and_typed_keyboards() {
    assert_eq!(
        ime_purpose(KeyboardType::Password, FieldSensitivity::Normal),
        ImePurpose::Password,
        "password keyboard type maps to Password"
    );
    assert_eq!(
        ime_purpose(KeyboardType::Text, FieldSensitivity::Password),
        ImePurpose::Password,
        "password semantics flag maps Text field to Password"
    );
    assert_eq!(
        ime_purpose(KeyboardType::NumberPassword, FieldSensitivity::Password),
        ImePurpose::Pin,
        "number password maps to Pin"
    );
    assert_eq!(
        ime_purpose(KeyboardType::Number, FieldSensitivity::Normal),
        ImePurpose::Number,
        "number maps to Number"
    );
    assert_eq!(
        ime_purpose(KeyboardType::Decimal, FieldSensitivity::Normal),
        ImePurpose::Number,
        "decimal maps to Number"
    );
    assert_eq!(
        ime_purpose(KeyboardType::Phone, FieldSensitivity::Normal),
        ImePurpose::Phone,
        "phone maps to Phone"
    );
    assert_eq!(
        ime_purpose(KeyboardType::Uri, FieldSensitivity::Normal),
        ImePurpose::Url,
        "uri maps to Url"
    );
    assert_eq!(
        ime_purpose(KeyboardType::Email, FieldSensitivity::Normal),
        ImePurpose::Email,
        "email maps to Email"
    );
    assert_eq!(
        ime_purpose(KeyboardType::Text, FieldSensitivity::Normal),
        ImePurpose::Normal,
        "plain text maps to Normal"
    );
}

#[test]
fn ime_hint_marks_passwords_sensitive_and_normal_fields_appropriately() {
    let mut normal = sample_editor("hello", 5, 5);
    normal.single_line = false;
    normal.keyboard_options.capitalization = KeyboardCapitalization::Sentences;
    let normal_hint = ime_hint(&normal, FieldSensitivity::Normal);
    assert!(
        normal_hint.contains(ImeHint::COMPLETION | ImeHint::SPELLCHECK),
        "auto-correcting field enables completion and spellcheck"
    );
    assert!(
        normal_hint.contains(ImeHint::AUTO_CAPITALIZATION),
        "sentence capitalization maps to AUTO_CAPITALIZATION"
    );
    assert!(
        normal_hint.contains(ImeHint::MULTILINE),
        "multi-line field sets MULTILINE"
    );
    assert!(
        !normal_hint.contains(ImeHint::SENSITIVE_DATA),
        "normal field is not sensitive"
    );

    let password_hint = ime_hint(&normal, FieldSensitivity::Password);
    assert!(
        password_hint.contains(ImeHint::HIDDEN_TEXT | ImeHint::SENSITIVE_DATA),
        "password field sets hidden and sensitive hints"
    );
    assert!(
        !password_hint.contains(ImeHint::COMPLETION | ImeHint::SPELLCHECK),
        "password field suppresses completion and spellcheck"
    );
}

#[test]
fn ime_cursor_area_converts_utf8_byte_offsets_and_prefers_composition() {
    // "éa" is 3 UTF-8 bytes ('é' = 2 bytes, 'a' = 1 byte) and 2 Unicode scalars.
    let mut editor = sample_editor("éa", 2, 3);
    let geometry = ImeCaretGeometry {
        caret_xs: vec![100.0, 112.0, 122.0],
        top: 54.0,
        line_height: 18.0,
        ..ImeCaretGeometry::default()
    };
    let area = ime_cursor_area(&ImeFieldSnapshot {
        editor: &editor,
        caret_geometry: Some(&geometry),
        caret_window_rect: None,
        field_bounds: None,
        sensitivity: FieldSensitivity::Normal,
    });
    assert_eq!(area.x().to_bits(), 112.0_f32.to_bits(), "x after 'é'");
    assert_eq!(area.y().to_bits(), 54.0_f32.to_bits(), "y with translation");
    assert_eq!(area.width().to_bits(), 10.0_f32.to_bits(), "width of 'a'");
    assert_eq!(area.height().to_bits(), 18.0_f32.to_bits(), "line height");

    // When composition is active, cursor area covers the preedit range.
    editor.composition = Some((0, 2));
    let comp_area = ime_cursor_area(&ImeFieldSnapshot {
        editor: &editor,
        caret_geometry: Some(&geometry),
        caret_window_rect: None,
        field_bounds: None,
        sensitivity: FieldSensitivity::Normal,
    });
    assert_eq!(
        comp_area.x().to_bits(),
        100.0_f32.to_bits(),
        "composition starts at char 0"
    );
    assert_eq!(
        comp_area.width().to_bits(),
        12.0_f32.to_bits(),
        "composition covers 'é'"
    );
}

#[test]
fn ime_cursor_area_falls_back_to_multiline_caret_then_field_bounds() {
    let editor = sample_editor("line1\nline2", 8, 8);
    let caret_rect = Rect {
        x: 40.0,
        y: 88.0,
        width: 2.0,
        height: 16.0,
    };
    let bounds = Rect {
        x: 10.0,
        y: 20.0,
        width: 200.0,
        height: 120.0,
    };

    let from_caret = ime_cursor_area(&ImeFieldSnapshot {
        editor: &editor,
        caret_geometry: None,
        caret_window_rect: Some(caret_rect),
        field_bounds: Some(bounds),
        sensitivity: FieldSensitivity::Normal,
    });
    assert_eq!(
        from_caret,
        DesktopImeRect::from_rect(caret_rect).expect("valid caret rect"),
        "multiline caret window rect takes precedence over full field bounds"
    );

    let from_bounds = ime_cursor_area(&ImeFieldSnapshot {
        editor: &editor,
        caret_geometry: None,
        caret_window_rect: None,
        field_bounds: Some(bounds),
        sensitivity: FieldSensitivity::Normal,
    });
    assert_eq!(
        from_bounds,
        DesktopImeRect::from_rect(bounds).expect("valid field bounds"),
        "field bounds used when caret rect is unavailable"
    );
}

#[test]
fn tracker_deduplicates_unchanged_updates_and_sends_minimal_diffs() {
    let tracker = DesktopImeTracker::default();
    assert!(
        !tracker.needs_sync(0, 0),
        "disabled tracker does zero work per frame"
    );

    let editor = sample_editor("hello", 0, 0);
    let initial = compute_ime_state(&ImeFieldSnapshot {
        editor: &editor,
        caret_geometry: None,
        caret_window_rect: Some(Rect {
            x: 10.0,
            y: 20.0,
            width: 2.0,
            height: 18.0,
        }),
        field_bounds: None,
        sensitivity: FieldSensitivity::Normal,
    });
    tracker.on_enabled(initial);
    assert!(
        tracker.needs_sync(0, 0),
        "freshly enabled tracker syncs once"
    );
    assert!(
        tracker.plan_update(initial, 0, 0).is_none(),
        "identical state emits no redundant winit Update"
    );
    assert!(
        !tracker.needs_sync(0, 0),
        "steady frames without edits or layer moves skip sync"
    );

    // Moving the caret emits only cursor_area, not hint_and_purpose.
    let moved = compute_ime_state(&ImeFieldSnapshot {
        editor: &editor,
        caret_geometry: None,
        caret_window_rect: Some(Rect {
            x: 44.0,
            y: 20.0,
            width: 2.0,
            height: 18.0,
        }),
        field_bounds: None,
        sensitivity: FieldSensitivity::Normal,
    });
    assert!(tracker.needs_sync(1, 0), "edit count bump triggers sync");
    let move_diff = tracker
        .plan_update(moved, 1, 0)
        .expect("caret move produces an IME update");
    assert!(
        move_diff.cursor_area.is_some(),
        "caret move sends cursor_area"
    );
    assert!(
        move_diff.hint_and_purpose.is_none(),
        "unchanged purpose is omitted from diff"
    );
    assert!(
        tracker.plan_update(moved, 1, 0).is_none(),
        "repeated caret state is deduplicated"
    );

    // Tabbing directly into a password field (AlreadyEnabled) updates purpose and hint.
    tracker.on_already_enabled();
    let password_state = compute_ime_state(&ImeFieldSnapshot {
        editor: &editor,
        caret_geometry: None,
        caret_window_rect: Some(Rect {
            x: 44.0,
            y: 20.0,
            width: 2.0,
            height: 18.0,
        }),
        field_bounds: None,
        sensitivity: FieldSensitivity::Password,
    });
    let pw_diff = tracker
        .plan_update(password_state, 2, 0)
        .expect("switching to password field sends hint_and_purpose update");
    assert!(
        pw_diff.cursor_area.is_none(),
        "unchanged cursor_area is omitted"
    );
    let (hint, purpose) = pw_diff
        .hint_and_purpose
        .expect("hint_and_purpose included for password switch");
    assert_eq!(
        purpose,
        ImePurpose::Password,
        "purpose switches to Password"
    );
    assert!(
        hint.contains(ImeHint::SENSITIVE_DATA),
        "hint switches to sensitive data"
    );

    tracker.on_disabled();
    assert!(
        !tracker.needs_sync(3, 1),
        "disabled tracker ignores subsequent edits and scrolls"
    );
}

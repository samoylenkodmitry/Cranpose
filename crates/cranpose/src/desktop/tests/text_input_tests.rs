use cranpose_app_shell::ImeEditorState;
use cranpose_foundation::text::TextRange;
use cranpose_ui::{KeyboardCapitalization, KeyboardOptions, KeyboardType, Rect};
use winit::{
    dpi::{PhysicalPosition, PhysicalSize},
    window::{ImeEnableRequest, ImeHint, ImePurpose},
};

use super::{
    DesktopImeState, DesktopImeTracker, FieldSensitivity, ImeFieldSnapshot, WindowScale,
    compute_ime_state, edited_range, ime_capabilities, ime_hint, ime_purpose,
};

fn caret_at(x: f32) -> Rect {
    Rect {
        x,
        y: 20.0,
        width: 2.0,
        height: 18.0,
    }
}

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
    let enable = ImeEnableRequest::new(
        caps,
        DesktopImeState::fallback(WindowScale::new(1.0)).to_request_data(),
    );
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
fn an_input_method_keeps_clear_of_the_composed_text_or_of_the_selection() {
    let mut editor = sample_editor("éa", 2, 3);
    assert_eq!(edited_range(&editor), TextRange::new(2, 3));
    editor.composition = Some((0, 2));
    assert_eq!(edited_range(&editor), TextRange::new(0, 2));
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
        area: Some(caret_at(10.0)),
        sensitivity: FieldSensitivity::Normal,
        scale: WindowScale::new(1.0),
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
    let moved_editor = sample_editor("hello", 3, 3);
    let moved = compute_ime_state(&ImeFieldSnapshot {
        editor: &moved_editor,
        area: Some(caret_at(40.0)),
        sensitivity: FieldSensitivity::Normal,
        scale: WindowScale::new(1.0),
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
        editor: &moved_editor,
        area: Some(caret_at(40.0)),
        sensitivity: FieldSensitivity::Password,
        scale: WindowScale::new(1.0),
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

#[test]
fn caret_area_follows_the_scale_of_the_window() {
    let editor = sample_editor("hello", 3, 3);
    let state_at = |scale: f64| {
        compute_ime_state(&ImeFieldSnapshot {
            editor: &editor,
            area: Some(caret_at(40.0)),
            sensitivity: FieldSensitivity::Normal,
            scale: WindowScale::new(scale),
        })
    };
    let tracker = DesktopImeTracker::default();
    tracker.on_enabled(state_at(1.0));

    // A desktop that scales the window by its own factor places the caret's
    // area by that factor, whatever scale winit gives the window.
    assert_eq!(
        tracker
            .plan_update(state_at(1.5), 1, 0)
            .and_then(|update| update.cursor_area),
        Some((
            PhysicalPosition::new(60, 30).into(),
            PhysicalSize::new(3, 27).into()
        )),
        "a new scale sends the area again, in pixels"
    );
}

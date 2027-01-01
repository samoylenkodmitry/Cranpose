use cranpose_app_shell::ImeEditorState;
use cranpose_ui::{
    KeyboardCapitalization, KeyboardOptions, KeyboardType, Rect,
    text_field_focus::{ImeCaretGeometry, ImeLineGeometry},
};
use cranpose_ui_graphics::ProjectiveTransform;
use winit::{
    dpi::{PhysicalPosition, PhysicalSize},
    window::{ImeEnableRequest, ImeHint, ImePurpose},
};

use super::{
    DesktopImeRect, DesktopImeState, DesktopImeTracker, FieldSensitivity, ImeFieldSnapshot,
    WindowScale, compute_ime_state, ime_capabilities, ime_cursor_area, ime_hint, ime_purpose,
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
fn ime_cursor_area_converts_utf8_byte_offsets_and_prefers_composition() {
    // "éa" is 3 UTF-8 bytes ('é' = 2 bytes, 'a' = 1 byte) and 2 Unicode scalars.
    let mut editor = sample_editor("éa", 2, 3);
    let geometry = ImeCaretGeometry::single_line(
        vec![100.0, 112.0, 122.0],
        54.0,
        18.0,
        ProjectiveTransform::identity(),
    );
    assert_eq!(
        geometry.caret_xs().len(),
        3,
        "single-line geometry stores caret x for each character boundary"
    );
    let area = ime_cursor_area(&ImeFieldSnapshot {
        editor: &editor,
        caret_geometry: Some(&geometry),
        field_bounds: None,
        sensitivity: FieldSensitivity::Normal,
        scale: WindowScale::new(1.0),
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
        field_bounds: None,
        sensitivity: FieldSensitivity::Normal,
        scale: WindowScale::new(1.0),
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
fn ime_cursor_area_tracks_multiline_caret_geometry_and_falls_back_to_field_bounds() {
    // "ab\ncd": char 0='a', 1='b', 2='\n', 3='c', 4='d', 5=end.
    let editor = sample_editor("ab\ncd", 4, 4);
    let geometry = ImeCaretGeometry::multi_line(
        vec![10.0, 20.0, 30.0, 10.0, 22.0, 34.0],
        vec![
            ImeLineGeometry {
                char_start: 0,
                char_end: 2,
                top: 20.0,
                height: 18.0,
                left: 10.0,
                right: 30.0,
            },
            ImeLineGeometry {
                char_start: 3,
                char_end: 5,
                top: 40.0,
                height: 18.0,
                left: 10.0,
                right: 34.0,
            },
        ],
        vec![0, 0, 0, 1, 1, 1],
        20.0,
        18.0,
        ProjectiveTransform::identity(),
    );
    assert_eq!(geometry.lines().len(), 2, "two visual lines recorded");
    assert_eq!(geometry.caret_lines()[4], 1, "char 4 sits on line 1");
    assert_eq!(
        geometry.selection_rects(0, 5).len(),
        2,
        "cross-line selection yields one rect per visual line"
    );

    let bounds = Rect {
        x: 10.0,
        y: 20.0,
        width: 200.0,
        height: 120.0,
    };

    let from_multiline = ime_cursor_area(&ImeFieldSnapshot {
        editor: &editor,
        caret_geometry: Some(&geometry),
        field_bounds: Some(bounds),
        sensitivity: FieldSensitivity::Normal,
        scale: WindowScale::new(1.0),
    });
    assert_eq!(
        from_multiline.x().to_bits(),
        22.0_f32.to_bits(),
        "multiline caret uses line 1 x"
    );
    assert_eq!(
        from_multiline.y().to_bits(),
        40.0_f32.to_bits(),
        "multiline caret uses line 1 top"
    );
    assert_eq!(
        from_multiline.height().to_bits(),
        18.0_f32.to_bits(),
        "multiline caret uses line 1 height"
    );

    let from_bounds = ime_cursor_area(&ImeFieldSnapshot {
        editor: &editor,
        caret_geometry: None,
        field_bounds: Some(bounds),
        sensitivity: FieldSensitivity::Normal,
        scale: WindowScale::new(1.0),
    });
    assert_eq!(
        from_bounds,
        DesktopImeRect::from_rect(bounds).expect("valid field bounds"),
        "field bounds used when caret geometry is unavailable"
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
    let initial_geometry = ImeCaretGeometry::single_line(
        vec![10.0, 20.0, 30.0, 40.0, 50.0, 60.0],
        20.0,
        18.0,
        ProjectiveTransform::identity(),
    );
    let initial = compute_ime_state(&ImeFieldSnapshot {
        editor: &editor,
        caret_geometry: Some(&initial_geometry),
        field_bounds: None,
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
        caret_geometry: Some(&initial_geometry),
        field_bounds: None,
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
        caret_geometry: Some(&initial_geometry),
        field_bounds: None,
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
    let geometry = ImeCaretGeometry::single_line(
        vec![10.0, 20.0, 30.0, 40.0, 50.0, 60.0],
        20.0,
        18.0,
        ProjectiveTransform::identity(),
    );
    let state_at = |scale: f64| {
        compute_ime_state(&ImeFieldSnapshot {
            editor: &editor,
            caret_geometry: Some(&geometry),
            field_bounds: None,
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

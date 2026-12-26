use std::{cell::Cell, rc::Rc};

use cranpose_app_shell::{AppShell, FrameUpdateResult, Key, KeyEvent, KeyEventType, Modifiers};
use cranpose_render_wgpu::WgpuRenderer;
use cranpose_ui::{
    BasicSecureTextField, BasicTextField, Modifier, Point, PointerButton, Rect,
    SecureTextFieldOptions, Text, TextFieldState, TextRange, TextStyle,
    text_field_focus::TextContextMenuKind,
    widgets::{SelectionContainer, local_selection_registrar},
};

use super::{
    EditableFieldCapabilities, ReadOnlySelectionCapabilities, TextEditMenuModel, TextEditTarget,
    TextMenuAction, anchor_from_rect, build_menu_model, build_menu_model_for_kind,
    capitalize_words, context_menu_anchor_for_keyboard, dispatch_text_menu_action,
    is_context_menu_shortcut, transform_text,
};

fn editable_model(caps: EditableFieldCapabilities) -> TextEditMenuModel {
    TextEditMenuModel::new(TextEditTarget::Editable(caps))
}

#[test]
fn editable_menu_model_gates_actions_by_selection_clipboard_and_history() {
    let collapsed = editable_model(EditableFieldCapabilities {
        has_selection: false,
        has_text: true,
        all_selected: false,
        is_password: false,
        clipboard_has_text: false,
        can_undo: false,
        can_redo: true,
    });
    assert!(collapsed.is_editable(), "editable model reports editable");
    assert!(
        !collapsed.is_enabled(TextMenuAction::Cut),
        "no cut at caret"
    );
    assert!(
        !collapsed.is_enabled(TextMenuAction::Copy),
        "no copy at caret"
    );
    assert!(
        !collapsed.is_enabled(TextMenuAction::Paste),
        "no paste when clipboard empty"
    );
    assert!(
        !collapsed.is_enabled(TextMenuAction::Delete),
        "no delete at caret"
    );
    assert!(
        collapsed.is_enabled(TextMenuAction::SelectAll),
        "select all enabled when text exists and not all selected"
    );
    assert!(
        !collapsed.is_enabled(TextMenuAction::Undo),
        "undo reflects can_undo=false"
    );
    assert!(
        collapsed.is_enabled(TextMenuAction::Redo),
        "redo reflects can_redo=true"
    );
    assert!(
        !collapsed.is_enabled(TextMenuAction::TransformUppercase),
        "transforms require non-empty selection"
    );

    let ranged = editable_model(EditableFieldCapabilities {
        has_selection: true,
        has_text: true,
        all_selected: true,
        is_password: false,
        clipboard_has_text: true,
        can_undo: true,
        can_redo: false,
    });
    for action in [
        TextMenuAction::Undo,
        TextMenuAction::Cut,
        TextMenuAction::Copy,
        TextMenuAction::Paste,
        TextMenuAction::Delete,
        TextMenuAction::TransformUppercase,
        TextMenuAction::TransformLowercase,
        TextMenuAction::TransformCapitalize,
    ] {
        assert!(
            ranged.is_enabled(action),
            "ranged editable selection enables {action:?}"
        );
    }
    assert!(
        !ranged.is_enabled(TextMenuAction::SelectAll),
        "select all disabled once whole text is selected"
    );
    assert!(
        !ranged.is_enabled(TextMenuAction::Redo),
        "redo reflects can_redo=false"
    );
}

#[test]
fn password_field_disables_copy_cut_and_transforms() {
    let secret = editable_model(EditableFieldCapabilities {
        has_selection: true,
        has_text: true,
        all_selected: false,
        is_password: true,
        clipboard_has_text: true,
        can_undo: true,
        can_redo: false,
    });
    assert!(
        !secret.is_enabled(TextMenuAction::Cut),
        "password field disables Cut"
    );
    assert!(
        !secret.is_enabled(TextMenuAction::Copy),
        "password field disables Copy"
    );
    assert!(
        !secret.is_enabled(TextMenuAction::TransformUppercase),
        "password field disables Uppercase"
    );
    assert!(
        !secret.is_enabled(TextMenuAction::TransformLowercase),
        "password field disables Lowercase"
    );
    assert!(
        !secret.is_enabled(TextMenuAction::TransformCapitalize),
        "password field disables Capitalize"
    );
    assert!(
        secret.is_enabled(TextMenuAction::Paste),
        "password field still allows Paste"
    );
    assert!(
        secret.is_enabled(TextMenuAction::Delete),
        "password field still allows Delete of selected characters"
    );
    assert!(
        secret.is_enabled(TextMenuAction::SelectAll),
        "password field still allows Select All"
    );
}

#[test]
fn readonly_selection_model_only_enables_copy_and_select_all() {
    let model = TextEditMenuModel::new(TextEditTarget::ReadOnlySelection(
        ReadOnlySelectionCapabilities {
            has_selection: true,
            can_select_all: true,
        },
    ));
    assert!(!model.is_editable(), "read-only model is not editable");
    assert!(
        model.is_enabled(TextMenuAction::Copy),
        "read-only selection allows Copy"
    );
    assert!(
        model.is_enabled(TextMenuAction::SelectAll),
        "read-only selection allows Select All"
    );
    for forbidden in [
        TextMenuAction::Undo,
        TextMenuAction::Redo,
        TextMenuAction::Cut,
        TextMenuAction::Paste,
        TextMenuAction::Delete,
        TextMenuAction::TransformUppercase,
        TextMenuAction::TransformLowercase,
        TextMenuAction::TransformCapitalize,
    ] {
        assert!(
            !model.is_enabled(forbidden),
            "read-only selection forbids {forbidden:?}"
        );
    }
}

#[test]
fn command_ids_round_trip_and_reject_zero() {
    assert_eq!(
        TextMenuAction::from_command_id(0),
        None,
        "0 represents cancelled Win32 TrackPopupMenuEx"
    );
    for action in [
        TextMenuAction::Undo,
        TextMenuAction::Redo,
        TextMenuAction::Cut,
        TextMenuAction::Copy,
        TextMenuAction::Paste,
        TextMenuAction::Delete,
        TextMenuAction::SelectAll,
        TextMenuAction::TransformUppercase,
        TextMenuAction::TransformLowercase,
        TextMenuAction::TransformCapitalize,
    ] {
        let id = action.command_id();
        assert_ne!(id, 0, "command id must be non-zero for {action:?}");
        assert_eq!(
            TextMenuAction::from_command_id(id),
            Some(action),
            "command id round-trips for {action:?}"
        );
    }
}

#[test]
fn text_transformations_handle_ascii_punctuation_and_unicode() {
    assert_eq!(
        transform_text("hello world", TextMenuAction::TransformUppercase).as_deref(),
        Some("HELLO WORLD"),
        "uppercase transforms ASCII"
    );
    assert_eq!(
        transform_text("HeLLo ÜBER", TextMenuAction::TransformLowercase).as_deref(),
        Some("hello über"),
        "lowercase transforms Unicode"
    );
    assert_eq!(
        capitalize_words("hELLO wORLD-fOO_bar über café"),
        "Hello World-Foo_Bar Über Café",
        "capitalize title-cases words across punctuation and Unicode"
    );
    assert_eq!(
        transform_text("abc", TextMenuAction::Copy),
        None,
        "non-transform action returns None"
    );
}

#[test]
fn context_menu_keyboard_shortcut_matches_menu_and_shift_f10_only() {
    let menu_down = KeyEvent::new(Key::Menu, "", Modifiers::NONE, KeyEventType::KeyDown);
    let menu_up = KeyEvent::new(Key::Menu, "", Modifiers::NONE, KeyEventType::KeyUp);
    let shift_f10 = KeyEvent::new(Key::F10, "", Modifiers::SHIFT, KeyEventType::KeyDown);
    let plain_f10 = KeyEvent::new(Key::F10, "", Modifiers::NONE, KeyEventType::KeyDown);
    let ctrl_shift_f10 = KeyEvent::new(
        Key::F10,
        "",
        Modifiers {
            shift: true,
            ctrl: true,
            ..Modifiers::NONE
        },
        KeyEventType::KeyDown,
    );

    assert!(is_context_menu_shortcut(&menu_down), "Key::Menu opens menu");
    assert!(!is_context_menu_shortcut(&menu_up), "KeyUp ignored");
    assert!(is_context_menu_shortcut(&shift_f10), "Shift+F10 opens menu");
    assert!(
        !is_context_menu_shortcut(&plain_f10),
        "plain F10 does not open menu"
    );
    assert!(
        !is_context_menu_shortcut(&ctrl_shift_f10),
        "Ctrl+Shift+F10 does not open menu"
    );
    assert_eq!(
        anchor_from_rect(Rect {
            x: 10.0,
            y: 20.0,
            width: 4.0,
            height: 18.0,
        }),
        Point::new(10.0, 38.0),
        "keyboard context menu anchors at bottom-left of caret rect"
    );
}

fn build_text_field_shell(initial: &'static str) -> (AppShell<WgpuRenderer>, TextFieldState) {
    let slot: Rc<Cell<Option<TextFieldState>>> = Rc::default();
    let captured = Rc::clone(&slot);
    let mut shell = AppShell::new(
        WgpuRenderer::new(&[]),
        cranpose_core::location_key(file!(), line!(), column!()),
        move || {
            let state =
                cranpose_core::remember(|| TextFieldState::new(initial)).with(|state| *state);
            captured.set(Some(state));
            BasicTextField(
                state,
                Modifier::empty().offset(20.0, 20.0).width(240.0),
                TextStyle::default(),
            );
        },
    );
    shell.set_buffer_size(400, 200);
    shell.set_viewport(400.0, 200.0);
    let _: FrameUpdateResult = shell.update();
    (shell, slot.get().expect("text field composed"))
}

#[test]
fn surface_dispatch_executes_edit_actions_transforms_and_native_menu_request() {
    let (mut shell, state) = build_text_field_shell("hello world");
    shell.primary().enable_native_text_context_menu();

    // Right-clicking the text field requests a native editable context menu
    // and focuses the field without opening the in-tree clicked capsule.
    let _: bool = shell.set_cursor(40.0, 28.0);
    let _: bool = shell
        .primary()
        .mouse_button_pressed(PointerButton::Secondary);
    let request = shell
        .primary()
        .take_pending_text_context_menu()
        .expect("right-click on BasicTextField requests native context menu");
    assert_eq!(
        request.kind,
        TextContextMenuKind::EditableField,
        "request targets editable field"
    );
    let _: bool = shell
        .primary()
        .mouse_button_released(PointerButton::Secondary);

    state.set_selection(TextRange::new(0, 5));
    let model = build_menu_model_for_kind(&mut shell.primary(), request.kind)
        .expect("focused field yields menu model for EditableField request");
    let keyboard_anchor = context_menu_anchor_for_keyboard(&mut shell.primary(), Some((1.0, 2.0)))
        .expect("focused field computes keyboard context menu anchor");
    assert!(
        keyboard_anchor.x >= 20.0 && keyboard_anchor.y >= 20.0,
        "keyboard anchor resolves inside field bounds, got {keyboard_anchor:?}"
    );
    assert!(
        model.is_enabled(TextMenuAction::Copy),
        "Copy enabled on selected range"
    );
    assert!(
        model.is_enabled(TextMenuAction::TransformUppercase),
        "Transform enabled on selected range"
    );

    assert!(
        dispatch_text_menu_action(&mut shell.primary(), TextMenuAction::TransformUppercase),
        "uppercase transform succeeds"
    );
    assert_eq!(state.text(), "HELLO world", "selected range uppercased");
    assert_eq!(
        state.selection(),
        TextRange::new(0, 5),
        "selection preserved after transform"
    );

    assert!(
        dispatch_text_menu_action(&mut shell.primary(), TextMenuAction::Copy),
        "copy succeeds"
    );
    assert_eq!(
        shell.primary().clipboard_read_text().as_deref(),
        Some("HELLO"),
        "clipboard holds copied text"
    );

    assert!(
        dispatch_text_menu_action(&mut shell.primary(), TextMenuAction::Delete),
        "delete removes selected text"
    );
    assert_eq!(state.text(), " world", "selected text deleted");

    assert!(
        dispatch_text_menu_action(&mut shell.primary(), TextMenuAction::Undo),
        "undo restores deleted text"
    );
    assert_eq!(state.text(), "HELLO world", "undo restored text");

    assert!(
        dispatch_text_menu_action(&mut shell.primary(), TextMenuAction::Redo),
        "redo reapplies deletion"
    );
    assert_eq!(state.text(), " world", "redo reapplied deletion");

    assert!(
        dispatch_text_menu_action(&mut shell.primary(), TextMenuAction::SelectAll),
        "select all succeeds"
    );
    assert_eq!(
        state.selection(),
        TextRange::new(0, " world".len()),
        "select all selects entire field"
    );

    assert!(
        dispatch_text_menu_action(&mut shell.primary(), TextMenuAction::Paste),
        "paste replaces selection with clipboard text"
    );
    assert_eq!(state.text(), "HELLO", "pasted clipboard text");
}

#[test]
fn secure_text_field_refuses_copy_cut_and_transform_via_dispatch() {
    let slot: Rc<Cell<Option<TextFieldState>>> = Rc::default();
    let captured = Rc::clone(&slot);
    let mut shell = AppShell::new(
        WgpuRenderer::new(&[]),
        cranpose_core::location_key(file!(), line!(), column!()),
        move || {
            let state =
                cranpose_core::remember(|| TextFieldState::new("secret")).with(|state| *state);
            captured.set(Some(state));
            BasicSecureTextField(
                state,
                Modifier::empty().offset(20.0, 20.0).width(240.0),
                SecureTextFieldOptions::default(),
            );
        },
    );
    shell.set_buffer_size(400, 200);
    shell.set_viewport(400.0, 200.0);
    let _: FrameUpdateResult = shell.update();
    let state = slot.get().expect("secure field composed");

    let _: bool = shell.set_cursor(40.0, 28.0);
    let _: bool = shell.pointer_pressed();
    let _: bool = shell.pointer_released();
    state.set_selection(TextRange::new(0, 6));

    let model = build_menu_model(&mut shell.primary()).expect("focused secure field has model");
    assert!(
        !model.is_enabled(TextMenuAction::Copy),
        "secure field disables Copy"
    );
    assert!(
        !model.is_enabled(TextMenuAction::Cut),
        "secure field disables Cut"
    );
    assert!(
        !dispatch_text_menu_action(&mut shell.primary(), TextMenuAction::Copy),
        "Copy dispatch rejected on secure field"
    );
    assert!(
        !dispatch_text_menu_action(&mut shell.primary(), TextMenuAction::TransformUppercase),
        "Transform dispatch rejected on secure field"
    );
    assert_eq!(
        state.text(),
        "secret",
        "secure text unchanged by refused transform"
    );
}

#[test]
fn readonly_selection_container_supports_native_menu_copy_and_select_all() {
    let registrar_slot = Rc::new(std::cell::RefCell::new(None));
    let captured = Rc::clone(&registrar_slot);
    let mut shell = AppShell::new(
        WgpuRenderer::new(&[]),
        cranpose_core::location_key(file!(), line!(), column!()),
        move || {
            let captured_inner = Rc::clone(&captured);
            SelectionContainer(Modifier::empty().offset(20.0, 20.0), move || {
                *captured_inner.borrow_mut() = local_selection_registrar().current();
                Text("copyable prose", Modifier::empty(), TextStyle::default());
            });
        },
    );
    shell.set_buffer_size(400, 200);
    shell.set_viewport(400.0, 200.0);
    let _: FrameUpdateResult = shell.update();
    shell.primary().enable_native_text_context_menu();

    let registrar = registrar_slot
        .borrow()
        .clone()
        .expect("SelectionContainer provided registrar");
    shell
        .app_context()
        .enter(|| registrar.select(TextRange::new(0, 8)));

    let model =
        build_menu_model(&mut shell.primary()).expect("active SelectionContainer yields model");
    assert!(!model.is_editable(), "SelectionContainer is read-only");
    assert!(
        model.is_enabled(TextMenuAction::Copy),
        "Copy enabled on selected range"
    );
    assert!(
        model.is_enabled(TextMenuAction::SelectAll),
        "SelectAll enabled when selection is partial"
    );

    assert!(
        dispatch_text_menu_action(&mut shell.primary(), TextMenuAction::Copy),
        "Copy copies selected read-only text"
    );
    assert_eq!(
        shell.primary().clipboard_read_text().as_deref(),
        Some("copyable"),
        "clipboard received SelectionContainer slice"
    );

    assert!(
        dispatch_text_menu_action(&mut shell.primary(), TextMenuAction::SelectAll),
        "SelectAll selects full SelectionContainer text"
    );
    assert!(
        dispatch_text_menu_action(&mut shell.primary(), TextMenuAction::Copy),
        "Copy copies full text after SelectAll"
    );
    assert_eq!(
        shell.primary().clipboard_read_text().as_deref(),
        Some("copyable prose"),
        "clipboard received entire SelectionContainer text"
    );
}

use std::{cell::Cell, rc::Rc};

use cranpose_app_shell::{AppShell, FrameUpdateResult, Key, KeyEvent, KeyEventType, Modifiers};
use cranpose_render_wgpu::WgpuRenderer;
use cranpose_ui::{
    BasicSecureTextField, BasicTextField, Modifier, Point, PointerButton, Rect,
    SecureTextFieldOptions, Size, Text, TextFieldState, TextMenuAction as UiTextMenuAction,
    TextMenuActions, TextMenuMutability, TextMenuPrivacy, TextMenuRequest, TextRange, TextStyle,
    widgets::{SelectionContainer, local_selection_registrar},
};

use super::{
    DesktopTextMenuBridge, EditableFieldCapabilities, ReadOnlySelectionCapabilities,
    TextEditMenuModel, TextEditTarget, TextMenuAction, anchor_from_rect, build_menu_bar_model,
    capitalize_words, dispatch_text_menu_action, popup_position_for_request, transform_text,
};

fn editable_model(caps: EditableFieldCapabilities) -> TextEditMenuModel {
    TextEditMenuModel::new(TextEditTarget::Editable(caps))
}

#[test]
fn editable_menu_model_gates_actions_by_selection_clipboard_and_history() {
    let collapsed = editable_model(EditableFieldCapabilities {
        has_selection: false,
        can_select_all: true,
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
        can_select_all: false,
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
        can_select_all: true,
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
fn model_from_text_menu_request_maps_actions_and_anchor_position() {
    let anchor = Rect {
        x: 10.0,
        y: 20.0,
        width: 4.0,
        height: 18.0,
    };
    let keyboard_request = TextMenuRequest {
        anchor_rect: anchor,
        pointer_position: None,
        actions: TextMenuActions::EMPTY
            .with(UiTextMenuAction::Delete)
            .with(UiTextMenuAction::Paste)
            .with(UiTextMenuAction::SelectAll)
            .with(UiTextMenuAction::Undo),
        mutability: TextMenuMutability::Editable,
        privacy: TextMenuPrivacy::Secure,
    };
    let model = TextEditMenuModel::from_request(keyboard_request);
    assert!(
        model.is_editable(),
        "editable request builds editable model"
    );
    assert!(
        !model.is_enabled(TextMenuAction::Copy),
        "secure request withholds Copy"
    );
    assert!(
        !model.is_enabled(TextMenuAction::TransformUppercase),
        "secure request withholds Transformations"
    );
    assert!(
        model.is_enabled(TextMenuAction::Delete),
        "secure request allows Delete"
    );
    assert!(
        model.is_enabled(TextMenuAction::Undo),
        "request carries Undo availability"
    );
    assert_eq!(
        popup_position_for_request(keyboard_request),
        anchor_from_rect(anchor),
        "keyboard request anchors at bottom-left of anchor_rect"
    );

    let pointer_request = TextMenuRequest {
        pointer_position: Some(Point::new(77.0, 88.0)),
        ..keyboard_request
    };
    assert_eq!(
        popup_position_for_request(pointer_request),
        Point::new(77.0, 88.0),
        "secondary-click request anchors at pointer_position"
    );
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

// The height is given, so that a build without a font has a field to click.
fn field_place() -> Modifier {
    Modifier::empty().offset(20.0, 20.0).size(Size {
        width: 240.0,
        height: 24.0,
    })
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
            BasicTextField(state, field_place(), TextStyle::default());
        },
    );
    shell.set_buffer_size(400, 200);
    shell.set_viewport(400.0, 200.0);
    let _: FrameUpdateResult = shell.update();
    (shell, slot.get().expect("text field composed"))
}

// Chooses the last entry of the drawn menu, the three dots.
fn open_system_menu(shell: &mut AppShell<WgpuRenderer>) {
    for key in [Key::DirectionUp, Key::Enter] {
        let event = KeyEvent::new(key, "", Modifiers::NONE, KeyEventType::KeyDown);
        assert!(shell.primary().on_key_event(&event), "the menu has the key");
        let _: FrameUpdateResult = shell.update();
    }
}

#[test]
fn a_right_click_into_a_field_without_the_focus_draws_the_menu_that_opens_the_systems() {
    let (mut shell, _state) = build_text_field_shell("hello world");
    let bridge = DesktopTextMenuBridge::install(&mut shell.primary());

    let _: bool = shell.set_cursor(40.0, 28.0);
    let _: bool = shell
        .primary()
        .mouse_button_pressed(PointerButton::Secondary);
    let _: bool = shell
        .primary()
        .mouse_button_released(PointerButton::Secondary);
    // The field takes the focus in one frame, and its menu opens in the next.
    for _ in 0..2 {
        assert!(shell.needs_redraw(), "the click asks for the frame");
        let _: FrameUpdateResult = shell.update();
    }
    assert!(
        bridge.take_pending().is_none(),
        "a right click opens the menu that Cranpose draws"
    );

    open_system_menu(&mut shell);
    let request = bridge
        .take_pending()
        .expect("the three dots ask for the system's menu");
    assert_eq!(request.pointer_position, Some(Point::new(40.0, 28.0)));
}

#[test]
fn platform_text_menu_bridge_takes_the_request_of_the_drawn_menu_and_dispatches_edits() {
    let (mut shell, state) = build_text_field_shell("hello world");
    let bridge = DesktopTextMenuBridge::install(&mut shell.primary());

    let _: bool = shell.set_cursor(40.0, 28.0);
    let _: bool = shell.primary().mouse_button_pressed(PointerButton::Primary);
    let _: bool = shell
        .primary()
        .mouse_button_released(PointerButton::Primary);
    state.set_selection(TextRange::new(0, 5));
    let _: FrameUpdateResult = shell.update();
    let menu_key = KeyEvent::new(Key::Menu, "", Modifiers::NONE, KeyEventType::KeyDown);
    assert!(shell.primary().on_key_event(&menu_key), "the field has it");
    let _: FrameUpdateResult = shell.update();
    assert!(
        bridge.take_pending().is_none(),
        "the menu key opens the menu that Cranpose draws"
    );

    open_system_menu(&mut shell);
    let request = bridge
        .take_pending()
        .expect("the three dots ask for the system's menu");
    assert_eq!(request.mutability, TextMenuMutability::Editable);
    assert!(request.pointer_position.is_some(), "{request:?}");
    let model = TextEditMenuModel::from_request(request);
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
            BasicSecureTextField(state, field_place(), SecureTextFieldOptions::default());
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

    let model =
        build_menu_bar_model(&mut shell.primary()).expect("focused secure field has menu model");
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
    let bridge = DesktopTextMenuBridge::install(&mut shell.primary());

    let registrar = registrar_slot
        .borrow()
        .clone()
        .expect("SelectionContainer provided registrar");
    shell
        .app_context()
        .enter(|| registrar.select(TextRange::new(0, 8)));

    let model = build_menu_bar_model(&mut shell.primary())
        .expect("active SelectionContainer yields menu bar model");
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
    assert!(
        bridge.take_pending().is_none(),
        "direct action dispatch leaves no pending menu request"
    );
}

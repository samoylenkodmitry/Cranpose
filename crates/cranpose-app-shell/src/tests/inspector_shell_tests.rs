use super::*;
use crate::inspector::{InspectorAction, InspectorNode};

fn project(
    semantics: &SemanticsTree,
    _bounds: &cranpose_core::collections::map::HashMap<NodeId, Rect>,
) -> Vec<InspectorNode> {
    vec![InspectorNode {
        node_id: semantics.root().node_id,
        canvas_key: None,
        bounds: semantics.root().bounds,
        label: "App".into(),
        details: "Application element".into(),
        focused: false,
        issue: false,
    }]
}

fn press<R: Renderer>(shell: &mut AppShell<R>, action: InspectorAction)
where
    R::Error: Debug,
{
    let bounds = shell
        .inspector_state()
        .controls
        .iter()
        .find(|control| control.action == action)
        .expect("inspector control")
        .bounds;
    shell.set_cursor(
        bounds.x + bounds.width / 2.0,
        bounds.y + bounds.height / 2.0,
    );
    assert!(shell.pointer_pressed());
    assert!(shell.pointer_released());
    shell.update();
}

#[test]
fn reader_activation_bypasses_picking_and_cancel_releases_inspector_capture() {
    let _guard = test_guard();
    let mut shell = AppShell::new(
        HitGraphRenderer::default(),
        location_key(file!(), line!(), column!()),
        app_shell_demo_like_clickable_tab_host,
    );
    shell.set_inspector_projector(Some(project));
    shell.update();
    let bounds =
        find_layout_box_with_text(shell.layout_tree().expect("layout").root(), "Increment")
            .expect("button")
            .rect;
    let (x, y) = (
        bounds.x + bounds.width / 2.0,
        bounds.y + bounds.height / 2.0,
    );
    press(&mut shell, InspectorAction::Toggle);
    press(&mut shell, InspectorAction::Pick);
    shell.set_cursor(x, y);
    shell.pointer_pressed();
    shell.pointer_released();
    shell.update();
    assert!(
        layout_tree_texts(shell.layout_tree().expect("picked layout"))
            .iter()
            .any(|text| text == "Counter: 0")
    );
    shell.on_key_event(&KeyEvent::key_down(Key::P, "p"));
    let node_id = reader_control_id(&mut shell, "Increment");
    assert!(shell.accessibility_activate(node_id, None));
    shell.update();
    assert!(shell.inspector_state().picking);
    assert!(
        layout_tree_texts(shell.layout_tree().expect("activated layout"))
            .iter()
            .any(|text| text == "Counter: 1")
    );
    assert!(shell.primary().accessibility_activate(node_id, None));
    shell.update();
    assert!(
        layout_tree_texts(shell.layout_tree().expect("second activation"))
            .iter()
            .any(|text| text == "Counter: 2")
    );
    shell.surfaces[0].inspector.pointer_captured = true;
    shell.cancel_gesture_unless_pressed();
    assert!(shell.surfaces[0].inspector.pointer_captured);
    shell.cancel_gesture();
    assert!(!shell.surfaces[0].inspector.pointer_captured);
}

#[test]
fn inspector_collects_only_while_open_and_never_enters_the_app_tree() {
    let _guard = test_guard();
    let mut shell = AppShell::new(
        TestRenderer::default(),
        location_key(file!(), line!(), column!()),
        box_content,
    );
    shell.set_semantics_enabled(true);
    shell.update();
    let before = shell
        .semantics_tree()
        .expect("app semantics")
        .root()
        .node_id;
    shell.set_inspector_projector(Some(project));
    shell.update();
    assert!(!shell.inspector_state().open);
    assert!(shell.inspector_state().nodes.is_empty());
    press(&mut shell, InspectorAction::Toggle);
    assert_eq!(shell.inspector_state().nodes.len(), 1);
    assert_eq!(
        shell
            .semantics_tree()
            .expect("app semantics")
            .root()
            .node_id,
        before
    );
    let state = shell.inspector_state().clone();
    assert_eq!(shell.primary().inspector_state(), &state);
    assert!(
        !shell.update().visual_changed,
        "stable inspector does not force frames"
    );
    press(&mut shell, InspectorAction::Toggle);
    assert!(shell.inspector_state().nodes.is_empty());
    shell.set_inspector_projector(None);
    shell.update();
    assert!(shell.inspector_state().controls.is_empty());
    assert!(!shell.primary().inspector_press(790.0, 590.0));
}

#[test]
fn inspector_can_read_semantics_without_enabling_a_platform_bridge() {
    let _guard = test_guard();
    let mut shell = AppShell::new(
        TestRenderer::default(),
        location_key(file!(), line!(), column!()),
        box_content,
    );
    assert!(!shell.semantics_active());
    shell.set_inspector_projector(Some(project));
    shell.update();
    press(&mut shell, InspectorAction::Toggle);
    assert_eq!(shell.inspector_state().nodes.len(), 1);
    assert!(!shell.semantics_active());
}

#[test]
fn floating_control_and_navigation_preserve_app_focus() {
    let _guard = test_guard();
    let mut shell = AppShell::new(
        TestRenderer::default(),
        location_key(file!(), line!(), column!()),
        box_content,
    );
    shell.set_inspector_projector(Some(project));
    shell.update();
    let event = KeyEvent::key_down_with_modifiers(
        Key::I,
        "",
        Modifiers {
            ctrl: true,
            shift: true,
            ..Default::default()
        },
    );
    let focus = shell.debug_enter_app_context(cranpose_ui::active_focus_target);
    shell.on_key_event(&event);
    shell.update();
    assert!(!shell.inspector_state().open);
    press(&mut shell, InspectorAction::Toggle);
    assert!(shell.inspector_state().open);
    assert!(shell.on_key_event(&KeyEvent::key_down(Key::A, "a")));
    assert!(shell.on_key_event(&KeyEvent::key_down(Key::Tab, "\t")));
    assert!(shell.on_paste("not for the app"));
    assert!(shell.on_ime_preedit("not for the app", None));
    assert!(shell.on_ime_set_selection(0, 1));
    assert!(shell.on_ime_set_composing_region(0, 1));
    assert!(shell.on_ime_finish_composing());
    assert!(shell.on_ime_delete_surrounding(1, 1));
    assert!(shell.on_copy().is_none());
    assert!(shell.on_cut().is_none());
    assert_eq!(
        shell.debug_enter_app_context(cranpose_ui::active_focus_target),
        focus
    );
    assert!(shell.on_key_event(&KeyEvent::key_down(Key::Escape, "")));
    shell.update();
    assert!(!shell.inspector_state().open);
}

#[test]
fn cancelled_launcher_drag_never_opens_or_keeps_moving() {
    let _guard = test_guard();
    let mut shell = AppShell::new(
        TestRenderer::default(),
        location_key(file!(), line!(), column!()),
        box_content,
    );
    shell.set_inspector_projector(Some(project));
    shell.update();
    let bounds = shell.inspector_state().controls[0].bounds;
    shell.set_cursor(bounds.x + 20.0, bounds.y + 20.0);
    assert!(shell.pointer_pressed());
    shell.set_cursor(bounds.x - 80.0, bounds.y - 40.0);
    shell.update();
    let position = shell.inspector_state().launcher_position;
    assert!(position.is_some());
    assert!(!shell.inspector_state().open);
    shell.cancel_gesture();
    shell.set_cursor(0.0, 0.0);
    shell.pointer_released();
    shell.update();
    assert_eq!(shell.inspector_state().launcher_position, position);
    assert!(!shell.inspector_state().open);
    press(&mut shell, InspectorAction::Toggle);
    assert!(shell.inspector_state().open);
}

fn project_many_lines(
    semantics: &SemanticsTree,
    bounds: &cranpose_core::collections::map::HashMap<NodeId, Rect>,
) -> Vec<InspectorNode> {
    let mut nodes = project(semantics, bounds);
    for node in &mut nodes {
        node.details = "a line of details\n".repeat(40);
    }
    nodes
}

#[test]
fn an_app_with_an_inspector_gets_the_input_beside_it() {
    let _guard = test_guard();
    let mut shell = AppShell::new(
        HitGraphRenderer::default(),
        location_key(file!(), line!(), column!()),
        app_shell_demo_like_clickable_tab_host,
    );
    shell.set_inspector_projector(Some(project_many_lines));
    shell.update();
    let button =
        find_layout_box_with_text(shell.layout_tree().expect("layout").root(), "Increment")
            .expect("button")
            .rect;
    shell.set_cursor(
        button.x + button.width / 2.0,
        button.y + button.height / 2.0,
    );
    shell.pointer_pressed();
    shell.pointer_released();
    shell.update();
    let texts = layout_tree_texts(shell.layout_tree().expect("clicked layout"));
    assert!(
        texts.iter().any(|text| text == "Counter: 1"),
        "a click beside the launcher reaches the app: {texts:?}"
    );

    press(&mut shell, InspectorAction::Toggle);
    press(&mut shell, InspectorAction::Next);
    assert!(shell.pointer_scrolled(0.0, -40.0), "the panel scrolls");
    shell.update();
    assert_eq!(shell.inspector_state().detail_offset, 3);
    assert!(shell.pointer_scrolled(0.0, 40.0), "the panel scrolls back");
    shell.update();
    assert_eq!(shell.inspector_state().detail_offset, 0);
    shell.set_cursor(1.0, 1.0);
    shell.pointer_scrolled(0.0, -40.0);
    shell.update();
    assert_eq!(
        shell.inspector_state().detail_offset,
        0,
        "a scroll beside the panel is the app's"
    );
}

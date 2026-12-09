// A context menu as the platform bridges publish it to readers (#2397):
// opened through its long press action, it is a dialog that holds the
// menu's rows with focus on one of them, and nothing of the screen behind
// it reaches a reader. Escape closes it and gives focus back to the
// control that held it.

use cranpose_app_shell::AppShell;
use cranpose_liquid::prelude::*;
use cranpose_render_wgpu::WgpuRenderer;
use cranpose_ui::{
    Button, ButtonSpec, Key, KeyEvent, Modifier, SemanticsLongClick, SemanticsNode, Text,
    TextStyle, composable,
};

use crate::accessibility::{
    AccessibilityElement, AccessibilityRole, AccessibilitySnapshot, snapshot_if_changed,
};

const FRAME_NANOS: u64 = 16_666_667;

#[composable]
fn Tile() {
    LiquidTheme(LiquidThemeSpec::default(), || {
        LiquidContextMenu(
            Modifier::empty().size_points(160.0, 100.0),
            LiquidShape::RoundedRect(16.0),
            "Photo options",
            |scope: &LiquidMenuScope| {
                for label in ["Copy", "Share", "Delete"] {
                    scope.item(LiquidMenuItem::new(label), || {});
                }
            },
            || {
                Button(
                    Modifier::empty().size_points(120.0, 48.0),
                    ButtonSpec::default(),
                    || {},
                    || {
                        Text("Photo", Modifier::empty(), TextStyle::default());
                    },
                );
            },
        );
    });
}

// Runs `frames` frames from `*now` on.
fn frames(shell: &mut AppShell<WgpuRenderer>, now: &mut u64, frames: u32) {
    for _ in 0..frames {
        *now += FRAME_NANOS;
        shell.update_at_frame_time_nanos(*now);
    }
}

fn elements(shell: &mut AppShell<WgpuRenderer>) -> Vec<AccessibilityElement> {
    snapshot_if_changed(shell, &mut None, &mut AccessibilitySnapshot::default())
        .expect("a snapshot")
}

// The long press a node of the tree offers readers.
fn long_press(node: &SemanticsNode) -> Option<SemanticsLongClick> {
    node.details()
        .on_long_click
        .clone()
        .or_else(|| node.children.iter().find_map(long_press))
}

fn press(shell: &mut AppShell<WgpuRenderer>, key: Key, text: &str) {
    shell.on_key_event(&KeyEvent::key_down(key, text));
    shell.on_key_event(&KeyEvent::key_up(key));
}

#[test]
fn readers_see_the_open_context_menu_as_a_dialog_with_focus_on_a_row() {
    let mut shell = AppShell::new(
        WgpuRenderer::new(&[]),
        cranpose_core::location_key(file!(), line!(), column!()),
        Tile,
    );
    shell.set_buffer_size(400, 800);
    shell.set_viewport(400.0, 800.0);
    shell.set_semantics_enabled(true);
    let mut now = 0;
    frames(&mut shell, &mut now, 2);
    press(&mut shell, Key::Tab, "\t");
    frames(&mut shell, &mut now, 2);
    let photo = elements(&mut shell)
        .into_iter()
        .find(|element| element.label == "Photo")
        .expect("readers reach the tile's button");
    assert!(photo.focused, "Tab focuses the tile's button");

    let open = long_press(shell.semantics_tree().expect("semantics").root())
        .expect("the tile offers readers a long press");
    assert!(open.invoke(), "the tile takes the reader's long press");
    frames(&mut shell, &mut now, 30);
    let open_menu = elements(&mut shell);
    assert!(
        open_menu
            .iter()
            .any(|element| element.role == AccessibilityRole::Dialog),
        "readers see the open menu as a dialog: {open_menu:#?}"
    );
    let focused = open_menu.iter().find(|element| element.focused);
    assert!(
        focused
            .is_some_and(|element| ["Copy", "Share", "Delete"].contains(&element.label.as_str())),
        "focus sits on a row of the menu, is on {focused:?}"
    );
    assert!(
        open_menu.iter().all(|element| element.label != "Photo"),
        "readers see nothing of the screen behind the menu"
    );

    press(&mut shell, Key::Escape, "");
    frames(&mut shell, &mut now, 30);
    let closed = elements(&mut shell);
    let photo = closed
        .iter()
        .find(|element| element.label == "Photo")
        .expect("the tile's button is back for readers");
    assert!(photo.focused, "focus comes back to the tile's button");
    assert!(
        closed
            .iter()
            .all(|element| element.role != AccessibilityRole::Dialog),
        "the dialog left with the menu"
    );
}

// A bridge that takes no semantics tree learns from the revision alone that a
// reader could find another screen: a composition, a layout or a layer that
// moved. A frame that only draws leaves the revision still.

use std::{cell::Cell, rc::Rc};

use cranpose_app_shell::AppShell;
use cranpose_core::{MutableState, mutableStateOf, remember};
use cranpose_macros::composable;
use cranpose_ui::{Box, BoxSpec, Column, ColumnSpec, Modifier, Text, TextStyle};
use cranpose_ui_graphics::{Brush, Color, DrawScope, GraphicsLayer};

mod support;
use support::{CheckingRenderer, checking_shell};

#[derive(Clone, Copy, PartialEq)]
struct Screen {
    label: MutableState<i32>,
    level: MutableState<f32>,
    width: MutableState<f32>,
    shift: MutableState<f32>,
}

#[composable]
fn Page(screen: Rc<Cell<Option<Screen>>>) {
    let shown = remember(|| Screen {
        label: mutableStateOf(0),
        level: mutableStateOf(0.0),
        width: mutableStateOf(8.0),
        shift: mutableStateOf(0.0),
    })
    .with(|shown| *shown);
    screen.set(Some(shown));
    Column(Modifier::empty(), ColumnSpec::default(), move || {
        Label(shown);
        Box(
            Modifier::empty().size_points(4.0, 4.0).draw_behind(
                move |scope: &mut dyn DrawScope| {
                    scope.draw_rect(Brush::solid(Color(shown.level.get(), 0.0, 0.0, 1.0)));
                },
            ),
            BoxSpec::default(),
            || {},
        );
        Sized(shown);
        Box(
            Modifier::empty()
                .size_points(4.0, 4.0)
                .graphics_layer(move || GraphicsLayer {
                    translation_x: shown.shift.get(),
                    ..Default::default()
                }),
            BoxSpec::default(),
            || {},
        );
    });
}

#[composable]
fn Label(shown: Screen) {
    Text(
        format!("row {}", shown.label.get()),
        Modifier::empty(),
        TextStyle::default(),
    );
}

#[composable]
fn Sized(shown: Screen) {
    Box(
        Modifier::empty().size_points(shown.width.get(), 4.0),
        BoxSpec::default(),
        || {},
    );
}

type Change = fn(Screen);

fn settled_page() -> (AppShell<CheckingRenderer>, Screen) {
    let screen = Rc::new(Cell::new(None));
    let content = Rc::clone(&screen);
    let (mut shell, _checks) = checking_shell(false, move || Page(Rc::clone(&content)));
    shell.set_semantics_enabled(true);
    for _ in 0..3 {
        shell.update();
    }
    let shown = screen.get().expect("the page composed");
    (shell, shown)
}

#[test]
fn a_frame_that_only_draws_leaves_the_revision_of_a_shell_without_a_tree_still() {
    let (mut shell, screen) = settled_page();
    let settled = shell.unread_semantics_revision();
    assert_eq!(shell.unread_semantics_revision(), settled, "nothing ran");
    shell.update();
    assert_eq!(shell.unread_semantics_revision(), settled, "an idle frame");
    for level in [0.25, 0.5] {
        screen.level.set(level);
        shell.update();
        assert_eq!(
            shell.unread_semantics_revision(),
            settled,
            "a draw of {level}"
        );
    }
}

#[test]
fn each_change_that_a_reader_could_find_moves_the_revision_of_a_shell_without_a_tree() {
    let (mut shell, screen) = settled_page();
    let changes: [(&str, Change); 3] = [
        ("another label", |screen| screen.label.set(1)),
        ("another width", |screen| screen.width.set(20.0)),
        ("a layer that moved", |screen| screen.shift.set(6.0)),
    ];
    for (name, change) in changes {
        let before = shell.unread_semantics_revision();
        change(screen);
        shell.update();
        let after = shell.unread_semantics_revision();
        assert_ne!(after, before, "{name}");
        assert_eq!(shell.unread_semantics_revision(), after, "{name}, once");
    }
}

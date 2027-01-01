use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use cranpose_app_shell::DisplayScale;
use cranpose_core::{
    DisposableEffect, MutableState, rememberMutableStateOf, run_in_mutable_snapshot,
};
use cranpose_render_wgpu::WgpuRenderer;
use cranpose_ui::{
    Box, BoxSpec, Button, ButtonSpec, Column, ColumnSpec, Key, KeyEvent, Modifier, Row, RowSpec,
    SemanticsNode, Size, Text, TextStyle,
    modal::register_modal,
    widgets::{Dialog, DialogSpec, PopupHost},
};

use crate::native_window::{NativeWindowRegistry, with_native_window_registry};

const WINDOW: (u32, u32) = (320, 240);

fn press_key(
    shell: &mut cranpose_app_shell::AppShell<WgpuRenderer>,
    registry: &Rc<NativeWindowRegistry>,
    key: Key,
) {
    with_native_window_registry(registry, || {
        assert!(
            shell.on_key_event(&KeyEvent::key_down(key, "")),
            "key down {key:?} should be handled"
        );
        shell.on_key_event(&KeyEvent::key_up(key));
        shell.update();
    });
}

fn contains_text(node: &SemanticsNode, needle: &str) -> bool {
    if node.description.as_deref() == Some(needle) {
        return true;
    }
    node.children
        .iter()
        .any(|child| contains_text(child, needle))
}

fn action_button(label: &'static str, on_click: impl Fn() + 'static) {
    Button(
        Modifier::empty().size(Size::new(160.0, 48.0)),
        ButtonSpec::default(),
        on_click,
        move || {
            Text(label, Modifier::empty(), TextStyle::default());
        },
    );
}

fn assert_modal_focus_round_trip<F: FnMut() + 'static>(
    label: &'static str,
    build_content: impl FnOnce(Rc<Cell<u32>>, Rc<Cell<u32>>) -> F,
) {
    let registry = Rc::new(NativeWindowRegistry::default());
    let opener_clicks = Rc::new(Cell::new(0u32));
    let modal_clicks = Rc::new(Cell::new(0u32));
    let content = build_content(Rc::clone(&opener_clicks), Rc::clone(&modal_clicks));
    let mut shell = crate::window_shell::window_shell(
        WgpuRenderer::new(&[]),
        &registry,
        content,
        WINDOW,
        (WINDOW.0 as f32, WINDOW.1 as f32),
        DisplayScale::linear(1.0, 1.0),
    );
    assert!(
        !shell.semantics_active(),
        "{label}: semantics start disabled with no reader"
    );

    press_key(&mut shell, &registry, Key::Tab);
    press_key(&mut shell, &registry, Key::Enter);
    assert_eq!(
        opener_clicks.get(),
        1,
        "{label}: pressing Enter on opener should open the modal"
    );
    assert!(
        !shell.semantics_active(),
        "{label}: opening a modal must not turn full semantics tracking on"
    );

    press_key(&mut shell, &registry, Key::Enter);
    assert_eq!(
        modal_clicks.get(),
        1,
        "{label}: focus must move into the open modal without a reader"
    );
    assert_eq!(
        opener_clicks.get(),
        1,
        "{label}: opener behind the modal must not receive Enter while modal is open"
    );

    press_key(&mut shell, &registry, Key::Escape);
    press_key(&mut shell, &registry, Key::Enter);
    assert_eq!(
        opener_clicks.get(),
        2,
        "{label}: closing the modal must restore focus back to the opener without a reader"
    );
    assert!(
        !shell.semantics_active(),
        "{label}: semantics remain disabled after the modal closes"
    );
}

#[test]
fn no_reader_and_no_modal_keeps_semantics_off_across_frames() {
    let registry = Rc::new(NativeWindowRegistry::default());
    let tick_slot: Rc<RefCell<Option<MutableState<u32>>>> = Rc::new(RefCell::new(None));
    let capture = Rc::clone(&tick_slot);
    let mut shell = crate::window_shell::window_shell(
        WgpuRenderer::new(&[]),
        &registry,
        move || {
            let tick = rememberMutableStateOf(|| 0u32);
            *capture.borrow_mut() = Some(tick);
            Column(
                Modifier::empty().fill_max_size(),
                ColumnSpec::default(),
                move || {
                    Text(
                        format!("tick {}", tick.get()),
                        Modifier::empty(),
                        TextStyle::default(),
                    );
                    Row(Modifier::empty(), RowSpec::default(), || {
                        Box(
                            Modifier::empty().size(Size::new(24.0, 24.0)),
                            BoxSpec::default(),
                            || {},
                        );
                        Text("static", Modifier::empty(), TextStyle::default());
                    });
                },
            );
        },
        WINDOW,
        (WINDOW.0 as f32, WINDOW.1 as f32),
        DisplayScale::linear(1.0, 1.0),
    );
    assert!(
        !shell.semantics_active(),
        "desktop window shell must not enable semantics before a reader connects"
    );

    let tick = tick_slot.borrow().expect("tick state remembered");
    with_native_window_registry(&registry, || {
        shell.app_context().enter(|| {
            run_in_mutable_snapshot(|| tick.set(1)).expect("tick update snapshot");
        });
        shell.update();
    });
    assert!(
        !shell.semantics_active(),
        "frame 1 without a reader or modal must leave semantics disabled"
    );
    assert!(
        shell.semantics_tree().is_none(),
        "no semantics tree should be built while semantics stay disabled"
    );

    shell.set_semantics_enabled(true);
    let tree = shell
        .semantics_tree()
        .expect("enabling semantics for a reader builds the tree on demand");
    assert!(
        contains_text(tree.root(), "tick 1"),
        "on-demand semantics tree should include the updated tick label"
    );
}

#[test]
fn modal_dialog_moves_focus_and_restores_opener_without_a_reader() {
    assert_modal_focus_round_trip("dialog", |opener_count, dialog_count| {
        move || {
            let opener_count = Rc::clone(&opener_count);
            let dialog_count = Rc::clone(&dialog_count);
            PopupHost(move || {
                let open = rememberMutableStateOf(|| false);
                let opener_count = Rc::clone(&opener_count);
                let dialog_count = Rc::clone(&dialog_count);
                Column(
                    Modifier::empty().fill_max_size(),
                    ColumnSpec::default(),
                    move || {
                        let opener_count = Rc::clone(&opener_count);
                        action_button("Open dialog", move || {
                            opener_count.set(opener_count.get() + 1);
                            open.set(true);
                        });
                        if open.get() {
                            let dialog_count = Rc::clone(&dialog_count);
                            Dialog(
                                DialogSpec::default(),
                                move |_| open.set(false),
                                move || {
                                    let dialog_count = Rc::clone(&dialog_count);
                                    action_button("Confirm", move || {
                                        dialog_count.set(dialog_count.get() + 1);
                                    });
                                },
                            );
                        }
                    },
                );
            });
        }
    });
}

#[test]
fn registered_inline_modal_moves_focus_without_a_reader_or_popup() {
    assert_modal_focus_round_trip("inline modal", |opener_count, modal_count| {
        move || {
            let open = rememberMutableStateOf(|| false);
            let opener_count = Rc::clone(&opener_count);
            let modal_count = Rc::clone(&modal_count);
            Column(
                Modifier::empty().fill_max_size(),
                ColumnSpec::default(),
                move || {
                    let opener_count = Rc::clone(&opener_count);
                    action_button("Open sheet", move || {
                        opener_count.set(opener_count.get() + 1);
                        open.set(true);
                    });
                    if open.get() {
                        let modal_count = Rc::clone(&modal_count);
                        DisposableEffect((), move |scope| {
                            let registration = register_modal(Rc::new(move || open.set(false)));
                            scope.on_dispose(move || drop(registration))
                        });
                        Column(
                            Modifier::empty()
                                .size(Size::new(200.0, 120.0))
                                .semantics(|config| config.is_modal = true),
                            ColumnSpec::default(),
                            move || {
                                let modal_count = Rc::clone(&modal_count);
                                action_button("Sheet action", move || {
                                    modal_count.set(modal_count.get() + 1);
                                });
                            },
                        );
                    }
                },
            );
        }
    });
}

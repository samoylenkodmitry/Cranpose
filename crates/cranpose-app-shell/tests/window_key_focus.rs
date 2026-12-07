// Keys pressed while a window is active reach the focused node of that
// window. Focus asked for when a window first composes holds there, and a
// window that becomes active again gets back the focus it held before
// another window took it.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use cranpose_app_shell::{AppShell, RootId};
use cranpose_core::{
    DisposableEffect, DisposableEffectResult, MutableState, NodeId, rememberMutableStateOf,
};
use cranpose_macros::composable;
use cranpose_render_common::graph_scene::Scene;
use cranpose_ui::{
    Box, BoxSpec, FocusRequester, Key, KeyEvent, Modifier, Size, WindowRootDescriptor,
};

mod support;
use support::{CheckingRenderer, checking_shell};

#[derive(PartialEq)]
struct TestWindow(&'static str);

impl WindowRootDescriptor for TestWindow {
    fn layout_size(&self) -> Size {
        Size::new(200.0, 100.0)
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

type Pressed = Rc<RefCell<Vec<(&'static str, Key)>>>;

// A window whose root takes focus when it first composes and records the
// keys it is handed.
#[composable]
fn KeyWindow(name: &'static str, pressed: Pressed) {
    let focus = cranpose_core::remember(FocusRequester::new).with(Clone::clone);
    let asked = focus.clone();
    DisposableEffect((), move |_| {
        asked
            .request_focus()
            .expect("the window root takes focus as it first composes");
        DisposableEffectResult::default()
    });
    Box(
        Modifier::empty()
            .window_root(Rc::new(TestWindow(name)))
            .on_key_event(move |event| {
                pressed.borrow_mut().push((name, event.key()));
                true
            })
            .focus_requester(&focus)
            .focusable(),
        BoxSpec::default(),
        || {},
    );
}

fn renderer() -> CheckingRenderer {
    CheckingRenderer {
        scene: Scene::new(),
        rebuilds: Rc::default(),
        mismatches: None,
    }
}

// The node of the window named `name`, with its surface attached, as a
// platform opens a window for each new window root after an update.
fn open(shell: &mut AppShell<CheckingRenderer>, name: &'static str) -> RootId {
    let node: NodeId = shell
        .window_roots()
        .into_iter()
        .find(|entry| {
            entry
                .descriptor
                .as_any()
                .downcast_ref::<TestWindow>()
                .is_some_and(|window| window.0 == name)
        })
        .expect("the window root is attached")
        .node;
    shell.add_window_surface(node, renderer(), (200, 100), (200.0, 100.0));
    shell.update();
    RootId::Window(node)
}

fn escape(shell: &mut AppShell<CheckingRenderer>, root: RootId) -> bool {
    shell
        .surface(root)
        .expect("the window has a surface")
        .on_key_event(&KeyEvent::key_down(Key::Escape, ""))
}

// An app that always shows the window `always` and shows `later` once the
// returned state is set. Each asks for focus as it first composes.
fn app(
    pressed: &Pressed,
    always: Option<&'static str>,
    later: &'static str,
) -> (AppShell<CheckingRenderer>, MutableState<bool>) {
    let captured: Rc<Cell<Option<MutableState<bool>>>> = Rc::default();
    let sink = Rc::clone(pressed);
    let capture = Rc::clone(&captured);
    let (mut shell, _) = checking_shell(false, move || {
        let shown = rememberMutableStateOf(|| false);
        capture.set(Some(shown));
        if let Some(name) = always {
            KeyWindow(name, Rc::clone(&sink));
        }
        if shown.get() {
            KeyWindow(later, Rc::clone(&sink));
        }
    });
    shell.update();
    let shown = captured.get().expect("the app composed");
    (shell, shown)
}

// The window `first` opens and becomes active; then `second` opens, takes
// focus and becomes active, as a platform activates a window it opens.
fn second_window_opened(pressed: &Pressed) -> (AppShell<CheckingRenderer>, RootId, RootId) {
    let (mut shell, second_shown) = app(pressed, Some("first"), "second");
    let first = open(&mut shell, "first");
    shell.set_active_root(first);
    second_shown.set(true);
    shell.update();
    let second = open(&mut shell, "second");
    shell.set_active_root(second);
    (shell, first, second)
}

#[test]
fn a_window_that_takes_focus_as_it_first_composes_takes_the_keys() {
    let pressed = Pressed::default();
    let (mut shell, shown) = app(&pressed, None, "overlay");
    shown.set(true);
    shell.update();
    let overlay = open(&mut shell, "overlay");
    shell.set_active_root(overlay);

    assert!(escape(&mut shell, overlay), "the overlay handles Escape");
    assert_eq!(*pressed.borrow(), vec![("overlay", Key::Escape)]);
}

#[test]
fn a_window_that_becomes_active_again_takes_back_its_focus() {
    let pressed = Pressed::default();
    let (mut shell, first, second) = second_window_opened(&pressed);

    shell.set_active_root(first);
    assert!(escape(&mut shell, first), "the first window handles Escape");
    shell.set_active_root(second);
    assert!(
        escape(&mut shell, second),
        "the second window handles Escape"
    );

    assert_eq!(
        *pressed.borrow(),
        vec![("first", Key::Escape), ("second", Key::Escape)]
    );
}

#[test]
fn an_inactive_window_does_not_take_the_keys_of_the_active_one() {
    let pressed = Pressed::default();
    let (mut shell, first, second) = second_window_opened(&pressed);

    assert!(
        !escape(&mut shell, first),
        "a key sent to the window that lost focus reaches nothing"
    );
    assert!(pressed.borrow().is_empty());
}

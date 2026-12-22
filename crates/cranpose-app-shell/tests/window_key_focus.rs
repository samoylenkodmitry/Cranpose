// Keys pressed while a window is active reach the focused node of that
// window. Focus asked for when a window first composes holds there, and a
// window that becomes active again, or gets a key while another window holds
// the focus, gets back the focus it held before another window took it.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use cranpose_app_shell::{AppShell, RootId};
use cranpose_core::{
    DisposableEffect, DisposableEffectResult, MutableState, NodeId, rememberMutableStateOf,
    run_in_mutable_snapshot,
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

// The focus requesters of the windows by name, in the order they composed.
#[derive(Clone, Default)]
struct Requesters(Rc<RefCell<Vec<(&'static str, FocusRequester)>>>);

impl PartialEq for Requesters {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl Requesters {
    fn of(&self, window: &str) -> FocusRequester {
        self.0
            .borrow()
            .iter()
            .find(|(name, _)| *name == window)
            .map(|(_, requester)| requester.clone())
            .expect("the window lists its requester")
    }
}

// A window whose root takes focus when it first composes, lists its focus
// requester and records the keys it is handed.
#[composable]
fn KeyWindow(name: &'static str, pressed: Pressed, requesters: Requesters) {
    let focus = cranpose_core::remember(FocusRequester::new).with(Clone::clone);
    let asked = focus.clone();
    DisposableEffect((), move |_| {
        requesters.0.borrow_mut().push((name, asked.clone()));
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
    requesters: &Requesters,
    always: Option<&'static str>,
    later: &'static str,
) -> (AppShell<CheckingRenderer>, MutableState<bool>) {
    let captured: Rc<Cell<Option<MutableState<bool>>>> = Rc::default();
    let sink = Rc::clone(pressed);
    let listed = requesters.clone();
    let capture = Rc::clone(&captured);
    let (mut shell, _) = checking_shell(false, move || {
        let shown = rememberMutableStateOf(|| false);
        capture.set(Some(shown));
        if let Some(name) = always {
            KeyWindow(name, Rc::clone(&sink), listed.clone());
        }
        if shown.get() {
            KeyWindow(later, Rc::clone(&sink), listed.clone());
        }
    });
    shell.update();
    let shown = captured.get().expect("the app composed");
    (shell, shown)
}

// The window `first` opens and becomes active; then `second` opens, takes
// focus and becomes active, as a platform activates a window it opens.
fn second_window_opened(
    pressed: &Pressed,
    requesters: &Requesters,
) -> (AppShell<CheckingRenderer>, RootId, RootId) {
    let (mut shell, second_shown) = app(pressed, requesters, Some("first"), "second");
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
    let (mut shell, shown) = app(&pressed, &Requesters::default(), None, "overlay");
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
    let (mut shell, first, second) = second_window_opened(&pressed, &Requesters::default());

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

// The platform sends keys only to the window it made active, so a key that
// reaches a window goes to that window's own focus, as it does in Compose,
// where each window has a focus owner of its own.
#[test]
fn a_key_that_reaches_a_window_goes_to_the_focus_of_that_window() {
    let pressed = Pressed::default();
    let (mut shell, first, _) = second_window_opened(&pressed, &Requesters::default());

    assert!(escape(&mut shell, first), "the first window handles Escape");
    assert_eq!(*pressed.borrow(), vec![("first", Key::Escape)]);
}

// A cut overlay opens over a pinned cut and takes focus. The cut's window
// then asks for focus while the platform keeps the overlay active, as the
// app or an accessibility client may ask: the keys still reach the overlay,
// and its Escape must not be lost.
#[test]
fn a_window_that_another_window_took_focus_from_while_it_stayed_active_takes_it_back_on_a_key() {
    let pressed = Pressed::default();
    let requesters = Requesters::default();
    let (mut shell, _, overlay) = second_window_opened(&pressed, &requesters);
    let cut = requesters.of("first");
    run_in_mutable_snapshot(|| cut.request_focus())
        .expect("the snapshot applies")
        .expect("the cut window takes focus");

    assert!(escape(&mut shell, overlay), "the overlay handles Escape");
    assert!(
        escape(&mut shell, overlay),
        "the overlay handles Escape again"
    );
    assert_eq!(
        *pressed.borrow(),
        vec![("second", Key::Escape), ("second", Key::Escape)]
    );
}

// One overlay opens on each display in the same composition, and each asks
// for focus: the last one takes it before any of them becomes active. The
// platform may give the keys to either, and Escape must work there.
#[test]
fn windows_that_ask_for_focus_in_one_composition_each_keep_their_own() {
    let pressed = Pressed::default();
    let sink = Rc::clone(&pressed);
    let (mut shell, _) = checking_shell(false, move || {
        for name in ["notebook", "external"] {
            KeyWindow(name, Rc::clone(&sink), Requesters::default());
        }
    });
    shell.update();
    let notebook = open(&mut shell, "notebook");
    let external = open(&mut shell, "external");
    shell.set_active_root(notebook);

    assert!(escape(&mut shell, notebook), "the notebook handles Escape");
    assert!(escape(&mut shell, external), "the external handles Escape");
    assert_eq!(
        *pressed.borrow(),
        vec![("notebook", Key::Escape), ("external", Key::Escape)]
    );
}

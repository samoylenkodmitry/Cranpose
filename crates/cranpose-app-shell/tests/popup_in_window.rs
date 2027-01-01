// A popup composed inside a window root belongs to that window: it draws
// and takes taps there, follows an anchor measured in that window, and
// leaves the primary root with nothing to show. The window's own children
// lay out as if no popup were there, and keep their state when their node
// becomes a window root and when it stops being one.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use cranpose_app_shell::{AppShell, RootId};
use cranpose_core::{MutableState, NodeId, location_key, rememberMutableStateOf};
use cranpose_render_common::{RenderScene, Renderer, graph_scene::Scene};
use cranpose_ui::{
    Box, BoxSpec, Column, ColumnSpec, LinearArrangement, Modifier, Point, Rect,
    WindowRootDescriptor,
    widgets::{Popup, PopupAnchored, PopupDismissable, popup::PopupDismissableWhen},
};
use cranpose_ui_graphics::Size;

#[derive(PartialEq)]
struct TestWindow;

impl WindowRootDescriptor for TestWindow {
    fn layout_size(&self) -> Size {
        Size::new(200.0, 100.0)
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

struct HitRenderer {
    scene: Scene,
}

impl Renderer for HitRenderer {
    type Scene = Scene;
    type Error = std::convert::Infallible;

    fn scene(&self) -> &Self::Scene {
        &self.scene
    }

    fn scene_mut(&mut self) -> &mut Self::Scene {
        &mut self.scene
    }

    fn rebuild_scene_from_applier(
        &mut self,
        applier: &mut cranpose_core::MemoryApplier,
        root: NodeId,
        _viewport: Size,
    ) -> Result<(), Self::Error> {
        self.scene.rebuild_from_applier(applier, root);
        Ok(())
    }
}

fn renderer() -> HitRenderer {
    HitRenderer {
        scene: Scene::new(),
    }
}

fn target(width: f32, height: f32) {
    Box(
        Modifier::empty()
            .size_points(width, height)
            .clickable(|_| {}),
        BoxSpec::default(),
        || {},
    );
}

// A shell whose content is one window root, with that window's surface
// attached and laid out.
fn shell_with_window(
    content: impl FnMut(Rc<dyn WindowRootDescriptor>) + 'static,
) -> (AppShell<HitRenderer>, NodeId) {
    let mut content = content;
    let window: Rc<dyn WindowRootDescriptor> = Rc::new(TestWindow);
    let mut shell = AppShell::new(
        renderer(),
        location_key(file!(), line!(), column!()),
        move || content(Rc::clone(&window)),
    );
    let root = shell
        .window_roots()
        .first()
        .expect("the window root is attached")
        .node;
    shell.add_window_surface(root, renderer(), (200, 100), (200.0, 100.0));
    for _ in 0..3 {
        shell.update();
    }
    (shell, root)
}

fn hits(shell: &mut AppShell<HitRenderer>, root: RootId, x: f32, y: f32) -> bool {
    !shell
        .surface(root)
        .expect("surface")
        .scene()
        .hit_test(x, y)
        .is_empty()
}

#[test]
fn a_popup_in_a_window_draws_in_that_window_and_leaves_the_primary_empty() {
    let (mut shell, window) = shell_with_window(|window| {
        Box(
            Modifier::empty().window_root(window),
            BoxSpec::default(),
            || {
                Popup(
                    Rect {
                        x: 10.0,
                        y: 10.0,
                        width: 40.0,
                        height: 20.0,
                    },
                    Point { x: 0.0, y: 24.0 },
                    || target(50.0, 20.0),
                );
            },
        );
    });
    assert!(
        hits(&mut shell, RootId::Window(window), 20.0, 40.0),
        "the popup draws in its window"
    );
    assert!(
        !hits(&mut shell, RootId::Primary, 20.0, 40.0),
        "the primary root holds no popup"
    );
    assert!(
        !shell.primary_has_content(),
        "the primary window has nothing to show"
    );
}

#[test]
fn a_tap_outside_a_dismissable_popup_in_a_window_dismisses_it() {
    let dismissed = Rc::new(Cell::new(false));
    let (mut shell, window) = shell_with_window({
        let dismissed = Rc::clone(&dismissed);
        move |window| {
            let dismissed = Rc::clone(&dismissed);
            Box(
                Modifier::empty().window_root(window),
                BoxSpec::default(),
                move || {
                    let dismissed = Rc::clone(&dismissed);
                    PopupDismissable(
                        Rect {
                            x: 10.0,
                            y: 10.0,
                            width: 40.0,
                            height: 20.0,
                        },
                        Point { x: 0.0, y: 24.0 },
                        move || dismissed.set(true),
                        || target(50.0, 20.0),
                    );
                },
            );
        }
    });
    let mut surface = shell.surface(RootId::Window(window)).expect("window");
    surface.pointer_pressed_at_position(150.0, 80.0);
    surface.pointer_released_at_position(150.0, 80.0);
    assert!(dismissed.get(), "the window's scrim took the tap");
}

// A popup that leaves draws for some frames more. A tap beside it in these
// frames belongs to the page.
#[test]
fn a_popup_that_is_not_dismissable_leaves_the_tap_beside_it_to_the_page() {
    for dismissable in [true, false] {
        let (mut shell, window) = shell_with_window(move |window| {
            Box(
                Modifier::empty().window_root(window),
                BoxSpec::default(),
                move || {
                    PopupDismissableWhen(
                        dismissable,
                        Rect {
                            x: 10.0,
                            y: 10.0,
                            width: 40.0,
                            height: 20.0,
                        },
                        Point { x: 0.0, y: 24.0 },
                        || {},
                        || target(50.0, 20.0),
                    );
                },
            );
        });
        assert_eq!(
            hits(&mut shell, RootId::Window(window), 150.0, 80.0),
            dismissable,
            "the scrim takes the tap of a popup that is dismissable: {dismissable}"
        );
        assert!(hits(&mut shell, RootId::Window(window), 20.0, 40.0));
    }
}

#[test]
fn a_popup_follows_an_anchor_measured_in_its_window() {
    let (mut shell, window) = shell_with_window(|window| {
        Box(
            Modifier::empty().window_root(window).padding(10.0),
            BoxSpec::default(),
            || {
                PopupAnchored(
                    Modifier::empty().size_points(40.0, 20.0),
                    true,
                    Point { x: 0.0, y: 30.0 },
                    || {},
                    || target(50.0, 20.0),
                );
            },
        );
    });
    // The anchor sits at (10, 10) in the window, so the popup covers
    // (10, 40) to (60, 60) there.
    assert!(
        hits(&mut shell, RootId::Window(window), 15.0, 45.0),
        "the popup sits below its anchor"
    );
    assert!(
        !hits(&mut shell, RootId::Window(window), 65.0, 65.0),
        "the window's padding does not move the popup"
    );
}

#[test]
fn a_popup_leaves_the_layout_of_its_windows_children_as_it_was() {
    let (mut shell, window) = shell_with_window(|window| {
        Column(
            Modifier::empty().window_root(window).fill_max_size(),
            ColumnSpec {
                vertical_arrangement: LinearArrangement::SpaceBetween,
                ..ColumnSpec::default()
            },
            || {
                target(90.0, 30.0);
                target(90.0, 30.0);
                Popup(
                    Rect {
                        x: 120.0,
                        y: 10.0,
                        width: 40.0,
                        height: 20.0,
                    },
                    Point { x: 0.0, y: 0.0 },
                    || target(50.0, 20.0),
                );
            },
        );
    });
    let window = RootId::Window(window);
    assert!(hits(&mut shell, window, 20.0, 15.0), "the first child");
    assert!(
        !hits(&mut shell, window, 20.0, 50.0),
        "the space between the children"
    );
    assert!(
        hits(&mut shell, window, 20.0, 85.0),
        "the last child at the window's bottom edge"
    );
    assert!(hits(&mut shell, window, 130.0, 20.0), "the popup");
}

#[test]
fn content_keeps_its_state_when_its_node_becomes_a_window_root_and_back() {
    type Captured = Rc<RefCell<Option<MutableState<u32>>>>;
    let window_shown: Rc<RefCell<Option<MutableState<bool>>>> = Rc::new(RefCell::new(None));
    let count: Captured = Rc::new(RefCell::new(None));
    let window: Rc<dyn WindowRootDescriptor> = Rc::new(TestWindow);
    let mut shell = AppShell::new(renderer(), location_key(file!(), line!(), column!()), {
        let window_shown = Rc::clone(&window_shown);
        let count = Rc::clone(&count);
        move || {
            let shown = rememberMutableStateOf(|| false);
            *window_shown.borrow_mut() = Some(shown);
            let modifier = if shown.get() {
                Modifier::empty().window_root(Rc::clone(&window))
            } else {
                Modifier::empty()
            };
            let count = Rc::clone(&count);
            Box(modifier, BoxSpec::default(), move || {
                *count.borrow_mut() = Some(rememberMutableStateOf(|| 0));
                target(90.0, 30.0);
            });
        }
    });
    shell.update();
    let counted = || {
        (*count.borrow())
            .expect("the content composed")
            .get_non_reactive()
    };
    (*count.borrow()).expect("the content composed").set(7);
    let shown = (*window_shown.borrow()).expect("the screen composed");
    shown.set(true);
    shell.update();
    shell.update();
    assert_eq!(counted(), 7, "the content keeps its state in the window");
    shown.set(false);
    shell.update();
    shell.update();
    assert_eq!(counted(), 7, "the content keeps its state back in place");
}

#[test]
fn a_popup_follows_its_node_into_a_window_and_back() {
    let window_shown: Rc<RefCell<Option<MutableState<bool>>>> = Rc::new(RefCell::new(None));
    let popup_shown: Rc<RefCell<Option<MutableState<bool>>>> = Rc::new(RefCell::new(None));
    let window: Rc<dyn WindowRootDescriptor> = Rc::new(TestWindow);
    let mut shell = AppShell::new(renderer(), location_key(file!(), line!(), column!()), {
        let window_shown = Rc::clone(&window_shown);
        let popup_shown = Rc::clone(&popup_shown);
        move || {
            let in_window = rememberMutableStateOf(|| false);
            let popup = rememberMutableStateOf(|| true);
            *window_shown.borrow_mut() = Some(in_window);
            *popup_shown.borrow_mut() = Some(popup);
            let modifier = if in_window.get() {
                Modifier::empty().window_root(Rc::clone(&window))
            } else {
                Modifier::empty()
            };
            Box(modifier, BoxSpec::default(), move || {
                target(90.0, 30.0);
                if popup.get() {
                    Popup(
                        Rect {
                            x: 10.0,
                            y: 10.0,
                            width: 40.0,
                            height: 20.0,
                        },
                        Point { x: 0.0, y: 24.0 },
                        || target(50.0, 20.0),
                    );
                }
            });
        }
    });
    let settle = |shell: &mut AppShell<HitRenderer>| {
        for _ in 0..3 {
            shell.update();
        }
    };
    settle(&mut shell);
    assert!(hits(&mut shell, RootId::Primary, 20.0, 40.0), "in place");

    let in_window = (*window_shown.borrow()).expect("the screen composed");
    in_window.set(true);
    shell.update();
    let root = shell
        .window_roots()
        .first()
        .expect("the window root is attached")
        .node;
    shell.add_window_surface(root, renderer(), (200, 100), (200.0, 100.0));
    settle(&mut shell);
    assert!(
        hits(&mut shell, RootId::Window(root), 20.0, 40.0),
        "the popup moved into the window"
    );
    assert!(
        !hits(&mut shell, RootId::Primary, 20.0, 40.0),
        "the primary root keeps no copy"
    );

    in_window.set(false);
    settle(&mut shell);
    assert!(
        hits(&mut shell, RootId::Primary, 20.0, 40.0),
        "the popup came back into place"
    );
    assert!(
        !hits(&mut shell, RootId::Window(root), 20.0, 40.0),
        "the window keeps no copy"
    );

    (*popup_shown.borrow())
        .expect("the screen composed")
        .set(false);
    settle(&mut shell);
    assert!(
        !hits(&mut shell, RootId::Primary, 20.0, 40.0),
        "the closed popup leaves"
    );
}

#[test]
fn a_popup_in_the_primary_window_positions_before_any_pointer_event_or_screen_origin() {
    let mut shell = AppShell::new(
        renderer(),
        location_key(file!(), line!(), column!()),
        || {
            Box(Modifier::empty().padding(12.0), BoxSpec::default(), || {
                PopupAnchored(
                    Modifier::empty().size_points(40.0, 20.0),
                    true,
                    Point { x: 0.0, y: 28.0 },
                    || {},
                    || target(60.0, 24.0),
                );
            });
        },
    );
    for _ in 0..3 {
        shell.update();
    }
    assert_eq!(
        shell.primary().screen_origin(),
        None,
        "screen_origin stays unset before the first pointer event"
    );
    // Anchor sits at (12, 12), so the popup spans (12, 40) to (72, 64).
    assert!(
        hits(&mut shell, RootId::Primary, 20.0, 48.0),
        "primary popup lays out and hit-tests before any pointer event"
    );
    assert!(
        !hits(&mut shell, RootId::Primary, 80.0, 70.0),
        "coordinates outside the popup bounds do not hit"
    );
}

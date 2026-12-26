// A host may compose the page before its window comes, for the size that it
// expects. The first frame then fits the window that came.

use std::{cell::Cell, rc::Rc};

use cranpose_app_shell::AppShell;
use cranpose_core::{
    CompositionLocalProvider, LaunchedEffect, MutableState, mutableStateOf, remember,
};
use cranpose_macros::composable;
use cranpose_render_common::graph_scene::Scene;
use cranpose_ui::{
    Box, BoxSpec, Column, ColumnSpec, Modifier, Text, TextStyle, local_safe_area_insets,
};
use cranpose_ui_graphics::{Color, EdgeInsets};

mod support;
use support::{CheckingRenderer, checking_shell, shell_of_size, signature_of};

// The size that `checking_shell` composes for.
const EXPECTED: (u32, u32) = (320, 240);
const INSETS: EdgeInsets = EdgeInsets {
    left: 0.0,
    top: 24.0,
    right: 0.0,
    bottom: 16.0,
};

// What the host of the page knows: the insets that it composed with, their
// state once the page has composed, and the frames counted by the page.
#[derive(Default, PartialEq)]
struct Host {
    composed_with: EdgeInsets,
    insets: Cell<Option<MutableState<EdgeInsets>>>,
    frames: Cell<usize>,
}

#[composable]
fn Page(host: Rc<Host>) {
    let insets = remember(|| mutableStateOf(host.composed_with)).with(|state| *state);
    host.insets.set(Some(insets));
    LaunchedEffect((), async move |scope| {
        while scope.is_active() {
            scope.with_frame_nanos(|_| {}).await;
            host.frames.set(host.frames.get() + 1);
        }
    });
    CompositionLocalProvider(
        [local_safe_area_insets().provides_computed(move |_| insets.get())],
        || {
            Column(
                Modifier::empty().fill_max_size().safe_area_padding(),
                ColumnSpec::default(),
                || {
                    Text(
                        "A line that wraps in a narrow window and stands on one line in a wide one",
                        Modifier::empty(),
                        TextStyle::default(),
                    );
                    Box(
                        Modifier::empty().fill_max_size().background(Color::BLACK),
                        BoxSpec::default(),
                        || {},
                    );
                },
            );
        },
    );
}

fn first_frame(shell: &mut AppShell<CheckingRenderer>) -> Vec<String> {
    shell.settle_initial_frame();
    signature_of(shell.scene().root_layer()).expect("the page has a scene")
}

fn composed_for(window: (u32, u32), insets: EdgeInsets) -> AppShell<CheckingRenderer> {
    let renderer = CheckingRenderer {
        scene: Scene::new(),
        rebuilds: Rc::default(),
        mismatches: None,
    };
    let host = Rc::new(Host {
        composed_with: insets,
        ..Host::default()
    });
    shell_of_size(window, renderer, move || Page(Rc::clone(&host)))
}

fn assert_first_frame_fits(window: (u32, u32), insets: EdgeInsets) {
    let host = Rc::new(Host::default());
    let page = Rc::clone(&host);
    let (mut ahead, _) = checking_shell(false, move || Page(Rc::clone(&page)));
    ahead.set_buffer_size(window.0, window.1);
    ahead.set_viewport(window.0 as f32, window.1 as f32);
    host.insets
        .get()
        .expect("the page has composed")
        .set(insets);

    assert_eq!(
        first_frame(&mut ahead),
        first_frame(&mut composed_for(window, insets)),
        "a window of {window:?} with {insets:?}"
    );
    assert_eq!(
        host.frames.get(),
        0,
        "the frame clock waits for the first frame"
    );
}

#[test]
fn the_first_frame_fits_a_window_of_another_size() {
    assert_first_frame_fits((200, 400), EdgeInsets::default());
}

#[test]
fn the_first_frame_keeps_clear_of_insets_that_came_with_the_window() {
    assert_first_frame_fits(EXPECTED, INSETS);
}

#[test]
fn the_first_frame_fits_another_size_and_its_insets() {
    assert_first_frame_fits((640, 160), INSETS);
}

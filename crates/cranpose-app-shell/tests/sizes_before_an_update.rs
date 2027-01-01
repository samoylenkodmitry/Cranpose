// A window that changes its size costs one layout an update, for the last of
// the sizes that came since the update before.

use std::{cell::RefCell, rc::Rc};

use cranpose_app_shell::AppShell;
use cranpose_macros::composable;
use cranpose_ui::{Box, BoxSpec, BoxWithConstraints, BoxWithConstraintsScope, Modifier};
use cranpose_ui_graphics::Color;

mod support;
use support::{CheckingRenderer, SceneChecks, checking_shell, shell_of_size, signature_of};

// The sizes that the page was laid out for.
type Layouts = Rc<RefCell<Vec<(f32, f32)>>>;

#[composable]
fn Page(layouts: Layouts) {
    BoxWithConstraints(Modifier::empty().fill_max_size(), move |scope| {
        let constraints = scope.constraints();
        layouts
            .borrow_mut()
            .push((constraints.max_width, constraints.max_height));
        Box(
            Modifier::empty().fill_max_size().background(Color::BLACK),
            BoxSpec::default(),
            || {},
        );
    });
}

fn page() -> (AppShell<CheckingRenderer>, Layouts) {
    let layouts = Layouts::default();
    let page = Rc::clone(&layouts);
    let (shell, _) = checking_shell(false, move || Page(Rc::clone(&page)));
    (shell, layouts)
}

fn page_composed_for(size: (u32, u32)) -> AppShell<CheckingRenderer> {
    let renderer = CheckingRenderer::new(&SceneChecks::default());
    shell_of_size(size, renderer, || Page(Layouts::default()))
}

fn drawn(shell: &AppShell<CheckingRenderer>) -> Vec<String> {
    signature_of(shell.scene().root_layer()).expect("the page has a scene")
}

const LAST: (u32, u32) = (200, 500);

fn set_sizes(shell: &mut AppShell<CheckingRenderer>, layouts: &Layouts) {
    layouts.borrow_mut().clear();
    for (width, height) in [(400, 300), (640, 160), LAST] {
        shell.set_buffer_size(width, height);
        shell.set_viewport(width as f32, height as f32);
    }
}

fn assert_one_layout_for_the_last_size(shell: &AppShell<CheckingRenderer>, layouts: &Layouts) {
    assert_eq!(
        *layouts.borrow(),
        [(LAST.0 as f32, LAST.1 as f32)],
        "the sizes that the page was laid out for"
    );
    assert_eq!(
        drawn(shell),
        drawn(&page_composed_for(LAST)),
        "the page draws as one composed for the last size"
    );
}

#[test]
fn sizes_between_two_frames_cost_one_layout() {
    let (mut shell, layouts) = page();
    shell.update();
    set_sizes(&mut shell, &layouts);
    assert!(shell.needs_update(), "a new size asks for an update");
    shell.update();
    assert_one_layout_for_the_last_size(&shell, &layouts);
}

#[test]
fn sizes_ahead_of_the_first_frame_cost_one_layout() {
    let (mut shell, layouts) = page();
    set_sizes(&mut shell, &layouts);
    shell.settle_initial_frame();
    assert_one_layout_for_the_last_size(&shell, &layouts);
}

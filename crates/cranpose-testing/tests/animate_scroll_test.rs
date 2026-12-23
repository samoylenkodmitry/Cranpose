//! A lazy column animates to an item far away and lands on it, through the
//! public shell.

use std::{cell::Cell, rc::Rc};

use cranpose_app_shell::AppShell;
use cranpose_core::location_key;
use cranpose_foundation::lazy::{LazyItems, LazyListScope, LazyListState, rememberLazyListState};
use cranpose_testing::{robot::TestRenderer, robot_assertions::find_semantics_node};
use cranpose_ui::{AnimateScroll, Box, BoxSpec, LazyColumn, LazyColumnSpec, Modifier};

const FRAME: u64 = 16_000_000;

// A lazy column of 100 rows after its first frame, with its state.
fn shown_column() -> (AppShell<TestRenderer>, LazyListState) {
    let state: Rc<Cell<Option<LazyListState>>> = Rc::new(Cell::new(None));
    let captured = Rc::clone(&state);
    let mut shell = AppShell::new(
        TestRenderer::default(),
        location_key(file!(), line!(), column!()),
        move || {
            let list = rememberLazyListState();
            captured.set(Some(list));
            LazyColumn(
                Modifier::empty().size_points(200.0, 100.0),
                list,
                LazyColumnSpec::default(),
                |scope| {
                    scope.items(LazyItems::new(100), |index| {
                        Box(
                            Modifier::empty()
                                .fill_max_width()
                                .height(if index % 2 == 0 { 20.0 } else { 30.0 })
                                .content_description(format!("row {index}")),
                            BoxSpec::default(),
                            || {},
                        );
                    });
                },
            );
        },
    );
    shell.set_viewport(200.0, 200.0);
    shell.set_buffer_size(200, 200);
    shell.set_semantics_enabled(true);
    shell.update_at_frame_time_nanos(FRAME);
    let list = state.get().expect("composed list");
    (shell, list)
}

fn run_frames(shell: &mut AppShell<TestRenderer>, frames: std::ops::Range<u64>) {
    for frame in frames {
        shell.update_at_frame_time_nanos(frame * FRAME);
    }
}

#[test]
fn animate_scroll_to_item_lands_on_an_item_beyond_the_viewport() {
    let (mut shell, list) = shown_column();
    list.animate_scroll_to_item(60, 0.0);
    run_frames(&mut shell, 2..152);
    assert_eq!(list.first_visible_item_index(), 60);
    let tree = shell.semantics_tree().expect("semantics");
    let row = find_semantics_node(tree.root(), &|node| {
        node.description.as_deref() == Some("row 60")
    })
    .expect("row 60 shows");
    assert_eq!(row.bounds.y, 0.0, "it lands at the top");
}

// Compose's `animateScrollBy` takes `spring()`: stiffness 1500 without a
// bounce, which leaves (1 + wt) e^(-wt) of the way after `t`, w = sqrt(1500).
#[test]
fn animate_scroll_by_moves_as_composes_default_spring() {
    let (mut shell, list) = shown_column();
    let scrolled = || {
        let rows = list.first_visible_item_index();
        rows.div_ceil(2) as f32 * 20.0
            + (rows / 2) as f32 * 30.0
            + list.first_visible_item_scroll_offset()
    };
    list.animate_scroll_by(1_000.0);
    run_frames(&mut shell, 2..3);
    let start = 2;
    for frame in 3..30 {
        run_frames(&mut shell, frame..frame + 1);
        let phase = 1_500_f32.sqrt() * ((frame - start) * FRAME) as f32 / 1e9;
        let expected = 1_000.0 * (1.0 - (1.0 + phase) * (-phase).exp());
        let at = scrolled();
        assert!(
            (at - expected).abs() < 1.0,
            "frame {frame}: at {at}, Compose's spring stands at {expected}"
        );
    }
}

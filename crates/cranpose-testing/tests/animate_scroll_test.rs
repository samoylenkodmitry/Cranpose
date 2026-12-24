//! A lazy column animates to an item far away and lands on it, through the
//! public shell.

use std::{cell::Cell, rc::Rc};

use cranpose_app_shell::AppShell;
use cranpose_core::location_key;
use cranpose_foundation::lazy::{LazyItems, LazyListScope, LazyListState, rememberLazyListState};
use cranpose_testing::{robot::TestRenderer, robot_assertions::find_semantics_node};
use cranpose_ui::{
    AnimateScroll, Box, BoxSpec, HorizontalPager, LazyColumn, LazyColumnSpec, Modifier, PagerSpec,
    PagerState, Size, rememberPagerState,
};

use crate::test_window;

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

// The rows of the list below: the ones after the first screen are higher.
const fn row_height(index: usize) -> f32 {
    if index < 10 { 20.0 } else { 90.0 }
}

fn rows_before(index: usize) -> f32 {
    (0..index).map(row_height).sum()
}

// The moves of a scroll until it rests, positive toward the end.
fn moves_to_rest(
    shell: &mut AppShell<TestRenderer>,
    frames: std::ops::Range<u64>,
    position: impl Fn() -> f32,
) -> Vec<f32> {
    let mut moves = Vec::new();
    for frame in frames {
        let from = position();
        run_frames(shell, frame..frame + 1);
        moves.push(position() - from);
    }
    moves.retain(|&way| way != 0.0);
    moves
}

// A spring slows down before its target, so its last moves are short. Its
// speed changes the most in the first frame, by an eighth of the way.
fn assert_springs_without_a_jump(name: &str, moves: &[f32]) {
    let end = &moves[moves.len() - 3..];
    assert!(
        end.iter().all(|&way| way.abs() < 2.0),
        "{name} ends with the moves {end:?}"
    );
    let way: f32 = moves.iter().sum();
    assert!(
        moves
            .windows(2)
            .all(|pair| (pair[1] - pair[0]).abs() < way.abs() / 5.0),
        "{name} jumps: {moves:?}"
    );
}

#[test]
fn a_spring_to_a_row_past_higher_rows_ends_without_a_jump() {
    let list: Rc<Cell<Option<LazyListState>>> = Rc::default();
    let shown = Rc::clone(&list);
    let mut shell = AppShell::new_with_size(
        TestRenderer::default(),
        location_key(file!(), line!(), column!()),
        move || {
            let state = rememberLazyListState();
            shown.set(Some(state));
            LazyColumn(
                Modifier::empty().fill_max_size(),
                state,
                LazyColumnSpec::default(),
                |scope| {
                    scope.items(LazyItems::new(100), |index| {
                        Box(
                            Modifier::empty().size_points(200.0, row_height(index)),
                            BoxSpec::default(),
                            || {},
                        );
                    });
                },
            );
        },
        (200, 200),
        (200.0, 200.0),
    );
    run_frames(&mut shell, 1..4);
    let list = list.get().expect("composed list");
    let position =
        || rows_before(list.first_visible_item_index()) + list.first_visible_item_scroll_offset();
    list.animate_scroll_to_item(60, 0.0);
    let moves = moves_to_rest(&mut shell, 100..300, position);
    assert_springs_without_a_jump("the way to row 60", &moves);
    assert!((position() - rows_before(60)).abs() < 0.001);

    // On the way back the rows get lower, and the spring comes too fast.
    list.animate_scroll_to_item(3, 0.0);
    let moves = moves_to_rest(&mut shell, 300..500, position);
    let past = moves.iter().position(|&way| way > 0.0);
    assert!(
        past.is_none_or(|frame| frame == moves.len() - 1),
        "a spring that passed row 3 rests on it in the next frame: {moves:?}"
    );
    assert!((position() - rows_before(3)).abs() < 0.001);
}

#[test]
fn a_page_turn_ends_without_a_jump_after_the_window_grew() {
    for page_spacing in [0.0, 24.0] {
        let pager: Rc<Cell<Option<PagerState>>> = Rc::default();
        let shown = Rc::clone(&pager);
        let mut shell = AppShell::new_with_size(
            TestRenderer::default(),
            location_key(file!(), line!(), column!()),
            move || {
                let state = rememberPagerState(0);
                shown.set(Some(state));
                HorizontalPager(
                    Modifier::empty().fill_max_size(),
                    state,
                    PagerSpec {
                        page_spacing,
                        ..PagerSpec::default()
                    },
                    5,
                    |_| {
                        Box(Modifier::empty().fill_max_size(), BoxSpec::default(), || {});
                    },
                );
            },
            (400, 400),
            (400.0, 400.0),
        );
        run_frames(&mut shell, 1..4);
        test_window::size_window(&mut shell, Size::new(600.0, 400.0));
        run_frames(&mut shell, 4..8);
        let pager = pager.get().expect("composed pager");
        let list = pager.lazy_list_state();
        let position = || {
            list.first_visible_item_index() as f32 * (600.0 + page_spacing)
                + list.first_visible_item_scroll_offset()
        };
        pager.animate_scroll_to_page(2);
        let moves = moves_to_rest(&mut shell, 100..300, position);
        assert_springs_without_a_jump(&format!("a turn with a gap of {page_spacing}"), &moves);
        assert_eq!(pager.current_page(), 2);
    }
}

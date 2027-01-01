// The policy of a subcompose layout may place one child twice in a pass, which
// Compose refuses. The layout shows that child once, where it placed it last,
// and goes on when the child leaves.

use std::{cell::Cell, rc::Rc};

use cranpose_core::{MutableState, SlotId, mutableStateOf, remember};
use cranpose_testing::{RobotTestRule, TestRenderer, create_headless_robot_test};
use cranpose_ui::{
    Column, ColumnSpec, MeasureResult, Modifier, Placement, Size, SubcomposeLayout,
    SubcomposeMeasureScope, Text, TextStyle,
};

const ROW: f32 = 40.0;

// The rows that each step places, one below the other, and the rows it
// measures: `1` leaves and comes back, once alone and once among others.
const STEPS: [&[u64]; 9] = [
    &[0, 1, 2],
    &[0, 1, 2, 1],
    &[0, 2, 1],
    &[1, 1, 2],
    &[2, 3],
    &[3, 1, 1, 1, 0],
    &[4, 3],
    &[4, 4],
    &[0, 1, 2, 3, 4],
];

fn row(index: u64) {
    Column(
        Modifier::empty().size_points(100.0, ROW).clickable(|_| {}),
        ColumnSpec::default(),
        move || {
            Text(
                format!("Row {index}"),
                Modifier::empty(),
                TextStyle::default(),
            );
        },
    );
}

fn rows_at(step: MutableState<usize>) {
    SubcomposeLayout(Modifier::empty(), move |scope, constraints| {
        let rows = STEPS[step.get()];
        let mut placements = Vec::new();
        for (place, &index) in rows.iter().enumerate() {
            if rows[..place].contains(&index) {
                let first = rows.iter().position(|&row| row == index).unwrap_or(place);
                let node = placements[first];
                let Placement { node_id, .. } = node;
                placements.push(Placement::new(node_id, 0.0, place as f32 * ROW, 0.0));
                continue;
            }
            let children = scope.subcompose(SlotId::new(index), (), move || row(index));
            for &child in &children {
                let child = scope.measure(child, constraints.loosen());
                placements.push(Placement::new(
                    child.node_id(),
                    0.0,
                    place as f32 * ROW,
                    0.0,
                ));
            }
        }
        MeasureResult::new(Size::new(100.0, 200.0), placements)
    });
}

// The texts on the screen and where each starts, from the top down.
fn shown(robot: &mut RobotTestRule<TestRenderer>) -> Vec<(String, f32)> {
    let mut texts: Vec<_> = robot
        .get_all_rects()
        .into_iter()
        .filter_map(|(rect, text)| Some((text?, rect.y)))
        .collect();
    texts.sort_by(|a, b| a.1.total_cmp(&b.1));
    texts
}

#[test]
fn a_child_placed_twice_shows_once_where_it_was_placed_last() {
    let slot = Rc::new(Cell::new(None));
    let captured = Rc::clone(&slot);
    let mut robot = create_headless_robot_test(100, 200, move || {
        let step = remember(|| mutableStateOf(0_usize)).with(|step| *step);
        captured.set(Some(step));
        rows_at(step);
    });
    let step: MutableState<usize> = slot.get().expect("the content composes");
    for (at, rows) in STEPS.iter().enumerate() {
        step.set(at);
        robot.wait_for_idle();
        let expected: Vec<_> = rows
            .iter()
            .enumerate()
            .filter(|&(place, index)| !rows[place + 1..].contains(index))
            .map(|(place, index)| (format!("Row {index}"), place as f32 * ROW))
            .collect();
        assert_eq!(shown(&mut robot), expected, "step {at}: {rows:?}");
    }
}

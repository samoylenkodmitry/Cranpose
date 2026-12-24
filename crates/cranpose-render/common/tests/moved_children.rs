// A container that moves its children, changes their order, drops some and
// takes new ones in one frame draws them in the order a fresh build does.

use std::{cell::Cell, rc::Rc};

use cranpose_core::MutableState;
use cranpose_ui::{
    Box, BoxSpec, Color, Column, ColumnSpec, Modifier, ScrollState, Size, Spacer, Text, TextStyle,
    run_test_composition,
};
use cranpose_ui_graphics::GraphicsLayer;

use crate::scene_probe::{fresh_graph, initial_graph, painted_text, picture, update_scene};

const VIEWPORT: Size = Size::new(240.0, 160.0);

#[derive(Clone, Copy)]
struct States {
    scroll: ScrollState,
    rows: MutableState<Vec<u64>>,
    // What every third row writes beside its number.
    turn: MutableState<u32>,
}

// The row `id`: a label, a plain box, a box around a label or a faded label.
// The first two draw in the layer of the column.
fn row(id: u64, turn: u32) {
    let turn = if id % 3 == 0 { turn } else { 0 };
    let text = format!("row {id} turn {turn}");
    let fill = Color(0.3, id as f32 / 64.0, 0.9, 1.0);
    let boxed = Modifier::empty().size_points(90.0, 14.0).background(fill);
    match id % 4 {
        0 => {
            Text(text, Modifier::empty(), TextStyle::default());
        }
        1 => {
            Box(boxed, BoxSpec::default(), || {});
        }
        2 => {
            Box(boxed, BoxSpec::default(), move || {
                Text(text.clone(), Modifier::empty(), TextStyle::default());
            });
        }
        _ => {
            let faded = Modifier::empty().graphics_layer_value(GraphicsLayer {
                alpha: 0.5,
                ..GraphicsLayer::default()
            });
            Text(text, faded, TextStyle::default());
        }
    }
}

struct Frame {
    name: &'static str,
    scroll: f32,
    turn: u32,
    rows: Vec<u64>,
}

fn frames() -> Vec<Frame> {
    let frame = |name, scroll, turn, rows| Frame {
        name,
        scroll,
        turn,
        rows,
    };
    vec![
        frame("all rows move", 10.0, 0, (0..8).collect()),
        frame(
            "rows move, turn round and two leave",
            20.0,
            0,
            vec![7, 6, 4, 2, 1, 0],
        ),
        frame(
            "rows move and the last two leave",
            30.0,
            0,
            vec![7, 6, 4, 2],
        ),
        frame(
            "rows move, change their text, the first leaves and two change places",
            5.0,
            1,
            vec![4, 6, 2],
        ),
        frame(
            "rows move, one leaves and rows enter between the others",
            15.0,
            1,
            vec![9, 2, 8, 11, 4, 10],
        ),
        frame("many rows enter", 25.0, 2, (0..60).collect()),
        frame(
            "many rows move, turn round and every fifth leaves",
            35.0,
            3,
            (0..60).rev().filter(|id| id % 5 != 0).collect(),
        ),
        frame(
            "many rows move, change places by pairs and every fourth leaves",
            0.0,
            4,
            (0..60)
                .filter(|id| id % 5 != 0 && id % 4 != 3)
                .map(|id| id ^ 1)
                .collect(),
        ),
        frame("all rows leave", 10.0, 4, Vec::new()),
        frame("rows come back", 20.0, 5, vec![3, 1, 2, 0]),
    ]
}

#[test]
fn children_that_move_and_leave_in_one_frame_draw_in_the_order_of_a_fresh_scene() {
    let states: Rc<Cell<Option<States>>> = Rc::new(Cell::new(None));
    let slot = Rc::clone(&states);
    let mut composition = run_test_composition(move || {
        let scroll = cranpose_core::remember(|| ScrollState::new(0.0)).with(|state| *state);
        let rows = cranpose_core::rememberMutableStateOf(|| (0..8).collect::<Vec<u64>>());
        let turn = cranpose_core::rememberMutableStateOf(|| 0_u32);
        slot.set(Some(States { scroll, rows, turn }));
        Column(
            Modifier::empty()
                .size(VIEWPORT)
                .vertical_scroll(scroll, false),
            ColumnSpec::default(),
            move || {
                Spacer(Modifier::empty().size_points(10.0, 200.0));
                for id in rows.get() {
                    cranpose_core::key(id, || row(id, turn.get()));
                }
            },
        );
    });
    let root = composition.root().expect("root");
    let mut graph = initial_graph(&mut composition, root, VIEWPORT);
    let states = states.get().expect("states");
    for frame in frames() {
        states.scroll.scroll_to(frame.scroll);
        states.turn.set(frame.turn);
        states.rows.set(frame.rows.clone());
        update_scene(&mut composition, root, VIEWPORT, &mut graph);
        assert_eq!(
            picture(&graph),
            picture(&fresh_graph(&mut composition, root)),
            "{}: the updated scene is the one a fresh build makes",
            frame.name
        );
        let mut painted = Vec::new();
        painted_text(graph.root_layer().expect("a scene"), &mut painted);
        let labels = frame.rows.iter().filter(|&id| id % 4 != 1);
        assert_eq!(
            painted,
            labels
                .map(|&id| {
                    let turn = if id % 3 == 0 { frame.turn } else { 0 };
                    format!("row {id} turn {turn}")
                })
                .collect::<Vec<_>>(),
            "{}: the rows paint in the order of the column",
            frame.name
        );
    }
}

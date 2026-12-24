// A container that moves its children, changes their order, drops some and
// takes new ones in one frame draws them in the order a fresh build does.

use std::{cell::Cell, rc::Rc};

use cranpose_core::{MutableState, NodeId};
use cranpose_render_common::NodeUpdate;
use cranpose_ui::{
    Box, BoxSpec, Color, Column, ColumnSpec, Modifier, ScrollState, Size, Spacer, Text, TextStyle,
    run_test_composition,
};
use cranpose_ui_graphics::GraphicsLayer;

use crate::scene_probe::{
    fresh_graph, initial_graph, painted_text, picture, update_scene_in_order,
};

const VIEWPORT: Size = Size::new(240.0, 160.0);
const ABOVE: f32 = 200.0;

#[derive(Clone, Copy)]
struct States {
    scroll: ScrollState,
    // The height of the spacer above the rows.
    above: MutableState<f32>,
    rows: MutableState<Vec<u64>>,
    turn: MutableState<u32>,
}

// What the row `id` writes: every third one names the turn too.
fn label(id: u64, turn: u32) -> String {
    let turn = if id.is_multiple_of(3) { turn } else { 0 };
    format!("row {id} turn {turn}")
}

// The row `id`: a label, a plain box, a box around a label or a faded label.
// The first two draw in the layer of the column.
fn row(id: u64, turn: u32) {
    let text = label(id, turn);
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
    above: f32,
    turn: u32,
    rows: Vec<u64>,
}

fn frames() -> Vec<Frame> {
    let frame = |name, scroll, turn, rows| Frame {
        name,
        scroll,
        above: ABOVE,
        turn,
        rows,
    };
    vec![
        frame("the column scrolls", 10.0, 0, (0..8).collect()),
        Frame {
            above: ABOVE + 7.0,
            ..frame("the rows move down", 10.0, 0, (0..8).collect())
        },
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
            "the first ten rows leave and ten follow the last",
            30.0,
            2,
            (10..70).collect(),
        ),
        frame(
            "ten rows enter before the others and the last ten leave",
            30.0,
            2,
            (0..60).collect(),
        ),
        frame(
            "a row moves to the front, one to the end and one between them leaves",
            30.0,
            2,
            [40].into_iter()
                .chain((0..60).filter(|id| ![7, 20, 40].contains(id)))
                .chain([7])
                .collect(),
        ),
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
    draw_as_a_fresh_scene(|_| {});
}

#[test]
fn the_picture_does_not_follow_the_order_of_the_updates() {
    draw_as_a_fresh_scene(<[_]>::reverse);
}

#[test]
fn root_losing_its_only_child_and_changing_color_draws_new_color() {
    #[derive(Clone, Copy)]
    struct RootStates {
        show_child: MutableState<bool>,
        color: MutableState<Color>,
    }

    for arrange in [|_: &mut [(NodeId, NodeUpdate)]| {}, <[_]>::reverse] {
        let states: Rc<Cell<Option<RootStates>>> = Rc::new(Cell::new(None));
        let slot = Rc::clone(&states);
        let mut composition = run_test_composition(move || {
            let show_child = cranpose_core::rememberMutableStateOf(|| true);
            let color = cranpose_core::rememberMutableStateOf(|| Color(0.2, 0.4, 0.6, 1.0));
            slot.set(Some(RootStates { show_child, color }));
            Box(
                Modifier::empty().size(VIEWPORT).background(color.get()),
                BoxSpec::default(),
                move || {
                    if show_child.get() {
                        Text(
                            "only child".to_string(),
                            Modifier::empty(),
                            TextStyle::default(),
                        );
                    }
                },
            );
        });
        let root = composition.root().expect("root");
        let mut graph = initial_graph(&mut composition, root, VIEWPORT);
        let RootStates { show_child, color } = states.get().expect("states");
        show_child.set(false);
        color.set(Color(0.9, 0.1, 0.2, 1.0));
        update_scene_in_order(&mut composition, root, VIEWPORT, &mut graph, arrange);
        assert_eq!(
            picture(&graph),
            picture(&fresh_graph(&mut composition, root)),
            "root losing its only child while changing color draws the new color"
        );
    }
}

// Draws every frame with its updates in the order that `arrange` gives them.
fn draw_as_a_fresh_scene(arrange: fn(&mut [(NodeId, NodeUpdate)])) {
    let states: Rc<Cell<Option<States>>> = Rc::new(Cell::new(None));
    let slot = Rc::clone(&states);
    let mut composition = run_test_composition(move || {
        let scroll = cranpose_core::remember(|| ScrollState::new(0.0)).with(|state| *state);
        let above = cranpose_core::rememberMutableStateOf(|| ABOVE);
        let rows = cranpose_core::rememberMutableStateOf(|| (0..8).collect::<Vec<u64>>());
        let turn = cranpose_core::rememberMutableStateOf(|| 0_u32);
        slot.set(Some(States {
            scroll,
            above,
            rows,
            turn,
        }));
        Column(
            Modifier::empty()
                .size(VIEWPORT)
                .vertical_scroll(scroll, false),
            ColumnSpec::default(),
            move || {
                Spacer(Modifier::empty().size_points(10.0, above.get()));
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
        states.above.set(frame.above);
        states.turn.set(frame.turn);
        states.rows.set(frame.rows.clone());
        update_scene_in_order(&mut composition, root, VIEWPORT, &mut graph, arrange);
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
            labels.map(|&id| label(id, frame.turn)).collect::<Vec<_>>(),
            "{}: the rows paint in the order of the column",
            frame.name
        );
    }
}

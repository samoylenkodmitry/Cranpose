//! A column whose children move in place tells a change of its own background
//! from the move of a child, and draws as a fresh scene does.

use std::{cell::Cell, rc::Rc};

use cranpose_core::MutableState;
use cranpose_render_common::{
    graph_scene::Scene,
    scene_store::{ItemRef, LayerRef},
};
use cranpose_ui::{Box, BoxSpec, Color, Column, ColumnSpec, Modifier, Size, run_test_composition};

use crate::scene_probe::{fresh_graph, initial_graph, solid_rects, update_scene};

const VIEWPORT: Size = Size::new(240.0, 240.0);
const RED: Color = Color(1.0, 0.0, 0.0, 1.0);
const BLUE: Color = Color(0.0, 0.0, 1.0, 1.0);
const CHILD: Color = Color(0.0, 1.0, 0.0, 1.0);

// The height of the column's first child, the height of the column and its
// background.
type Look = (
    MutableState<f32>,
    MutableState<f32>,
    MutableState<Option<Color>>,
);

// A box that holds a box, which keeps a record of its own.
fn nested_box(height: f32) {
    Box(
        Modifier::empty().size(Size::new(20.0, height)),
        BoxSpec::default(),
        || {
            Box(
                Modifier::empty()
                    .size(Size::new(4.0, 4.0))
                    .background(CHILD),
                BoxSpec::default(),
                || {},
            );
        },
    );
}

fn column(scene: &Scene) -> LayerRef<'_> {
    let root = scene.root_layer().expect("a scene");
    root.items()
        .find_map(|item| match item {
            ItemRef::Layer(child) => Some(child),
            _ => None,
        })
        .expect("the column keeps a layer")
}

#[test]
fn a_column_changes_itself_only_with_its_own_draws_or_size() {
    let look = Rc::new(Cell::new(None::<Look>));
    let slot = Rc::clone(&look);
    let mut composition = run_test_composition(move || {
        let slot = Rc::clone(&slot);
        Box(Modifier::empty(), BoxSpec::default(), move || {
            let gap = cranpose_core::rememberMutableStateOf(|| 20.0_f32);
            let height = cranpose_core::rememberMutableStateOf(|| 100.0_f32);
            let fill = cranpose_core::rememberMutableStateOf(|| None::<Color>);
            slot.set(Some((gap, height, fill)));
            let mut modifier = Modifier::empty().size(Size::new(200.0, height.get()));
            if let Some(fill) = fill.get() {
                modifier = modifier.background(fill);
            }
            Column(modifier, ColumnSpec::default(), move || {
                nested_box(gap.get());
                nested_box(20.0);
            });
        });
    });
    let root = composition.root().expect("a root node");
    let mut scene = initial_graph(&mut composition, root, VIEWPORT);
    let (gap_state, height_state, fill_state) = look.get().expect("the column composed");

    for (gap, height, fill, changes) in [
        (30.0, 100.0, None, false),
        (35.0, 100.0, Some(RED), true),
        (40.0, 100.0, Some(RED), false),
        (45.0, 100.0, Some(BLUE), true),
        (50.0, 100.0, None, true),
        (55.0, 120.0, None, true),
        (60.0, 140.0, Some(RED), true),
        (65.0, 140.0, Some(RED), false),
    ] {
        let before = column(&scene).changes();
        gap_state.set(gap);
        height_state.set(height);
        fill_state.set(fill);
        update_scene(&mut composition, root, VIEWPORT, &mut scene);
        let step = format!("gap {gap}, height {height}, fill {fill:?}");
        assert_eq!(
            !column(&scene).changes().same_own(before),
            changes,
            "whether the column changed itself: {step}"
        );
        let fresh = fresh_graph(&mut composition, root);
        assert_eq!(solid_rects(&scene), solid_rects(&fresh), "{step}");
    }
}

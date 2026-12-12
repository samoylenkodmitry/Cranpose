// The nodes a layout names to the scene: a first layout measures and then
// places every node, and the scene takes each node it reshaped once, on a
// screen of thousands of nodes.

use cranpose_ui::{Box, BoxSpec, Column, ColumnSpec, Modifier, Size};

use crate::text_measured_layout_integration::layout_composition;

const ROWS: usize = 5000;

#[test]
fn a_first_layout_names_each_node_to_the_scene_once() {
    let mut composition = cranpose_ui::run_test_composition(|| {
        Column(Modifier::empty(), ColumnSpec::default(), || {
            for _ in 0..ROWS {
                Box(
                    Modifier::empty().size_points(10.0, 0.2),
                    BoxSpec::default(),
                    || {},
                );
            }
        });
    });
    layout_composition(
        &mut composition,
        Size {
            width: 100.0,
            height: 1000.0,
        },
    );
    let reshaped = cranpose_ui::take_geometry_scene_nodes().reshaped;
    let mut once = reshaped.clone();
    once.sort_unstable();
    once.dedup();
    assert!(reshaped.len() > ROWS, "{} reshaped nodes", reshaped.len());
    assert_eq!(once.len(), reshaped.len(), "a node is named twice");
}

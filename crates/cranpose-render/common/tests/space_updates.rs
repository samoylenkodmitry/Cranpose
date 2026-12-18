// A node beneath a layer in 3D that an update moves in place publishes its
// window rect where the scene shows it now, as a fresh scene publishes it.

use std::{cell::Cell, rc::Rc};

use cranpose_core::{MutableState, NodeId, mutableStateOf};
use cranpose_render_common::NodeUpdate;
use cranpose_ui::{Box, BoxSpec, Modifier, Size, space::Scene3d};
use cranpose_ui_graphics::Rect;

use crate::{
    mesh_surface_hits::{FAR, PANEL, VIEWPORT, camera, panel_transform, pressable},
    scene_probe::{fresh_graph, initial_graph, relayout, with_applier},
};

#[test]
fn a_node_moved_beneath_a_layer_in_3d_publishes_where_it_shows() {
    let shift = Rc::new(Cell::new(None::<MutableState<f32>>));
    let moved = Rc::new(Cell::new(None::<NodeId>));
    let sink = Rc::new(Cell::new(Rect::from_size(Size::ZERO)));
    let (draw_shift, draw_moved, draw_sink) =
        (Rc::clone(&shift), Rc::clone(&moved), Rc::clone(&sink));
    let mut composition = cranpose_ui::run_test_composition(move || {
        let surface = pressable(Rc::default());
        let (shift, moved, sink) = (
            Rc::clone(&draw_shift),
            Rc::clone(&draw_moved),
            Rc::clone(&draw_sink),
        );
        Box(
            Modifier::empty()
                .fill_max_size()
                .scene3d(|| Scene3d::new(camera())),
            BoxSpec::default(),
            move || {
                let (shift, moved, sink) = (Rc::clone(&shift), Rc::clone(&moved), Rc::clone(&sink));
                Box(
                    surface(("panel", PANEL, panel_transform(FAR, 0.4))),
                    BoxSpec::default(),
                    move || {
                        let x = cranpose_core::remember(|| mutableStateOf(0.0_f32))
                            .with(|state| *state);
                        shift.set(Some(x));
                        moved.set(Some(Box(
                            Modifier::empty()
                                .offset(x.get(), 0.0)
                                .size(Size::new(40.0, 40.0))
                                .report_window_rect(Rc::clone(&sink)),
                            BoxSpec::default(),
                            || {},
                        )));
                    },
                );
            },
        );
    });
    let root = composition.root().expect("a root");
    let mut scene = initial_graph(&mut composition, root, VIEWPORT);
    let before = sink.get();

    shift.get().expect("composed").set(120.0);
    relayout(&mut composition, root, VIEWPORT);
    let node = moved.get().expect("the moved box");
    with_applier(&mut composition, |applier| {
        assert!(
            scene.update_from_applier(applier, root, &[(node, NodeUpdate::Moved)]),
            "the update applies in place"
        );
    });
    let published = sink.get();
    assert_ne!(published, before, "the node publishes its new place");
    let _fresh = fresh_graph(&mut composition, root);
    assert_eq!(sink.get(), published, "a fresh scene publishes the same");
}

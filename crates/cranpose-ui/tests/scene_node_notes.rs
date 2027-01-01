// The nodes a layout names to the scene: a first layout measures and then
// places every node, and the scene takes each node it reshaped once, on a
// screen of thousands of nodes.

use cranpose_ui::{Box, BoxSpec, Column, ColumnSpec, Modifier, Size};

use crate::text_measured_layout_integration::layout_composition;

const ROWS: usize = 5000;

#[test]
fn returning_an_earlier_pass_keeps_the_next_resize() {
    use cranpose_core::{Composition, MemoryApplier, location_key};
    use cranpose_ui::LayoutEngine;

    let mut composition = Composition::new(MemoryApplier::new());
    let handle = composition.runtime_handle();
    let context = cranpose_ui::AppContext::new_with_density(1.0, Some(handle.clone()));
    let _scope = context.enter_scope();
    composition
        .render(location_key(file!(), line!(), column!()), || {
            Box(
                Modifier::empty().fill_max_width(),
                BoxSpec::default(),
                || {},
            );
        })
        .expect("render");
    let root = composition.root().expect("composition root");
    let applier = composition.applier_handle();
    applier.borrow().set_runtime_handle(handle);
    let layout = |width| {
        applier
            .compute_layout(
                root,
                Size {
                    width,
                    height: 100.0,
                },
            )
            .expect("layout");
    };
    layout(80.0);
    let mut first = cranpose_ui::take_geometry_scene_nodes();
    assert!(first.reshaped.contains(&root));
    layout(140.0);
    first.recycle(&context);
    let mut second = cranpose_ui::take_geometry_scene_nodes();
    assert!(second.reshaped.contains(&root));
    second.recycle(&context);
    assert!(cranpose_ui::take_geometry_scene_nodes().is_empty());
    applier.borrow().clear_runtime_handle();
}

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

#[test]
fn suppressed_geometry_notes_skip_per_node_lists_and_restore_recording() {
    use cranpose_core::{Composition, MemoryApplier, location_key};
    use cranpose_ui::LayoutEngine;

    let mut composition = Composition::new(MemoryApplier::new());
    let context =
        cranpose_ui::AppContext::new_with_density(1.0, Some(composition.runtime_handle()));
    let _scope = context.enter_scope();
    composition
        .render(location_key(file!(), line!(), column!()), || {
            Column(
                Modifier::empty().fill_max_width(),
                ColumnSpec::default(),
                || {
                    for _ in 0..32 {
                        Box(
                            Modifier::empty().size_points(10.0, 4.0),
                            BoxSpec::default(),
                            || {},
                        );
                    }
                },
            );
        })
        .expect("initial render succeeds");
    let root = composition.root().expect("composition root");
    let handle = composition.runtime_handle();

    let guard = context.suppress_geometry_scene_notes();
    {
        let applier = composition.applier_handle();
        applier.borrow().set_runtime_handle(handle.clone());
        let _layout = applier
            .compute_layout(
                root,
                Size {
                    width: 100.0,
                    height: 200.0,
                },
            )
            .expect("initial layout");
        applier.borrow().clear_runtime_handle();
    }
    assert!(
        guard.finish(),
        "suppressed layout must report geometry dirt"
    );
    assert!(
        cranpose_ui::take_geometry_scene_nodes().is_empty(),
        "suppressed layout must not populate per-node geometry lists"
    );

    {
        let applier = composition.applier_handle();
        applier.borrow().set_runtime_handle(handle);
        let _layout = applier
            .compute_layout(
                root,
                Size {
                    width: 120.0,
                    height: 200.0,
                },
            )
            .expect("second layout");
        applier.borrow().clear_runtime_handle();
    }
    assert!(
        !cranpose_ui::take_geometry_scene_nodes().reshaped.is_empty(),
        "recording must resume once the suppression guard finishes"
    );
}

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use cranpose_core::{ApplierHandle, MemoryApplier, NodeId, SlotId};
use cranpose_ui::{
    Box, BoxSpec, LayoutEngine, LayoutNode, MeasureLayoutOptions, Modifier, Placement, Size,
    SubcomposeLayout, SubcomposeLayoutScope, SubcomposeMeasureScope,
    build_layout_tree_from_applier, build_semantics_tree_from_applier,
    layout::can_skip_scroll_reveal_from_applier, measure_layout_with_options, run_test_composition,
    top_modal_from_applier, update_semantics_tree_from_applier,
};

const VIEWPORT: Size = Size {
    width: 320.0,
    height: 240.0,
};

type Tree = ApplierHandle<MemoryApplier>;

/// What the recorders of a composition find when they borrow the tree that
/// reports them.
#[derive(Default)]
struct Probe {
    tree: RefCell<Option<Tree>>,
    recorded: RefCell<Vec<&'static str>>,
    refused: RefCell<Vec<&'static str>>,
}

impl Probe {
    fn modifier(self: &Rc<Self>, name: &'static str) -> Modifier {
        let probe = Rc::clone(self);
        Modifier::empty().semantics(move |config| {
            config.content_description = Some(name.into());
            if let Some(tree) = &*probe.tree.borrow() {
                probe.recorded.borrow_mut().push(name);
                if tree.try_borrow().is_err() {
                    probe.refused.borrow_mut().push(name);
                }
            }
        })
    }
}

fn probed_content(probe: &Rc<Probe>, inner: &Rc<Cell<Option<NodeId>>>) {
    let outer = Rc::clone(probe);
    let inner = Rc::clone(inner);
    Box(probe.modifier("box"), BoxSpec::default(), move || {
        let slot = Rc::clone(&outer);
        let inner = Rc::clone(&inner);
        SubcomposeLayout(outer.modifier("subcompose"), move |scope, constraints| {
            let slot = Rc::clone(&slot);
            let inner = Rc::clone(&inner);
            let children = scope.subcompose(SlotId::new(0), (), move || {
                inner.set(Some(Box(
                    slot.modifier("slot").size_points(20.0, 20.0),
                    BoxSpec::default(),
                    || {},
                )));
            });
            let child = scope.measure(children[0], constraints);
            let placement = Placement::new(child.node_id(), 0.0, 0.0, 0.0);
            scope.layout(child.width(), child.height(), [placement])
        });
    });
}

const EVERY_RECORDER: &[&str] = &["box", "subcompose", "slot"];

/// Runs `output` on a tree that is laid out. Each of `recorders` has to run,
/// with nothing borrowing the tree.
fn assert_recorders_find_the_tree_free(
    name: &str,
    recorders: &[&str],
    output: impl FnOnce(&Tree, NodeId, NodeId),
) {
    let probe = Rc::new(Probe::default());
    let inner = Rc::new(Cell::new(None));
    let mut composition = run_test_composition({
        let (probe, inner) = (Rc::clone(&probe), Rc::clone(&inner));
        move || probed_content(&probe, &inner)
    });
    let root = composition.root().expect("composed root");
    composition
        .measure_layout(root, VIEWPORT)
        .expect("the first layout");
    composition.with_runtime_applier(|tree| {
        probe.tree.replace(Some(tree.clone()));
        output(tree, root, inner.get().expect("the slot's content"));
        probe.tree.take();
    });
    for recorder in recorders {
        assert!(
            probe.recorded.borrow().contains(recorder),
            "{name}: the recorder of the {recorder} did not run"
        );
    }
    assert_eq!(
        *probe.refused.borrow(),
        [""; 0],
        "{name}: the tree was borrowed"
    );
}

#[test]
fn a_layout_pass_runs_recorders_while_nothing_borrows_the_tree() {
    for (collect_semantics, build_layout_tree) in [(true, true), (true, false), (false, true)] {
        let options = MeasureLayoutOptions {
            collect_semantics,
            build_layout_tree,
        };
        assert_recorders_find_the_tree_free(
            &format!("{options:?}"),
            EVERY_RECORDER,
            |tree, root, _| {
                measure_layout_with_options(tree, root, VIEWPORT, options).expect("layout");
            },
        );
    }
    assert_recorders_find_the_tree_free("compute_layout", EVERY_RECORDER, |tree, root, _| {
        tree.compute_layout(root, VIEWPORT).expect("layout");
    });
}

#[test]
fn a_walk_of_the_placed_nodes_runs_recorders_while_nothing_borrows_the_tree() {
    assert_recorders_find_the_tree_free("layout tree", EVERY_RECORDER, |tree, root, _| {
        build_layout_tree_from_applier(tree, root).expect("layout tree");
    });
    assert_recorders_find_the_tree_free("semantics tree", EVERY_RECORDER, |tree, root, _| {
        build_semantics_tree_from_applier(tree, root).expect("semantics tree");
    });
    assert_recorders_find_the_tree_free(
        "kept semantics tree",
        EVERY_RECORDER,
        |tree, root, inner| {
            let mut kept = None;
            update_semantics_tree_from_applier(tree, root, &mut kept).expect("the first tree");
            tree.borrow()
                .with_node::<LayoutNode, _>(inner, |node| node.mark_needs_semantics())
                .expect("the slot's content");
            update_semantics_tree_from_applier(tree, root, &mut kept).expect("an update");
        },
    );
    assert_recorders_find_the_tree_free("top modal", EVERY_RECORDER, |tree, root, _| {
        assert_eq!(top_modal_from_applier(tree, root), Ok(None));
    });
    assert_recorders_find_the_tree_free(
        "scroll reveal",
        &["box", "subcompose"],
        |tree, root, inner| {
            assert_eq!(
                can_skip_scroll_reveal_from_applier(tree, root, inner),
                Ok(true)
            );
        },
    );
}

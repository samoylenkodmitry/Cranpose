use std::{cell::RefCell, rc::Rc};

use cranpose_core::Node;
use cranpose_ui_graphics::Size as GeometrySize;
use cranpose_ui_layout::{Constraints, Measurables, MeasureResult, MeasureScope};

use super::*;
use crate::{
    MovedSceneNode,
    widgets::nodes::{OwnedParts, layout_node_registry::layout_node_registry_stats},
};

/// The node that places the nodes of these tests.
const PLACER: Option<NodeId> = Some(NodeId(3));

/// The nodes the last layout moved, taken.
fn moved_ids() -> Vec<NodeId> {
    crate::take_geometry_scene_nodes()
        .moved
        .iter()
        .map(|moved| moved.node)
        .collect()
}

#[derive(Default)]
struct TestMeasurePolicy;

impl MeasurePolicy for TestMeasurePolicy {
    fn measure(
        &self,
        _scope: &dyn MeasureScope,
        _measurables: Measurables<'_>,
        _constraints: Constraints,
    ) -> MeasureResult {
        MeasureResult::new(
            GeometrySize {
                width: 0.0,
                height: 0.0,
            },
            Vec::new(),
        )
    }

    fn min_intrinsic_width(&self, _measurables: Measurables<'_>, _height: f32) -> f32 {
        0.0
    }

    fn max_intrinsic_width(&self, _measurables: Measurables<'_>, _height: f32) -> f32 {
        0.0
    }

    fn min_intrinsic_height(&self, _measurables: Measurables<'_>, _width: f32) -> f32 {
        0.0
    }

    fn max_intrinsic_height(&self, _measurables: Measurables<'_>, _width: f32) -> f32 {
        0.0
    }
}

fn fresh_node() -> LayoutNode {
    node_with(Modifier::empty())
}

fn node_with(modifier: Modifier) -> LayoutNode {
    LayoutNode::new(modifier, Rc::new(TestMeasurePolicy))
}

#[test]
fn bubbling_preserves_the_layout_nodes_existing_owner() {
    let _app_context = crate::render_state::app_context_test_scope();
    let mut node = fresh_node();
    node.set_parent_for_bubbling(NodeId(41));
    node.set_parent_for_bubbling(NodeId(42));
    assert_eq!(node.parent(), Some(NodeId(41)));
    node.on_removed_from_parent();
    node.set_parent_for_bubbling(NodeId(42));
    assert_eq!(node.parent(), Some(NodeId(42)));
}

#[test]
fn modifier_slices_cache_preserves_live_snapshot_isolation() {
    let _app_context = crate::render_state::app_context_test_scope();
    let mut node = fresh_node();
    let old_snapshot = node.modifier_slices_snapshot();
    let old_snapshot_ptr = Rc::as_ptr(&old_snapshot);

    node.set_modifier(Modifier::empty().background(crate::modifier::Color::WHITE));

    let updated = node.modifier_slices_snapshot();
    assert_ne!(Rc::as_ptr(&updated), old_snapshot_ptr);
    assert_eq!(old_snapshot.draw_commands().len(), 0);
}

#[test]
fn a_changed_modifier_collects_its_slices_once_at_the_next_update() {
    let _app_context = crate::render_state::app_context_test_scope();
    let mut node = fresh_node();
    node.set_node_id(NodeId(7));
    node.set_modifier(Modifier::empty().background(crate::modifier::Color::WHITE));
    assert!(
        node.modifier_slices_stale(),
        "composition leaves the slices to the next scene"
    );
    assert_eq!(node.modifier_slices().draw_commands().len(), 1);

    node.update_modifier_slices();
    let slices = node.modifier_slices_snapshot();
    assert_eq!(slices.draw_commands().len(), 1);
    assert!(!node.modifier_slices_stale());
    assert!(
        Rc::ptr_eq(&slices, &node.modifier_slices_snapshot()),
        "a second read reuses the collected slices"
    );
}

#[test]
fn an_equal_modifier_leaves_the_chain_and_its_slices_as_they_were() {
    let _app_context = crate::render_state::app_context_test_scope();
    let mut node = fresh_node();
    let padded = |padding| {
        Modifier::empty()
            .padding(padding)
            .background(crate::modifier::Color::WHITE)
    };
    node.set_modifier(padded(4.0));
    node.update_modifier_slices();
    let held = node.modifier_slices_snapshot();

    node.set_modifier(padded(4.0));
    assert!(
        Rc::ptr_eq(&held, &node.modifier_slices_snapshot()),
        "an equal modifier is not synced or collected again"
    );

    node.set_modifier(padded(5.0));
    assert!(
        !Rc::ptr_eq(&held, &node.modifier_slices_snapshot()),
        "a changed modifier is"
    );
}

#[test]
fn layout_node_registry_frees_its_room_after_large_cleanup() {
    let _app_context = crate::render_state::app_context_test_scope();
    let app_context = AppContext::new_with_density(1.0, None);
    app_context.enter(|| {
        let nodes: Vec<_> = (0..2048)
            .map(|id| {
                let node = fresh_node();
                let owner_context_id = register_layout_node(NodeId(id), &node);
                (id, owner_context_id, node)
            })
            .collect();

        for (id, owner_context_id, _) in &nodes {
            unregister_layout_node(*owner_context_id, NodeId(*id));
        }

        let stats = layout_node_registry_stats();
        assert_eq!(stats.len, 0);
        assert_eq!(stats.capacity, 0, "an emptied registry keeps no room");
    });
}

#[test]
fn layout_node_registry_is_scoped_by_app_context() {
    let _app_context = crate::render_state::app_context_test_scope();
    let first = AppContext::new_with_density(1.0, None);
    let second = AppContext::new_with_density(1.0, None);

    let first_id = 100;
    let virtual_node = LayoutNode::new_virtual();
    let regular_node = fresh_node();

    first.enter(|| {
        register_layout_node(NodeId(first_id), &virtual_node);
        register_layout_node(NodeId(101), &regular_node);
        assert_eq!(layout_node_registry_stats().len, 2);
    });

    second.enter(|| {
        assert_eq!(layout_node_registry_stats().len, 0);
    });

    first.enter(|| {
        let owner_context_id = crate::render_state::current_app_context_id();
        unregister_layout_node(owner_context_id, NodeId(first_id));
        unregister_layout_node(owner_context_id, NodeId(101));
        assert_eq!(layout_node_registry_stats().len, 0);
    });
}

fn invalidation(kind: InvalidationKind) -> ModifierInvalidation {
    ModifierInvalidation::new(kind, NodeCapabilities::for_invalidation(kind))
}

#[test]
fn layout_invalidation_requires_layout_capability() {
    let _app_context = crate::render_state::app_context_test_scope();
    let node = node_with(Modifier::empty().draw_behind(|_| {}));
    node.clear_needs_measure();
    node.clear_needs_layout();

    node.dispatch_modifier_invalidations(&[invalidation(InvalidationKind::Layout)]);

    assert!(!node.needs_measure());
    assert!(!node.needs_layout());
}

#[test]
fn semantics_configuration_reflects_modifier_state() {
    let _app_context = crate::render_state::app_context_test_scope();
    let mut node = fresh_node();
    node.set_modifier(Modifier::empty().semantics(|config| {
        config.content_description = Some("greeting".into());
        config.is_clickable = true;
    }));

    let config = node
        .semantics_configuration()
        .expect("expected semantics configuration");
    assert_eq!(config.content_description.as_deref(), Some("greeting"));
    assert!(config.is_clickable);
}

#[test]
fn layout_invalidation_marks_flags_when_capability_present() {
    let _app_context = crate::render_state::app_context_test_scope();
    let _guard = crate::render_state::render_state_test_guard();
    crate::reset_render_state_for_tests();
    let node = node_with(Modifier::empty().padding(1.0));
    node.id.set(Some(NodeId(11)));
    node.clear_needs_measure();
    node.clear_needs_layout();

    node.dispatch_modifier_invalidations(&[invalidation(InvalidationKind::Layout)]);

    assert!(node.needs_measure());
    assert!(node.needs_layout());
    assert_eq!(crate::take_layout_repass_nodes(), vec![NodeId(11)]);
    assert!(
        !crate::take_layout_invalidation(),
        "a scoped modifier invalidation must not invalidate the whole tree"
    );
}

#[test]
fn layout_invalidation_skips_repass_while_composing() {
    let _app_context = crate::render_state::app_context_test_scope();
    let _guard = crate::render_state::render_state_test_guard();
    crate::reset_render_state_for_tests();

    let node = Rc::new(RefCell::new(node_with(Modifier::empty().padding(1.0))));
    {
        let node = node.borrow_mut();
        node.id.set(Some(NodeId(17)));
        node.clear_needs_measure();
        node.clear_needs_layout();
    }

    let node_for_composition = Rc::clone(&node);
    let _composition = crate::run_test_composition(move || {
        node_for_composition
            .borrow()
            .dispatch_modifier_invalidations(&[invalidation(InvalidationKind::Layout)]);
    });

    let node = node.borrow();
    assert!(node.needs_measure());
    assert!(node.needs_layout());
    assert!(crate::take_layout_repass_nodes().is_empty());
    assert!(!crate::take_layout_invalidation());
}

#[test]
fn draw_invalidation_marks_redraw_flag_when_capable() {
    let _app_context = crate::render_state::app_context_test_scope();
    let node = node_with(Modifier::empty().draw_behind(|_| {}));
    node.clear_needs_measure();
    node.clear_needs_layout();

    node.dispatch_modifier_invalidations(&[invalidation(InvalidationKind::Draw)]);

    assert!(node.needs_redraw());
    assert!(!node.needs_layout());
}

#[test]
fn draw_invalidation_capability_marks_redraw_for_layout_modifier_update() {
    let _app_context = crate::render_state::app_context_test_scope();
    let node = node_with(Modifier::empty().padding(1.0));
    node.clear_needs_measure();
    node.clear_needs_layout();
    node.clear_needs_redraw();

    node.dispatch_modifier_invalidations(&[ModifierInvalidation::new(
        InvalidationKind::Draw,
        NodeCapabilities::DRAW,
    )]);

    assert!(node.needs_redraw());
    assert!(!node.needs_measure());
    assert!(!node.needs_layout());
}

#[test]
fn semantics_invalidation_sets_semantics_flag_only() {
    let _app_context = crate::render_state::app_context_test_scope();
    let node = node_with(Modifier::empty().semantics(|_| {}));
    node.clear_needs_measure();
    node.clear_needs_layout();
    node.clear_needs_semantics();

    node.dispatch_modifier_invalidations(&[invalidation(InvalidationKind::Semantics)]);

    assert!(node.needs_semantics());
    assert!(!node.needs_measure());
    assert!(!node.needs_layout());
}

#[test]
fn pointer_invalidation_requires_pointer_capability() {
    let _app_context = crate::render_state::app_context_test_scope();
    let node = node_with(Modifier::empty().draw_behind(|_| {}));
    node.clear_needs_pointer_pass();

    node.dispatch_modifier_invalidations(&[invalidation(InvalidationKind::PointerInput)]);

    assert!(!node.needs_pointer_pass());
}

#[test]
fn pointer_invalidation_marks_flag_and_requests_queue() {
    let _app_context = crate::render_state::app_context_test_scope();
    let node = node_with(Modifier::empty().clickable(|_| {}));
    node.clear_needs_pointer_pass();

    node.dispatch_modifier_invalidations(&[invalidation(InvalidationKind::PointerInput)]);

    assert!(node.needs_pointer_pass());
}

#[test]
fn focus_invalidation_requires_focus_capability() {
    let _app_context = crate::render_state::app_context_test_scope();
    let node = node_with(Modifier::empty().draw_behind(|_| {}));
    node.clear_needs_focus_sync();
    crate::take_focus_invalidation();

    node.dispatch_modifier_invalidations(&[invalidation(InvalidationKind::Focus)]);

    assert!(!node.needs_focus_sync());
    assert!(!crate::take_focus_invalidation());
}

#[test]
fn focus_invalidation_marks_flag_and_requests_queue() {
    let _app_context = crate::render_state::app_context_test_scope();
    let node = node_with(Modifier::empty().focus_target());
    node.clear_needs_focus_sync();
    crate::take_focus_invalidation();

    node.dispatch_modifier_invalidations(&[invalidation(InvalidationKind::Focus)]);

    assert!(node.needs_focus_sync());
    assert!(crate::take_focus_invalidation());
}

#[test]
fn set_modifier_marks_semantics_dirty() {
    let _app_context = crate::render_state::app_context_test_scope();
    let mut node = fresh_node();
    node.clear_needs_semantics();
    node.set_modifier(Modifier::empty().semantics(|config| {
        config.is_clickable = true;
    }));

    assert!(node.needs_semantics());
}

#[test]
fn modifier_child_capabilities_reflect_chain_head() {
    let _app_context = crate::render_state::app_context_test_scope();
    let mut node = fresh_node();
    node.set_modifier(Modifier::empty().padding(4.0));
    assert!(
        node.modifier_child_capabilities()
            .contains(NodeCapabilities::LAYOUT),
        "padding should introduce layout capability"
    );
}

fn drain_semantics_layout_changes() -> Vec<NodeId> {
    let mut changed = Vec::new();
    crate::render_state::with_current_semantics_layout_log(|log| log.begin_sync(&mut changed));
    changed
}

#[test]
fn layout_state_reports_the_changes_a_semantics_tree_reads() {
    let _app_context = crate::render_state::app_context_test_scope();
    let context = crate::render_state::require_current_app_context("a test");
    drain_semantics_layout_changes();
    let parts = OwnedParts::empty_policy();
    let parts_ref = parts.parts_ref();
    let key = parts_ref.index();
    let state = parts_ref.parts().layout_state();
    let id = Some(NodeId(9));
    state.set_content_offset(key, id, Point::default());
    state.set_size(id, Size::default(), &context);
    state.clear_placed(id, &context);
    assert!(
        drain_semantics_layout_changes().is_empty(),
        "writes that change nothing report nothing"
    );

    state.place(id, Point::default(), PLACER, &context);
    assert_eq!(drain_semantics_layout_changes(), vec![NodeId(9)], "placed");
    state.clear_placed(id, &context);
    state.place(id, Point::default(), PLACER, &context);
    assert_eq!(
        drain_semantics_layout_changes(),
        vec![NodeId(9)],
        "placed again in a pass, reported once"
    );
    state.place(id, Point { x: 1.0, y: 0.0 }, PLACER, &context);
    assert_eq!(drain_semantics_layout_changes(), vec![NodeId(9)], "moved");
    state.set_content_offset(key, id, Point { x: 2.0, y: 0.0 });
    assert_eq!(
        state.snapshot(key).content_offset(),
        Point { x: 2.0, y: 0.0 }
    );
    assert_eq!(
        drain_semantics_layout_changes(),
        vec![NodeId(9)],
        "content moved"
    );
    state.set_size(
        id,
        Size {
            width: 4.0,
            height: 4.0,
        },
        &context,
    );
    assert_eq!(drain_semantics_layout_changes(), vec![NodeId(9)], "resized");
}

#[test]
fn a_new_child_list_is_reported_to_the_semantics_tree() {
    let _app_context = crate::render_state::app_context_test_scope();
    drain_semantics_layout_changes();
    let mut node = fresh_node();
    node.set_node_id(NodeId(4));
    assert!(node.insert_child(NodeId(5)));
    assert_eq!(
        drain_semantics_layout_changes(),
        vec![NodeId(4)],
        "a child joined"
    );
    node.move_child(0, 0);
    assert!(node.remove_child(NodeId(5)));
    assert_eq!(
        drain_semantics_layout_changes(),
        vec![NodeId(4)],
        "a child left"
    );
    node.update_children(&[NodeId(6), NodeId(7)]);
    node.move_child(0, 1);
    assert_eq!(
        drain_semantics_layout_changes(),
        vec![NodeId(4)],
        "the children changed"
    );
}

fn origin() -> Point {
    Point { x: 0.0, y: 0.0 }
}

#[test]
fn a_first_placement_reports_the_node_even_at_the_origin() {
    let _app_context = crate::render_state::app_context_test_scope();
    let context = crate::render_state::require_current_app_context("a test");
    context.placement_pass().begin();
    let id = Some(NodeId(7));
    let parts = OwnedParts::empty_policy();
    let parts_ref = parts.parts_ref();
    let state = parts_ref.parts().layout_state();
    state.place(id, origin(), PLACER, &context);
    assert!(state.is_placed());
    assert_eq!(crate::take_geometry_scene_nodes().reshaped, vec![NodeId(7)]);
}

#[test]
fn a_node_its_pass_clears_and_places_where_it_was_reports_nothing() {
    let _app_context = crate::render_state::app_context_test_scope();
    let context = crate::render_state::require_current_app_context("a test");
    let id = Some(NodeId(7));
    let parts = OwnedParts::empty_policy();
    let parts_ref = parts.parts_ref();
    let state = parts_ref.parts().layout_state();
    state.place(id, origin(), PLACER, &context);
    let _ = crate::take_geometry_scene_nodes();

    context.placement_pass().begin();
    state.clear_placed(id, &context);
    state.clear_placed(id, &context);
    assert!(context.placement_pass().with_unplaced_nodes().is_some());
    state.place(id, origin(), PLACER, &context);
    assert_eq!(context.placement_pass().with_unplaced_nodes(), None);
    assert!(crate::take_geometry_scene_nodes().is_empty());

    state.place(id, Point { x: 0.0, y: 18.0 }, PLACER, &context);
    assert_eq!(
        crate::take_geometry_scene_nodes(),
        crate::GeometrySceneNodes {
            reshaped: Vec::new(),
            moved: vec![MovedSceneNode {
                node: NodeId(7),
                placer: PLACER,
            }],
            unplaced: Vec::new(),
        },
        "a move is reported apart from a reshape"
    );

    state.set_size(
        id,
        Size {
            width: 10.0,
            height: 4.0,
        },
        &context,
    );
    state.place(id, Point { x: 3.0, y: 18.0 }, PLACER, &context);
    assert_eq!(
        crate::take_geometry_scene_nodes(),
        crate::GeometrySceneNodes {
            reshaped: vec![NodeId(7)],
            moved: vec![MovedSceneNode {
                node: NodeId(7),
                placer: PLACER,
            }],
            unplaced: Vec::new(),
        },
        "a node that moved and resized is reported as both"
    );
}

#[test]
fn a_node_moved_again_before_a_take_is_reported_once_and_again_after_it() {
    let _app_context = crate::render_state::app_context_test_scope();
    let context = crate::render_state::require_current_app_context("a test");
    let first_id = Some(NodeId(7));
    let first_parts = OwnedParts::empty_policy();
    let first_ref = first_parts.parts_ref();
    let first = first_ref.parts().layout_state();
    let second_id = Some(NodeId(8));
    let second_parts = OwnedParts::empty_policy();
    let second_ref = second_parts.parts_ref();
    let second = second_ref.parts().layout_state();
    first.place(first_id, origin(), PLACER, &context);
    second.place(second_id, origin(), PLACER, &context);
    let _ = crate::take_geometry_scene_nodes();

    for y in [6.0, 12.0, 18.0] {
        first.place(first_id, Point { x: 0.0, y }, PLACER, &context);
    }
    second.place(second_id, Point { x: 0.0, y: 6.0 }, PLACER, &context);
    assert_eq!(moved_ids(), vec![NodeId(7), NodeId(8)]);

    first.place(first_id, Point { x: 0.0, y: 24.0 }, PLACER, &context);
    assert_eq!(
        moved_ids(),
        vec![NodeId(7)],
        "a take starts the next list afresh"
    );
}

#[test]
fn a_node_its_pass_clears_and_never_places_is_left_unplaced() {
    let _app_context = crate::render_state::app_context_test_scope();
    let context = crate::render_state::require_current_app_context("a test");
    let id = Some(NodeId(7));
    let parts = OwnedParts::empty_policy();
    let parts_ref = parts.parts_ref();
    let key = parts_ref.index();
    let state = parts_ref.parts().layout_state();
    state.place(id, origin(), PLACER, &context);
    context.placement_pass().begin();
    state.clear_placed(id, &context);
    let pass = context
        .placement_pass()
        .with_unplaced_nodes()
        .expect("the pass left a node unplaced");
    assert!(state.snapshot(key).unplaced_in(pass));
    assert!(!state.snapshot(key).unplaced_in(pass + 1));

    context.placement_pass().begin();
    assert_eq!(
        context.placement_pass().with_unplaced_nodes(),
        None,
        "a new pass starts with nothing unplaced"
    );
    let _ = crate::take_geometry_scene_nodes();
    state.place(id, origin(), PLACER, &context);
    assert_eq!(
        crate::take_geometry_scene_nodes().reshaped,
        vec![NodeId(7)],
        "placing a node an earlier pass left unplaced reports it, where it was or not"
    );
}

// A removed slot container's shell shares the pool of the layout nodes: a
// node an emit fills from it is a plain node, as a node made new is.
#[test]
fn a_filled_shell_of_a_virtual_node_is_a_plain_node() {
    let mut shell = LayoutNode::new_virtual();
    shell.prepare_for_recycle();
    assert!(shell.is_virtual(), "a shell keeps the kind of its node");
    shell.fill(
        crate::widgets::held_policy::StoredMeasurePolicy::from_rc(Rc::new(TestMeasurePolicy)),
        LayoutEnvironment::default(),
        RecyclableShell::Pooled,
    );
    shell.apply_modifier(&Modifier::empty(), None, ModifierApply::Fill);
    let made = fresh_node();
    assert!(!shell.is_virtual());
    assert_eq!(shell.needs_semantics(), made.needs_semantics());
    assert_eq!(shell.needs_redraw(), made.needs_redraw());
    assert_eq!(shell.needs_measure(), made.needs_measure());
}

#[test]
fn retiring_parts_under_active_slab_borrows_queues_and_reclaims_policy() {
    struct DropFlagPolicy(Rc<Cell<bool>>);

    impl Drop for DropFlagPolicy {
        fn drop(&mut self) {
            self.0.set(true);
        }
    }

    impl MeasurePolicy for DropFlagPolicy {
        fn measure(
            &self,
            scope: &dyn MeasureScope,
            measurables: Measurables<'_>,
            constraints: Constraints,
        ) -> MeasureResult {
            TestMeasurePolicy.measure(scope, measurables, constraints)
        }

        fn min_intrinsic_width(&self, m: Measurables<'_>, h: f32) -> f32 {
            TestMeasurePolicy.min_intrinsic_width(m, h)
        }

        fn max_intrinsic_width(&self, m: Measurables<'_>, h: f32) -> f32 {
            TestMeasurePolicy.max_intrinsic_width(m, h)
        }

        fn min_intrinsic_height(&self, m: Measurables<'_>, w: f32) -> f32 {
            TestMeasurePolicy.min_intrinsic_height(m, w)
        }

        fn max_intrinsic_height(&self, m: Measurables<'_>, w: f32) -> f32 {
            TestMeasurePolicy.max_intrinsic_height(m, w)
        }
    }

    let make_parts = || {
        let dropped = Rc::new(Cell::new(false));
        let policy = crate::widgets::held_policy::StoredMeasurePolicy::from_rc(Rc::new(
            DropFlagPolicy(Rc::clone(&dropped)),
        ));
        (OwnedParts::new(policy), dropped)
    };

    // Case 1: drop an OwnedParts while parts_slab holds a shared borrow.
    let reader = OwnedParts::empty_policy();
    let (shared_target, shared_dropped) = make_parts();
    reader.with(|_, _| {
        drop(shared_target);
        assert!(
            !shared_dropped.get(),
            "policy drop defers while parts_slab is shared-borrowed"
        );
    });
    let _flush_shared = OwnedParts::empty_policy();
    assert!(
        shared_dropped.get(),
        "deferred retirement under shared borrow must reclaim and drop policy"
    );

    // Case 2: drop an OwnedParts while parts_slab holds a mutable borrow.
    let (mut_target, mut_dropped) = make_parts();
    crate::thread_state::with(|state| {
        let _slab_guard = state.parts_slab.borrow_mut();
        drop(mut_target);
        assert!(
            !mut_dropped.get(),
            "policy drop defers while parts_slab is mutably borrowed"
        );
    });
    let _flush_mut = OwnedParts::empty_policy();
    assert!(
        mut_dropped.get(),
        "deferred retirement under mutable borrow must reclaim and drop policy"
    );
}

#[test]
fn espidf_packed_parts_handle_roundtrips_at_last_index_and_wraps_generation() {
    use crate::widgets::nodes::parts_handle::{
        ESPIDF_GEN_MASK, ESPIDF_MAX_SLOTS, next_espidf_live_gen, next_espidf_retired_gen,
        pack_espidf_handle, unpack_espidf_handle,
    };

    let last_index = ESPIDF_MAX_SLOTS - 1;
    let max_odd_gen = ESPIDF_GEN_MASK;
    for &(index, generation) in &[
        (0, 1),
        (last_index, 1),
        (0, max_odd_gen),
        (last_index, max_odd_gen),
    ] {
        let packed = pack_espidf_handle(index, generation);
        assert_eq!(
            unpack_espidf_handle(packed),
            (index, generation),
            "14+18 packed handle must preserve (index={index}, gen={generation})"
        );
    }

    let wrapped_even = next_espidf_retired_gen(max_odd_gen);
    assert_eq!(wrapped_even, 0, "retiring max 18-bit odd gen wraps to 0");
    assert_eq!(
        next_espidf_live_gen(wrapped_even).get(),
        1,
        "next live gen after 0 is odd 1"
    );
}

#[test]
#[should_panic(expected = "16384")]
fn espidf_packed_parts_handle_panics_past_last_index() {
    use crate::widgets::nodes::parts_handle::{ESPIDF_MAX_SLOTS, pack_espidf_handle};

    let _packed = pack_espidf_handle(ESPIDF_MAX_SLOTS, 1);
}

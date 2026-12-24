use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use cranpose_core::{
    Applier, Composition, Key, MemoryApplier, MutableState, Node, NodeId, SlotId, SlotTable,
    SlotsHost, location_key, movable, with_current_composer,
};
use cranpose_ui::{
    AppContext, LayoutEngine, MeasureResult, Modifier, Placement, Size, SubcomposeMeasureScope,
};
use smallvec::SmallVec;

const INITIAL_SLOTS: usize = 24;
const PROBE_RESOURCE_BYTES: usize = 4096;
const RETAINED_MOVABLES: usize = 2;

#[derive(Default)]
struct RetainedMovableLifecycle {
    remembered_drops: Rc<Cell<usize>>,
    unmounts_saw_state_alive: Cell<usize>,
    unmounts_saw_state_dropped: Cell<usize>,
}

#[derive(Default)]
struct OrdinarySlotLifecycle {
    remembered_drops: Rc<Cell<usize>>,
    unmount_saw_state_alive: Cell<bool>,
    unmount_saw_state_dropped: Cell<bool>,
}

fn nested_layout_key() -> Key {
    location_key(file!(), line!(), column!())
}

struct DropProbe {
    _resource: Resource,
    parent: Option<NodeId>,
    retained_lifecycle: Option<Rc<RetainedMovableLifecycle>>,
    ordinary_slot_lifecycle: Option<Rc<OrdinarySlotLifecycle>>,
}

impl Node for DropProbe {
    fn parent(&self) -> Option<NodeId> {
        self.parent
    }

    fn on_attached_to_parent(&mut self, parent: NodeId) {
        self.parent = Some(parent);
    }

    fn on_removed_from_parent(&mut self) {
        self.parent = None;
    }

    fn unmount(&mut self) {
        if let Some(lifecycle) = &self.retained_lifecycle {
            if lifecycle.remembered_drops.get() == 0 {
                lifecycle
                    .unmounts_saw_state_alive
                    .set(lifecycle.unmounts_saw_state_alive.get() + 1);
            } else {
                lifecycle
                    .unmounts_saw_state_dropped
                    .set(lifecycle.unmounts_saw_state_dropped.get() + 1);
            }
        }
        if let Some(lifecycle) = &self.ordinary_slot_lifecycle {
            if lifecycle.remembered_drops.get() == 0 {
                lifecycle.unmount_saw_state_alive.set(true);
            } else {
                lifecycle.unmount_saw_state_dropped.set(true);
            }
        }
    }
}

struct Resource {
    dropped: Rc<Cell<usize>>,
    _bytes: Box<[u8]>,
}

impl Resource {
    fn new(dropped: Rc<Cell<usize>>) -> Self {
        Self {
            dropped,
            _bytes: vec![0; PROBE_RESOURCE_BYTES].into_boxed_slice(),
        }
    }
}

impl Drop for Resource {
    fn drop(&mut self) {
        self.dropped.set(self.dropped.get() + 1);
    }
}

fn render_layout(
    context: &Rc<AppContext>,
    composition: &mut Composition<MemoryApplier>,
    slot_count: usize,
    content_type: Option<u64>,
    dropped: Rc<Cell<usize>>,
    forgotten: Rc<Cell<usize>>,
    slot_lifecycles: Rc<RefCell<Vec<Rc<OrdinarySlotLifecycle>>>>,
) {
    context
        .enter(|| {
            composition.render(location_key(file!(), line!(), column!()), move || {
                let dropped = Rc::clone(&dropped);
                let forgotten = Rc::clone(&forgotten);
                let slot_lifecycles = Rc::clone(&slot_lifecycles);
                cranpose_ui::SubcomposeLayout(Modifier::empty(), move |scope, constraints| {
                    for slot in 0..slot_count {
                        let dropped = Rc::clone(&dropped);
                        let forgotten = Rc::clone(&forgotten);
                        let slot_lifecycle = Rc::new(OrdinarySlotLifecycle::default());
                        slot_lifecycles
                            .borrow_mut()
                            .push(Rc::clone(&slot_lifecycle));
                        let slot_lifecycle = Rc::clone(&slot_lifecycle);
                        let slot_id = SlotId::new(slot as u64);
                        scope.update_content_type(slot_id, content_type);
                        scope.subcompose(slot_id, (), move || {
                            cranpose_core::remember(|| Resource::new(Rc::clone(&forgotten)));
                            cranpose_core::remember(|| {
                                Resource::new(Rc::clone(&slot_lifecycle.remembered_drops))
                            });
                            with_current_composer(|composer| {
                                composer.emit_node(|| DropProbe {
                                    _resource: Resource::new(Rc::clone(&dropped)),
                                    parent: None,
                                    retained_lifecycle: None,
                                    ordinary_slot_lifecycle: Some(Rc::clone(&slot_lifecycle)),
                                });
                            });
                        });
                    }
                    let (width, height) = constraints.constrain(0.0, 0.0);
                    MeasureResult::new(Size::new(width, height), Vec::new())
                });
            })
        })
        .expect("subcompose composition");

    measure_layout(context, composition);
}

pub(super) fn measure_layout(
    context: &Rc<AppContext>,
    composition: &mut Composition<MemoryApplier>,
) {
    context.enter(|| {
        let root = composition.root().expect("subcompose root");
        let runtime = composition.runtime_handle();
        let applier = composition.applier_handle();
        applier.borrow().set_runtime_handle(runtime);
        applier
            .compute_layout(root, Size::new(320.0, 480.0))
            .expect("subcompose layout");
        applier.borrow().clear_runtime_handle();
    });
}

fn compose_retained_pair(
    probe_node_ids: &Rc<RefCell<Vec<NodeId>>>,
    dropped: &Rc<Cell<usize>>,
    lifecycle: &Rc<RetainedMovableLifecycle>,
) {
    for index in 0..RETAINED_MOVABLES {
        let probe_node_ids = Rc::clone(probe_node_ids);
        let dropped = Rc::clone(dropped);
        let lifecycle = Rc::clone(lifecycle);
        movable(("nested-retained-probe", index), move || {
            cranpose_core::remember(|| Resource::new(Rc::clone(&lifecycle.remembered_drops)));
            with_current_composer(|composer| {
                let id = composer.emit_node(|| DropProbe {
                    _resource: Resource::new(Rc::clone(&dropped)),
                    parent: None,
                    retained_lifecycle: Some(Rc::clone(&lifecycle)),
                    ordinary_slot_lifecycle: None,
                });
                probe_node_ids.borrow_mut().push(id);
            });
        });
    }
}

struct NestedMovableState {
    show_movable: MutableState<bool>,
    nested_node_id: Rc<Cell<Option<NodeId>>>,
    probe_node_ids: Rc<RefCell<Vec<NodeId>>>,
    dropped: Rc<Cell<usize>>,
    retained_lifecycle: Rc<RetainedMovableLifecycle>,
}

fn compose_nested_movable_layout(
    context: &Rc<AppContext>,
    composition: &mut Composition<MemoryApplier>,
    slot_count: usize,
    state: &NestedMovableState,
) {
    let show_movable = state.show_movable;
    let nested_node_id = Rc::clone(&state.nested_node_id);
    let probe_node_ids = Rc::clone(&state.probe_node_ids);
    let dropped = Rc::clone(&state.dropped);
    let retained_lifecycle = Rc::clone(&state.retained_lifecycle);
    context
        .enter(|| {
            composition.render(nested_layout_key(), move || {
                let nested_node_id = Rc::clone(&nested_node_id);
                let probe_node_ids = Rc::clone(&probe_node_ids);
                let dropped = Rc::clone(&dropped);
                let retained_lifecycle = Rc::clone(&retained_lifecycle);
                cranpose_ui::SubcomposeLayout(Modifier::empty(), move |scope, constraints| {
                    let mut placements = Vec::new();
                    for slot in 0..slot_count {
                        let nested_node_id = Rc::clone(&nested_node_id);
                        let probe_node_ids = Rc::clone(&probe_node_ids);
                        let dropped = Rc::clone(&dropped);
                        let retained_lifecycle = Rc::clone(&retained_lifecycle);
                        let children = scope.subcompose(SlotId::new(slot as u64), (), move || {
                            if slot == slot_count - 1 {
                                let show = show_movable.value();
                                let probe_node_ids = Rc::clone(&probe_node_ids);
                                let dropped = Rc::clone(&dropped);
                                let retained_lifecycle = Rc::clone(&retained_lifecycle);
                                let nested = cranpose_ui::SubcomposeLayout(
                                    Modifier::empty(),
                                    move |inner_scope, inner_constraints| {
                                        let probe_node_ids = Rc::clone(&probe_node_ids);
                                        let dropped = Rc::clone(&dropped);
                                        let retained_lifecycle = Rc::clone(&retained_lifecycle);
                                        inner_scope.subcompose(SlotId::new(0), show, move || {
                                            if show {
                                                compose_retained_pair(
                                                    &probe_node_ids,
                                                    &dropped,
                                                    &retained_lifecycle,
                                                );
                                            }
                                        });
                                        let (width, height) = inner_constraints.constrain(0.0, 0.0);
                                        MeasureResult::new(Size::new(width, height), Vec::new())
                                    },
                                );
                                nested_node_id.set(Some(nested));
                            }
                        });
                        for child in children {
                            let placeable = scope.measure(child, constraints);
                            placements.push(Placement::new(placeable.node_id(), 0.0, 0.0, 0.0));
                        }
                    }
                    let (width, height) = constraints.constrain(320.0, 480.0);
                    MeasureResult::new(Size::new(width, height), placements)
                });
            })
        })
        .expect("nested subcompose composition");

    measure_layout(context, composition);
}

#[test]
fn evicting_subcompose_slots_releases_their_node_owned_resources() {
    for content_type in [None, Some(9)] {
        let context = AppContext::new();
        let mut composition = Composition::new(MemoryApplier::new());
        let dropped = Rc::new(Cell::new(0));
        let forgotten = Rc::new(Cell::new(0));
        let slot_lifecycles = Rc::new(RefCell::new(Vec::new()));

        render_layout(
            &context,
            &mut composition,
            INITIAL_SLOTS,
            content_type,
            Rc::clone(&dropped),
            Rc::clone(&forgotten),
            Rc::clone(&slot_lifecycles),
        );
        assert_eq!(dropped.get(), 0, "active slot nodes must remain alive");
        assert_eq!(forgotten.get(), 0, "active slot state must remain alive");

        render_layout(
            &context,
            &mut composition,
            0,
            content_type,
            Rc::clone(&dropped),
            Rc::clone(&forgotten),
            Rc::clone(&slot_lifecycles),
        );

        assert!(
            dropped.get() > 0,
            "slot roots evicted from the bounded reuse pool must release their child nodes"
        );
        assert!(
            forgotten.get() > 0,
            "evicted slots must release remembered resources"
        );
        let slot_lifecycles = slot_lifecycles.borrow();
        assert_eq!(slot_lifecycles.len(), INITIAL_SLOTS);
        let mut observed_disposed_slots = 0;
        for lifecycle in slot_lifecycles.iter() {
            if lifecycle.remembered_drops.get() == 1 {
                observed_disposed_slots += 1;
                assert!(
                    lifecycle.unmount_saw_state_alive.get(),
                    "each virtual root must unmount while its own remembered state is alive"
                );
                assert!(
                    !lifecycle.unmount_saw_state_dropped.get(),
                    "a virtual root must not unmount after its remembered state was dropped"
                );
            } else {
                assert_eq!(lifecycle.remembered_drops.get(), 0);
            }
        }
        assert_eq!(observed_disposed_slots, dropped.get());
    }
}

/// The slot hosts the subcompose node at the composition's root lists, each
/// checked to be alive and to name that node as its parent.
fn owned_slot_hosts(composition: &mut Composition<MemoryApplier>) -> SmallVec<[NodeId; 8]> {
    let root = composition.root().expect("subcompose root");
    let mut applier = composition.applier_mut();
    let mut hosts = SmallVec::new();
    applier
        .get_mut(root)
        .expect("subcompose node")
        .collect_owned_children_into(&mut hosts);
    for (index, host) in hosts.iter().enumerate() {
        assert!(
            !hosts[..index].contains(host),
            "slot host #{host} is listed twice"
        );
        let parent = applier.get_mut(*host).expect("listed slot host").parent();
        assert_eq!(parent, Some(root), "slot host #{host} names another parent");
    }
    hosts
}

#[test]
fn a_pass_composing_fewer_slots_keeps_the_other_hosts_until_they_are_evicted() {
    let context = AppContext::new();
    let mut composition = Composition::new(MemoryApplier::new());
    let dropped = Rc::new(Cell::new(0));
    let forgotten = Rc::new(Cell::new(0));
    let slot_lifecycles = Rc::new(RefCell::new(Vec::new()));
    for slot_count in [INITIAL_SLOTS, INITIAL_SLOTS, 4, 0] {
        render_layout(
            &context,
            &mut composition,
            slot_count,
            None,
            Rc::clone(&dropped),
            Rc::clone(&forgotten),
            Rc::clone(&slot_lifecycles),
        );
        assert_eq!(
            owned_slot_hosts(&mut composition).len(),
            INITIAL_SLOTS - dropped.get(),
            "after a pass of {slot_count} slots the node lists every slot host it keeps"
        );
    }
    assert!(
        dropped.get() > 0,
        "the bounded reuse pool evicts some hosts"
    );
}

fn assert_nested_host_disposal_releases_retained_movable(remove_outer_layout: bool) {
    let context = AppContext::new();
    let mut composition = Composition::new(MemoryApplier::new());
    let show_movable =
        context.enter(|| MutableState::with_runtime(true, composition.runtime_handle()));
    let state = NestedMovableState {
        show_movable,
        nested_node_id: Rc::new(Cell::new(None)),
        probe_node_ids: Rc::new(RefCell::new(Vec::new())),
        dropped: Rc::new(Cell::new(0)),
        retained_lifecycle: Rc::new(RetainedMovableLifecycle::default()),
    };

    compose_nested_movable_layout(&context, &mut composition, INITIAL_SLOTS, &state);
    let probe_ids = state.probe_node_ids.borrow().clone();
    assert_eq!(
        probe_ids.len(),
        RETAINED_MOVABLES,
        "both movable nodes compose"
    );
    assert!(
        state.nested_node_id.get().is_some(),
        "nested subcompose node"
    );

    context.enter(|| state.show_movable.set(false));
    while context
        .enter(|| composition.process_invalid_scopes())
        .expect("recompose the nested slot")
    {}
    measure_layout(&context, &mut composition);
    assert_eq!(
        state.dropped.get(),
        0,
        "the inner slot must retain the movable"
    );
    assert_eq!(
        state.retained_lifecycle.remembered_drops.get(),
        0,
        "the retained movable must keep its remembered state alive"
    );
    {
        let mut applier = composition.applier_mut();
        for &probe_id in &probe_ids {
            assert_eq!(
                applier.get_mut(probe_id).expect("retained node").parent(),
                None,
                "each retained movable root must be detached from its old slot"
            );
        }
    }

    if remove_outer_layout {
        context
            .enter(|| composition.render(nested_layout_key(), || {}))
            .expect("remove outer subcompose layout");
    } else {
        compose_nested_movable_layout(&context, &mut composition, 0, &state);
    }

    assert_eq!(
        state.dropped.get(),
        RETAINED_MOVABLES,
        "disposing the outer subcomposition must release its retained movable"
    );
    assert_eq!(
        state.retained_lifecycle.remembered_drops.get(),
        RETAINED_MOVABLES,
        "disposing the retained movable must release its remembered state"
    );
    assert_eq!(
        state.retained_lifecycle.unmounts_saw_state_alive.get(),
        RETAINED_MOVABLES,
        "both retained nodes must unmount while their remembered states are alive"
    );
    assert_eq!(
        state.retained_lifecycle.unmounts_saw_state_dropped.get(),
        0,
        "neither retained node may unmount after its remembered state was dropped"
    );
}

#[test]
fn evicting_or_removing_outer_layout_disposes_nested_retained_movable_content() {
    assert_nested_host_disposal_releases_retained_movable(false);
    assert_nested_host_disposal_releases_retained_movable(true);
}

struct SecondaryResetState {
    secondary_slots: Rc<SlotsHost>,
    reset_result: Rc<RefCell<Option<Result<(), cranpose_core::NodeError>>>>,
    probe_node_ids: Rc<RefCell<Vec<NodeId>>>,
    dropped: Rc<Cell<usize>>,
    retained_lifecycle: Rc<RetainedMovableLifecycle>,
}

fn render_secondary_slots_with_subcompose(
    context: &Rc<AppContext>,
    composition: &mut Composition<MemoryApplier>,
    state: &SecondaryResetState,
    show_movable: bool,
    reset_in_measure: bool,
) {
    let sub_slots = Rc::clone(&state.secondary_slots);
    let sub_slots_for_measure = Rc::clone(&state.secondary_slots);
    let reset_result = Rc::clone(&state.reset_result);
    let probe_node_ids = Rc::clone(&state.probe_node_ids);
    let dropped = Rc::clone(&state.dropped);
    let retained_lifecycle = Rc::clone(&state.retained_lifecycle);
    context
        .enter(|| {
            composition.render(nested_layout_key(), move || {
                let sub_slots = Rc::clone(&sub_slots);
                let sub_slots_for_measure = Rc::clone(&sub_slots_for_measure);
                let reset_result = Rc::clone(&reset_result);
                let probe_node_ids = Rc::clone(&probe_node_ids);
                let dropped = Rc::clone(&dropped);
                let retained_lifecycle = Rc::clone(&retained_lifecycle);
                cranpose_ui::Column(
                    Modifier::empty(),
                    cranpose_ui::ColumnSpec::default(),
                    move || {
                        let probe_node_ids = Rc::clone(&probe_node_ids);
                        let dropped = Rc::clone(&dropped);
                        let retained_lifecycle = Rc::clone(&retained_lifecycle);
                        with_current_composer(|composer| {
                            composer
                                .subcompose_in(&sub_slots, None, |_| {
                                    if show_movable {
                                        compose_retained_pair(
                                            &probe_node_ids,
                                            &dropped,
                                            &retained_lifecycle,
                                        );
                                    }
                                })
                                .expect("secondary subcomposition");
                        });
                        let sub_slots_for_measure = Rc::clone(&sub_slots_for_measure);
                        let reset_result = Rc::clone(&reset_result);
                        cranpose_ui::SubcomposeLayout(
                            Modifier::empty(),
                            move |scope, constraints| {
                                let _children = scope.subcompose(
                                    SlotId::new(0),
                                    (show_movable, reset_in_measure),
                                    || {},
                                );
                                if reset_in_measure {
                                    *reset_result.borrow_mut() =
                                        Some(sub_slots_for_measure.reset());
                                }
                                let (width, height) = constraints.constrain(0.0, 0.0);
                                MeasureResult::new(Size::new(width, height), Vec::new())
                            },
                        );
                    },
                );
            })
        })
        .expect("composition render");
}

#[test]
fn resetting_secondary_slots_during_subcompose_measure_disposes_via_composition_applier() {
    let context = AppContext::new();
    let mut composition = Composition::new(MemoryApplier::new());
    let state = SecondaryResetState {
        secondary_slots: Rc::new(SlotsHost::new(SlotTable::new())),
        reset_result: Rc::new(RefCell::new(None)),
        probe_node_ids: Rc::new(RefCell::new(Vec::new())),
        dropped: Rc::new(Cell::new(0)),
        retained_lifecycle: Rc::new(RetainedMovableLifecycle::default()),
    };

    render_secondary_slots_with_subcompose(&context, &mut composition, &state, true, false);
    measure_layout(&context, &mut composition);
    let probe_ids = state.probe_node_ids.borrow().clone();
    assert_eq!(probe_ids.len(), RETAINED_MOVABLES);

    // Detach the movables into `secondary_slots`'s retention table, then reset
    // `secondary_slots` from inside `SubcomposeLayout`'s measure pass. Because
    // layout runs directly on the composition's live `ConcreteApplierHost`
    // rather than swapping the applier into a separate `LayoutHost`, the
    // composition's applier host still holds the real nodes during measure.
    render_secondary_slots_with_subcompose(&context, &mut composition, &state, false, true);
    assert_eq!(
        state.dropped.get(),
        0,
        "movables stay retained until measure resets host"
    );
    measure_layout(&context, &mut composition);

    state
        .reset_result
        .borrow_mut()
        .take()
        .expect("subcompose measure policy must run and reset secondary_slots")
        .expect("resetting secondary_slots during measure must dispose via composition applier");

    assert_eq!(
        state.dropped.get(),
        RETAINED_MOVABLES,
        "retained movable nodes must be removed and dropped from the composition applier"
    );
    assert_eq!(
        state.retained_lifecycle.remembered_drops.get(),
        RETAINED_MOVABLES
    );
    assert_eq!(
        state.retained_lifecycle.unmounts_saw_state_alive.get(),
        RETAINED_MOVABLES,
        "retained movables must unmount while remembered state is alive"
    );
    assert_eq!(
        state.retained_lifecycle.unmounts_saw_state_dropped.get(),
        0,
        "retained movables must not unmount after remembered state dropped"
    );
    let mut applier = composition.applier_mut();
    for probe_id in probe_ids {
        assert!(
            applier.get_mut(probe_id).is_err(),
            "disposed movable node {probe_id:?} must no longer exist in the composition applier"
        );
    }
}

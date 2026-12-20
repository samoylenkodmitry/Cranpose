use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use cranpose_core::{
    Applier, Composition, MemoryApplier, MovableContent, MutableState, NodeId, SlotId,
    SubcomposeState, location_key, pop_parent, push_parent, remember, rememberMovableContentOf,
    with_current_composer, with_key,
};

use super::{
    ordered_parent::{FixtureLeaf, ParentTracked},
    tracked_parent::TrackedParent,
};

struct Tag(RefCell<String>);

impl FixtureLeaf for Tag {}

fn emit_parent() -> NodeId {
    with_current_composer(|composer| composer.emit_node(TrackedParent::default))
}

fn emit_tag(text: &str) {
    with_current_composer(|composer| {
        let id = composer.emit_node(|| ParentTracked::new(Tag(RefCell::default())));
        composer
            .with_node_mut::<ParentTracked<Tag>, _>(id, |node| {
                *node.0.borrow_mut() = text.to_string();
            })
            .expect("tag node");
    });
}

fn read_tags(applier: &mut MemoryApplier, parent: NodeId) -> Vec<String> {
    let children = applier
        .get_mut(parent)
        .expect("parent node")
        .as_any_mut()
        .downcast_mut::<TrackedParent>()
        .expect("TrackedParent")
        .inner
        .children
        .clone();
    let mut out = Vec::new();
    for child in children {
        let any = applier.get_mut(child).expect("child node").as_any_mut();
        if let Some(tag) = any.downcast_mut::<ParentTracked<Tag>>() {
            out.push(tag.0.borrow().clone());
        } else if let Some(nested) = any.downcast_mut::<TrackedParent>() {
            let nested_children = nested.inner.children.clone();
            let mut inner = Vec::new();
            for grand in nested_children {
                let g = applier
                    .get_mut(grand)
                    .expect("grandchild")
                    .as_any_mut()
                    .downcast_mut::<ParentTracked<Tag>>()
                    .expect("Tag");
                inner.push(g.0.borrow().clone());
            }
            out.push(format!("[{}]", inner.join(",")));
        }
    }
    out
}

#[cranpose_macros::composable]
fn ScopedInserter(expand: MutableState<bool>) {
    if expand.value() {
        with_key(&"wide", || {
            for i in 0..24usize {
                with_key(&i, || {
                    remember(|| i);
                });
            }
        });
    }
}

#[cranpose_macros::composable]
fn TailSibling(tick: MutableState<usize>, births: Rc<Cell<usize>>, observed: Rc<Cell<usize>>) {
    let _: usize = tick.value();
    let id = remember(|| {
        let next = births.get() + 1;
        births.set(next);
        next
    });
    id.with(|v| observed.set(*v));
}

#[test]
fn scoped_recomposition_parks_and_preserves_unvisited_sibling() {
    let mut composition = Composition::new(MemoryApplier::new());
    let runtime = composition.runtime_handle();
    let expand = MutableState::with_runtime(false, runtime.clone());
    let tick = MutableState::with_runtime(0usize, runtime);
    let births = Rc::new(Cell::new(0usize));
    let observed = Rc::new(Cell::new(0usize));

    let root_key = location_key(file!(), line!(), column!());
    let births_c = Rc::clone(&births);
    let observed_c = Rc::clone(&observed);
    composition
        .render(root_key, move || {
            with_key(&"a", || ScopedInserter(expand));
            with_key(&"b", || {
                TailSibling(tick, Rc::clone(&births_c), Rc::clone(&observed_c));
            });
            with_key(&"tail", || {
                for i in 0..1024usize {
                    with_key(&i, || {
                        remember(|| i);
                    });
                }
            });
        })
        .expect("initial render");
    assert_eq!(births.get(), 1);
    assert_eq!(observed.get(), 1);

    expand.set(true);
    composition
        .process_invalid_scopes()
        .expect("scoped recomposition with parked tail");

    observed.set(0);
    tick.set(1);
    composition
        .process_invalid_scopes()
        .expect("tail sibling recomposition after parked pass");
    assert_eq!(births.get(), 1);
    assert_eq!(observed.get(), 1);
}

#[cranpose_macros::composable]
fn SecondSiblingTripRoot(
    prepend: MutableState<bool>,
    root_node: Rc<Cell<Option<NodeId>>>,
    seen: Rc<RefCell<Vec<(usize, usize)>>>,
    births: Rc<Cell<usize>>,
) {
    let parent = emit_parent();
    root_node.set(Some(parent));
    push_parent(parent);
    seen.borrow_mut().clear();
    if prepend.value() {
        // First sibling inserts 2 records (< MIN_PARK_INSERTS = 4).
        with_key(&"new-1", || {
            remember(|| 1u32);
            emit_tag("new-1");
        });
        // Second sibling crosses MIN_PARK_INSERTS inside a large tail (> 1024).
        with_key(&"new-2", || {
            remember(|| 2u32);
            remember(|| 3u32);
            remember(|| 4u32);
            emit_tag("new-2");
        });
    }
    for i in 0..4usize {
        with_key(&("head", i), || {
            let born = remember(|| {
                let id = births.get() + 1;
                births.set(id);
                id
            })
            .with(|v| *v);
            seen.borrow_mut().push((i, born));
            emit_tag(&format!("old-{i}"));
        });
    }
    with_key(&"long-tail", || {
        for i in 0..1200usize {
            with_key(&i, || {
                remember(|| i);
            });
        }
    });
    pop_parent();
}

#[test]
fn park_threshold_trips_inside_second_sibling() {
    let mut composition = Composition::new(MemoryApplier::new());
    let runtime = composition.runtime_handle();
    let prepend = MutableState::with_runtime(false, runtime);
    let root_node = Rc::new(Cell::new(None::<NodeId>));
    let seen = Rc::new(RefCell::new(Vec::<(usize, usize)>::new()));
    let next_birth = Rc::new(Cell::new(0usize));

    let root_key = location_key(file!(), line!(), column!());
    let root_node_c = Rc::clone(&root_node);
    let seen_c = Rc::clone(&seen);
    let births_c = Rc::clone(&next_birth);
    composition
        .render(root_key, move || {
            SecondSiblingTripRoot(
                prepend,
                Rc::clone(&root_node_c),
                Rc::clone(&seen_c),
                Rc::clone(&births_c),
            );
        })
        .expect("initial render");
    let initial_seen = seen.borrow().clone();
    assert_eq!(initial_seen, vec![(0, 1), (1, 2), (2, 3), (3, 4)]);

    prepend.set(true);
    composition
        .process_invalid_scopes()
        .expect("recompose with park tripping in second sibling");
    assert_eq!(*seen.borrow(), initial_seen);
    let parent = root_node.get().expect("root node");
    assert_eq!(
        read_tags(&mut composition.applier_mut(), parent),
        vec!["new-1", "new-2", "old-0", "old-1", "old-2", "old-3"]
    );
}

#[cranpose_macros::composable]
fn InterleavedRoot(
    interleave: MutableState<bool>,
    count: usize,
    births: Rc<Cell<usize>>,
    new_visits: Rc<Cell<usize>>,
    root_seen: Rc<RefCell<Vec<(usize, usize)>>>,
    nested_seen: Rc<RefCell<Vec<(usize, usize)>>>,
) {
    let add_new = interleave.value();
    new_visits.set(0);
    root_seen.borrow_mut().clear();
    nested_seen.borrow_mut().clear();
    // Interleaved keys directly under the root parent (`AnchorId::INVALID`).
    for i in 0..count {
        if add_new {
            with_key(&("r-new", i), || {
                remember(|| i);
                new_visits.set(new_visits.get() + 1);
            });
        }
        with_key(&("r-old", i), || {
            let born = remember(|| {
                let id = births.get() + 1;
                births.set(id);
                id
            })
            .with(|v| *v);
            root_seen.borrow_mut().push((i, born));
        });
    }
    // Interleaved keys under a nested parent.
    with_key(&"nested", || {
        for i in 0..count {
            if add_new {
                with_key(&("n-new", i), || {
                    remember(|| i);
                    new_visits.set(new_visits.get() + 1);
                });
            }
            with_key(&("n-old", i), || {
                let born = remember(|| {
                    let id = births.get() + 1;
                    births.set(id);
                    id
                })
                .with(|v| *v);
                nested_seen.borrow_mut().push((i, born));
            });
        }
    });
}

#[test]
fn interleaved_keyed_prepends_preserve_identities_in_root_and_parent() {
    let mut composition = Composition::new(MemoryApplier::new());
    let runtime = composition.runtime_handle();
    let interleave = MutableState::with_runtime(false, runtime);
    let births = Rc::new(Cell::new(0usize));
    let new_visits = Rc::new(Cell::new(0usize));
    let root_seen = Rc::new(RefCell::new(Vec::<(usize, usize)>::new()));
    let nested_seen = Rc::new(RefCell::new(Vec::<(usize, usize)>::new()));

    let count = 64usize;
    let root_key = location_key(file!(), line!(), column!());
    let births_c = Rc::clone(&births);
    let new_visits_c = Rc::clone(&new_visits);
    let root_seen_c = Rc::clone(&root_seen);
    let nested_seen_c = Rc::clone(&nested_seen);
    composition
        .render(root_key, move || {
            InterleavedRoot(
                interleave,
                count,
                Rc::clone(&births_c),
                Rc::clone(&new_visits_c),
                Rc::clone(&root_seen_c),
                Rc::clone(&nested_seen_c),
            );
        })
        .expect("initial render");

    let initial_root = root_seen.borrow().clone();
    let initial_nested = nested_seen.borrow().clone();
    assert_eq!(births.get(), 2 * count);
    assert_eq!(new_visits.get(), 0);

    interleave.set(true);
    composition
        .process_invalid_scopes()
        .expect("interleaved prepend");
    assert_eq!(new_visits.get(), 2 * count);
    assert_eq!(births.get(), 2 * count);
    assert_eq!(*root_seen.borrow(), initial_root);
    assert_eq!(*nested_seen.borrow(), initial_nested);

    interleave.set(false);
    composition
        .process_invalid_scopes()
        .expect("remove interleaved items");
    assert_eq!(new_visits.get(), 0);
    assert_eq!(births.get(), 2 * count);
    assert_eq!(*root_seen.borrow(), initial_root);
    assert_eq!(*nested_seen.borrow(), initial_nested);
}

#[derive(Clone)]
struct DumpProbe {
    subcompose: Rc<RefCell<SubcomposeState>>,
    mid_dump_groups: Rc<Cell<usize>>,
    mid_dump_entries: Rc<Cell<usize>>,
    old_sibling_births: Rc<Cell<usize>>,
}

impl PartialEq for DumpProbe {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.subcompose, &other.subcompose)
    }
}

#[cranpose_macros::composable]
fn MidPrependDumpRoot(prepend: MutableState<bool>, probe: DumpProbe) {
    let root = emit_parent();
    let parent_slots = {
        let mut state = probe.subcompose.borrow_mut();
        state.begin_pass();
        state.get_or_create_slots(SlotId::new(1))
    };
    let do_prepend = prepend.value();
    let mid_groups_in = Rc::clone(&probe.mid_dump_groups);
    let mid_entries_in = Rc::clone(&probe.mid_dump_entries);
    let births_in = Rc::clone(&probe.old_sibling_births);
    let subcompose_in = Rc::clone(&probe.subcompose);
    with_current_composer(|composer| {
        composer
            .subcompose_in(&parent_slots, Some(root), |_| {
                if do_prepend {
                    with_key(&"wide-prepend", || {
                        for i in 0..24usize {
                            with_key(&i, || {
                                remember(|| i);
                            });
                        }
                    });
                    let state_ref = subcompose_in.borrow();
                    let groups = state_ref
                        .debug_slot_table_groups_for_slot(SlotId::new(1))
                        .expect("parent slot groups");
                    let entries = state_ref
                        .debug_slot_table_for_slot(SlotId::new(1))
                        .expect("parent slot entries");
                    mid_groups_in.set(groups.len());
                    mid_entries_in.set(entries.len());
                }
                with_key(&"old-tail", || {
                    for i in 0..300usize {
                        with_key(&i, || {
                            remember(|| {
                                if i == 0 {
                                    births_in.set(births_in.get() + 1);
                                }
                                i
                            });
                        });
                    }
                });
            })
            .expect("subcompose parent slot");
    });
    let mut state = probe.subcompose.borrow_mut();
    state.register_active(SlotId::new(1), &[], &[]);
    drop(state.finish_pass());
}

#[test]
fn nested_composition_reads_parent_slot_dump_mid_prepend() {
    let mut composition = Composition::new(MemoryApplier::new());
    let runtime = composition.runtime_handle();
    let prepend = MutableState::with_runtime(false, runtime);
    let probe = DumpProbe {
        subcompose: Rc::new(RefCell::new(SubcomposeState::default())),
        mid_dump_groups: Rc::new(Cell::new(0usize)),
        mid_dump_entries: Rc::new(Cell::new(0usize)),
        old_sibling_births: Rc::new(Cell::new(0usize)),
    };

    let root_key = location_key(file!(), line!(), column!());
    let probe_c = probe.clone();
    composition
        .render(root_key, move || {
            MidPrependDumpRoot(prepend, probe_c.clone());
        })
        .expect("initial render");
    assert_eq!(probe.old_sibling_births.get(), 1);

    prepend.set(true);
    composition
        .process_invalid_scopes()
        .expect("recompose with mid-prepend dump");
    assert_eq!(probe.old_sibling_births.get(), 1);
    assert!(
        probe.mid_dump_groups.get() >= 325,
        "mid-prepend dump missed parked old siblings: only {} groups",
        probe.mid_dump_groups.get()
    );
    assert!(
        probe.mid_dump_entries.get() >= 600,
        "mid-prepend entry dump missed parked payloads: only {} entries",
        probe.mid_dump_entries.get()
    );
}

#[cranpose_macros::composable]
fn SkippableInner(label: &'static str, runs: Rc<Cell<usize>>, births: Rc<Cell<usize>>) {
    runs.set(runs.get() + 1);
    let born = remember(|| {
        let id = births.get() + 1;
        births.set(id);
        id
    })
    .with(|v| *v);
    emit_tag(&format!("{label}#{born}"));
}

#[derive(Clone)]
struct SegmentProbe {
    root_node: Rc<Cell<Option<NodeId>>>,
    host2_node: Rc<Cell<Option<NodeId>>>,
    skip_runs: Rc<Cell<usize>>,
    skip_births: Rc<Cell<usize>>,
    moved_births: Rc<Cell<usize>>,
    deep_movable_births: Rc<Cell<usize>>,
    host2_movable: Rc<RefCell<Option<MovableContent>>>,
    subcompose: Rc<RefCell<SubcomposeState>>,
}

impl PartialEq for SegmentProbe {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.root_node, &other.root_node)
    }
}

fn emit_wide_prepend() {
    with_key(&"prepend", || {
        for i in 0..20usize {
            with_key(&i, || {
                remember(|| i);
            });
        }
        emit_tag("prepended");
    });
}

fn emit_straddle_and_deletable(phase: usize, probe: &SegmentProbe) {
    with_key(&"straddle", || {
        emit_tag("before-skip");
        with_key(&"inner-skip", || {
            SkippableInner(
                "skip",
                Rc::clone(&probe.skip_runs),
                Rc::clone(&probe.skip_births),
            );
        });
        emit_tag("after-skip");
    });
    with_key(&"deletable-holder", || {
        if phase == 0 {
            with_key(&"big-delete", || {
                for i in 0..30usize {
                    with_key(&i, || {
                        remember(|| i);
                    });
                }
                emit_tag("deleted");
            });
        }
    });
}

fn emit_swapped_pair_and_deep_movable(phase: usize, probe: &SegmentProbe) {
    let pair = if phase == 0 {
        ["m-a", "m-b"]
    } else {
        ["m-b", "m-a"]
    };
    for name in pair {
        with_key(&name, || {
            let born = remember(|| {
                let id = probe.moved_births.get() + 1;
                probe.moved_births.set(id);
                id
            })
            .with(|v| *v);
            emit_tag(&format!("{name}#{born}"));
        });
    }
    let deep_births_in = Rc::clone(&probe.deep_movable_births);
    let deep = rememberMovableContentOf(move || {
        let born = remember(|| {
            let id = deep_births_in.get() + 1;
            deep_births_in.set(id);
            id
        })
        .with(|v| *v);
        emit_tag(&format!("deep-mov#{born}"));
    });
    *probe.host2_movable.borrow_mut() = Some(deep.clone());
    if phase < 2 {
        with_key(&"deep-home", || {
            deep.show();
        });
    }
    with_key(&"pad", || {
        for i in 0..256usize {
            with_key(&i, || {
                remember(|| i);
            });
        }
    });
}

fn subcompose_second_host(phase: usize, root: NodeId, probe: &SegmentProbe) {
    let mut state = probe.subcompose.borrow_mut();
    state.begin_pass();
    let slot2 = state.get_or_create_slots(SlotId::new(2));
    let content = probe.host2_movable.borrow().clone();
    let host2_node = Rc::clone(&probe.host2_node);
    with_current_composer(|composer| {
        composer
            .subcompose_in(&slot2, Some(root), |_| {
                with_key(&"host2", || {
                    let host2 = emit_parent();
                    host2_node.set(Some(host2));
                    push_parent(host2);
                    if phase >= 2
                        && let Some(content) = content
                    {
                        content.show();
                    }
                    pop_parent();
                });
            })
            .expect("subcompose second host");
    });
    let slot2_root = probe.host2_node.get().expect("host2");
    state.register_active(SlotId::new(2), &[slot2_root], &[]);
    drop(state.finish_pass());
}

#[cranpose_macros::composable]
fn SegmentStressRoot(step: MutableState<usize>, probe: SegmentProbe) {
    let phase = step.value();
    let root = emit_parent();
    probe.root_node.set(Some(root));
    push_parent(root);
    with_key(&"host1-body", || {
        if phase >= 1 {
            emit_wide_prepend();
        }
        emit_straddle_and_deletable(phase, &probe);
        emit_swapped_pair_and_deep_movable(phase, &probe);
    });
    pop_parent();
    subcompose_second_host(phase, root, &probe);
}

#[test]
fn prepend_skip_with_straddling_nodes_delete_then_move_and_deep_movable() {
    let mut composition = Composition::new(MemoryApplier::new());
    let runtime = composition.runtime_handle();
    let step = MutableState::with_runtime(0usize, runtime);
    let probe = SegmentProbe {
        root_node: Rc::new(Cell::new(None::<NodeId>)),
        host2_node: Rc::new(Cell::new(None::<NodeId>)),
        skip_runs: Rc::new(Cell::new(0usize)),
        skip_births: Rc::new(Cell::new(0usize)),
        moved_births: Rc::new(Cell::new(0usize)),
        deep_movable_births: Rc::new(Cell::new(0usize)),
        host2_movable: Rc::new(RefCell::new(None)),
        subcompose: Rc::new(RefCell::new(SubcomposeState::default())),
    };

    let root_key = location_key(file!(), line!(), column!());
    let probe_c = probe.clone();
    composition
        .render(root_key, move || {
            SegmentStressRoot(step, probe_c.clone());
        })
        .expect("initial render");

    let root = probe.root_node.get().expect("root");
    assert_eq!(
        read_tags(&mut composition.applier_mut(), root),
        vec![
            "before-skip",
            "skip#1",
            "after-skip",
            "deleted",
            "m-a#1",
            "m-b#2",
            "deep-mov#1"
        ]
    );

    step.set(1);
    composition.process_invalid_scopes().expect("phase 1");
    assert_eq!(probe.skip_runs.get(), 1);
    assert_eq!(probe.moved_births.get(), 2);
    assert_eq!(
        read_tags(&mut composition.applier_mut(), root),
        vec![
            "prepended",
            "before-skip",
            "skip#1",
            "after-skip",
            "m-b#2",
            "m-a#1",
            "deep-mov#1"
        ]
    );

    let mut host2 = None;
    for phase in [2usize, 3] {
        step.set(phase);
        composition
            .process_invalid_scopes()
            .expect("post-move phase");
        let current_host2 = probe.host2_node.get().expect("host2 node");
        if let Some(expected) = host2 {
            assert_eq!(current_host2, expected);
        }
        host2 = Some(current_host2);
        assert_eq!(probe.skip_runs.get(), 1);
        assert_eq!(probe.moved_births.get(), 2);
        assert_eq!(probe.deep_movable_births.get(), 1);
        assert_eq!(
            read_tags(&mut composition.applier_mut(), root),
            vec![
                "prepended",
                "before-skip",
                "skip#1",
                "after-skip",
                "m-b#2",
                "m-a#1"
            ]
        );
        assert_eq!(
            read_tags(&mut composition.applier_mut(), current_host2),
            vec!["deep-mov#1"]
        );
    }
}

#[cranpose_macros::composable]
fn DeepSameHostMovableRoot(
    move_early: MutableState<bool>,
    root_node: Rc<Cell<Option<NodeId>>>,
    births: Rc<Cell<usize>>,
) {
    let early = move_early.value();
    let root = emit_parent();
    root_node.set(Some(root));
    push_parent(root);
    let births_c = Rc::clone(&births);
    let deep = rememberMovableContentOf(move || {
        let born = remember(|| {
            let id = births_c.get() + 1;
            births_c.set(id);
            id
        })
        .with(|v| *v);
        emit_tag(&format!("same-host-deep#{born}"));
    });
    if early {
        emit_wide_prepend();
        with_key(&"early-slot", || {
            deep.show();
        });
    }
    with_key(&"middle-pad", || {
        for i in 0..256usize {
            with_key(&i, || {
                remember(|| i);
            });
        }
        emit_tag("middle");
    });
    if !early {
        with_key(&"late-slot", || {
            deep.show();
        });
    }
    pop_parent();
}

#[test]
fn deep_parked_movable_moves_earlier_in_same_host() {
    let mut composition = Composition::new(MemoryApplier::new());
    let runtime = composition.runtime_handle();
    let move_early = MutableState::with_runtime(false, runtime);
    let root_node = Rc::new(Cell::new(None::<NodeId>));
    let births = Rc::new(Cell::new(0usize));

    let root_key = location_key(file!(), line!(), column!());
    let root_node_c = Rc::clone(&root_node);
    let births_c = Rc::clone(&births);
    composition
        .render(root_key, move || {
            DeepSameHostMovableRoot(move_early, Rc::clone(&root_node_c), Rc::clone(&births_c));
        })
        .expect("initial render");
    let root = root_node.get().expect("root");
    assert_eq!(births.get(), 1);
    assert_eq!(
        read_tags(&mut composition.applier_mut(), root),
        vec!["middle", "same-host-deep#1"]
    );

    // Wide prepend parks the tail; `deep.show()` in `early-slot` sees the movable
    // sitting deeper in the parked tail (`NeedsSettle`), settles cleanly, and then
    // wakes once `late-slot` detaches it.
    move_early.set(true);
    composition.process_invalid_scopes().expect("move pass 1");
    composition
        .process_invalid_scopes()
        .expect("move wakeup pass");
    assert_eq!(births.get(), 1);
    assert_eq!(
        read_tags(&mut composition.applier_mut(), root),
        vec!["prepended", "same-host-deep#1", "middle"]
    );
}

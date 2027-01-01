use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use cranpose_core::{
    Applier, Composition, MemoryApplier, MovableContent, MutableState, NodeId, SlotDebugEntryKind,
    SlotId, SubcomposeState, location_key, pop_parent, push_parent, remember,
    rememberMovableContentOf, with_current_composer, with_key,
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
    assert_eq!(births.get(), 1, "initial tail sibling born once");
    assert_eq!(observed.get(), 1, "initial tail sibling observed id 1");

    expand.set(true);
    composition
        .process_invalid_scopes()
        .expect("scoped recomposition settles parked tail");
    assert_eq!(births.get(), 1, "unvisited sibling not recreated");

    tick.set(1);
    composition
        .process_invalid_scopes()
        .expect("recompose unvisited tail sibling");
    assert_eq!(
        births.get(),
        1,
        "tail sibling identity preserved across park"
    );
    assert_eq!(observed.get(), 1, "tail sibling still observes id 1");
}

fn emit_second_sibling_prepends() {
    with_key(&"new-1", || {
        remember(|| 1u32);
        emit_tag("new-1");
    });
    with_key(&"new-2", || {
        for (val, tag) in [
            (2u32, "new-2-a"),
            (3, "new-2-b"),
            (4, "new-2-c"),
            (5, "new-2-d"),
        ] {
            with_key(&tag, || {
                remember(|| val);
                emit_tag(tag);
            });
        }
    });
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
        emit_second_sibling_prepends();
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
            with_key(&("head-child", i), || {
                remember(|| i + 100);
                emit_tag(&format!("old-{i}"));
            });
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
    assert_eq!(
        *seen.borrow(),
        initial_seen,
        "kept sibling identities preserved"
    );
    let parent = root_node.get().expect("root node");
    assert_eq!(
        read_tags(&mut composition.applier_mut(), parent),
        vec![
            "new-1", "new-2-a", "new-2-b", "new-2-c", "new-2-d", "old-0", "old-1", "old-2",
            "old-3",
        ],
        "open sibling children before and after park threshold stay ordered"
    );
}

#[derive(Clone)]
struct InterleavedProbe {
    subcompose: Rc<RefCell<SubcomposeState>>,
    births: Rc<Cell<usize>>,
    new_visits: Rc<Cell<usize>>,
    root_seen: Rc<RefCell<Vec<(usize, usize)>>>,
    nested_seen: Rc<RefCell<Vec<(usize, usize)>>>,
    first_root_subtree_len: Rc<Cell<usize>>,
}

impl PartialEq for InterleavedProbe {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.subcompose, &other.subcompose)
    }
}

#[cranpose_macros::composable]
fn InterleavedSubcomposeHost(
    interleave: MutableState<bool>,
    count: usize,
    probe: InterleavedProbe,
) {
    let add_new = interleave.value();
    probe.new_visits.set(0);
    probe.root_seen.borrow_mut().clear();
    probe.nested_seen.borrow_mut().clear();

    let host_slots = {
        let mut state = probe.subcompose.borrow_mut();
        state.begin_pass();
        state.get_or_create_slots(SlotId::new(1))
    };
    let births = Rc::clone(&probe.births);
    let new_visits = Rc::clone(&probe.new_visits);
    let root_seen = Rc::clone(&probe.root_seen);
    let nested_seen = Rc::clone(&probe.nested_seen);
    // Emit keyed siblings directly at true root (AnchorId::INVALID) inside
    // `subcompose_in`, with no enclosing composable or `with_key` wrapper.
    with_current_composer(|composer| {
        composer
            .subcompose_in(&host_slots, None, |_| {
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
            })
            .expect("subcompose interleaved host");
    });

    let mut state = probe.subcompose.borrow_mut();
    let groups = state
        .debug_slot_table_groups_for_slot(SlotId::new(1))
        .expect("interleaved host groups");
    probe.first_root_subtree_len.set(groups[0].3);
    state.register_active(SlotId::new(1), &[], &[]);
    drop(state.finish_pass());
}

#[test]
fn interleaved_keyed_prepends_preserve_identities_in_root_and_parent() {
    let mut composition = Composition::new(MemoryApplier::new());
    let runtime = composition.runtime_handle();
    let interleave = MutableState::with_runtime(false, runtime);
    let probe = InterleavedProbe {
        subcompose: Rc::new(RefCell::new(SubcomposeState::default())),
        births: Rc::new(Cell::new(0usize)),
        new_visits: Rc::new(Cell::new(0usize)),
        root_seen: Rc::new(RefCell::new(Vec::<(usize, usize)>::new())),
        nested_seen: Rc::new(RefCell::new(Vec::<(usize, usize)>::new())),
        first_root_subtree_len: Rc::new(Cell::new(0usize)),
    };

    let count = 64usize;
    let root_key = location_key(file!(), line!(), column!());
    let probe_c = probe.clone();
    composition
        .render(root_key, move || {
            InterleavedSubcomposeHost(interleave, count, probe_c.clone());
        })
        .expect("initial render");

    assert_eq!(
        probe.first_root_subtree_len.get(),
        1,
        "first root keyed sibling must sit at true root with no wrapper group"
    );
    let initial_root = probe.root_seen.borrow().clone();
    let initial_nested = probe.nested_seen.borrow().clone();
    assert_eq!(probe.births.get(), 2 * count, "initial births");
    assert_eq!(probe.new_visits.get(), 0, "no fresh items initially");

    interleave.set(true);
    composition
        .process_invalid_scopes()
        .expect("interleaved prepend");
    assert_eq!(probe.new_visits.get(), 2 * count, "all fresh items visited");
    assert_eq!(
        probe.births.get(),
        2 * count,
        "true-root and nested kept identities must survive interleaved prepends"
    );
    assert_eq!(
        *probe.root_seen.borrow(),
        initial_root,
        "true-root identities preserved"
    );
    assert_eq!(
        *probe.nested_seen.borrow(),
        initial_nested,
        "nested identities preserved"
    );

    interleave.set(false);
    composition
        .process_invalid_scopes()
        .expect("remove interleaved items");
    assert_eq!(probe.new_visits.get(), 0, "fresh items removed");
    assert_eq!(
        probe.births.get(),
        2 * count,
        "kept identities not recreated"
    );
    assert_eq!(*probe.root_seen.borrow(), initial_root);
    assert_eq!(*probe.nested_seen.borrow(), initial_nested);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MidDumpReadMode {
    EntriesOnly,
    GroupsOnly,
}

struct OuterPayload;
struct PrependPayload;
struct PrependChildPayload;
struct TailPayload;

type GroupDump = Vec<(usize, cranpose_core::Key, Option<usize>, usize)>;

#[derive(Clone)]
struct NestedDumpProbe {
    subcompose: Rc<RefCell<SubcomposeState>>,
    read_mode: MidDumpReadMode,
    borrowed_entries: Rc<RefCell<Vec<cranpose_core::SlotDebugEntry>>>,
    settled_entries: Rc<RefCell<Vec<cranpose_core::SlotDebugEntry>>>,
    borrowed_groups: Rc<RefCell<GroupDump>>,
    settled_groups: Rc<RefCell<GroupDump>>,
    outer_late_node: Rc<Cell<Option<NodeId>>>,
    wide_late_node: Rc<Cell<Option<NodeId>>>,
    old_sibling_births: Rc<Cell<usize>>,
}

impl PartialEq for NestedDumpProbe {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.subcompose, &other.subcompose) && self.read_mode == other.read_mode
    }
}

fn emit_tag_id(composer: &cranpose_core::Composer, text: &str) -> NodeId {
    let id = composer.emit_node(|| ParentTracked::new(Tag(RefCell::default())));
    composer
        .with_node_mut::<ParentTracked<Tag>, _>(id, |node| {
            *node.0.borrow_mut() = text.to_string();
        })
        .expect("tag node");
    id
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DumpCapture {
    Borrowed,
    Settled,
}

fn record_paused_parent_dump(probe: &NestedDumpProbe, capture: DumpCapture) {
    let state_ref = probe.subcompose.borrow();
    match probe.read_mode {
        MidDumpReadMode::EntriesOnly => {
            let entries = state_ref
                .debug_slot_table_for_slot(SlotId::new(1))
                .expect("parent slot entries");
            match capture {
                DumpCapture::Borrowed => *probe.borrowed_entries.borrow_mut() = entries,
                DumpCapture::Settled => *probe.settled_entries.borrow_mut() = entries,
            }
        }
        MidDumpReadMode::GroupsOnly => {
            let groups = state_ref
                .debug_slot_table_groups_for_slot(SlotId::new(1))
                .expect("parent slot groups");
            match capture {
                DumpCapture::Borrowed => *probe.borrowed_groups.borrow_mut() = groups,
                DumpCapture::Settled => *probe.settled_groups.borrow_mut() = groups,
            }
        }
    }
}

fn emit_old_tail_with_nodes(births: &Rc<Cell<usize>>) {
    with_key(&"old-tail", || {
        for i in 0..300usize {
            with_key(&i, || {
                remember(|| {
                    if i == 0 {
                        births.set(births.get() + 1);
                    }
                    TailPayload
                });
                if i < 70 || i == 299 {
                    emit_tag(&format!("tail-{i}"));
                }
            });
        }
    });
}

#[cranpose_macros::composable]
fn MidPrependNestedHostRoot(prepend: MutableState<bool>, probe: NestedDumpProbe) {
    let root = emit_parent();
    let do_prepend = prepend.value();
    let (parent_slots, child_slots) = {
        let mut state = probe.subcompose.borrow_mut();
        state.begin_pass();
        (
            state.get_or_create_slots(SlotId::new(1)),
            state.get_or_create_slots(SlotId::new(2)),
        )
    };
    let probe_in = probe.clone();
    with_current_composer(|composer| {
        composer
            .subcompose_in(&parent_slots, Some(root), move |composer| {
                with_key(&"outer-parent", || {
                    remember(|| OuterPayload);
                    with_key(&"outer-prefix-nodes", || {
                        for i in 0..70usize {
                            with_key(&i, || emit_tag(&format!("outer-prefix-{i}")));
                        }
                    });
                    if do_prepend {
                        // Direct node on `outer-parent` after >64 child nodes queues in `late_nodes`.
                        probe_in
                            .outer_late_node
                            .set(Some(emit_tag_id(composer, "outer-late")));
                        with_key(&"wide-prepend", || {
                            let hold = composer.use_value_slot(|| PrependPayload);
                            for i in 0..70usize {
                                with_key(&i, || {
                                    remember(|| PrependChildPayload);
                                    emit_tag(&format!("prepended-{i}"));
                                });
                            }
                            // Direct node on `wide-prepend` after >64 child nodes queues in `late_nodes`.
                            probe_in
                                .wide_late_node
                                .set(Some(emit_tag_id(composer, "wide-late")));

                            // Hold a genuine public shared borrow of `parent_slots` via
                            // `with_slot_value` so `settle_for_introspection`'s `try_borrow_mut()`
                            // fails and `PendingIntrospection` produces the entire dump.
                            let probe_borrowed = probe_in.clone();
                            composer.with_slot_value(hold, |_| {
                                composer
                                    .subcompose_in(&child_slots, None, |_| {
                                        record_paused_parent_dump(
                                            &probe_borrowed,
                                            DumpCapture::Borrowed,
                                        );
                                    })
                                    .expect("nested host borrowed read of paused parent");
                            });

                            // Shared borrow released: reading again at the exact same paused point
                            // settles the table so we can compare every group, payload, and node.
                            let probe_settled = probe_in.clone();
                            composer
                                .subcompose_in(&child_slots, None, |_| {
                                    record_paused_parent_dump(&probe_settled, DumpCapture::Settled);
                                })
                                .expect("nested host settled read of paused parent");
                        });
                    }
                    emit_old_tail_with_nodes(&probe_in.old_sibling_births);
                });
            })
            .expect("subcompose parent slot");
    });
    let mut state = probe.subcompose.borrow_mut();
    state.register_active(SlotId::new(1), &[], &[]);
    state.register_active(SlotId::new(2), &[], &[]);
    drop(state.finish_pass());
}

fn run_nested_paused_parent_read(read_mode: MidDumpReadMode) -> NestedDumpProbe {
    let mut composition = Composition::new(MemoryApplier::new());
    let runtime = composition.runtime_handle();
    let prepend = MutableState::with_runtime(false, runtime);
    let probe = NestedDumpProbe {
        subcompose: Rc::new(RefCell::new(SubcomposeState::default())),
        read_mode,
        borrowed_entries: Rc::new(RefCell::new(Vec::new())),
        settled_entries: Rc::new(RefCell::new(Vec::new())),
        borrowed_groups: Rc::new(RefCell::new(Vec::new())),
        settled_groups: Rc::new(RefCell::new(Vec::new())),
        outer_late_node: Rc::new(Cell::new(None)),
        wide_late_node: Rc::new(Cell::new(None)),
        old_sibling_births: Rc::new(Cell::new(0usize)),
    };

    let root_key = location_key(file!(), line!(), column!());
    let probe_c = probe.clone();
    composition
        .render(root_key, move || {
            MidPrependNestedHostRoot(prepend, probe_c.clone());
        })
        .expect("initial render");
    assert_eq!(probe.old_sibling_births.get(), 1, "old tail born once");

    prepend.set(true);
    composition
        .process_invalid_scopes()
        .expect("recompose with nested host reading paused parent");
    assert_eq!(
        probe.old_sibling_births.get(),
        1,
        "old tail preserved after nested host dump"
    );
    probe
}

#[test]
fn nested_host_reads_paused_parent_entries_first_and_groups_first() {
    // Pass 1: fresh parked state with two open ancestors holding direct pending `late_nodes`,
    // read under a genuine shared borrow (`with_slot_value`) entries-first, then compared
    // entry-for-entry against the settled table at the exact same paused point.
    let entries_probe = run_nested_paused_parent_read(MidDumpReadMode::EntriesOnly);
    let borrowed_entries = entries_probe.borrowed_entries.borrow();
    let settled_entries = entries_probe.settled_entries.borrow();
    assert!(
        !borrowed_entries.is_empty(),
        "borrowed entries must be captured"
    );
    assert_eq!(
        *borrowed_entries, *settled_entries,
        "shared-borrow entries dump must match settled dump across every group, payload owner/type, and node"
    );
    let outer_late = entries_probe
        .outer_late_node
        .get()
        .expect("outer ancestor direct late node");
    let wide_late = entries_probe
        .wide_late_node
        .get()
        .expect("wide-prepend direct late node");
    assert!(
        borrowed_entries
            .iter()
            .any(|e| e.path == "group[0].node[0]" && e.line.contains(&format!("id={outer_late}"))),
        "outer ancestor direct late node must appear at group[0].node[0]"
    );
    assert!(
        borrowed_entries.iter().any(|e| {
            e.kind == SlotDebugEntryKind::Node
                && e.path.ends_with(".node[0]")
                && e.path != "group[0].node[0]"
                && e.line.contains(&format!("id={wide_late}"))
        }),
        "second open ancestor direct late node must appear on wide-prepend"
    );
    // A release build's dump names no types: the outer payload, the held one,
    // 70 of the prepended children and 300 of the parked tail.
    assert_eq!(
        borrowed_entries
            .iter()
            .filter(|e| e.kind == SlotDebugEntryKind::Payload)
            .count(),
        1 + 1 + 70 + 300,
        "every payload, those of the parked tail too, must be visible under shared borrow"
    );

    // Pass 2: fresh parked state, groups-first under shared borrow vs settled.
    let groups_probe = run_nested_paused_parent_read(MidDumpReadMode::GroupsOnly);
    let borrowed_groups = groups_probe.borrowed_groups.borrow();
    let settled_groups = groups_probe.settled_groups.borrow();
    assert!(
        !borrowed_groups.is_empty(),
        "borrowed groups must be captured"
    );
    assert_eq!(
        *borrowed_groups, *settled_groups,
        "shared-borrow groups dump must match settled groups dump"
    );
}

#[cranpose_macros::composable]
fn SkippableInner(
    label: &'static str,
    runs: Rc<Cell<usize>>,
    births: Rc<Cell<usize>>,
    gc_births: Rc<Cell<usize>>,
) {
    runs.set(runs.get() + 1);
    let born = remember(|| {
        let id = births.get() + 1;
        births.set(id);
        id
    })
    .with(|v| *v);
    emit_tag(&format!("{label}#{born}"));
    // Keyed grandchild with its own remembered identity and node so skipping
    // `SkippableInner` while parked MUST copy its parked descendant subtree.
    with_key(&"skip-grandchild", || {
        let gborn = remember(|| {
            let id = gc_births.get() + 1;
            gc_births.set(id);
            id
        })
        .with(|v| *v);
        emit_tag(&format!("{label}-gc#{gborn}"));
    });
}

#[derive(Clone)]
struct SegmentProbe {
    root_node: Rc<Cell<Option<NodeId>>>,
    host2_node: Rc<Cell<Option<NodeId>>>,
    skip_runs: Rc<Cell<usize>>,
    skip_births: Rc<Cell<usize>>,
    skip_gc_births: Rc<Cell<usize>>,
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

fn emit_wide_prepend(key: &'static str, tag: &'static str) {
    with_key(&key, || {
        for i in 0..20usize {
            with_key(&i, || {
                remember(|| i);
            });
        }
        emit_tag(tag);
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
                Rc::clone(&probe.skip_gc_births),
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
    with_key(&"deep-pad", || {
        for i in 0..256usize {
            with_key(&i, || {
                remember(|| i);
            });
        }
        if phase < 2
            && let Some(deep) = probe.host2_movable.borrow().as_ref()
        {
            deep.show();
        }
    });
}

#[cranpose_macros::composable]
fn Host2DeepMount(deep: MovableContent) {
    deep.show();
}

fn emit_host2_target(probe: &SegmentProbe) {
    let host2_slots = {
        let mut state = probe.subcompose.borrow_mut();
        state.begin_pass();
        state.get_or_create_slots(SlotId::new(2))
    };
    let host2_node = Rc::clone(&probe.host2_node);
    let deep = probe.host2_movable.borrow().clone();
    with_current_composer(|composer| {
        composer
            .subcompose_in(&host2_slots, None, |_| {
                with_key(&"host2", || {
                    let h2 = emit_parent();
                    host2_node.set(Some(h2));
                    push_parent(h2);
                    if let Some(deep) = deep.clone() {
                        Host2DeepMount(deep);
                    }
                    pop_parent();
                });
            })
            .expect("subcompose host 2");
    });
    let mut state = probe.subcompose.borrow_mut();
    state.register_active(SlotId::new(2), &[], &[]);
    drop(state.finish_pass());
}

#[cranpose_macros::composable]
fn SegmentEdgeCasesRoot(step: MutableState<usize>, probe: SegmentProbe) {
    let phase = step.value();
    let root = emit_parent();
    probe.root_node.set(Some(root));
    push_parent(root);

    let deep_births = Rc::clone(&probe.deep_movable_births);
    let deep = rememberMovableContentOf(move || {
        let born = remember(|| {
            let id = deep_births.get() + 1;
            deep_births.set(id);
            id
        })
        .with(|v| *v);
        emit_tag(&format!("deep-mov#{born}"));
    });
    *probe.host2_movable.borrow_mut() = Some(deep);

    if phase >= 1 {
        emit_wide_prepend("prepend", "prepended");
    }
    if phase >= 2 {
        emit_wide_prepend("prepend-2", "prepended-2");
    }
    emit_straddle_and_deletable(phase, &probe);
    // Call host 2 BEFORE the `"m-a"/"m-b"` swap, while host 1 is still parked.
    if phase >= 2 {
        emit_host2_target(&probe);
    }
    emit_swapped_pair_and_deep_movable(phase, &probe);
    pop_parent();
}

impl SegmentProbe {
    fn new() -> Self {
        Self {
            root_node: Rc::new(Cell::new(None)),
            host2_node: Rc::new(Cell::new(None)),
            skip_runs: Rc::new(Cell::new(0)),
            skip_births: Rc::new(Cell::new(0)),
            skip_gc_births: Rc::new(Cell::new(0)),
            moved_births: Rc::new(Cell::new(0)),
            deep_movable_births: Rc::new(Cell::new(0)),
            host2_movable: Rc::new(RefCell::new(None)),
            subcompose: Rc::new(RefCell::new(SubcomposeState::default())),
        }
    }

    fn assert_counts(&self) {
        assert_eq!(self.skip_runs.get(), 1, "skip group runs once");
        assert_eq!(self.skip_births.get(), 1, "skip group born once");
        assert_eq!(self.skip_gc_births.get(), 1, "skip grandchild born once");
        assert_eq!(self.moved_births.get(), 2, "swapped pair born once each");
        assert_eq!(
            self.deep_movable_births.get(),
            1,
            "deep movable must never be recreated"
        );
    }
}

#[test]
fn prepend_skip_with_straddling_nodes_delete_then_move_and_deep_movable() {
    let mut composition = Composition::new(MemoryApplier::new());
    let runtime = composition.runtime_handle();
    let step = MutableState::with_runtime(0usize, runtime);
    let probe = SegmentProbe::new();

    let root_key = location_key(file!(), line!(), column!());
    let probe_c = probe.clone();
    composition
        .render(root_key, move || {
            SegmentEdgeCasesRoot(step, probe_c.clone());
        })
        .expect("initial render");
    let root = probe.root_node.get().expect("root node");
    probe.assert_counts();
    assert_eq!(
        read_tags(&mut composition.applier_mut(), root),
        vec![
            "before-skip",
            "skip#1",
            "skip-gc#1",
            "after-skip",
            "deleted",
            "m-a#1",
            "m-b#2",
            "deep-mov#1",
        ]
    );

    step.set(1);
    composition.process_invalid_scopes().expect("phase 1");
    probe.assert_counts();
    assert_eq!(
        read_tags(&mut composition.applier_mut(), root),
        vec![
            "prepended",
            "before-skip",
            "skip#1",
            "skip-gc#1",
            "after-skip",
            "m-b#2",
            "m-a#1",
            "deep-mov#1",
        ],
        "skipped parked subtree must stream grandchild tag and preserve straddling order"
    );

    let mut host2 = None;
    for phase in [2usize, 3] {
        step.set(phase);
        composition
            .process_invalid_scopes()
            .expect("post-move phase");
        if phase == 2 {
            assert_eq!(
                probe.deep_movable_births.get(),
                1,
                "host 2 must see deep movable as attached in host 1's parked tail"
            );
            composition
                .process_invalid_scopes()
                .expect("host 2 movable wakeup pass");
        }
        let current_host2 = probe.host2_node.get().expect("host2 node");
        if let Some(expected) = host2 {
            assert_eq!(current_host2, expected, "host2 root preserved");
        }
        host2 = Some(current_host2);
        probe.assert_counts();
        assert_eq!(
            read_tags(&mut composition.applier_mut(), root),
            vec![
                "prepended",
                "prepended-2",
                "before-skip",
                "skip#1",
                "skip-gc#1",
                "after-skip",
                "m-b#2",
                "m-a#1",
            ]
        );
        assert_eq!(
            read_tags(&mut composition.applier_mut(), current_host2),
            vec!["deep-mov#1"]
        );
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum WrapperChildren {
    Present,
    Omitted,
}

fn emit_detach_park_wrappers(children: WrapperChildren) {
    for i in 0..4usize {
        with_key(&("drop-wrap", i), || {
            if children == WrapperChildren::Present {
                with_key(&("drop-child", i), || {
                    remember(|| i);
                });
            }
        });
    }
}

fn emit_early_slot_collision_pad(deep: &MovableContent) {
    with_key(&"early-slot", || {
        for i in 0..16usize {
            with_key(&("early-pad", i), || {
                remember(|| i);
            });
        }
        deep.show();
    });
}

#[cranpose_macros::composable]
fn DeepSameHostDetachParkRoot(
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
    emit_detach_park_wrappers(if early {
        WrapperChildren::Omitted
    } else {
        WrapperChildren::Present
    });
    if early {
        emit_early_slot_collision_pad(&deep);
    }
    with_key(&"kept-before-late", || {
        let kept_val = remember(|| 777u32).with(|v| *v);
        assert_eq!(
            kept_val, 777,
            "parked remembered value stays intact across prefix growth"
        );
        emit_tag("kept");
    });
    if !early {
        with_key(&"late-slot", || {
            deep.show();
        });
    }
    with_key(&"middle-pad", || {
        for i in 0..1200usize {
            with_key(&i, || {
                remember(|| i);
            });
        }
        emit_tag("middle");
    });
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
            DeepSameHostDetachParkRoot(move_early, Rc::clone(&root_node_c), Rc::clone(&births_c));
        })
        .expect("initial render");
    let root = root_node.get().expect("root");
    assert_eq!(births.get(), 1, "movable born once initially");
    assert_eq!(
        read_tags(&mut composition.applier_mut(), root),
        vec!["kept", "same-host-deep#1", "middle"]
    );

    // Detach-only park (zero pending insert shifts) parks `kept-before-late`,
    // `late-slot` (`deep` at small stored index), and `middle-pad` (1200 groups).
    // `early-slot` grows the active prefix past `deep`'s stored index before
    // `deep.show()` checks attachment and moves it cleanly.
    move_early.set(true);
    composition.process_invalid_scopes().expect("move pass 1");
    composition
        .process_invalid_scopes()
        .expect("move wakeup pass");
    assert_eq!(
        births.get(),
        1,
        "deep parked movable must move without colliding or recreating"
    );
    assert_eq!(
        read_tags(&mut composition.applier_mut(), root),
        vec!["same-host-deep#1", "kept", "middle"]
    );
}

// The node commands of subcompositions that run inside each other and of one
// whose apply fails.

use std::rc::Rc;

use cranpose_core::{
    ApplierHost, Composer, CompositionLocal, ConcreteApplierHost, DefaultScheduler, Key,
    MemoryApplier, Node, NodeId, Phase, Runtime, SlotTable, SlotsHost, compositionLocalOf,
    scheduler_ref,
};

use super::{
    applier_disposal::{RetryApplier, RetryGate},
    ordered_parent::OrderedParent,
};

struct Leaf;

impl Node for Leaf {}

fn slots() -> Rc<SlotsHost> {
    Rc::new(SlotsHost::new(SlotTable::default()))
}

// A parent and its two children, which each subcomposition makes around the
// one inside it.
struct Family {
    parent: NodeId,
    children: [NodeId; 2],
}

fn subcompose_inside_each_other(
    composer: &Composer,
    levels: &[Rc<SlotsHost>],
    round: u8,
    families: &mut Vec<Family>,
) {
    let Some((own, inner)) = levels.split_first() else {
        return;
    };
    let leaf = |composer: &Composer, place: u8| {
        composer.with_key(&(round, place), |composer| composer.emit_node(|| Leaf))
    };
    let family = composer
        .subcompose_in(own, None, |composer| {
            let parent = composer.emit_node(OrderedParent::default);
            composer.push_parent(parent);
            let first = leaf(composer, 0);
            subcompose_inside_each_other(composer, inner, round, families);
            let second = leaf(composer, 1);
            composer.pop_parent();
            Family {
                parent,
                children: [first, second],
            }
        })
        .expect("subcomposition");
    families.push(family);
}

#[test]
fn subcompositions_inside_each_other_keep_their_nodes_apart() {
    const LEVELS: usize = 12;
    let host = Rc::new(ConcreteApplierHost::new(MemoryApplier::new()));
    let runtime = Runtime::new(scheduler_ref(DefaultScheduler));
    let applier: Rc<dyn ApplierHost> = Rc::<ConcreteApplierHost<MemoryApplier>>::clone(&host);
    let composer = Composer::new(slots(), applier, runtime.handle(), None);
    let levels: Vec<_> = (0..LEVELS).map(|_| slots()).collect();

    for round in 0..3 {
        let mut families = Vec::new();
        subcompose_inside_each_other(&composer, &levels, round, &mut families);
        assert_eq!(families.len(), LEVELS);
        for Family { parent, children } in families {
            let held = host
                .borrow_typed()
                .with_node(parent, |node: &mut OrderedParent| node.children.clone())
                .expect("parent");
            assert_eq!(held, children, "round {round}");
        }
    }
}

#[test]
fn a_subcomposition_composes_again_after_its_apply_failed() {
    let gate = Rc::new(RetryGate::default());
    let host = Rc::new(ConcreteApplierHost::new(RetryApplier::new(Rc::clone(
        &gate,
    ))));
    let runtime = Runtime::new(scheduler_ref(DefaultScheduler));
    let applier: Rc<dyn ApplierHost> = Rc::<ConcreteApplierHost<RetryApplier>>::clone(&host);
    let composer = Composer::new(slots(), applier, runtime.handle(), None);
    let local: CompositionLocal<u8> = compositionLocalOf(|| 0);
    let (outer, own) = (slots(), slots());
    let compose = |phase: Phase, value: u8, leaf: Option<u8>| {
        composer.enter_phase(phase);
        let mut parent = None;
        let subcomposition = |composer: &Composer| {
            composer.subcompose_in(&own, None, |composer| {
                let id = composer.emit_node(OrderedParent::default);
                parent = Some(id);
                composer.push_parent(id);
                let leaf =
                    leaf.map(|key| composer.with_key(&key, |composer| composer.emit_node(|| Leaf)));
                composer.pop_parent();
                (
                    composer.phase(),
                    composer.read_composition_local(&local),
                    leaf,
                )
            })
        };
        // A pass of its own holds the slot of the provided local.
        let applied = composer
            .subcompose_in(&outer, None, |composer| {
                composer.with_composition_locals([local.provides(value)], Key(0), subcomposition)
            })
            .expect("the pass around it");
        (parent.expect("the body ran"), applied)
    };

    let (_, applied) = compose(Phase::Measure, 1, Some(1));
    let (phase, value, first) = applied.expect("first pass");
    assert_eq!((phase, value), (Phase::Measure, 1));

    gate.fail_get_mut_id(first.expect("first leaf"));
    let (_, applied) = compose(Phase::Measure, 2, None);
    assert!(applied.is_err(), "the applier refuses the first leaf");
    gate.open_all();

    let (parent, applied) = compose(Phase::Layout, 3, Some(2));
    let (phase, value, second) = applied.expect("the pass after the failed one");
    assert_eq!((phase, value), (Phase::Layout, 3));
    let held = host
        .borrow_typed()
        .inner
        .with_node(parent, |node: &mut OrderedParent| node.children.clone())
        .expect("parent");
    assert_eq!(held, [second.expect("second leaf")]);
}

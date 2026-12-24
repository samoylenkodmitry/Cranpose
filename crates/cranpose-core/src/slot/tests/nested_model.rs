// Groups inside groups whose counts of values and nodes change, on both sides
// of their children, with children that come, go, wait aside and return. The
// table holds what the model holds after each pass.

use super::*;
use crate::slot::BRANCH_PATH_ROOT;

const PART: Key = Key(900);
const ROOT: u64 = 0;
const MOST_PARTS: usize = 60;

#[derive(Clone, Copy, Default)]
struct Own {
    before: u64,
    after: u64,
}

impl Own {
    fn random(seed: &mut u64) -> Self {
        Self {
            before: below(seed, 4),
            after: below(seed, 4),
        }
    }

    fn all(self) -> u64 {
        self.before + self.after
    }
}

#[derive(Clone, Default)]
struct Part {
    values: Own,
    nodes: Own,
    children: Vec<u64>,
    // What the table gave the part when it composed last.
    slots: Vec<ValueSlotId>,
    node_ids: Vec<NodeId>,
}

fn below(seed: &mut u64, end: u64) -> u64 {
    next_bool(seed);
    *seed % end
}

fn index_below(seed: &mut u64, len: usize) -> usize {
    usize::try_from(below(seed, len as u64)).expect("an index of a short list")
}

fn value(part: u64, index: u64) -> u64 {
    part * 1_000 + index
}

struct NestedModel {
    harness: SlotHarness,
    parts: BTreeMap<u64, Part>,
    // The subtrees that wait aside, by the part at their root.
    aside: BTreeMap<u64, DetachedSubtree>,
    next_part: u64,
    next_node: NodeId,
    seed: u64,
}

impl NestedModel {
    fn new(seed: u64) -> Self {
        let mut model = Self {
            harness: SlotHarness::new(),
            parts: BTreeMap::new(),
            aside: BTreeMap::new(),
            next_part: ROOT,
            next_node: NodeId::default(),
            seed,
        };
        model.new_part(0);
        model
    }

    fn new_part(&mut self, depth: u32) -> u64 {
        let id = self.next_part;
        self.next_part += 1;
        let mut part = Part {
            values: Own::random(&mut self.seed),
            nodes: Own::random(&mut self.seed),
            ..Part::default()
        };
        if depth > 0 {
            for _ in 0..below(&mut self.seed, 3) {
                part.children.push(self.new_part(depth - 1));
            }
        }
        self.parts.insert(id, part);
        id
    }

    // The parts in the table, each before its children.
    fn shown(&self) -> Vec<u64> {
        let mut shown = vec![ROOT];
        let mut next = 0;
        while let Some(id) = shown.get(next) {
            let children = self.parts[id].children.clone();
            shown.splice(next + 1..next + 1, children);
            next += 1;
        }
        shown
    }

    fn edit(&mut self) {
        let shown = self.shown();
        let id = shown[index_below(&mut self.seed, shown.len())];
        let count = self.parts[&id].children.len();
        let place = index_below(&mut self.seed, count + 1);
        match below(&mut self.seed, 7) {
            0 | 1 if shown.len() < MOST_PARTS => {
                let child = self.new_part(2);
                self.children(id).insert(place, child);
            }
            2 if !self.aside.is_empty() => {
                let waiting = index_below(&mut self.seed, self.aside.len());
                let child = *self.aside.keys().nth(waiting).expect("a waiting part");
                if !shown.contains(&child) {
                    self.children(id).insert(place, child);
                }
            }
            3 | 4 if place < count => {
                self.children(id).remove(place);
            }
            5 if count > 1 => self.children(id).rotate_left(place % count),
            _ => {
                let values = Own::random(&mut self.seed);
                let nodes = Own::random(&mut self.seed);
                let part = self.parts.get_mut(&id).expect("a shown part");
                (part.values, part.nodes) = (values, nodes);
            }
        }
    }

    fn children(&mut self, id: u64) -> &mut Vec<u64> {
        &mut self.parts.get_mut(&id).expect("a shown part").children
    }

    fn compose(&mut self) {
        let mut detached = Vec::new();
        self.harness.begin_pass(SlotPassMode::Compose);
        let Self {
            harness,
            parts,
            aside,
            next_node,
            ..
        } = self;
        harness.session(|session| {
            compose_part(session, parts, aside, next_node, &mut detached, ROOT);
        });
        self.harness.finish_pass();
        for subtree in detached {
            if next_bool(&mut self.seed) {
                let root = subtree.root_key().explicit_key().expect("a keyed part");
                self.aside.insert(root.0, subtree);
            } else {
                self.harness
                    .table
                    .invalidate_detached_subtree_anchors(&subtree);
                self.harness.lifecycle.queue_subtree_disposal(subtree);
            }
        }
        self.harness.lifecycle.flush_pending_drops();
        if below(&mut self.seed, 8) == 0 {
            self.harness.table.compact_storage();
            self.harness.lifecycle.compact_storage();
        }
    }

    fn assert_table_holds_the_parts(&self) {
        let table = &self.harness.table;
        assert_eq!(table.validate(), Ok(()));
        let shown = self.shown();
        assert_eq!(table.group_count(), shown.len());
        for (index, id) in shown.iter().enumerate() {
            let part = &self.parts[id];
            assert_eq!(table.group_explicit_key_at(index), Some(Key(*id)));
            let anchors: Vec<_> = table
                .group_payload_records_at(index)
                .map(PayloadRecord::anchor)
                .collect();
            let expected: Vec<_> = part.slots.iter().map(|slot| slot.anchor()).collect();
            assert_eq!(anchors, expected, "the values of part {id}");
            for (index, slot) in (0..).zip(&part.slots) {
                assert_eq!(*table.read_value::<u64>(*slot), value(*id, index));
            }
            let nodes: Vec<_> = table
                .group_node_records_at(index)
                .iter()
                .map(|node| node.id())
                .collect();
            assert_eq!(nodes, part.node_ids, "the nodes of part {id}");
            let mut roots = Vec::new();
            table.for_each_subtree_root_node_id_at(index, |node| roots.push(node));
            let mut emitted = Vec::new();
            self.push_emitted(*id, &mut emitted);
            assert_eq!(roots, emitted, "the roots of part {id}");
            assert_eq!(
                table.first_subtree_root_node_id_at(index),
                emitted.first().copied(),
                "the first root of part {id}"
            );
        }
    }

    fn push_emitted(&self, id: u64, out: &mut Vec<NodeId>) {
        let part = &self.parts[&id];
        let before = usize::try_from(part.nodes.before).expect("a short run");
        out.extend_from_slice(&part.node_ids[..before]);
        for child in &part.children {
            self.push_emitted(*child, out);
        }
        out.extend_from_slice(&part.node_ids[before..]);
    }
}

fn compose_part(
    session: &mut SlotWriteSession<'_>,
    parts: &mut BTreeMap<u64, Part>,
    aside: &mut BTreeMap<u64, DetachedSubtree>,
    next_node: &mut NodeId,
    detached: &mut Vec<DetachedSubtree>,
    id: u64,
) {
    let mut part = parts.remove(&id).expect("a shown part");
    begin_keyed(session, PART, Key(id), aside.remove(&id));
    let (had_slots, had_nodes) = (mem::take(&mut part.slots), mem::take(&mut part.node_ids));
    let mut own = |session: &mut SlotWriteSession<'_>,
                   next_node: &mut NodeId,
                   values: std::ops::Range<u64>,
                   nodes: u64| {
        for index in values {
            let slot =
                session.value_slot_with_kind(PayloadKind::Internal, BRANCH_PATH_ROOT, || {
                    value(id, index)
                });
            if let Some(had) = had_slots.get(part.slots.len()) {
                assert_eq!(slot, *had, "value {index} of part {id} stays");
            }
            part.slots.push(slot);
        }
        for _ in 0..nodes {
            let node = had_nodes
                .get(part.node_ids.len())
                .copied()
                .unwrap_or_else(|| {
                    let made = *next_node;
                    *next_node = made.next();
                    made
                });
            session.record_node_with_parent(node, 1, None, BRANCH_PATH_ROOT);
            part.node_ids.push(node);
        }
    };
    own(session, next_node, 0..part.values.before, part.nodes.before);
    for child in &part.children {
        compose_part(session, parts, aside, next_node, detached, *child);
    }
    own(
        session,
        next_node,
        part.values.before..part.values.all(),
        part.nodes.after,
    );
    detached.extend(session.finish_group_body().detached_children);
    session.end_group();
    parts.insert(id, part);
}

#[test]
fn nested_parts_match_the_slot_table() {
    for seed in [
        0x9E37_79B9_7F4A_7C15,
        0xD1B5_4A32_D192_ED03,
        0xA24B_AED4_963E_E407,
    ] {
        let mut model = NestedModel::new(seed);
        for _ in 0..200 {
            for _ in 0..=below(&mut model.seed, 4) {
                model.edit();
            }
            model.compose();
            model.assert_table_holds_the_parts();
        }
    }
}

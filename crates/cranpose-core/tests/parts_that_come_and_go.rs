// Parts inside parts, each composing alone, that come, go, change places and
// take other counts of remembered values and labels. After each pass the tree
// shows what a model of the parts shows: each part keeps its state while it
// stays and drops it when it leaves.

use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    rc::Rc,
};

use cranpose_core::{
    Composition, MemoryApplier, MutableState, NodeId, RuntimeHandle, key, location_key, pop_parent,
    push_parent, remember, with_current_composer,
};

use super::{
    ordered_parent::{FixtureLeaf, ParentTracked},
    tracked_parent::TrackedParent,
};

const ROOT: u32 = 0;
const MOST_PARTS: usize = 90;
const MOST_VALUES: u32 = 6;
const MOST_LABELS: u32 = 3;

struct Label(RefCell<String>);

impl FixtureLeaf for Label {}

#[derive(Clone, Default, PartialEq)]
struct Content {
    values: u32,
    labels_before: u32,
    labels_after: u32,
    parts: Vec<u32>,
}

// Whether a part puts its nodes into a node of its own. The others put them
// into the node of the part around them.
fn has_own_node(id: u32) -> bool {
    id.is_multiple_of(3)
}

// A part's remembered state: its stamp. It names its part in `dropped` when
// it goes.
struct Stamp {
    part: u32,
    born: u32,
    dropped: Rc<RefCell<Vec<u32>>>,
}

impl Drop for Stamp {
    fn drop(&mut self) {
        self.dropped.borrow_mut().push(self.part);
    }
}

#[derive(Default)]
struct Shared {
    contents: RefCell<BTreeMap<u32, MutableState<Content>>>,
    // The stamp that each part took last.
    stamps: RefCell<BTreeMap<u32, u32>>,
    births: Cell<u32>,
    dropped: Rc<RefCell<Vec<u32>>>,
}

#[derive(Clone)]
struct Screen(Rc<Shared>);

impl PartialEq for Screen {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl Screen {
    fn state(&self, id: u32) -> MutableState<Content> {
        self.0.contents.borrow()[&id]
    }

    fn stamp(&self, id: u32) -> Stamp {
        let born = self.0.births.get() + 1;
        self.0.births.set(born);
        self.0.stamps.borrow_mut().insert(id, born);
        Stamp {
            part: id,
            born,
            dropped: Rc::clone(&self.0.dropped),
        }
    }
}

fn parent_node() -> NodeId {
    with_current_composer(|composer| composer.emit_node(TrackedParent::default))
}

fn leaf(text: &str) {
    with_current_composer(|composer| {
        let id = composer.emit_node(|| ParentTracked::new(Label(RefCell::default())));
        composer
            .with_node_mut::<ParentTracked<Label>, _>(id, |leaf| {
                text.clone_into(&mut leaf.0.borrow_mut());
            })
            .expect("a label node");
    });
}

fn label(id: u32, born: u32, sum: u32, place: u32) -> String {
    format!("{id}#{born}+{sum}.{place} ")
}

fn value(id: u32, born: u32, index: u32) -> u32 {
    id * 100 + born * 10 + index
}

#[cranpose_macros::composable]
fn Part(id: u32, screen: Screen) {
    let born = remember(|| screen.stamp(id)).with(|stamp| stamp.born);
    let content = screen.state(id).get();
    let mut sum = 0;
    for index in 0..content.values {
        sum += remember(|| value(id, born, index)).with(|value| *value);
    }
    if has_own_node(id) {
        push_parent(parent_node());
    }
    for place in 0..content.labels_before {
        leaf(&label(id, born, sum, place));
    }
    for part in content.parts {
        let screen = screen.clone();
        key(part, move || Part(part, screen));
    }
    for place in 0..content.labels_after {
        leaf(&label(id, born, sum, content.labels_before + place));
    }
    if has_own_node(id) {
        pop_parent();
    }
}

struct Random(u64);

impl Random {
    fn below(&mut self, end: u32) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        u32::try_from(self.0 % u64::from(end)).expect("below a u32")
    }

    fn index(&mut self, len: usize) -> usize {
        self.below(u32::try_from(len).expect("a short list")) as usize
    }
}

// The parts as they should show, and the edits of a pass.
struct Parts {
    model: BTreeMap<u32, Content>,
    // The parts that left in earlier passes, which may come back, and in this
    // one.
    gone: Vec<u32>,
    leaving: Vec<u32>,
    next_id: u32,
    added: u32,
    runtime: RuntimeHandle,
    screen: Screen,
}

impl Parts {
    fn new(runtime: RuntimeHandle) -> Self {
        let mut parts = Self {
            model: BTreeMap::new(),
            gone: Vec::new(),
            leaving: Vec::new(),
            next_id: ROOT,
            added: 0,
            runtime,
            screen: Screen(Rc::default()),
        };
        parts.add(Content::default());
        parts
    }

    fn add(&mut self, content: Content) -> u32 {
        let id = self.gone.pop().unwrap_or_else(|| {
            self.next_id += 1;
            self.next_id - 1
        });
        self.added += 1;
        self.put(id, content);
        id
    }

    fn put(&mut self, id: u32, content: Content) {
        let state = self.screen.0.contents.borrow().get(&id).copied();
        match state {
            Some(state) => state.set(content.clone()),
            None => {
                let state = MutableState::with_runtime(content.clone(), self.runtime.clone());
                self.screen.0.contents.borrow_mut().insert(id, state);
            }
        }
        self.model.insert(id, content);
    }

    fn drop_part(&mut self, id: u32) {
        let content = self.model.remove(&id).expect("a part of the model");
        for part in content.parts {
            self.drop_part(part);
        }
        self.leaving.push(id);
    }

    fn new_part(&mut self, random: &mut Random, depth: u32) -> u32 {
        let mut content = Content {
            values: random.below(MOST_VALUES),
            labels_before: random.below(MOST_LABELS),
            labels_after: random.below(MOST_LABELS),
            parts: Vec::new(),
        };
        if depth > 0 {
            for _ in 0..random.below(3) {
                content.parts.push(self.new_part(random, depth - 1));
            }
        }
        self.add(content)
    }

    fn edit(&mut self, random: &mut Random) {
        let ids: Vec<u32> = self.model.keys().copied().collect();
        let id = ids[random.index(ids.len())];
        let mut content = self.model[&id].clone();
        match random.below(8) {
            0..=2 if ids.len() < MOST_PARTS => {
                for _ in 0..=random.below(4) {
                    let at = random.index(content.parts.len() + 1);
                    content.parts.insert(at, self.new_part(random, 2));
                }
            }
            0..=4 if !content.parts.is_empty() => {
                let left = content.parts.remove(random.index(content.parts.len()));
                self.drop_part(left);
            }
            5 if content.parts.len() > 1 => {
                let by = random.index(content.parts.len());
                content.parts.rotate_left(by);
            }
            6 => content.values = random.below(MOST_VALUES),
            _ => {
                content.labels_before = random.below(MOST_LABELS);
                content.labels_after = random.below(MOST_LABELS);
            }
        }
        self.put(id, content);
    }

    // The parts from `id` on, in the order in which they compose.
    fn in_order(&self, id: u32, out: &mut Vec<u32>) {
        out.push(id);
        for part in &self.model[&id].parts {
            self.in_order(*part, out);
        }
    }

    fn expected(&self, id: u32, out: &mut String) {
        let content = &self.model[&id];
        let born = self.screen.0.stamps.borrow()[&id];
        let sum = (0..content.values)
            .map(|index| value(id, born, index))
            .sum();
        if has_own_node(id) {
            out.push('[');
        }
        for place in 0..content.labels_before {
            out.push_str(&label(id, born, sum, place));
        }
        for part in &content.parts {
            self.expected(*part, out);
        }
        for place in 0..content.labels_after {
            out.push_str(&label(id, born, sum, content.labels_before + place));
        }
        if has_own_node(id) {
            out.push(']');
        }
    }
}

fn shape_of(applier: &mut MemoryApplier, node: NodeId, out: &mut String) {
    match applier.with_node::<TrackedParent, _>(node, |parent| parent.inner.children.clone()) {
        Ok(children) => {
            out.push('[');
            for child in children {
                shape_of(applier, child, out);
            }
            out.push(']');
        }
        Err(_) => applier
            .with_node::<ParentTracked<Label>, _>(node, |leaf| {
                out.push_str(&leaf.0.borrow());
            })
            .expect("every node is a parent or a label"),
    }
}

fn shown(composition: &mut Composition<MemoryApplier>) -> String {
    let root = composition.root().expect("the root part has a node");
    let mut out = String::new();
    shape_of(&mut composition.applier_mut(), root, &mut out);
    out
}

fn compose_random_parts(seed: u64, passes: usize) {
    let mut random = Random(seed);
    let mut composition = Composition::new(MemoryApplier::new());
    let mut parts = Parts::new(composition.runtime_handle());
    let screen = parts.screen.clone();
    composition
        .render(location_key(file!(), line!(), column!()), move || {
            Part(ROOT, screen.clone());
        })
        .expect("the first pass");
    for pass in 0..passes {
        for _ in 0..=random.below(3) {
            parts.edit(&mut random);
        }
        parts.gone.append(&mut parts.leaving);
        composition.process_invalid_scopes().expect("a pass");
        let mut expected = String::new();
        parts.expected(ROOT, &mut expected);
        let at = format!("seed {seed:#x}, pass {pass}");
        assert_eq!(shown(&mut composition), expected, "{at}");
        assert_eq!(
            parts.screen.0.births.get(),
            parts.added,
            "a part that stays keeps its state: {at}"
        );
        assert_eq!(
            parts.screen.0.dropped.borrow().len() + parts.model.len(),
            parts.added as usize,
            "a part that leaves drops its state: {at}"
        );
    }
    parts.screen.0.dropped.borrow_mut().clear();
    drop(composition);
    let mut order = Vec::new();
    parts.in_order(ROOT, &mut order);
    order.reverse();
    assert_eq!(
        *parts.screen.0.dropped.borrow(),
        order,
        "the state of the last part goes first: seed {seed:#x}"
    );
}

#[test]
fn parts_show_what_their_model_shows() {
    for seed in [
        0x9E37_79B9_7F4A_7C15,
        0xD1B5_4A32_D192_ED03,
        0xA24B_AED4_963E_E407,
    ] {
        compose_random_parts(seed, 160);
    }
}

#[cranpose_macros::composable]
fn LaterCell(index: u32) {
    let kept = remember(|| index).with(|kept| *kept);
    leaf(&format!("{kept} "));
}

// Three places, each with a window of cells, between runs of cells that never
// change.
#[cranpose_macros::composable]
fn Places(windows: [MutableState<u32>; 3]) {
    push_parent(parent_node());
    for (place, window) in (0..).zip(windows) {
        key(place, move || Window(window));
        for index in 0..100 {
            key((place, index), move || LaterCell(index));
        }
    }
    pop_parent();
}

#[cranpose_macros::composable]
fn Window(first: MutableState<u32>) {
    for index in first.get()..first.get() + 24 {
        key(index, move || LaterCell(index));
    }
}

#[test]
fn a_table_whose_parts_come_and_go_keeps_its_size() {
    const ROUNDS: u32 = 400;
    let mut composition = Composition::new(MemoryApplier::new());
    let runtime = composition.runtime_handle();
    let windows = [0, 0, 0].map(|first| MutableState::with_runtime(first, runtime.clone()));
    composition
        .render(location_key(file!(), line!(), column!()), move || {
            Places(windows);
        })
        .expect("the first pass");
    // The windows move on at three speeds: new cells come after the kept ones
    // while the oldest leave.
    let mut largest_of = |rounds: std::ops::Range<u32>| {
        rounds
            .map(|round| {
                for (step, first) in [1, 2, 3].into_iter().zip(windows) {
                    first.set(round / step * 8);
                }
                composition.process_invalid_scopes().expect("a pass");
                composition.slot_table_heap_bytes()
            })
            .max()
    };
    let earlier = largest_of(1..ROUNDS / 2);
    let later = largest_of(ROUNDS / 2..ROUNDS);
    assert!(later <= earlier, "the table grows: {earlier:?}, {later:?}");
}

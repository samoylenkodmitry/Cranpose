//! The state reads of the work a pass does for each node, as a layout pass's
//! measures: a read is kept for the node whose work made it, the node's next
//! run replaces its reads, and a change of a state it read hands the node to
//! the owner. Compose observes a measure's reads the same way; work that
//! reads nothing pays for a cell write.

use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
};

use smallvec::SmallVec;

use crate::{
    NodeId,
    collections::map::HashMap,
    snapshot_v2::{ObserverHandle, ReadObserver, ReadPasses, register_apply_observer},
    state::{ObjectId, StateObject},
};

// Takes the nodes whose reads a change of state reaches.
type OnChanged = Box<dyn Fn(&[NodeId])>;

// The last run of a node's work: its pass and the states it read.
struct NodeRun {
    pass: u32,
    states: SmallVec<[ObjectId; 2]>,
}

// The nodes whose last run read a state.
#[derive(Default)]
struct Readers {
    nodes: SmallVec<[NodeId; 2]>,
    // Whether the end of the pass took out the nodes that ran again already.
    swept: bool,
}

/// Which states the work of each node read in the passes it ran in.
pub struct NodeReads {
    this: Weak<Self>,
    // The node whose work runs: `None` outside it and while it is paused.
    reader: Cell<Option<NodeId>>,
    // The reads of the running pass, with the node that made each.
    seen: RefCell<Vec<(NodeId, ObjectId)>>,
    // The nodes that left or that the pass ran again, and that hold reads of
    // an earlier run.
    ran_again: RefCell<Vec<NodeId>>,
    // The last run of each node that read a state.
    by_node: RefCell<HashMap<NodeId, NodeRun>>,
    by_state: RefCell<HashMap<ObjectId, Readers>>,
    // Storage of a pass's end: the states that the nodes it ran again read
    // before.
    left: RefCell<Vec<ObjectId>>,
    // Storage of a notice: the nodes it reaches.
    reached: RefCell<Vec<NodeId>>,
    // How many nodes hold reads, which a run checks before it looks its
    // node up.
    holders: Cell<usize>,
    read_observer: ReadObserver,
    passes: ReadPasses,
    // Counts the passes, to tell a node that ran in the last one.
    pass: Cell<u32>,
    // Whether the running notice is about states that a pass wrote itself.
    own_writes: Cell<bool>,
    // Whether a pass wrote a state that a node it did not run had read.
    outran: Cell<bool>,
    // Registered when a pass first keeps a read.
    apply: RefCell<Option<ObserverHandle>>,
    on_changed: OnChanged,
}

/// Puts back the reader it replaced when dropped.
pub struct ReaderGuard<'a> {
    reads: &'a NodeReads,
    previous: Option<NodeId>,
}

impl Drop for ReaderGuard<'_> {
    fn drop(&mut self) {
        self.reads.reader.set(self.previous);
    }
}

// While it lives, the notices are about states that a pass wrote itself.
struct OwnWrites<'a>(&'a NodeReads);

impl<'a> OwnWrites<'a> {
    fn of(reads: &'a NodeReads) -> Self {
        reads.own_writes.set(true);
        Self(reads)
    }
}

impl Drop for OwnWrites<'_> {
    fn drop(&mut self) {
        self.0.own_writes.set(false);
    }
}

impl NodeReads {
    /// Reads that call `on_changed` with the nodes whose reads a change of
    /// state reaches.
    pub fn new(on_changed: impl Fn(&[NodeId]) + 'static) -> Rc<Self> {
        Rc::new_cyclic(|this: &Weak<Self>| {
            let observer = Weak::clone(this);
            Self {
                this: Weak::clone(this),
                reader: Cell::new(None),
                seen: RefCell::default(),
                ran_again: RefCell::default(),
                by_node: RefCell::default(),
                by_state: RefCell::default(),
                left: RefCell::default(),
                reached: RefCell::default(),
                holders: Cell::new(0),
                read_observer: Rc::new(move |state: &dyn StateObject| {
                    if let Some(reads) = observer.upgrade() {
                        reads.note(state.object_id());
                    }
                }),
                passes: ReadPasses::default(),
                pass: Cell::new(0),
                own_writes: Cell::new(false),
                outran: Cell::new(false),
                apply: RefCell::new(None),
                on_changed: Box::new(on_changed),
            }
        })
    }

    /// Runs `pass`, keeping each read for the node whose work made it. A
    /// state that the pass writes reaches the other observers and the nodes
    /// that read it in an earlier pass and did not run in this one. A node
    /// that ran in this pass is not handed over: work that writes what it
    /// reads would ask for passes without end.
    pub fn observe<R>(&self, pass: impl FnOnce() -> R) -> R {
        self.pass.set(self.pass.get().wrapping_add(1));
        let result = self.passes.run(&self.read_observer, pass);
        self.keep_seen();
        let _own = OwnWrites::of(self);
        self.passes.tell_writes();
        result
    }

    /// Makes `node` the reader until the guard drops: the reads of its work
    /// replace those of its earlier run.
    #[inline]
    pub fn reading(&self, node: NodeId) -> ReaderGuard<'_> {
        if self.holders.get() != 0 {
            self.note_run(node);
        }
        ReaderGuard {
            reads: self,
            previous: self.reader.replace(Some(node)),
        }
    }

    /// Makes `node` the reader until the guard drops, as [`Self::reading`]
    /// does. The reads add to those of its earlier run, for a run that leaves
    /// out a part of the node's work.
    #[inline]
    pub fn reading_more(&self, node: NodeId) -> ReaderGuard<'_> {
        ReaderGuard {
            reads: self,
            previous: self.reader.replace(Some(node)),
        }
    }

    /// Drops the reads of `node` at the end of the running pass, or of the
    /// next one outside a pass, as when it leaves or runs work that cannot
    /// read snapshot state.
    #[inline]
    pub fn forget(&self, node: NodeId) {
        if self.holders.get() != 0 {
            self.note_run(node);
        }
    }

    /// Keeps no reads until the guard drops, as while a node's work composes
    /// content of its own.
    #[inline]
    pub fn paused(&self) -> ReaderGuard<'_> {
        ReaderGuard {
            reads: self,
            previous: self.reader.replace(None),
        }
    }

    /// How many reads the running pass has kept, to tell whether some work
    /// read a state.
    #[inline]
    pub fn seen(&self) -> usize {
        self.seen.borrow().len()
    }

    // Out of line: few passes run a node that holds reads.
    #[inline(never)]
    fn note_run(&self, node: NodeId) {
        if self.by_node.borrow().contains_key(&node) {
            self.ran_again.borrow_mut().push(node);
        }
    }

    fn note(&self, state: ObjectId) {
        if let Some(node) = self.reader.get() {
            self.seen.borrow_mut().push((node, state));
        }
    }

    // Replaces the reads of the nodes the pass ran again with those it saw.
    fn keep_seen(&self) {
        let again = !self.ran_again.borrow().is_empty();
        if again {
            self.empty_runs();
        }
        if !self.seen.borrow().is_empty() {
            self.index_seen();
        }
        if again {
            self.drop_emptied();
        }
    }

    // Takes the reads out of the runs that the pass replaces, with one walk
    // over the readers of each state. The runs and the lists of readers stay:
    // most work reads the same states again.
    #[inline(never)]
    fn empty_runs(&self) {
        let mut by_node = self.by_node.borrow_mut();
        let mut left = self.left.borrow_mut();
        let ran_again = self.ran_again.borrow();
        for node in ran_again.iter() {
            if let Some(run) = by_node.get_mut(node) {
                left.extend(run.states.drain(..));
            }
        }
        let mut by_state = self.by_state.borrow_mut();
        left.retain(|state| {
            let Some(readers) = by_state.get_mut(state) else {
                return false;
            };
            if std::mem::replace(&mut readers.swept, true) {
                return false;
            }
            // Finding a few nodes costs less than a lookup for each reader.
            if ran_again.len() <= 4 {
                for gone in ran_again.iter() {
                    if let Some(at) = readers.nodes.iter().position(|node| node == gone) {
                        readers.nodes.swap_remove(at);
                    }
                }
            } else {
                readers
                    .nodes
                    .retain(|node| by_node.get(node).is_some_and(|run| !run.states.is_empty()));
            }
            true
        });
    }

    // Drops the runs that read no state this time and the states that no node
    // reads any more.
    fn drop_emptied(&self) {
        let mut by_node = self.by_node.borrow_mut();
        for node in self.ran_again.borrow_mut().drain(..) {
            if by_node.get(&node).is_some_and(|run| run.states.is_empty()) {
                by_node.remove(&node);
                self.holders.set(self.holders.get() - 1);
            }
        }
        let mut by_state = self.by_state.borrow_mut();
        for state in self.left.borrow_mut().drain(..) {
            let Some(readers) = by_state.get_mut(&state) else {
                continue;
            };
            readers.swept = false;
            if readers.nodes.is_empty() {
                by_state.remove(&state);
            }
        }
    }

    // Out of line: few nodes read a state while they are measured or drawn,
    // and every pass ends with the check before this.
    #[inline(never)]
    fn index_seen(&self) {
        let mut seen = self.seen.borrow_mut();
        // A node that reads one state again and again notes it once.
        seen.dedup();
        {
            let pass = self.pass.get();
            let mut by_node = self.by_node.borrow_mut();
            let mut by_state = self.by_state.borrow_mut();
            for &(node, state) in seen.iter() {
                let run = by_node.entry(node).or_insert_with(|| {
                    self.holders.set(self.holders.get() + 1);
                    NodeRun {
                        pass,
                        states: SmallVec::new(),
                    }
                });
                run.pass = pass;
                if !run.states.contains(&state) {
                    run.states.push(state);
                    by_state.entry(state).or_default().nodes.push(node);
                }
            }
        }
        seen.clear();
        drop(seen);
        self.watch_changes();
    }

    fn watch_changes(&self) {
        if self.apply.borrow().is_some() {
            return;
        }
        let this = Weak::clone(&self.this);
        let handle = register_apply_observer(Rc::new(move |modified, _| {
            if let Some(reads) = this.upgrade() {
                reads.changed(modified);
            }
        }));
        *self.apply.borrow_mut() = Some(handle);
    }

    fn changed(&self, modified: &[Rc<dyn StateObject>]) {
        let own = self.own_writes.get();
        let mut reached = self.reached.take();
        {
            let by_state = self.by_state.borrow();
            let by_node = self.by_node.borrow();
            let pass = self.pass.get();
            for state in modified {
                let Some(readers) = by_state.get(&state.object_id()) else {
                    continue;
                };
                for node in &readers.nodes {
                    if !own || by_node.get(node).is_some_and(|run| run.pass != pass) {
                        reached.push(*node);
                    }
                }
            }
        }
        if !reached.is_empty() {
            if own {
                self.outran.set(true);
            }
            (self.on_changed)(&reached);
            reached.clear();
        }
        *self.reached.borrow_mut() = reached;
    }

    /// Whether a pass since the last call wrote a state that a node it did
    /// not run had read. The owner took that node: another pass runs it.
    #[inline]
    pub fn take_outran(&self) -> bool {
        self.outran.get() && self.outran.replace(false)
    }
}

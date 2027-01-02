//! A layout pass that starts from the nodes the dirty bubbles started from,
//! as Compose's relayout nodes do, instead of walking down to them through
//! every unchanged ancestor.
//!
//! Each such node measures again at the constraints its parent last gave it.
//! When it then reads the same for its parent, or the parent's measurement
//! ignores what changed, the walk up stops there and the node stays where
//! the parent placed it. Otherwise the parent measures again at its own last
//! constraints, and the walk goes on from it.
//!
//! A subcompose node keeps no record of what its policy gave each child or
//! read of it, so the walk up treats it as the walk down does. A child that
//! did not change itself measures again at the constraints its own cache
//! holds, and the subcompose node keeps its measurement when the child reads
//! the same for it; for a child that changed itself, the walk starts at the
//! subcompose node, whose policy measures the child again. A child the walk
//! measured stays marked for the policy, which may keep measurements of its
//! own, as a lazy list keeps its items'. A slot host lays out nothing
//! itself: the walk passes over it, and a dirty one starts the walk at its
//! subcompose node.
//!
//! The pass runs only when every node from a dirty node up to the root is a
//! layout node, a subcompose node or a slot host, none of them the root of
//! another window, and no ancestor needs measure itself. It clears the
//! marks the bubbles left on those ancestors as it checks them, and keeps
//! what it cleared; a node a subcompose node lays out keeps its marks for
//! the policy. When it cannot go on, it puts the marks back and the pass
//! walks down from the root, which they lead to everything left undone: a
//! parent the walk up was about to measure again is marked as needing
//! measure first.

use std::rc::Rc;

use cranpose_core::{MemoryApplier, Node, NodeError, NodeId};
use cranpose_ui_layout::Constraints;
use smallvec::SmallVec;

use super::{
    CacheQuery, LayoutBuilderState, MeasuredNode,
    for_parent::{ForParent, FromChildren, KeptFor},
    live_layout_node::{LiveLayoutNode, live_layout_node, live_layout_node_cold},
};
use crate::widgets::nodes::{LayoutDirt, LayoutNode, NodeCache, WatchedHold};

// The marks the pass cleared, with the node each was on.
type Cleared = Vec<(NodeId, LayoutDirt)>;

// A dirty node the pass measures, with its parent and the constraints the
// parent last gave it.
#[derive(Clone, Copy)]
struct Start {
    node: NodeId,
    parent: NodeId,
    constraints: Constraints,
    // The node's own layout changed, not only a node below it: it may give
    // new parent data.
    changed_itself: bool,
    // The dirty node the walk starts for: `node`, or a node below it that
    // `node`'s subcompose policy measures again.
    dirty: NodeId,
}

// What the plan reads of a dirty node: the node itself, or the subcompose
// node a dirty slot host stands for.
struct DirtyNode {
    node: NodeId,
    dirt: LayoutDirt,
    window_root: bool,
    parent: Option<NodeId>,
    // The constraints the node's own cache holds, for a subcompose parent.
    own_constraints: Option<Constraints>,
    // The layout parent that last bound this node, and the constraints it gave.
    holder: Option<NodeId>,
    given_constraints: Option<Constraints>,
}

// The plan's walk from a dirty node up to the root. A subcompose node
// keeps no record of what it gave a child or read of it, so for a child
// that changed itself, or holds no constraints, the walk starts at the
// subcompose node, whose policy measures the child again.
struct PlanWalk {
    dirty: NodeId,
    // The node the walk up measures first.
    start: NodeId,
    changed_itself: bool,
    // The constraints `start`'s own cache holds, for a subcompose parent.
    own: Option<Constraints>,
    start_holder: Option<NodeId>,
    start_given_constraints: Option<Constraints>,
    // The node that lays out `start`, once the walk passed it.
    first_parent: Option<NodeId>,
    // The constraints `first_parent` gave `start`.
    constraints: Option<Constraints>,
    // The last node the walk passed.
    child: NodeId,
}

impl PlanWalk {
    fn new(dirty: &DirtyNode) -> Self {
        Self {
            dirty: dirty.node,
            start: dirty.node,
            changed_itself: dirty.dirt.measure || dirty.dirt.layout,
            own: dirty.own_constraints,
            start_holder: dirty.holder,
            start_given_constraints: dirty.given_constraints,
            first_parent: None,
            constraints: None,
            child: dirty.node,
        }
    }

    // What the walk finds at `ancestor`, the node `id` names; the marks it
    // clears go into `cleared`.
    fn visit(&mut self, id: NodeId, ancestor: &LiveLayoutNode<'_>, cleared: &mut Cleared) -> Step {
        if ancestor.is_virtual() {
            return Step::SlotHost(ancestor.parent());
        }
        if ancestor.is_window_root() || needs_layout_itself(ancestor.cache()) {
            return Step::WalkDown;
        }
        if self.child == self.start {
            self.constraints = match ancestor {
                LiveLayoutNode::Layout(_) => (self.start_holder == Some(id))
                    .then_some(self.start_given_constraints)
                    .flatten(),
                LiveLayoutNode::Subcompose(_) => match self.own.filter(|_| !self.changed_itself) {
                    Some(constraints) => Some(constraints),
                    None => {
                        let ancestor_parts = ancestor.parts();
                        return Step::StartHere {
                            parent: ancestor.parent(),
                            own: own_constraints(ancestor_parts.cache()),
                            holder: ancestor_parts.record().holder_for(id),
                            given_constraints: ancestor_parts.recorded_measured_constraints(),
                        };
                    }
                },
            };
        }
        cleared.push((id, ancestor.cache().take_layout_dirt()));
        Step::Up(ancestor.parent())
    }

    fn passed(&mut self, id: NodeId) {
        self.first_parent.get_or_insert(id);
        self.child = id;
    }

    // Starts the walk up at the subcompose node `id`, whose own cache holds
    // `own`.
    fn start_at(
        &mut self,
        id: NodeId,
        own: Option<Constraints>,
        holder: Option<NodeId>,
        given_constraints: Option<Constraints>,
    ) {
        self.start = id;
        self.changed_itself = false;
        self.own = own;
        self.start_holder = holder;
        self.start_given_constraints = given_constraints;
        self.first_parent = None;
        self.child = id;
    }

    fn into_plan(self) -> Plan {
        match (self.first_parent, self.constraints) {
            (Some(parent), Some(constraints)) => Plan::Start(Start {
                node: self.start,
                parent,
                constraints,
                changed_itself: self.changed_itself,
                dirty: self.dirty,
            }),
            _ => Plan::WalkDown,
        }
    }
}

// What the plan finds at an ancestor of a dirty node.
enum Step {
    // A layout or subcompose node it cleared, with its parent.
    Up(Option<NodeId>),
    // A slot host, with the subcompose node it belongs to.
    SlotHost(Option<NodeId>),
    // A subcompose node whose policy has to measure the walk's start again,
    // with its parent and the constraints its own cache holds.
    StartHere {
        parent: Option<NodeId>,
        own: Option<Constraints>,
        holder: Option<NodeId>,
        given_constraints: Option<Constraints>,
    },
    WalkDown,
}

// Whether a dirty node can measure from where it is.
enum Plan {
    // The node needs nothing: a pass measured it already.
    Clean,
    Start(Start),
    // The pass has to walk down from the root.
    WalkDown,
}

// Where the walk up from one dirty node ended.
enum Climb {
    // At a parent that lays out as before; `measured_ancestor` when the
    // walk measured an ancestor again on its way there.
    Stopped { measured_ancestor: bool },
    // At the root, which measured again.
    Root(MeasuredNode),
    // At a node the walk up cannot measure: the pass walks down.
    WalkDown,
}

// What `parent_take` asks the walk up to do next.
enum ParentTake {
    // The parent keeps its measurement and no ancestor read its intrinsics.
    Stopped,
    // The parent keeps its measurement, yet an ancestor read its intrinsics:
    // climb from its parent to find any ancestor that read them directly.
    IntrinsicsChanged(Option<NodeId>),
    // The parent has to measure again, with its own parent.
    Remeasure(Option<NodeId>),
}

// What `climb_intrinsics` finds above a kept node whose intrinsics were read.
enum IntrinsicClimb {
    Stopped,
    Remeasure(NodeId, Option<NodeId>),
    WalkDown,
}

impl LayoutBuilderState {
    // Measures `root` for a pass: from the dirty nodes up when it can,
    // otherwise down from the root.
    pub(super) fn measure_root(
        self: &Rc<Self>,
        root: NodeId,
        constraints: Constraints,
    ) -> Result<MeasuredNode, NodeError> {
        // Each measure's state reads are kept for its node.
        let measured = self.context.measure_reads.observe(|| {
            match self.measure_dirty_nodes_first(root, constraints)? {
                Some(measured) => Ok(measured),
                None => self.measure_node(root, constraints, CacheQuery::Ask),
            }
        });
        self.leave_moves();
        measured
    }

    // Takes the nodes the dirty bubbles started from and measures from
    // them up: see [`Self::measure_from_dirty_nodes`]. Every pass takes
    // them, so a pass that walks down from the root leaves none behind.
    fn measure_dirty_nodes_first(
        self: &Rc<Self>,
        root: NodeId,
        constraints: Constraints,
    ) -> Result<Option<MeasuredNode>, NodeError> {
        let mut dirty = std::mem::take(&mut self.frame_arena.borrow_mut().dirty_roots);
        let complete = match self.applier.try_borrow() {
            Ok(mut applier) => applier.take_layout_dirt_roots(&mut dirty),
            Err(_) => false,
        };
        let measured = if complete {
            self.measure_from_dirty_nodes(root, constraints, &dirty)
        } else {
            Ok(None)
        };
        dirty.clear();
        self.frame_arena.borrow_mut().dirty_roots = dirty;
        measured
    }

    // The root's measurement after measuring again the nodes `dirty` names
    // and the ancestors their changes reach. `None` when the pass has to
    // walk down from the root.
    fn measure_from_dirty_nodes(
        self: &Rc<Self>,
        root: NodeId,
        constraints: Constraints,
        dirty: &[NodeId],
    ) -> Result<Option<MeasuredNode>, NodeError> {
        if dirty.is_empty() {
            return Ok(None);
        }
        let Some(root_measured) = self.held_root_measurement(root, constraints) else {
            return Ok(None);
        };
        let mut cleared = std::mem::take(&mut self.frame_arena.borrow_mut().cleared_marks);
        cleared.clear();
        let measured = self.measure_from_dirty_nodes_clearing(
            root,
            constraints,
            dirty,
            root_measured,
            &mut cleared,
        );
        self.frame_arena.borrow_mut().cleared_marks = cleared;
        measured
    }

    // [`Self::measure_from_dirty_nodes`] with `cleared` to keep the marks
    // it clears in.
    fn measure_from_dirty_nodes_clearing(
        self: &Rc<Self>,
        root: NodeId,
        constraints: Constraints,
        dirty: &[NodeId],
        mut root_measured: MeasuredNode,
        cleared: &mut Cleared,
    ) -> Result<Option<MeasuredNode>, NodeError> {
        let mut starts: SmallVec<[Start; 4]> = SmallVec::new();
        for &node in dirty {
            match self.plan(node, root, cleared) {
                Plan::Clean => {}
                Plan::Start(start) => starts.push(start),
                Plan::WalkDown => {
                    self.restore_marks(cleared);
                    return Ok(None);
                }
            }
        }
        if starts.is_empty() {
            return Ok(None);
        }
        // A dirty node measures already only when a walk up from another one
        // measured an ancestor of it again.
        let mut measured_ancestors = false;
        for start in &starts {
            match self.measure_up(start, root, constraints, measured_ancestors)? {
                Climb::Stopped { measured_ancestor } => measured_ancestors |= measured_ancestor,
                Climb::Root(measured) => {
                    root_measured = measured;
                    measured_ancestors = true;
                }
                Climb::WalkDown => {
                    self.restore_marks(cleared);
                    return Ok(None);
                }
            }
        }
        // A subcompose node that composed while it measured may have marked
        // ancestors the walks up did not measure again. The walk down clears
        // a node's marks once it measured the node, and so does this pass.
        if self
            .applier
            .try_borrow()
            .is_ok_and(|applier| applier.has_layout_dirt_roots())
        {
            self.clear_marks(cleared);
        }
        Ok(Some(root_measured))
    }

    // The root's measurement, while the root is a clean layout node that
    // measured at `constraints`.
    fn held_root_measurement(
        &self,
        root: NodeId,
        constraints: Constraints,
    ) -> Option<MeasuredNode> {
        let applier = self.applier.try_borrow().ok()?;
        let node = applier.typed_ref::<LayoutNode>(root)?;
        if needs_layout_itself(node.cache())
            || Node::is_virtual(node)
            || node.cache().epoch() < self.cache_floor
        {
            return None;
        }
        // The dirty nodes measure at the constraints that the root's own gave
        // them, so its hold cannot answer for others.
        let parts = node.layout_parts();
        if parts.cache().measured_constraints() != Some(constraints) {
            return None;
        }
        parts.held_measurement()
    }

    // Checks that every node from `node` up to `root` is a layout node or
    // a subcompose node, passing over slot hosts, reads the constraints the
    // node's parent last gave it, and clears the marks the bubbles left on
    // its ancestors into `cleared`.
    fn plan(&self, node: NodeId, root: NodeId, cleared: &mut Cleared) -> Plan {
        let Ok(applier) = self.applier.try_borrow() else {
            return Plan::WalkDown;
        };
        let dirty = match read_dirty_node(&applier, node) {
            Some(dirty) if !dirty.dirt.any() => return Plan::Clean,
            Some(dirty) if !dirty.window_root && dirty.node != root => dirty,
            _ => return Plan::WalkDown,
        };
        let moves = self.content_moves();
        let mut walk = PlanWalk::new(&dirty);
        let mut next = dirty.parent;
        while let Some(id) = next {
            // The modifiers of a node whose content moves run in a walk down.
            if moves && self.places_content_again(id) {
                return Plan::WalkDown;
            }
            let step =
                live_layout_node(&applier, id).map(|ancestor| walk.visit(id, &ancestor, cleared));
            next = match step {
                Some(Step::Up(parent)) => {
                    walk.passed(id);
                    if id == root {
                        return walk.into_plan();
                    }
                    parent
                }
                Some(Step::StartHere {
                    parent,
                    own,
                    holder,
                    given_constraints,
                }) if id != root => {
                    walk.start_at(id, own, holder, given_constraints);
                    parent
                }
                Some(Step::SlotHost(parent)) => {
                    // The node below the slot host keeps its marks for the
                    // subcompose node's policy.
                    if walk.child != walk.start
                        && let Some(&(content, dirt)) = cleared.last()
                    {
                        let Some(content) = live_layout_node(&applier, content) else {
                            return Plan::WalkDown;
                        };
                        content.cache().restore_dirt(dirt);
                        cleared.pop();
                    }
                    parent
                }
                _ => return Plan::WalkDown,
            };
        }
        Plan::WalkDown
    }

    // Clears the marks of the nodes `cleared` names.
    fn clear_marks(&self, cleared: &Cleared) {
        let Ok(applier) = self.applier.try_borrow() else {
            return;
        };
        for &(id, _) in cleared {
            if let Some(node) = live_layout_node_cold(&applier, id) {
                node.cache().clear_layout_dirt();
            }
        }
    }

    // Puts back the marks `cleared` holds, the latest first, so a node it
    // names twice gets the marks it had before the first.
    fn restore_marks(&self, cleared: &Cleared) {
        let Ok(applier) = self.applier.try_borrow() else {
            return;
        };
        for &(id, dirt) in cleared.iter().rev() {
            if let Some(node) = live_layout_node_cold(&applier, id) {
                node.cache().restore_dirt(dirt);
            }
        }
    }

    // Measures the node `start` names again, if it still needs it, and
    // walks up as far as its change reaches; the root measures with
    // `root_constraints`. Only when `measured_ancestors` can a walk up from
    // another dirty node have measured this one already.
    fn measure_up(
        self: &Rc<Self>,
        start: &Start,
        root: NodeId,
        root_constraints: Constraints,
        measured_ancestors: bool,
    ) -> Result<Climb, NodeError> {
        if measured_ancestors
            && !self
                .read_node(start.dirty, |node| node.cache().dirt().any())
                .unwrap_or(false)
        {
            return Ok(Climb::Stopped {
                measured_ancestor: false,
            });
        }
        let mut child = start.node;
        let mut parent = start.parent;
        let mut previous = self.read_for_parent(child, parent);
        let mut measured = self.measure_node(child, start.constraints, CacheQuery::Ask)?;
        let mut changed_itself = start.changed_itself;
        loop {
            let (target, target_parent) =
                match self.parent_take(child, parent, previous, &measured, changed_itself)? {
                    ParentTake::Stopped => {
                        return Ok(Climb::Stopped {
                            measured_ancestor: child != start.dirty,
                        });
                    }
                    ParentTake::Remeasure(grandparent) => (parent, grandparent),
                    ParentTake::IntrinsicsChanged(grandparent) => {
                        match self.climb_intrinsics(parent, grandparent)? {
                            IntrinsicClimb::Stopped => {
                                return Ok(Climb::Stopped {
                                    measured_ancestor: child != start.dirty,
                                });
                            }
                            IntrinsicClimb::Remeasure(target, target_parent) => {
                                (target, target_parent)
                            }
                            IntrinsicClimb::WalkDown => return Ok(Climb::WalkDown),
                        }
                    }
                };
            if target == root {
                return Ok(Climb::Root(self.measure_node(
                    root,
                    root_constraints,
                    CacheQuery::Ask,
                )?));
            }
            let Some((above, constraints)) =
                target_parent.and_then(|above| self.layout_parent_constraints(above, target))
            else {
                return Ok(Climb::WalkDown);
            };
            previous = self.read_for_parent(target, above);
            measured = self.measure_node(target, constraints, CacheQuery::Ask)?;
            child = target;
            parent = above;
            changed_itself = false;
        }
    }

    // Climbs past ancestors whose own measurement stayed, dropping their
    // cached intrinsics until reaching one that directly read its child's
    // intrinsics (or a subcompose node, which does not track per-child reads)
    // and therefore has to measure again.
    #[cold]
    #[inline(never)]
    fn climb_intrinsics(
        &self,
        node: NodeId,
        mut above: Option<NodeId>,
    ) -> Result<IntrinsicClimb, NodeError> {
        let applier = self
            .applier
            .try_borrow()
            .map_err(|_| NodeError::MissingContext {
                id: node,
                reason: "layout applier borrowed",
            })?;
        let mut child_record = live_layout_node(&applier, node).map(|live| {
            let record = live.parts().record();
            (record.holder_for(node), record.read_intrinsics())
        });
        while let Some(ancestor_id) = above {
            let Some(ancestor) = live_layout_node(&applier, ancestor_id) else {
                return Ok(IntrinsicClimb::WalkDown);
            };
            if ancestor.is_virtual() {
                above = ancestor.parent();
                continue;
            }
            match &ancestor {
                LiveLayoutNode::Layout(layout) => {
                    let read_intrinsics = child_record
                        .is_none_or(|(holder, read)| holder != Some(ancestor_id) || read);
                    if read_intrinsics {
                        layout.cache().mark_needs_measure();
                        return Ok(IntrinsicClimb::Remeasure(ancestor_id, ancestor.parent()));
                    }
                    if !layout.cache().has_intrinsics() {
                        return Ok(IntrinsicClimb::Stopped);
                    }
                    layout.cache().forget_intrinsics();
                    let record = layout.layout_parts().record();
                    child_record = Some((record.holder_for(ancestor_id), record.read_intrinsics()));
                    above = ancestor.parent();
                }
                LiveLayoutNode::Subcompose(subcompose) => {
                    subcompose.cache().mark_needs_measure();
                    return Ok(IntrinsicClimb::Remeasure(ancestor_id, ancestor.parent()));
                }
            }
        }
        Ok(IntrinsicClimb::Stopped)
    }

    fn read_for_parent(&self, child: NodeId, parent: NodeId) -> Option<ForParent> {
        let applier = self.applier.try_borrow().ok()?;
        let hold_use = live_layout_node(&applier, parent)?.cache().hold_use();
        ForParent::watch(live_layout_node(&applier, child)?.parts(), hold_use)
    }

    fn read_node<R>(&self, node: NodeId, read: impl FnOnce(LiveLayoutNode<'_>) -> R) -> Option<R> {
        let applier = self.applier.try_borrow().ok()?;
        live_layout_node(&applier, node).map(read)
    }

    // The node that lays out `child`: its parent `parent` or, when that is
    // a slot host, the subcompose node above it; and the constraints it
    // last gave `child`. A subcompose node keeps no record of them, and
    // `child`'s own cache holds them.
    fn layout_parent_constraints(
        &self,
        parent: NodeId,
        child: NodeId,
    ) -> Option<(NodeId, Constraints)> {
        let applier = self.applier.try_borrow().ok()?;
        let recorded = match live_layout_node(&applier, parent)? {
            LiveLayoutNode::Layout(node) if !Node::is_virtual(node) => {
                let child_node = live_layout_node(&applier, child)?;
                let child_parts = child_node.parts();
                Ok(child_parts
                    .record()
                    .is_held_by(parent, child)
                    .then(|| child_parts.recorded_measured_constraints())
                    .flatten())
            }
            LiveLayoutNode::Layout(host) => Err(Node::parent(host)),
            LiveLayoutNode::Subcompose(_) => Err(Some(parent)),
        };
        match recorded {
            Ok(constraints) => Some((parent, constraints?)),
            Err(layout_parent) => {
                let constraints = own_constraints(live_layout_node(&applier, child)?.cache());
                Some((layout_parent?, constraints?))
            }
        }
    }

    // Whether `parent` lays out as before now that `child` measured
    // `measured`, and the parent's own parent. The child stays where the
    // parent placed it; a parent that has to measure again places it
    // anew, and is marked as needing measure. A child that `changed_itself`
    // may give new parent data; a subcompose parent never sees one, as the
    // walk starts at it instead. A child of a subcompose parent stays
    // marked for its policy, which did not see it measure again.
    fn parent_take(
        &self,
        child: NodeId,
        parent: NodeId,
        previous: Option<ForParent>,
        measured: &MeasuredNode,
        changed_itself: bool,
    ) -> Result<ParentTake, NodeError> {
        let applier = self
            .applier
            .try_borrow()
            .map_err(|_| NodeError::MissingContext {
                id: parent,
                reason: "layout applier borrowed",
            })?;
        let (parent_data, in_parent, hold, child_record) = live_layout_node(&applier, child)
            .map_or_default(|child_node| {
                let child_parts = child_node.parts();
                let record = child_parts.record();
                (
                    (changed_itself && record.parent_data_dirty())
                        .then(|| child_node.parent_data()),
                    record.has_in_parent(),
                    child_parts.cache().watched_hold(),
                    Some((
                        record.holder_for(child),
                        record.read_intrinsics(),
                        record.parent_data_record(),
                    )),
                )
            });
        let now = (measured, hold);
        let taken = live_layout_node(&applier, parent).map(|node| {
            let kept_for = match &node {
                LiveLayoutNode::Layout(node) => Self::kept_for(
                    node,
                    parent,
                    child_record,
                    in_parent,
                    previous,
                    now,
                    parent_data.as_ref(),
                ),
                LiveLayoutNode::Subcompose(node) => {
                    // The record of a child the last measure did not place
                    // is from an earlier measure.
                    let placed = in_parent
                        && node.with_active_children(|children| children.contains(&child));
                    keeps_measurement(node.cache(), previous.filter(|_| placed), now)
                }
            };
            let take = match kept_for {
                KeptFor::Nothing => {
                    node.cache().mark_needs_measure();
                    ParentTake::Remeasure(node.parent())
                }
                KeptFor::Own | KeptFor::Held => {
                    if kept_for == KeptFor::Own {
                        forget_held_constraints(&applier, &node);
                    }
                    if node.cache().has_intrinsics() {
                        node.cache().forget_intrinsics();
                        ParentTake::IntrinsicsChanged(node.parent())
                    } else {
                        ParentTake::Stopped
                    }
                }
            };
            let subcompose = matches!(node, LiveLayoutNode::Subcompose(_));
            (take, subcompose)
        });
        drop(applier);
        let Some((take, subcompose)) = taken else {
            return Ok(ParentTake::Remeasure(None));
        };
        if subcompose {
            self.mark_measured_without_policy(child);
        }
        Ok(take)
    }

    // What stays of `parent`'s measurement with `child` reading `now` and,
    // when it changed, `parent_data`: nothing for a parent that read the
    // child's intrinsic sizes and for one whose policy reads the changed
    // parent data.
    fn kept_for(
        parent: &LayoutNode,
        parent_id: NodeId,
        child_record: Option<(
            Option<NodeId>,
            bool,
            super::layout_runtime_state::ParentDataRecord,
        )>,
        placed: bool,
        previous: Option<ForParent>,
        now: (&MeasuredNode, WatchedHold),
        parent_data: Option<&crate::modifier::SharedParentData>,
    ) -> KeptFor {
        let Some((holder, read_intrinsics, record_data)) = child_record else {
            return KeptFor::Nothing;
        };
        if holder != Some(parent_id) || read_intrinsics {
            return KeptFor::Nothing;
        }
        if let Some(data) = parent_data
            && record_data.reads_parent_data_change(parent.layout_runtime_state(), data)
        {
            return KeptFor::Nothing;
        }
        keeps_measurement(parent.cache(), previous.filter(|_| placed), now)
    }
}

// Reads the node `node` names, or the subcompose node above it when it is
// a slot host, which lays out nothing itself.
fn read_dirty_node(applier: &MemoryApplier, mut node: NodeId) -> Option<DirtyNode> {
    loop {
        let live = live_layout_node(applier, node)?;
        if live.is_virtual() {
            node = live.parent()?;
            continue;
        }
        let parts = live.parts();
        let cache = parts.cache();
        return Some(DirtyNode {
            node,
            dirt: cache.dirt(),
            window_root: live.is_window_root(),
            parent: live.parent(),
            own_constraints: own_constraints(cache),
            holder: parts.record().holder_for(node),
            given_constraints: parts.recorded_measured_constraints(),
        });
    }
}

// The constraints a node's cache holds, while no parent read its intrinsic
// sizes: what a subcompose node gave it.
fn own_constraints(cache: &NodeCache) -> Option<Constraints> {
    (!cache.has_intrinsics())
        .then(|| cache.measured_constraints())
        .flatten()
}

// What stays of the measurement in `cache` now that a child, of which its
// node's last measure kept `previous`, measured `measured`, and of `hold`, what
// became of the constraints for which the child held.
fn keeps_measurement(
    cache: &NodeCache,
    previous: Option<ForParent>,
    (measured, hold): (&MeasuredNode, WatchedHold),
) -> KeptFor {
    previous
        .filter(|_| cache.has_measurement())
        .map_or(KeptFor::Nothing, |previous| {
            previous.keeps(measured, hold, FromChildren::of(cache))
        })
}

// Keeps the measurement of `node` for its own constraints alone, and those of
// the nodes above it, whose holds come from the holds below them. A node that
// holds for no others gave its parent none, and one that holds alone gives its
// parent the same hold as before.
fn forget_held_constraints(applier: &MemoryApplier, node: &LiveLayoutNode<'_>) {
    let mut held = node.parts().forget_held_constraints();
    let mut above = node.parent();
    while held
        && let Some(node) = above.and_then(|id| live_layout_node(applier, id))
        && !node.cache().holds_alone()
    {
        held = node.parts().forget_held_constraints();
        above = node.parent();
    }
}

fn needs_layout_itself(cache: &NodeCache) -> bool {
    let dirt = cache.dirt();
    dirt.measure || dirt.layout
}

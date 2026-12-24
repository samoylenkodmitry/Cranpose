use std::{any::TypeId, num::NonZeroU64};

use smallvec::SmallVec;

use crate::{
    Applier, Node, NodeError, NodeId, NodeMarks, PooledNode, RecycleOrigin, RecyclePool,
    RecyclePools, RecycledNode, RuntimeHandle, bubble_passes,
    collections::map::{HashMap, HashSet},
    layout_dirt_roots,
    node_marks::MarkPlace,
    stable_index,
};

mod applier_impl;
mod debug_stats;
mod dense_slot;
mod lent_node;
mod node_slab;
mod typed_nodes;
mod typed_ops;
pub use debug_stats::MemoryApplierDebugStats;
pub(crate) use dense_slot::{DenseSlot, PooledShell};
pub use lent_node::LentNode;
use lent_node::TypedRestore;
pub(crate) use node_slab::{NodeSlabs, SlabTier};
pub use typed_nodes::TypedNodes;
pub(crate) use typed_ops::{EmittedNode, NodeVirtuality};

/// The stock [`Applier`]: it keeps nodes in memory under ids that stay stable for the life of the
/// node.
#[derive(Default)]
pub struct MemoryApplier {
    pub(crate) state: MemoryApplierState,
}

#[derive(Default)]
pub(crate) struct MemoryApplierState {
    pub(crate) slabs: NodeSlabs,
    pub(crate) live_count: usize,
    pub(crate) stable_index: stable_index::StableIndex,
    pub(crate) high_ids: HashMap<NodeId, HighIdSlot>,
    pub(crate) next_stable_id: NodeId,
    pub(crate) layout_runtime: Option<RuntimeHandle>,
    pub(crate) recycle_pools: RecyclePools,
    pub(crate) structural_change_parents: Vec<NodeId>,
    pub(crate) bubble_passes: bubble_passes::BubblePasses,
    pub(crate) layout_dirt_roots: layout_dirt_roots::LayoutDirtRoots,
    pub(crate) active_dense_loans: u32,
    pub(crate) loan_id: Option<NonZeroU64>,
}

impl Drop for MemoryApplierState {
    #[inline]
    fn drop(&mut self) {
        if self.active_dense_loans > 0
            && let Some(loan_id) = self.loan_id
        {
            let _: u32 = lent_node::take_orphaned_loans(loan_id);
        }
    }
}

impl MemoryApplierState {
    #[inline]
    pub(super) fn ensure_loan_id(&mut self) -> NonZeroU64 {
        if let Some(id) = self.loan_id {
            id
        } else {
            let id = lent_node::alloc_loan_id();
            self.loan_id = Some(id);
            id
        }
    }

    #[cold]
    #[inline(never)]
    pub(super) fn reconcile_orphaned_dense_loans(&mut self) {
        let Some(loan_id) = self.loan_id else {
            return;
        };
        let orphaned = lent_node::take_orphaned_loans(loan_id);
        if orphaned == 0 {
            return;
        }
        self.active_dense_loans = self.active_dense_loans.saturating_sub(orphaned);
        if self.active_dense_loans == 0 {
            self.stable_index.release_all_lent();
        }
    }

    #[inline]
    pub(super) fn alloc_fresh_stable_id(&mut self) -> NodeId {
        applier_impl::alloc_fresh_stable_id_parts(&mut self.next_stable_id, &self.high_ids)
    }

    pub(super) fn alloc_warm_recycled_id(&mut self) -> NodeId {
        let stable_id = self.alloc_fresh_stable_id();
        applier_impl::reserve_retired_generation_parts(
            stable_id,
            &mut self.stable_index,
            &mut self.high_ids,
        );
        stable_id
    }
}

// A node stored under an id too high for the dense table: the node while it
// lives, whether it came from a warm shell, whether a `LentNode` guard holds
// it, and the generation its id has reached, which stays after the node goes.
#[derive(Default)]
pub(crate) struct HighIdSlot {
    node: Option<Box<dyn Node>>,
    origin: RecycleOrigin,
    lent: bool,
    generation: u32,
}

/// Reusable ancestry storage for [`MemoryApplier::scene_nodes_attached_to_into`].
///
/// Attachment results are kept only for one batch, so callers can reuse this
/// value without keeping stale attachment results after graph mutations.
#[derive(Default)]
pub struct SceneNodeAttachmentScratch {
    attached: NodeMarks,
    path: Vec<MarkPlace>,
}

const ATTACHED: u8 = 1;
const DETACHED: u8 = 2;

struct RemovalFrame {
    node_id: NodeId,
    children: SmallVec<[NodeId; 8]>,
    next_child: usize,
}

impl MemoryApplier {
    const EAGER_COMPACT_NODE_LEN: usize = 1_024;
    pub(crate) const HIGH_ID_THRESHOLD: NodeId = NodeId(1_000_000_000);

    /// Creates an applier with no nodes.
    pub fn new() -> Self {
        Self::default()
    }

    /// Resolves a scene-scope candidate the way structural records are
    /// resolved: to its nearest non-virtual ancestor, and only while still
    /// attached to `root`. A node detached after recording must not reach the
    /// scoped scene update — an id the graph cannot resolve forces it to give
    /// up and rebuild the whole scene.
    pub fn scene_node_attached_to(&mut self, node_id: NodeId, root: NodeId) -> Option<NodeId> {
        let (resolved, _) = self.first_non_virtual_ancestor(node_id)?;
        self.is_attached_to(resolved, root).then_some(resolved)
    }

    /// [`Self::scene_node_attached_to`] for each of `nodes`, in order, with
    /// every ancestor looked up at most once: a batch costs the distinct
    /// ancestors of its nodes, not each node's depth.
    pub fn scene_nodes_attached_to(
        &mut self,
        nodes: impl IntoIterator<Item = NodeId>,
        root: NodeId,
    ) -> Vec<Option<NodeId>> {
        let mut result = Vec::new();
        self.scene_nodes_attached_to_into(
            nodes,
            root,
            &mut result,
            &mut SceneNodeAttachmentScratch::default(),
        );
        result
    }

    /// Fills `output` with [`Self::scene_nodes_attached_to`] results, reusing
    /// its storage and the ancestry cache in `scratch` across batches.
    ///
    /// Each distinct ancestor is inspected at most once per call. The cache
    /// is cleared for each call, so graph mutations are observed by the next
    /// batch.
    ///
    /// ```
    /// use cranpose_core::{MemoryApplier, NodeId, SceneNodeAttachmentScratch};
    ///
    /// let mut applier = MemoryApplier::new();
    /// let mut scratch = SceneNodeAttachmentScratch::default();
    /// let mut attached: Vec<Option<NodeId>> = Vec::new();
    /// let root = NodeId::default();
    /// applier.scene_nodes_attached_to_into([], root, &mut attached, &mut scratch);
    /// assert!(attached.is_empty());
    /// ```
    pub fn scene_nodes_attached_to_into(
        &mut self,
        nodes: impl IntoIterator<Item = NodeId>,
        root: NodeId,
        output: &mut Vec<Option<NodeId>>,
        scratch: &mut SceneNodeAttachmentScratch,
    ) {
        let nodes = nodes.into_iter();
        output.clear();
        let (lower_bound, upper_bound) = nodes.size_hint();
        if lower_bound == 0 && upper_bound == Some(0) {
            scratch.path.clear();
            return;
        }
        scratch.attached.reset(self);
        scratch.attached.set(self, root, ATTACHED);
        output.reserve(lower_bound);
        scratch.path.clear();
        for node_id in nodes {
            let Some((resolved, mut current)) = self.first_non_virtual_ancestor(node_id) else {
                output.push(None);
                continue;
            };
            scratch.path.clear();
            let answer = loop {
                match scratch.attached.mark_at(current) {
                    ATTACHED => break true,
                    DETACHED => break false,
                    _ => {}
                }
                scratch.path.push(current);
                match self.parent_at(current) {
                    Some(parent) if scratch.path.len() < 100_000 => {
                        current = MarkPlace::of(self, parent);
                    }
                    _ => break false,
                }
            };
            let mark = if answer { ATTACHED } else { DETACHED };
            for visited in scratch.path.drain(..) {
                *scratch.attached.entry_at(visited) = mark;
            }
            output.push(answer.then_some(resolved));
        }
    }

    /// Drains the parents recorded via [`Applier::record_structural_change`],
    /// keeping only nodes still attached to `root` (a parent that was itself
    /// removed is covered by its own surviving ancestor's record). A virtual
    /// parent — a subcompose slot wrapper the render graph never contains —
    /// is reported as its nearest non-virtual ancestor: that is the node
    /// whose graph child set the change altered, and an id the graph cannot
    /// resolve would force the scoped scene update to give up and rebuild.
    pub fn take_structural_change_parents_attached_to(&mut self, root: NodeId) -> Vec<NodeId> {
        let mut candidates = Vec::new();
        self.take_structural_change_parents_into(&mut candidates);
        let mut seen = HashSet::<NodeId>::default();
        candidates.retain_mut(|parent_id| {
            let Some((resolved, _)) = self.first_non_virtual_ancestor(*parent_id) else {
                return false;
            };
            *parent_id = resolved;
            self.is_attached_to(resolved, root) && seen.insert(resolved)
        });
        candidates
    }

    /// Takes the recorded structural-change candidates into reusable storage.
    /// Candidates are not resolved or attachment-filtered; callers that route
    /// them into scenes should use [`Self::scene_nodes_attached_to_into`].
    ///
    /// ```
    /// use cranpose_core::MemoryApplier;
    ///
    /// let mut applier = MemoryApplier::new();
    /// let mut nodes = Vec::new();
    /// applier.take_structural_change_parents_into(&mut nodes);
    /// assert!(nodes.is_empty());
    /// ```
    pub fn take_structural_change_parents_into(&mut self, output: &mut Vec<NodeId>) {
        output.clear();
        if output.capacity() > 4096
            && self.state.structural_change_parents.len().saturating_mul(8) < output.capacity()
        {
            output.shrink_to(self.state.structural_change_parents.len().max(64));
        }
        std::mem::swap(&mut self.state.structural_change_parents, output);
    }

    // The first of `node_id` and its ancestors that is not virtual, and
    // where it is stored; an id with no node is its own answer.
    fn first_non_virtual_ancestor(&self, node_id: NodeId) -> Option<(NodeId, MarkPlace)> {
        let mut current = node_id;
        for _ in 0..100_000 {
            let (place, is_virtual) = match self.state.stable_index.low_slot_and_virtual(current) {
                Some((slot, index, is_virtual)) => (MarkPlace::Dense { index, slot }, is_virtual),
                None => (
                    MarkPlace::Elsewhere(current),
                    self.state
                        .stable_index
                        .slot_and_virtual(current)
                        .map_or_else(
                            || self.high_id_node(current).is_ok_and(Node::is_virtual),
                            |(_, is_virtual)| is_virtual,
                        ),
                ),
            };
            if !is_virtual {
                return Some((current, place));
            }
            current = self.parent_at(place)?;
        }
        None
    }

    fn is_attached_to(&mut self, node_id: NodeId, root: NodeId) -> bool {
        let mut current = node_id;
        for _ in 0..100_000 {
            if current == root {
                return true;
            }
            match self.get_ref(current) {
                Ok(node) => match node.parent() {
                    Some(parent) => current = parent,
                    None => return false,
                },
                Err(_) => return false,
            }
        }
        false
    }

    /// Lends the node `id` until the returned [`LentNode`] is dropped; `None` when `id` names no
    /// live node.
    #[inline]
    pub fn lend(&mut self, id: NodeId) -> Option<LentNode<'_>> {
        LentNode::take(self, id)
    }

    /// Runs `f` on the node `id` as an `N`. Returns an error if the node does not exist or is not
    /// an `N`.
    pub fn with_node<N: Node + 'static, R>(
        &mut self,
        id: NodeId,
        f: impl FnOnce(&mut N) -> R,
    ) -> Result<R, NodeError> {
        let Some(typed) = self.typed_mut::<N>(id) else {
            return Err(self.typed_lookup_error::<N>(id));
        };
        Ok(f(typed))
    }

    #[cold]
    #[inline(never)]
    fn typed_lookup_error<N: Node + 'static>(&self, id: NodeId) -> NodeError {
        if let Some(slot) = self.state.stable_index.slot(id) {
            if self.state.slabs.node_ref(slot).is_none() {
                return NodeError::Missing { id };
            }
            return NodeError::TypeMismatch {
                id,
                expected: std::any::type_name::<N>(),
            };
        }
        match self.high_id_node(id) {
            Ok(_) => NodeError::TypeMismatch {
                id,
                expected: std::any::type_name::<N>(),
            },
            Err(err) => err,
        }
    }

    /// Returns the number of live nodes.
    pub fn len(&self) -> usize {
        self.state.live_count
    }

    /// Returns the number of slots in the dense node table, both live and free.
    pub fn capacity(&self) -> usize {
        self.state.live_count + self.state.slabs.free_slot_count()
    }

    /// Returns the number of free slots in the dense node table.
    pub fn tombstone_count(&self) -> usize {
        self.state.slabs.free_slot_count()
    }

    /// Returns the number of freed table slots that new nodes can reuse.
    pub fn freelist_len(&self) -> usize {
        self.state.slabs.free_slot_count()
    }

    /// Ends a frame for the recycle pools: each keeps as many removed nodes as its recent frames
    /// asked for, the most of one frame over the last two spans of
    /// [`IDLE_PASSES`](crate::collections::pass_aged::IDLE_PASSES) frames, and lets the oldest of
    /// the rest go. A pool whose frames ask for no node of its type keeps none. The thread's spare
    /// buffers for the records that an entering group parks aside keep a long tail's room only
    /// while consecutive frames park such tails. A shell calls it at the end of each frame.
    pub fn end_recycle_frame(&mut self) {
        let released = {
            let state = &mut self.state;
            state.recycle_pools.end_frame(&mut state.slabs)
        };
        if released {
            self.compact_after_recycle_drop();
        }
        crate::slot::SpareTails::end_frame();
    }

    #[cold]
    #[inline(never)]
    fn compact_after_recycle_drop(&mut self) {
        self.compact();
    }

    /// Lets every pooled recycled node go, and the room the pools took: the tree rests, and its
    /// next nodes come fresh. A shell calls it when it trims at rest.
    pub fn trim_recycled_nodes(&mut self) {
        let state = &mut self.state;
        state.recycle_pools.rest(&mut state.slabs);
        self.compact();
    }

    /// Returns the number of pooled recycled nodes of all types.
    pub fn debug_recycled_node_count(&self) -> usize {
        self.total_recycled_node_count()
    }

    /// Returns the number of pooled recycled nodes of type `N`.
    pub fn debug_recycled_node_count_for<N: Node + 'static>(&self) -> usize {
        let key = TypeId::of::<N>();
        self.state
            .recycle_pools
            .find(&key)
            .map_or(0, RecyclePool::len)
    }

    /// Returns the sizes of the applier's tables, for leak and memory checks.
    pub fn debug_stats(&self) -> MemoryApplierDebugStats {
        MemoryApplierDebugStats::from_applier(self)
    }

    /// Returns `true` if the applier holds no live nodes.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Calls `visit` with every live node, dense and high-id alike.
    pub fn for_each_node_mut(&mut self, mut visit: impl FnMut(&mut dyn Node)) {
        let state = &mut self.state;
        let slabs = &mut state.slabs;
        state.stable_index.for_each_live_slot(|slot, _| {
            if let Some(node) = slabs.node_mut(slot) {
                visit(node);
            }
        });
        for node in self
            .state
            .high_ids
            .values_mut()
            .filter_map(|slot| slot.node.as_mut())
        {
            visit(node.as_mut());
        }
    }

    /// Returns the heap bytes that the live nodes take, including what they own.
    pub fn debug_live_node_heap_bytes(&self) -> usize {
        let mut dense_nodes = 0usize;
        self.state.stable_index.for_each_live_slot(|slot, _| {
            dense_nodes += self.state.slabs.slot_heap_bytes(slot);
        });
        let high_id_nodes = self
            .high_id_nodes()
            .map(|node| size_of_val(node) + node.debug_heap_bytes())
            .sum::<usize>();
        dense_nodes + high_id_nodes
    }

    /// Returns the heap bytes that the pooled recycled nodes take, including what they own.
    pub fn debug_recycled_node_heap_bytes(&self) -> usize {
        self.state
            .recycle_pools
            .values()
            .flat_map(RecyclePool::nodes)
            .map(|pooled| self.state.slabs.pooled_shell_heap_bytes(&pooled.shell))
            .sum::<usize>()
    }

    /// Gives the applier the runtime of its composition, so code that runs during layout with only
    /// the applier in hand can reach the runtime.
    pub fn set_runtime_handle(&mut self, handle: RuntimeHandle) {
        self.state.layout_runtime = Some(handle);
    }

    /// Removes the runtime handle.
    pub fn clear_runtime_handle(&mut self) {
        self.state.layout_runtime = None;
    }

    /// Returns the runtime handle set with `set_runtime_handle`, if any.
    pub fn runtime_handle(&self) -> Option<RuntimeHandle> {
        self.state.layout_runtime.clone()
    }

    fn total_recycled_node_count(&self) -> usize {
        self.state
            .recycle_pools
            .values()
            .map(RecyclePool::len)
            .sum()
    }

    fn total_recycled_node_capacity(&self) -> usize {
        self.state
            .recycle_pools
            .values()
            .map(RecyclePool::capacity)
            .sum()
    }

    fn total_warm_recycled_node_id_count(&self) -> usize {
        self.live_warm_recycled_origin_count()
            + self
                .state
                .recycle_pools
                .values()
                .map(|pool| pool.warm.len() + pool.returning.len())
                .sum::<usize>()
    }

    fn total_warm_recycled_node_id_capacity(&self) -> usize {
        self.live_warm_recycled_origin_capacity()
            + self
                .state
                .recycle_pools
                .values()
                .map(|pool| pool.warm.capacity() + pool.returning.capacity())
                .sum::<usize>()
    }

    // One lookup of the pool: a limit makes the pool, and no limit clears
    // the limit of a pool that exists.
    fn remember_recycle_pool_limit(&mut self, key: TypeId, recycle_pool_limit: Option<usize>) {
        let pools = &mut self.state.recycle_pools;
        if recycle_pool_limit.is_some() {
            pools.pool_mut(key).limit = recycle_pool_limit;
        } else if let Some(pool) = pools.find_mut(&key) {
            pool.limit = None;
        }
    }

    fn warm_recycled_pool_len(&self, key: TypeId) -> usize {
        self.state
            .recycle_pools
            .find(&key)
            .map_or(0, |pool| pool.warm.len())
    }

    fn live_warm_recycled_origin_count(&self) -> usize {
        let mut dense = 0usize;
        self.state.stable_index.for_each_live_slot(|_, origin| {
            if origin == RecycleOrigin::Warm {
                dense += 1;
            }
        });
        dense
            + self
                .state
                .high_ids
                .values()
                .filter(|slot| slot.origin == RecycleOrigin::Warm && slot.node.is_some())
                .count()
    }

    fn high_id_nodes(&self) -> impl Iterator<Item = &dyn Node> {
        self.state
            .high_ids
            .values()
            .filter_map(|slot| slot.node.as_deref())
    }

    fn live_warm_recycled_origin_capacity(&self) -> usize {
        self.state.stable_index.capacity() + self.state.high_ids.capacity()
    }

    fn push_recycled_node(
        &mut self,
        key: TypeId,
        recycle_pool_limit: Option<usize>,
        recycled: RecycledNode,
    ) {
        self.remember_recycle_pool_limit(key, recycle_pool_limit);
        let state = &mut self.state;
        let pool = state.recycle_pools.pool_mut(key);
        pool.remember_prototype(recycled.node.as_ref());
        pool.push(PooledNode::from_recycled(recycled), &mut state.slabs);
    }

    // The shell is made only when the pool keeps it: a pool with no room,
    // as with little memory left, costs a fresh node nothing.
    fn seed_recycled_node_shell_impl(&mut self, key: TypeId, node: &dyn Node) {
        let recycle_pool_limit = node.recycle_pool_limit();
        if self.warm_recycled_pool_len(key) >= RecyclePool::made_ahead_limit(recycle_pool_limit) {
            return;
        }
        let Some(shell) = node.rehouse_for_recycle() else {
            return;
        };

        self.remember_recycle_pool_limit(key, recycle_pool_limit);
        let state = &mut self.state;
        let stable_id = state.alloc_warm_recycled_id();
        let pool = state.recycle_pools.pool_mut(key);
        pool.remember_prototype(shell.as_ref());
        pool.push_warm(
            PooledNode::from_recycled(RecycledNode::from_shell(
                stable_id,
                shell,
                RecycleOrigin::Warm,
            )),
            &mut state.slabs,
        );
    }

    fn prune_stable_generations(&mut self) {
        let retained_len = self.state.stable_index.live() + self.total_recycled_node_count();
        let rebase = if self.state.bubble_passes.is_idle() {
            stable_index::WindowRebase::Allowed
        } else {
            stable_index::WindowRebase::Deferred
        };
        let needs_recenter = rebase == stable_index::WindowRebase::Allowed
            && self.state.stable_index.needs_window_recenter();
        if retained_len == self.state.stable_index.occupied() && !needs_recenter {
            return;
        }

        let recycled: HashSet<NodeId> = self
            .state
            .recycle_pools
            .values()
            .flat_map(RecyclePool::nodes)
            .map(PooledNode::stable_id)
            .collect();
        if self
            .state
            .stable_index
            .retain_retired_with_window(|stable_id| recycled.contains(&stable_id), rebase)
        {
            self.state.bubble_passes.clear_dense();
        }
    }

    /// Returns an indented text outline of the tree below `root` for debugging, or a `(no root)`
    /// line when `root` is `None`.
    pub fn dump_tree(&self, root: Option<NodeId>) -> String {
        let mut output = String::new();
        if let Some(root_id) = root {
            self.dump_node(&mut output, root_id, 0);
        } else {
            output.push_str("(no root)\n");
        }
        output
    }

    fn dump_node(&self, output: &mut String, id: NodeId, depth: usize) {
        let indent = "  ".repeat(depth);
        let Ok(node) = self.get_ref(id) else {
            if let Some(slot) = self.state.stable_index.slot(id) {
                output.push_str(&format!(
                    "{indent}[{id}] (missing physical node {})\n",
                    slot.index()
                ));
            } else {
                output.push_str(&format!("{indent}[{id}] (missing)\n"));
            }
            return;
        };
        let type_name = std::any::type_name_of_val(node);
        output.push_str(&format!("{indent}[{id}] {type_name}\n"));

        let mut children = SmallVec::<[NodeId; 8]>::new();
        node.collect_children_into(&mut children);
        for child_id in children {
            self.dump_node(output, child_id, depth + 1);
        }
    }

    /// Moves into `out` the nodes the layout dirty bubbles started from
    /// since the last call, for a layout pass that starts from them, and
    /// forgets them. `false` when there were more than the applier keeps:
    /// `out` is then empty and the pass walks down from the root.
    pub fn take_layout_dirt_roots(&mut self, out: &mut Vec<NodeId>) -> bool {
        self.state.layout_dirt_roots.take_into(out)
    }

    /// Whether a layout dirty bubble started since the last
    /// [`Self::take_layout_dirt_roots`].
    pub fn has_layout_dirt_roots(&self) -> bool {
        self.state.layout_dirt_roots.any()
    }

    pub(super) fn is_reserved_node_id(&self, id: NodeId) -> bool {
        if id >= Self::HIGH_ID_THRESHOLD {
            return self
                .state
                .high_ids
                .get(&id)
                .is_some_and(|slot| slot.node.is_some() || slot.lent);
        }
        self.state.stable_index.is_reserved(id)
    }

    pub(super) fn can_reuse_preferred_id(&self, id: NodeId) -> bool {
        if id >= Self::HIGH_ID_THRESHOLD {
            return match self.state.high_ids.get(&id) {
                Some(slot) => {
                    slot.node.is_none()
                        && !slot.lent
                        && slot.generation > 0
                        && slot.generation < u32::MAX
                }
                None => id >= self.state.next_stable_id,
            };
        }
        if id >= self.state.next_stable_id {
            return true;
        }
        self.state.stable_index.can_reuse_retired(id)
    }

    fn insert_high_id_node(
        &mut self,
        stable_id: NodeId,
        node: Box<dyn Node>,
        origin: RecycleOrigin,
    ) {
        let slot = self.state.high_ids.entry(stable_id).or_default();
        slot.node = Some(node);
        slot.origin = origin;
    }

    fn insert_available_with_id(&mut self, stable_id: NodeId, node: Box<dyn Node>) {
        if stable_id >= Self::HIGH_ID_THRESHOLD {
            self.insert_high_id_node(stable_id, node, RecycleOrigin::Cold);
            return;
        }

        let virtuality = NodeVirtuality::of(&*node);
        let slot = self.state.slabs.insert_boxed(node);
        self.state.live_count += 1;
        self.state.next_stable_id = self.state.next_stable_id.max(stable_id.next());
        self.state
            .stable_index
            .set_slot(stable_id, slot, RecycleOrigin::Cold, virtuality);
    }

    /// Borrows a live node without requiring exclusive access to the tree.
    /// Returns [`NodeError::Missing`] when `id` does not name a live node.
    #[inline(never)]
    pub fn get_ref(&self, id: NodeId) -> Result<&dyn Node, NodeError> {
        if let Some(slot) = self.state.stable_index.low_slot(id)
            && let Some(index) = slot.primary_index()
        {
            return self.state.slabs.primary_ref().node_ref_result(index, id);
        }
        self.node_ref_slow(id)
    }

    #[cold]
    #[inline(never)]
    fn node_ref_slow(&self, id: NodeId) -> Result<&dyn Node, NodeError> {
        if let Some(slot) = self.state.stable_index.slot(id) {
            return self
                .state
                .slabs
                .node_ref(slot)
                .ok_or(NodeError::Missing { id });
        }
        self.high_id_node(id)
    }

    /// Returns the stable-id generation of the live node `id`, or `None` when `id` does not name
    /// a live node.
    #[inline]
    pub fn live_node_generation(&self, id: NodeId) -> Option<u32> {
        if let Some(generation) = self.state.stable_index.low_live_generation(id) {
            return Some(generation);
        }
        self.live_node_generation_slow(id)
    }

    #[cold]
    #[inline(never)]
    fn live_node_generation_slow(&self, id: NodeId) -> Option<u32> {
        if let Some((_, generation)) = self.state.stable_index.slot_and_generation(id) {
            return Some(generation);
        }
        self.high_id_node_with_generation(id)
            .ok()
            .map(|(_, generation)| generation)
    }

    /// Borrows a live node together with its stable-id generation without requiring exclusive
    /// access to the tree. Returns [`NodeError::Missing`] when `id` does not name a live node.
    pub fn node_ref_with_generation(&self, id: NodeId) -> Result<(&dyn Node, u32), NodeError> {
        if let Some((slot, generation)) = self.state.stable_index.low_slot_and_generation(id)
            && let Some(index) = slot.primary_index()
        {
            return self
                .state
                .slabs
                .primary_ref()
                .node_ref_with_generation(index, id, generation);
        }
        self.node_ref_with_generation_slow(id)
    }

    #[cold]
    #[inline(never)]
    fn node_ref_with_generation_slow(&self, id: NodeId) -> Result<(&dyn Node, u32), NodeError> {
        if let Some((slot, generation)) = self.state.stable_index.slot_and_generation(id) {
            return self
                .state
                .slabs
                .node_ref(slot)
                .map(|node| (node, generation))
                .ok_or(NodeError::Missing { id });
        }
        self.high_id_node_with_generation(id)
    }

    // The parent of the node at `place`, `None` for a root or a node that
    // is gone.
    #[inline]
    pub(crate) fn parent_at(&self, place: MarkPlace) -> Option<NodeId> {
        match place {
            MarkPlace::Dense { slot, .. } => self.state.slabs.parent(slot),
            MarkPlace::Elsewhere(id) => self.node_ref_slow(id).ok()?.parent(),
        }
    }

    #[inline]
    pub(crate) fn high_id_node(&self, id: NodeId) -> Result<&dyn Node, NodeError> {
        self.high_id_node_with_generation(id).map(|(node, _)| node)
    }

    #[cold]
    #[inline(never)]
    pub(crate) fn high_id_node_with_generation(
        &self,
        id: NodeId,
    ) -> Result<(&dyn Node, u32), NodeError> {
        self.state
            .high_ids
            .get(&id)
            .and_then(|slot| slot.node.as_deref().map(|node| (node, slot.generation)))
            .ok_or(NodeError::Missing { id })
    }

    #[cold]
    #[inline(never)]
    pub(super) fn high_id_node_mut(&mut self, id: NodeId) -> Result<&mut dyn Node, NodeError> {
        self.state
            .high_ids
            .get_mut(&id)
            .and_then(|slot| slot.node.as_deref_mut())
            .ok_or(NodeError::Missing { id })
    }

    #[cold]
    #[inline(never)]
    pub(super) fn node_mut_slow(&mut self, id: NodeId) -> Result<&mut dyn Node, NodeError> {
        if let Some(slot) = self.state.stable_index.slot(id) {
            return self
                .state
                .slabs
                .node_mut(slot)
                .ok_or(NodeError::Missing { id });
        }
        self.high_id_node_mut(id)
    }

    fn node_parent(&self, id: NodeId) -> Result<Option<NodeId>, NodeError> {
        Ok(self.get_ref(id)?.parent())
    }

    fn collect_owned_children(
        &self,
        node_id: NodeId,
        out: &mut SmallVec<[NodeId; 8]>,
    ) -> Result<(), NodeError> {
        self.get_ref(node_id)?.collect_owned_children_into(out);
        out.retain(|child_id| {
            self.node_parent(*child_id)
                .is_ok_and(|parent| parent == Some(node_id))
        });
        Ok(())
    }

    fn remove_node_storage(&mut self, node_id: NodeId) -> Result<(), NodeError> {
        if let Some(slot) = self.state.high_ids.get_mut(&node_id)
            && let Some(node) = slot.node.take()
        {
            let origin = std::mem::take(&mut slot.origin);
            slot.generation = slot.generation.saturating_add(1);
            if let Some(key) = node.recycle_key() {
                let recycle_pool_limit = node.recycle_pool_limit();
                self.push_recycled_node(
                    key,
                    recycle_pool_limit,
                    RecycledNode::new(node_id, node, origin),
                );
            }
            return Ok(());
        }

        let Some((slot, origin)) = self.state.stable_index.release(node_id) else {
            return Err(NodeError::Missing { id: node_id });
        };
        self.state.live_count -= 1;
        let recycle_meta = self.state.slabs.node_ref(slot).and_then(|node| {
            node.recycle_key()
                .map(|key| (key, node.recycle_pool_limit()))
        });
        if let Some((key, recycle_pool_limit)) = recycle_meta {
            if let Some(node) = self.state.slabs.node_mut(slot) {
                node.prepare_for_recycle();
            }
            self.remember_recycle_pool_limit(key, recycle_pool_limit);
            let state = &mut self.state;
            let pool = state.recycle_pools.pool_mut(key);
            if let Some(node) = state.slabs.node_ref(slot) {
                pool.remember_prototype(node);
            }
            if let Some(shell) = state.slabs.remove_into_pooled_shell(slot) {
                let pooled = match shell {
                    PooledShell::Boxed(node) => {
                        PooledNode::from_recycled(RecycledNode::from_shell(node_id, node, origin))
                    }
                    PooledShell::Slab { slab, index } => {
                        PooledNode::from_slab(node_id, slab, index, origin)
                    }
                };
                pool.push(pooled, &mut state.slabs);
            }
        } else {
            self.state.slabs.free_slot(slot);
        }
        Ok(())
    }

    fn remove_subtree_postorder(&mut self, id: NodeId) -> Result<usize, NodeError> {
        self.get_ref(id)?;

        let mut root_children = SmallVec::<[NodeId; 8]>::new();
        self.collect_owned_children(id, &mut root_children)?;
        if root_children.is_empty() {
            self.remove_node_storage(id)?;
            return Ok(1);
        }

        let mut stack = SmallVec::<[RemovalFrame; 4]>::new();
        stack.push(RemovalFrame {
            node_id: id,
            children: root_children,
            next_child: 0,
        });
        let mut max_depth = stack.len();

        while let Some(frame) = stack.last_mut() {
            if frame.next_child < frame.children.len() {
                let child_id = frame.children[frame.next_child];
                frame.next_child += 1;

                if let Ok(child) = self.get_mut(child_id) {
                    child.on_removed_from_parent();
                    child.unmount();
                }

                let mut child_children = SmallVec::<[NodeId; 8]>::new();
                self.collect_owned_children(child_id, &mut child_children)?;
                stack.push(RemovalFrame {
                    node_id: child_id,
                    children: child_children,
                    next_child: 0,
                });
                max_depth = max_depth.max(stack.len());
                continue;
            }

            let node_id = frame.node_id;
            stack.pop();
            self.remove_node_storage(node_id)?;
        }

        Ok(max_depth)
    }

    #[cfg(test)]
    pub(crate) fn debug_remove_max_traversal_depth(
        &mut self,
        id: NodeId,
    ) -> Result<usize, NodeError> {
        self.remove_subtree_postorder(id)
    }
}

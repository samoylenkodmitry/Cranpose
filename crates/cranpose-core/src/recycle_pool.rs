// The recycled shells of one node type and what sizes their pool.

use std::collections::VecDeque;

use crate::{
    Node, NodeId, RecycleOrigin, RecycledNode,
    collections::pass_aged::IDLE_PASSES,
    memory_applier::{NodeSlabs, PooledShell},
};

// The most shells a pool with no limit makes ahead of demand.
const MADE_AHEAD: usize = 32;

// One recycled shell stored inside `RecyclePool`.
pub(crate) struct PooledNode {
    stable_id: NodeId,
    pub(crate) shell: PooledShell,
    origin: RecycleOrigin,
}

impl PooledNode {
    pub(crate) fn from_recycled(recycled: RecycledNode) -> Self {
        let (stable_id, node, origin) = recycled.into_parts();
        Self {
            stable_id,
            shell: PooledShell::Boxed(node),
            origin,
        }
    }

    pub(crate) fn from_slab(
        stable_id: NodeId,
        slab: u8,
        index: u32,
        origin: RecycleOrigin,
    ) -> Self {
        Self {
            stable_id,
            shell: PooledShell::Slab { slab, index },
            origin,
        }
    }

    #[inline]
    pub(crate) fn stable_id(&self) -> NodeId {
        self.stable_id
    }

    #[inline]
    pub(crate) fn origin(&self) -> RecycleOrigin {
        self.origin
    }

    #[inline]
    pub(crate) fn set_origin(&mut self, origin: RecycleOrigin) {
        self.origin = origin;
    }

    #[inline]
    pub(crate) fn into_parts(self) -> (NodeId, PooledShell, RecycleOrigin) {
        (self.stable_id, self.shell, self.origin)
    }
}

// The recycled shells of one node type, and what sizes its pool: the shells
// warm from the last pass, the ones returned this pass by a node that came
// warm or cold, the limit its nodes ask for, the warm count it keeps, the
// shells this pass had to create fresh, what its recent frames asked for
// and a prototype to make more from. Each list keeps its oldest shell first
// and drops it first: a ring, so a full list drops one without moving the
// others.
#[derive(Default)]
pub(crate) struct RecyclePools {
    entries: Vec<(std::any::TypeId, RecyclePool)>,
    // Pending fresh-creation count for one type while no pool holds a shell,
    // avoiding per-node pool lookup on initial composition without altering
    // demand accounting.
    pending_fresh: Option<(std::any::TypeId, u32)>,
    may_have_pooled: bool,
}

impl RecyclePools {
    #[inline]
    fn entry_mut_raw(&mut self, key: std::any::TypeId) -> &mut RecyclePool {
        if let Some(index) = self.entries.iter().position(|(known, _)| *known == key) {
            return &mut self.entries[index].1;
        }
        self.push_pool(key)
    }

    #[inline]
    fn flush_pending_fresh(&mut self) {
        if let Some((key, count)) = self.pending_fresh.take() {
            self.flush_pending_fresh_entry(key, count);
        }
    }

    #[cold]
    #[inline(never)]
    fn flush_pending_fresh_entry(&mut self, key: std::any::TypeId, count: u32) {
        self.entry_mut_raw(key).add_fresh_creations(count);
    }

    #[cold]
    #[inline(never)]
    fn note_pending_fresh_slow(&mut self, key: std::any::TypeId) {
        self.flush_pending_fresh();
        self.pending_fresh = Some((key, 1));
    }

    #[inline]
    pub(crate) fn take_or_note_fresh(&mut self, key: std::any::TypeId) -> Option<PooledNode> {
        if !self.may_have_pooled {
            if let Some((saved, count)) = &mut self.pending_fresh
                && *saved == key
            {
                *count = count.saturating_add(1);
                return None;
            }
            self.note_pending_fresh_slow(key);
            return None;
        }
        self.take_or_note_fresh_pooled(key)
    }

    fn take_or_note_fresh_pooled(&mut self, key: std::any::TypeId) -> Option<PooledNode> {
        let pool = self.pool_mut(key);
        match pool.take() {
            Some(pooled) => Some(pooled),
            None => {
                pool.note_fresh_creation();
                None
            }
        }
    }

    #[inline]
    pub(crate) fn find(&self, key: &std::any::TypeId) -> Option<&RecyclePool> {
        self.entries
            .iter()
            .find_map(|(known, pool)| (known == key).then_some(pool))
    }

    #[inline]
    pub(crate) fn find_mut(&mut self, key: &std::any::TypeId) -> Option<&mut RecyclePool> {
        self.flush_pending_fresh();
        self.may_have_pooled = true;
        self.entries
            .iter_mut()
            .find_map(|(known, pool)| (known == key).then_some(pool))
    }

    #[inline]
    pub(crate) fn pool_mut(&mut self, key: std::any::TypeId) -> &mut RecyclePool {
        self.flush_pending_fresh();
        self.may_have_pooled = true;
        self.entry_mut_raw(key)
    }

    #[cold]
    #[inline(never)]
    fn push_pool(&mut self, key: std::any::TypeId) -> &mut RecyclePool {
        self.entries.push((key, RecyclePool::default()));
        &mut self.entries.last_mut().expect("pool just pushed").1
    }

    #[inline]
    pub(crate) fn values(&self) -> impl Iterator<Item = &RecyclePool> {
        self.entries.iter().map(|(_, pool)| pool)
    }

    #[inline]
    pub(crate) fn values_mut(&mut self) -> impl Iterator<Item = &mut RecyclePool> {
        self.flush_pending_fresh();
        self.may_have_pooled = true;
        self.entries.iter_mut().map(|(_, pool)| pool)
    }

    #[inline]
    pub(crate) fn capacity(&self) -> usize {
        self.entries.capacity()
    }

    // A frame ends for every pool.
    pub(crate) fn end_frame(&mut self, slabs: &mut NodeSlabs) -> bool {
        self.flush_pending_fresh();
        let mut released = false;
        let mut any_pooled = false;
        for (_, pool) in &mut self.entries {
            released |= pool.end_frame(slabs);
            any_pooled |= pool.len() != 0;
        }
        self.may_have_pooled = any_pooled;
        released
    }

    // The tree rests: every pool lets its shells go.
    pub(crate) fn rest(&mut self, slabs: &mut NodeSlabs) {
        self.pending_fresh = None;
        self.may_have_pooled = false;
        for (_, pool) in &mut self.entries {
            pool.rest(slabs);
        }
    }
}

#[derive(Default)]
pub(crate) struct RecyclePool {
    pub(crate) warm: VecDeque<PooledNode>,
    pub(crate) returning: VecDeque<PooledNode>,
    cold: VecDeque<PooledNode>,
    pub(crate) limit: Option<usize>,
    warm_target: Option<usize>,
    fresh_creations: usize,
    demand: RecentDemand,
    prototype: Option<Box<dyn Node>>,
    // The shells the pool kept when it last let the rest go and gave back
    // the room of its lists.
    settled_kept: usize,
}

// The most nodes of the type one frame asked for, over the current span of
// `IDLE_PASSES` frames and the span before: the shells the pool keeps. A
// burst that recurs within two spans finds its shells; a pool whose frames
// ask for none for two spans keeps none.
#[derive(Default)]
struct RecentDemand {
    // The nodes this frame asked for: the shells it took and the nodes it
    // made fresh.
    frame: u32,
    // The most of a frame in this span, and in the span before.
    span: u32,
    span_before: u32,
    // The frames since this span began.
    frames: u64,
}

impl RecentDemand {
    fn bound(&self) -> usize {
        self.frame.max(self.span).max(self.span_before) as usize
    }

    fn end_frame(&mut self) {
        self.span = self.span.max(std::mem::take(&mut self.frame));
        self.frames += 1;
        if self.frames >= IDLE_PASSES {
            self.frames = 0;
            self.span_before = std::mem::take(&mut self.span);
        }
    }
}

impl RecyclePool {
    pub(crate) fn len(&self) -> usize {
        self.warm.len() + self.returning.len() + self.cold.len()
    }

    pub(crate) fn capacity(&self) -> usize {
        self.warm.capacity() + self.returning.capacity() + self.cold.capacity()
    }

    pub(crate) fn nodes(&self) -> impl Iterator<Item = &PooledNode> {
        self.warm.iter().chain(&self.returning).chain(&self.cold)
    }

    pub(crate) fn remember_prototype(&mut self, shell: &dyn Node) {
        if self.prototype.is_none() {
            self.prototype = shell.rehouse_for_recycle();
        }
    }

    pub(crate) fn push(&mut self, pooled: PooledNode, slabs: &mut NodeSlabs) {
        let pool = if pooled.origin() == RecycleOrigin::Warm {
            &mut self.returning
        } else {
            &mut self.cold
        };
        pool.push_back(pooled);
        drop_oldest_past(pool, self.limit, slabs);
    }

    pub(crate) fn push_warm(&mut self, mut pooled: PooledNode, slabs: &mut NodeSlabs) {
        pooled.set_origin(RecycleOrigin::Warm);
        self.warm.push_back(pooled);
        drop_oldest_past(&mut self.warm, self.limit, slabs);
    }

    pub(crate) fn take(&mut self) -> Option<PooledNode> {
        let list = if !self.returning.is_empty() {
            &mut self.returning
        } else if !self.warm.is_empty() {
            &mut self.warm
        } else {
            &mut self.cold
        };
        let taken = list.pop_back();
        self.demand.frame += u32::from(taken.is_some());
        taken
    }

    pub(crate) fn note_fresh_creation(&mut self) {
        self.fresh_creations += 1;
        self.demand.frame += 1;
    }

    pub(crate) fn add_fresh_creations(&mut self, count: u32) {
        self.fresh_creations += count as usize;
        self.demand.frame = self.demand.frame.saturating_add(count);
    }

    pub(crate) fn made_ahead_limit(limit: Option<usize>) -> usize {
        limit.unwrap_or(MADE_AHEAD)
    }

    fn warm_target_limit(&self) -> usize {
        match self.limit {
            None => MADE_AHEAD,
            Some(limit) if limit <= 8 => limit,
            Some(limit) => limit / 4,
        }
    }

    fn update_warm_target(&mut self, observed_demand: usize) -> usize {
        let target_limit = self.warm_target_limit();
        let existing = self.warm_target.unwrap_or(0).min(target_limit);
        if observed_demand == 0 {
            return existing;
        }
        let target = match self.limit {
            Some(limit) if limit <= 8 => observed_demand.min(target_limit),
            _ => target_limit,
        };
        self.warm_target = Some(target);
        target
    }

    // Seeds warm shells made from the prototype until the warm pool holds
    // `target`, each under a new stable id.
    fn replenish_warm(
        &mut self,
        target: usize,
        alloc_warm_id: &mut impl FnMut() -> NodeId,
        slabs: &mut NodeSlabs,
    ) {
        let missing = target.saturating_sub(self.warm.len());
        let Some(prototype) = &self.prototype else {
            return;
        };
        let mut shells = Vec::with_capacity(missing);
        for _ in 0..missing {
            let Some(shell) = prototype.rehouse_for_recycle() else {
                break;
            };
            shells.push(shell);
        }
        for shell in shells {
            if self.warm.len() >= self.limit.unwrap_or(usize::MAX) {
                return;
            }
            let stable_id = alloc_warm_id();
            self.push_warm(
                PooledNode::from_recycled(RecycledNode::from_shell(
                    stable_id,
                    shell,
                    RecycleOrigin::Warm,
                )),
                slabs,
            );
        }
    }

    // Gives back the room of a list that holds far fewer shells than its
    // room and than the pool keeps: the room a burst took.
    fn compact(&mut self, kept: usize) {
        for list in [&mut self.warm, &mut self.returning, &mut self.cold] {
            if list.capacity() > list.len().saturating_mul(4).max(64).max(kept) {
                list.shrink_to_fit();
            }
        }
    }

    // The shells the pool keeps: as many as its recent frames asked for,
    // with the warm count it keeps while they ask for any, within its limit.
    fn kept(&self) -> usize {
        let demand = self.demand.bound();
        let kept = if demand == 0 {
            0
        } else {
            demand.max(self.warm_target.unwrap_or(0))
        };
        kept.min(self.limit.unwrap_or(usize::MAX))
    }

    // Lets the oldest shells go until the pool holds `kept`: the shells of
    // nodes made fresh first, then the returned ones, then the warm ones.
    fn give_back_past(&mut self, kept: usize, slabs: &mut NodeSlabs) -> bool {
        let mut excess = self.len().saturating_sub(kept);
        if excess == 0 {
            return false;
        }
        for list in [&mut self.cold, &mut self.returning, &mut self.warm] {
            let dropped = excess.min(list.len());
            drop_oldest(list, list.len() - dropped, slabs);
            excess -= dropped;
        }
        true
    }

    // A frame ends: the pool keeps as many shells as its recent frames
    // asked for and lets the oldest of the rest go. A frame that took no
    // shell, when the pool keeps as many as when it last settled and holds
    // no more, leaves it as it is: a returned shell grows a list's room to
    // at most twice its shells, which a compaction keeps.
    fn end_frame(&mut self, slabs: &mut NodeSlabs) -> bool {
        let took = self.demand.frame != 0;
        self.demand.end_frame();
        let kept = self.kept();
        if !took && kept == self.settled_kept && self.len() <= kept {
            return false;
        }
        self.settle(kept, slabs)
    }

    // Lets the oldest shells past `kept` go and gives back the room the
    // lists do not need.
    #[cold]
    #[inline(never)]
    fn settle(&mut self, kept: usize, slabs: &mut NodeSlabs) -> bool {
        let released = self.give_back_past(kept, slabs);
        self.compact(kept);
        self.settled_kept = kept;
        released
    }

    // The tree rests: the pool lets every shell, its prototype and the room
    // of its lists go, and forgets what its frames asked for.
    fn rest(&mut self, slabs: &mut NodeSlabs) {
        for list in [&mut self.cold, &mut self.returning, &mut self.warm] {
            while let Some(pooled) = list.pop_front() {
                slabs.free_pooled_shell(pooled.shell);
            }
        }
        *self = Self {
            limit: self.limit,
            ..Self::default()
        };
    }

    // At the end of an apply pass that compacted the applier: the returned
    // shells and those of nodes made fresh join the warm ones, the warm pool
    // grows to its target, and the pool keeps as many shells as its recent
    // frames asked for.
    pub(crate) fn end_pass(
        &mut self,
        alloc_warm_id: &mut impl FnMut() -> NodeId,
        slabs: &mut NodeSlabs,
    ) {
        // Shell by shell, as below: `VecDeque::append` and `split_off` bring
        // code of their own for a ring that wraps.
        let returning = std::mem::take(&mut self.returning);
        let cold = std::mem::take(&mut self.cold);
        self.warm.reserve(returning.len() + cold.len());
        for pooled in returning {
            self.warm.push_back(pooled);
        }
        for mut pooled in cold {
            pooled.set_origin(RecycleOrigin::Warm);
            self.warm.push_back(pooled);
        }
        let needed = std::mem::take(&mut self.fresh_creations);
        // A type that only had shells created fresh has nothing to size yet.
        if self.warm.is_empty()
            && self.limit.is_none()
            && self.warm_target.is_none()
            && self.prototype.is_none()
        {
            return;
        }
        let target = self.update_warm_target(needed);
        let kept = self.kept();
        self.replenish_warm(target.min(kept), alloc_warm_id, slabs);
        self.settle(kept, slabs);
    }

    pub(crate) fn remap_slab_slots(
        &mut self,
        slab_id: u8,
        mut remap: impl FnMut(u32) -> Option<u32>,
    ) {
        for list in [&mut self.warm, &mut self.returning, &mut self.cold] {
            for pooled in list.iter_mut() {
                if let PooledShell::Slab { slab, index } = &mut pooled.shell
                    && *slab == slab_id
                    && let Some(new_index) = remap(*index)
                {
                    *index = new_index;
                }
            }
        }
    }
}

// Drops the oldest shells of `pool` past `limit`, oldest first.
fn drop_oldest_past(pool: &mut VecDeque<PooledNode>, limit: Option<usize>, slabs: &mut NodeSlabs) {
    let Some(limit) = limit else {
        return;
    };
    drop_oldest(pool, limit, slabs);
}

// Drops from the front of `pool` until at most `kept` shells stay.
fn drop_oldest(pool: &mut VecDeque<PooledNode>, kept: usize, slabs: &mut NodeSlabs) {
    while pool.len() > kept {
        if let Some(pooled) = pool.pop_front() {
            slabs.free_pooled_shell(pooled.shell);
        }
    }
}

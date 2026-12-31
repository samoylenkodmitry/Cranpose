use std::{
    cell::{BorrowMutError, Cell, RefCell, RefMut},
    ops::{Deref, DerefMut},
    rc::Rc,
};

use crate::{
    Applier, NodeError, NodeId, SlotsHost,
    slot::{
        DetachedSubtree, PendingNodeDisposal, SlotLifecycleCoordinator, dispose_pending_node_now,
    },
};

/// Detached node identities and the resources that must outlive their unmount.
#[derive(Default)]
pub struct NodeDisposal {
    nodes: Vec<PendingNodeDisposal>,
    lifecycle: SlotLifecycleCoordinator,
    slot_hosts: Vec<Rc<SlotsHost>>,
}

impl NodeDisposal {
    /// Creates a disposal batch from node IDs and their current generations.
    ///
    /// ```
    /// use cranpose_core::{Applier, MemoryApplier, Node, NodeDisposal};
    /// struct Leaf;
    /// impl Node for Leaf {}
    /// let mut applier = MemoryApplier::new();
    /// let id = applier.create(Box::new(Leaf));
    /// let disposal = NodeDisposal::new(vec![(id, applier.node_generation(id))]);
    /// ```
    pub fn new(nodes: Vec<(NodeId, u32)>) -> Self {
        Self {
            nodes: nodes
                .into_iter()
                .map(|(id, generation)| PendingNodeDisposal::new(id, generation))
                .collect(),
            lifecycle: SlotLifecycleCoordinator::default(),
            slot_hosts: Vec::new(),
        }
    }

    pub(crate) fn from_subcomposed(
        disposal: crate::subcompose::SubcomposeDisposal,
        applier: &dyn Applier,
    ) -> Self {
        Self {
            nodes: disposal
                .nodes
                .into_iter()
                .map(|id| PendingNodeDisposal::new(id, applier.node_generation(id)))
                .collect(),
            lifecycle: SlotLifecycleCoordinator::default(),
            slot_hosts: disposal.slot_hosts,
        }
    }

    pub(crate) fn from_host_parts(
        nodes: Vec<PendingNodeDisposal>,
        lifecycle: SlotLifecycleCoordinator,
    ) -> Self {
        Self::from_parts(nodes, lifecycle, Vec::new())
    }

    pub(crate) fn from_parts(
        nodes: Vec<PendingNodeDisposal>,
        lifecycle: SlotLifecycleCoordinator,
        slot_hosts: Vec<Rc<SlotsHost>>,
    ) -> Self {
        Self {
            nodes,
            lifecycle,
            slot_hosts,
        }
    }

    pub(crate) fn retain_subtree(&mut self, subtree: DetachedSubtree) {
        subtree.append_disposal_roots(&mut self.nodes);
        self.lifecycle.queue_subtree_disposal(subtree);
    }
}

#[derive(Default)]
struct NodeDisposalQueue {
    batches: RefCell<Vec<NodeDisposal>>,
    pending: Cell<bool>,
}

impl NodeDisposalQueue {
    fn enqueue(&self, disposal: NodeDisposal) {
        if !disposal.nodes.is_empty()
            || !disposal.slot_hosts.is_empty()
            || disposal.lifecycle.pending_drops_len() != 0
        {
            self.batches.borrow_mut().push(disposal);
            self.pending.set(true);
        }
    }

    #[inline(never)]
    fn flush(&self, applier: &mut dyn Applier) -> Result<(), NodeError> {
        if !self.pending.get() {
            return Ok(());
        }
        // Keep dropped runtime cells and states alive until every queued node
        // in this flush unmounts.
        let _teardown = crate::runtime::enter_state_teardown_scope();
        while self.pending.get() {
            let next = self.batches.borrow_mut().pop();
            let Some(mut batch) = next else {
                self.pending.set(false);
                break;
            };
            if let Some(mut pending) = batch.nodes.pop() {
                let resume_at = self.batches.borrow().len();
                self.batches.borrow_mut().push(batch);
                if let Err(error) = dispose_pending_node_now(applier, &mut pending) {
                    self.batches.borrow_mut()[resume_at].nodes.push(pending);
                    return Err(error);
                }
            } else if let Some(host) = batch.slot_hosts.pop() {
                self.batches.borrow_mut().push(batch);
                drop(host);
            } else if let Some(payload) = batch.lifecycle.pop_pending_drop() {
                self.batches.borrow_mut().push(batch);
                drop(payload);
            }
        }
        Ok(())
    }
}

/// Owns an applier and completes node disposal when an outstanding borrow ends.
pub trait ApplierHost {
    /// Borrows the applier mutably as a trait object. Dropping the guard finishes any node disposal
    /// queued while it was held.
    fn borrow_dyn(&self) -> ApplierGuard<'_, dyn Applier>;

    /// Disposes detached roots, deferring recursive cleanup to the current borrow's guard.
    ///
    /// ```
    /// use cranpose_core::{
    ///     Applier, ApplierHost, ConcreteApplierHost, MemoryApplier, Node, NodeDisposal,
    /// };
    /// # fn example() -> Result<(), cranpose_core::NodeError> {
    /// struct Leaf;
    /// impl Node for Leaf {}
    /// let host = ConcreteApplierHost::new(MemoryApplier::new());
    /// let mut applier = host.borrow_typed();
    /// let root = applier.create(Box::new(Leaf));
    /// host.dispose_nodes(NodeDisposal::new(vec![(
    ///     root,
    ///     applier.node_generation(root),
    /// )]))?;
    /// drop(applier);
    /// assert!(host.borrow_typed().get_mut(root).is_err());
    /// # Ok(())
    /// # }
    /// ```
    fn dispose_nodes(&self, disposal: NodeDisposal) -> Result<(), NodeError>;

    /// Compacts internal storage after commands have been applied.
    fn compact(&self) {}

    /// Returns the shared concrete [`MemoryApplier`](crate::MemoryApplier) host
    /// when this host owns one directly.
    fn memory_applier_host(
        self: Rc<Self>,
    ) -> Option<Rc<ConcreteApplierHost<crate::MemoryApplier>>> {
        None
    }
}

/// An [`ApplierHost`] that stores one applier of the concrete type `A`.
pub struct ConcreteApplierHost<A: Applier + 'static> {
    inner: RefCell<A>,
    disposals: NodeDisposalQueue,
}

impl<A: Applier + 'static> ConcreteApplierHost<A> {
    /// Creates a host that owns `applier`.
    pub fn new(applier: A) -> Self {
        Self {
            inner: RefCell::new(applier),
            disposals: NodeDisposalQueue::default(),
        }
    }

    /// Borrows the applier mutably with its concrete type. Panics if it is already borrowed.
    #[inline]
    pub fn borrow_typed(&self) -> ApplierGuard<'_, A> {
        self.guard(
            self.inner
                .try_borrow_mut()
                .unwrap_or_else(|_| applier_reentrant_borrow_panic()),
        )
    }

    /// Borrows the applier mutably with its concrete type. Returns an error if it is already
    /// borrowed.
    #[inline]
    pub fn try_borrow_typed(&self) -> Result<ApplierGuard<'_, A>, BorrowMutError> {
        self.inner.try_borrow_mut().map(|inner| self.guard(inner))
    }

    #[inline]
    fn guard<'a>(&'a self, inner: RefMut<'a, A>) -> ApplierGuard<'a, A> {
        ApplierGuard {
            inner,
            disposals: &self.disposals,
            as_dyn: |applier| applier,
        }
    }

    pub(crate) fn flush_disposals(&self) -> Result<(), NodeError> {
        if !self.disposals.pending.get() {
            return Ok(());
        }
        match self.inner.try_borrow_mut() {
            Ok(mut applier) => self.disposals.flush(&mut *applier),
            Err(_) => Err(NodeError::SlotHostUnavailable {
                operation: "ApplierHandle::try_into_inner",
                reason: "applier is currently borrowed",
            }),
        }
    }

    /// Returns the applier after all queued nodes have been disposed.
    ///
    /// On failure, returns this host with its pending resources and the error,
    /// allowing the caller to repair the cause and retry extraction.
    ///
    /// ```
    /// use cranpose_core::{ConcreteApplierHost, MemoryApplier};
    /// let host = ConcreteApplierHost::new(MemoryApplier::new());
    /// assert!(host.try_into_inner().is_ok());
    /// ```
    pub fn try_into_inner(mut self) -> Result<A, (Self, NodeError)> {
        if let Err(error) = self.disposals.flush(self.inner.get_mut()) {
            return Err((self, error));
        }
        Ok(self.inner.into_inner())
    }
}

impl<A: Applier + 'static> ApplierHost for ConcreteApplierHost<A> {
    fn borrow_dyn(&self) -> ApplierGuard<'_, dyn Applier> {
        let inner = self
            .inner
            .try_borrow_mut()
            .unwrap_or_else(|_| applier_reentrant_borrow_panic());
        ApplierGuard {
            inner: RefMut::map(inner, |applier| applier as &mut dyn Applier),
            disposals: &self.disposals,
            as_dyn: |applier| applier,
        }
    }

    fn dispose_nodes(&self, mut disposal: NodeDisposal) -> Result<(), NodeError> {
        if !self.disposals.pending.get()
            && disposal.nodes.is_empty()
            && disposal.slot_hosts.is_empty()
        {
            flush_drops_in_teardown(&mut disposal.lifecycle);
            return Ok(());
        }
        self.disposals.enqueue(disposal);
        if let Ok(mut applier) = self.inner.try_borrow_mut() {
            return self.disposals.flush(&mut *applier);
        }
        Ok(())
    }

    fn compact(&self) {
        self.borrow_typed().compact();
    }

    fn memory_applier_host(
        self: Rc<Self>,
    ) -> Option<Rc<ConcreteApplierHost<crate::MemoryApplier>>> {
        let any: Rc<dyn std::any::Any> = self;
        any.downcast::<ConcreteApplierHost<crate::MemoryApplier>>()
            .ok()
    }
}

#[cold]
#[inline(never)]
fn applier_reentrant_borrow_panic() -> ! {
    panic!(
        "applier is already mutably borrowed: a node mutation callback \
         (such as emit_recyclable_node_with or with_node_mut) cannot compose \
         or reenter the applier; return an action and run it after the borrow ends"
    );
}

#[inline(never)]
fn flush_drops_in_teardown(lifecycle: &mut SlotLifecycleCoordinator) {
    let _teardown = crate::runtime::enter_state_teardown_scope();
    lifecycle.flush_pending_drops();
}

/// Shared handle to a hosted [`Applier`].
///
/// Cloning the handle shares the same underlying host so composition, layout,
/// and measure-time subcomposition all operate on one applier identity without
/// swapping the applier between temporary hosts.
pub struct ApplierHandle<A: Applier + 'static> {
    host: Rc<ConcreteApplierHost<A>>,
}

impl<A: Applier + 'static> ApplierHandle<A> {
    /// Creates a hosted handle that owns `applier`.
    pub fn new(applier: A) -> Self {
        Self {
            host: Rc::new(ConcreteApplierHost::new(applier)),
        }
    }

    pub(crate) fn from_host(host: Rc<ConcreteApplierHost<A>>) -> Self {
        Self { host }
    }

    #[inline]
    pub(crate) fn host_ref(&self) -> &ConcreteApplierHost<A> {
        &self.host
    }

    #[inline]
    pub(crate) fn as_dyn_host(&self) -> Rc<dyn ApplierHost> {
        Rc::<ConcreteApplierHost<A>>::clone(&self.host)
    }

    /// Borrows the applier mutably with its concrete type. Panics if it is already borrowed.
    #[inline]
    pub fn borrow(&self) -> ApplierGuard<'_, A> {
        self.host.borrow_typed()
    }

    /// Borrows the applier mutably with its concrete type. Returns an error if it is already
    /// borrowed.
    #[inline]
    pub fn try_borrow(&self) -> Result<ApplierGuard<'_, A>, BorrowMutError> {
        self.host.try_borrow_typed()
    }

    /// Consumes the sole handle and returns the underlying applier after flushing
    /// queued node disposals.
    pub fn try_into_inner(self) -> Result<A, (Self, NodeError)> {
        if Rc::strong_count(&self.host) != 1 {
            return Err(outstanding_references_err(self.host));
        }
        // Flush before unwrapping so a failed disposal keeps the original Rc
        // allocation and all weak bindings alive for retries and retained hosts.
        if let Err(error) = self.host.flush_disposals() {
            return Err((self, error));
        }
        match Rc::try_unwrap(self.host) {
            Ok(host) => host.try_into_inner().map_err(|(host, err)| {
                (
                    Self {
                        host: Rc::new(host),
                    },
                    err,
                )
            }),
            Err(host) => Err(outstanding_references_err(host)),
        }
    }
}

fn outstanding_references_err<A: Applier + 'static>(
    host: Rc<ConcreteApplierHost<A>>,
) -> (ApplierHandle<A>, NodeError) {
    (
        ApplierHandle { host },
        NodeError::SlotHostUnavailable {
            operation: "ApplierHandle::try_into_inner",
            reason: "applier handle still has outstanding references",
        },
    )
}

impl<A: Applier + 'static> Clone for ApplierHandle<A> {
    #[inline]
    fn clone(&self) -> Self {
        Self {
            host: Rc::clone(&self.host),
        }
    }
}

impl<A: Applier + Default + 'static> Default for ApplierHandle<A> {
    fn default() -> Self {
        Self::new(A::default())
    }
}

impl<A: Applier + 'static> ApplierHost for ApplierHandle<A> {
    #[inline]
    fn borrow_dyn(&self) -> ApplierGuard<'_, dyn Applier> {
        self.host.borrow_dyn()
    }

    #[inline]
    fn dispose_nodes(&self, disposal: NodeDisposal) -> Result<(), NodeError> {
        self.host.dispose_nodes(disposal)
    }

    #[inline]
    fn compact(&self) {
        self.host.compact();
    }

    #[inline]
    fn memory_applier_host(
        self: Rc<Self>,
    ) -> Option<Rc<ConcreteApplierHost<crate::MemoryApplier>>> {
        Rc::clone(&self.host).memory_applier_host()
    }
}

/// A mutable applier borrow that drains recursive node disposal before returning.
pub struct ApplierGuard<'a, A: Applier + ?Sized + 'static> {
    inner: RefMut<'a, A>,
    disposals: &'a NodeDisposalQueue,
    as_dyn: fn(&mut A) -> &mut dyn Applier,
}

impl<A: Applier + ?Sized + 'static> ApplierGuard<'_, A> {
    // Out of line: few guards have disposals to flush, and every function
    // that drops a guard stays small.
    #[cold]
    #[inline(never)]
    fn flush_disposals(&mut self) {
        if let Err(error) = self.disposals.flush((self.as_dyn)(&mut *self.inner)) {
            log::error!("deferred node disposal failed: {error}");
        }
    }
}

impl<A: Applier + ?Sized + 'static> Deref for ApplierGuard<'_, A> {
    type Target = A;

    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}

impl<A: Applier + ?Sized + 'static> DerefMut for ApplierGuard<'_, A> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.inner
    }
}

impl<A: Applier + ?Sized + 'static> Drop for ApplierGuard<'_, A> {
    fn drop(&mut self) {
        if self.disposals.pending.get() {
            self.flush_disposals();
        }
    }
}

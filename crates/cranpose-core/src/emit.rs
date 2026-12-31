#[cfg(target_arch = "wasm32")]
use crate::recycled_node::take_once;
use crate::{
    Applier, ApplierGuard, ChildPlace, Command, Composer, DirtyBubble, LentChildren, MemoryApplier,
    MutableState, Node, NodeError, NodeId, OwnedMutableState, ParentAttachMode, PassCommands,
    RecyclableShell, debug_scope_label, join_made_children, memory_applier::EmittedNode,
    recycled_node::emit_recyclable_into_applier, slot::NodeSlotUpdate,
};

enum BorrowedApplier<'a> {
    Memory(ApplierGuard<'a, MemoryApplier>),
    Generic(ApplierGuard<'a, dyn Applier>),
}

impl BorrowedApplier<'_> {
    #[inline]
    fn as_emit_applier(&mut self) -> EmitApplier<'_> {
        match self {
            Self::Memory(memory) => EmitApplier::Memory(memory),
            Self::Generic(applier) => EmitApplier::Generic(&mut **applier),
        }
    }
}

enum EmitApplier<'a> {
    Memory(&'a mut MemoryApplier),
    Generic(&'a mut dyn Applier),
}

#[derive(Clone, Copy)]
enum ReusedParent {
    Attached(Option<NodeId>),
    WithoutFrame(Option<NodeId>),
}

fn noop_on_reuse<N>(_: (), _: &mut N) {}

#[expect(clippy::multiple_inherent_impl, reason = "one file per concern")]
impl Composer {
    #[inline]
    pub(crate) fn parent_stack(&self) -> std::cell::RefMut<'_, crate::composer::ParentStack> {
        self.core.parent_stack.borrow_mut()
    }

    #[inline]
    pub(crate) fn borrow_applier(&self) -> ApplierGuard<'_, dyn Applier> {
        self.core.applier.borrow_dyn()
    }

    #[inline]
    fn borrow_applier_fast(&self) -> BorrowedApplier<'_> {
        if let Some(memory_host) = self.core.memory_applier.as_deref() {
            BorrowedApplier::Memory(memory_host.borrow_typed())
        } else {
            BorrowedApplier::Generic(self.borrow_applier())
        }
    }

    pub(crate) fn clear_parent_stack(&self) {
        self.parent_stack().clear();
        self.core.made_parent.set(None);
    }

    #[inline]
    pub(crate) fn current_parent_hint(&self) -> Option<NodeId> {
        if let Some(parent) = self.core.made_parent.get() {
            return Some(parent);
        }
        self.current_parent_hint_slow()
    }

    fn current_parent_hint_slow(&self) -> Option<NodeId> {
        let stack = self.core.parent_stack.borrow();
        let stack_hint = stack
            .top()
            .and_then(|frame| (!frame.synthetic_root).then_some(frame.id));
        stack_hint.or_else(|| self.core.recompose_parent_hint.get())
    }

    fn planned_node_parent(&self, id: NodeId) -> Option<NodeId> {
        if let Some(parent) = self.current_parent_hint().filter(|parent| *parent != id) {
            return Some(parent);
        }
        let mut applier = self.borrow_applier();
        applier.get_mut(id).ok().and_then(|node| node.parent())
    }

    fn queue_replaced_slot_node_removal(&self, old_id: NodeId, old_generation: u32) {
        log::trace!(
            target: "cranpose::compose::emit",
            "queueing replaced node #{old_id} (generation={old_generation}) in disposal batch",
        );
        self.commands_mut().disposals.push_direct_node(
            &self.core.applier,
            crate::slot::PendingNodeDisposal::new(old_id, old_generation),
        );
    }

    /// Returns a [`MutableState`] holding the value `init` made on the first composition at this
    /// call site. Later compositions return the same state, so its value survives recomposition.
    #[track_caller]
    pub fn use_state<T: Clone + 'static>(&self, init: impl FnOnce() -> T) -> MutableState<T> {
        let source = crate::caller_location_key();
        let runtime = self.runtime_handle();
        let state = self.with_slot_session_mut(|slots| {
            slots.remember(source, || {
                OwnedMutableState::with_runtime(init(), runtime.clone())
            })
        });
        state.with(OwnedMutableState::handle)
    }

    fn trace_scope(&self) -> (usize, Option<&'static str>) {
        self.peek_recompose_scope().map_or((0, None), |scope| {
            (scope.id(), debug_scope_label(scope.id()))
        })
    }

    fn emit_node_with<N: Node + 'static, S, R>(
        &self,
        source: crate::Key,
        state: S,
        insert_node: impl FnOnce(S, EmitApplier<'_>, Option<NodeId>) -> (EmittedNode, R),
        on_reuse: impl FnOnce(S, &mut N) -> R,
    ) -> (NodeId, R) {
        let missed_state = match self.peek_node_for_emit(source, 0) {
            Some(found) => {
                match self.try_reuse_emitted_node::<N, S, R>(source, found, state, on_reuse) {
                    Ok(reused) => return reused,
                    Err(state) => state,
                }
            }
            None => state,
        };
        self.emit_new_node::<N, R>(source, |applier, mount_parent| {
            insert_node(missed_state, applier, mount_parent)
        })
    }

    #[inline(never)]
    fn try_reuse_emitted_node<N: Node + 'static, S, R>(
        &self,
        source: crate::Key,
        mut found: crate::slot::FoundNodeRecord,
        state: S,
        on_reuse: impl FnOnce(S, &mut N) -> R,
    ) -> Result<(NodeId, R), S> {
        let mut skip = 0;
        loop {
            let id = found.id;
            let stale_root = self.stale_root_parent_id();
            let mut applier = self.borrow_applier_fast();
            let node = match applier.as_emit_applier() {
                EmitApplier::Memory(memory) => {
                    if let Some(root_parent) = stale_root
                        && memory.get_ref(root_parent).is_err()
                    {
                        self.pop_stale_root_parent();
                    }
                    memory
                        .typed_mut_with_generation::<N>(id)
                        .and_then(|(node, generation)| {
                            (generation == found.generation).then_some(node)
                        })
                }
                EmitApplier::Generic(generic) => {
                    if let Some(root_parent) = stale_root
                        && generic.get_ref(root_parent).is_err()
                    {
                        self.pop_stale_root_parent();
                    }
                    if let Some(memory) = generic.as_memory_applier_mut() {
                        memory
                            .typed_mut_with_generation::<N>(id)
                            .and_then(|(node, generation)| {
                                (generation == found.generation).then_some(node)
                            })
                    } else {
                        reuse_in_generic_applier::<N>(generic, id, found.generation)
                    }
                }
            };
            let Some(node) = node else {
                drop(applier);
                skip += 1;
                let Some(next) = self.peek_node_for_retry(source, found, skip) else {
                    return Err(state);
                };
                found = next;
                continue;
            };
            if log::log_enabled!(target: "cranpose::compose::emit", log::Level::Trace) {
                self.trace_reused_node::<N>(id);
            }
            let parent = self.attach_reused_node(id, node);
            let result = on_reuse(state, node);
            drop(applier);
            if !matches!(
                parent,
                ReusedParent::Attached(parent_id) if found.matches_attached_parent(parent_id)
            ) {
                self.finish_reused_node(found, parent, source);
            }
            return Ok((id, result));
        }
    }

    #[cold]
    #[inline(never)]
    fn peek_node_for_retry(
        &self,
        source: crate::Key,
        previous: crate::slot::FoundNodeRecord,
        skip: usize,
    ) -> Option<crate::slot::FoundNodeRecord> {
        self.with_slot_session_mut(|slots| {
            if previous.in_place {
                slots.rewind_node_cursor();
            }
            slots.peek_node_for_emit(source, skip)
        })
    }

    #[inline(never)]
    fn finish_reused_node(
        &self,
        found: crate::slot::FoundNodeRecord,
        parent: ReusedParent,
        source: crate::Key,
    ) {
        let id = found.id;
        let parent_id = match parent {
            ReusedParent::Attached(parent_id) => parent_id,
            ReusedParent::WithoutFrame(existing_parent) => {
                self.attach_reused_without_parent_frame(id, existing_parent)
            }
        };
        if found.matches_attached_parent(parent_id) {
            return;
        }
        let recorded = self.with_slot_session_mut(|slots| {
            if found.in_place {
                slots.rewind_node_cursor();
            }
            slots.adopt_node_record(found, parent_id, source)
        });
        self.finish_adopted_slot_record(id, found.generation, recorded);
    }

    #[inline]
    fn stale_root_parent_id(&self) -> Option<NodeId> {
        let root = self.core.root.get()?;
        let top = self.parent_stack().top().map(|frame| frame.id)?;
        (top == root).then_some(root)
    }

    #[cold]
    #[inline(never)]
    fn pop_stale_root_parent(&self) {
        let mut stack = self.parent_stack();
        stack.pop();
        self.core.made_parent.set(stack.top_made_parent());
        self.set_root(None);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[inline]
    fn attach_reused_node<N: Node + 'static>(&self, id: NodeId, node: &mut N) -> ReusedParent {
        self.attach_reused_node_impl(id, node)
    }

    #[cfg(target_arch = "wasm32")]
    #[inline(never)]
    fn attach_reused_node(&self, id: NodeId, node: &mut dyn Node) -> ReusedParent {
        self.attach_reused_node_impl(id, node)
    }

    #[inline]
    fn attach_reused_node_impl<N: Node + ?Sized>(&self, id: NodeId, node: &mut N) -> ReusedParent {
        let mut parent_stack = self.parent_stack();
        if let Some(mut top) = parent_stack.top_mut() {
            let parent_id = top.frame.id;
            let synthetic_root = top.frame.synthetic_root;
            if parent_id == id {
                drop(parent_stack);
                return ReusedParent::Attached(
                    self.core
                        .recompose_parent_hint
                        .get()
                        .filter(|&parent| parent != id)
                        .or_else(|| node.parent()),
                );
            }
            let joined = top.join_kept_child(id);
            self.core.made_parent.set(None);
            drop(parent_stack);

            if joined.attached_before {
                debug_assert!(
                    node.parent().is_none_or(|p| p == parent_id),
                    "a parent's previous child must name no other parent"
                );
            } else {
                node.set_parent_for_bubbling(parent_id);
            }
            if joined.attach_mode == ParentAttachMode::ImmediateAppend {
                self.queue_command(Command::AttachChild {
                    parent_id,
                    child_id: id,
                    place: ChildPlace::Last,
                    bubble: DirtyBubble::LAYOUT_AND_MEASURE,
                });
            }
            return ReusedParent::Attached(
                (!synthetic_root)
                    .then_some(parent_id)
                    .or_else(|| self.core.recompose_parent_hint.get())
                    .filter(|&parent| parent != id)
                    .or_else(|| node.parent()),
            );
        }
        drop(parent_stack);
        let existing_parent = node.parent();
        if self.core.moved_depth.get() == 0
            && let Some(parent_hint) = self.core.recompose_parent_hint.get()
            && existing_parent == Some(parent_hint)
            && parent_hint != id
            && self.core.subcompose_stack.borrow().is_empty()
        {
            self.core.recompose_place.set(ChildPlace::After(id));
            return ReusedParent::Attached(Some(parent_hint));
        }
        ReusedParent::WithoutFrame(existing_parent)
    }

    #[cold]
    #[inline(never)]
    fn attach_reused_without_parent_frame(
        &self,
        id: NodeId,
        existing_parent: Option<NodeId>,
    ) -> Option<NodeId> {
        if !self.subcompose_stack().is_empty() {
            if existing_parent.is_none()
                && let Some(frame) = self.subcompose_stack().last_mut()
            {
                frame.nodes.push(id);
            }
            return self
                .core
                .recompose_parent_hint
                .get()
                .filter(|&parent| parent != id)
                .or(existing_parent);
        }

        if let Some(parent_hint) = self.core.recompose_parent_hint.get() {
            if parent_hint == id {
                debug_assert_ne!(
                    parent_hint, id,
                    "a node cannot be attached as its own parent"
                );
                return existing_parent;
            }
            let place = match existing_parent {
                None => Some(self.core.recompose_place.get()),
                // The parent holds a kept node where it was before its group
                // moved.
                Some(existing) if existing == parent_hint => {
                    (self.core.moved_depth.get() > 0).then(|| self.core.recompose_place.get())
                }
                Some(_) => return Some(parent_hint),
            };
            if let Some(place) = place {
                self.queue_command(Command::AttachChild {
                    parent_id: parent_hint,
                    child_id: id,
                    place,
                    bubble: DirtyBubble::LAYOUT_AND_MEASURE,
                });
            }
            self.core.recompose_place.set(ChildPlace::After(id));
            return Some(parent_hint);
        }

        if existing_parent.is_none() {
            self.set_root(Some(id));
        }
        existing_parent
    }

    #[inline]
    fn finish_adopted_slot_record(
        &self,
        id: NodeId,
        expected_generation: u32,
        recorded: NodeSlotUpdate,
    ) {
        if let NodeSlotUpdate::Reused {
            id: recorded_id,
            generation,
        } = recorded
        {
            debug_assert_eq!(recorded_id, id, "adopted slot must keep node id");
            debug_assert_eq!(
                generation, expected_generation,
                "adopted slot must keep node generation"
            );
            return;
        }
        self.report_unexpected_adopted_slot(id, recorded);
    }

    #[cold]
    #[inline(never)]
    fn report_unexpected_adopted_slot(&self, id: NodeId, recorded: NodeSlotUpdate) {
        match recorded {
            NodeSlotUpdate::Reused { .. } => {}
            NodeSlotUpdate::Inserted { .. } => {
                log::warn!(
                    target: "cranpose::compose::emit",
                    "slot writer inserted node #{id} while reusing the same node identity",
                );
            }
            NodeSlotUpdate::Replaced {
                old_id,
                old_generation,
                ..
            } => {
                log::warn!(
                    target: "cranpose::compose::emit",
                    "slot writer replaced node #{old_id} while reusing node #{id}",
                );
                self.queue_replaced_slot_node_removal(old_id, old_generation);
            }
        }
    }

    #[cold]
    #[inline(never)]
    fn trace_reused_node<N: Node + 'static>(&self, id: NodeId) {
        let (scope_id, scope_label) = self.trace_scope();
        log::trace!(
            target: "cranpose::compose::emit",
            "reusing node #{id} as {} [scope_id={scope_id} scope_label={scope_label:?}]",
            std::any::type_name::<N>(),
        );
    }

    // Makes the node `make_node` gives and records it at `source`. Out of
    // line: a composition that reuses its nodes never runs it, and the emit
    // of every node stays small.
    #[inline(never)]
    fn emit_new_node<N: Node + 'static, R>(
        &self,
        source: crate::Key,
        insert_node: impl FnOnce(EmitApplier<'_>, Option<NodeId>) -> (EmittedNode, R),
    ) -> (NodeId, R) {
        let trace_enabled = log::log_enabled!(target: "cranpose::compose::emit", log::Level::Trace);
        let made_parent = if trace_enabled {
            None
        } else {
            self.core.made_parent.get()
        };
        let (emitted, result) = {
            let mut applier = self.borrow_applier_fast();
            insert_node(applier.as_emit_applier(), made_parent)
        };
        let id = self.finish_emit_new_node(source, emitted, std::any::type_name::<N>());
        (id, result)
    }

    #[inline(never)]
    fn finish_emit_new_node(
        &self,
        source: crate::Key,
        emitted: EmittedNode,
        type_name: &'static str,
    ) -> NodeId {
        let (id, generation) = (emitted.id, emitted.generation);
        let parent_id = if let Some(parent) = emitted.mounted_under
            && self.parent_stack().record_made_child(parent, id)
        {
            Some(parent)
        } else {
            self.finish_unmounted_new_node(emitted, type_name)
        };
        let recorded = self.with_slot_session_mut(|slots| {
            slots.record_node_with_parent(id, generation, parent_id, source)
        });
        match recorded {
            NodeSlotUpdate::Inserted {
                id: recorded_id,
                generation: recorded_generation,
            } => {
                debug_assert_eq!(recorded_id, id, "inserted slot must record emitted node id");
                debug_assert_eq!(
                    recorded_generation, generation,
                    "inserted slot must record emitted generation"
                );
            }
            other => self.finish_non_inserted_slot_record(id, generation, other),
        }
        id
    }

    #[cold]
    #[inline(never)]
    fn finish_unmounted_new_node(
        &self,
        emitted: EmittedNode,
        type_name: &'static str,
    ) -> Option<NodeId> {
        let (id, generation) = (emitted.id, emitted.generation);
        if emitted.mounted_under.is_none()
            && log::log_enabled!(target: "cranpose::compose::emit", log::Level::Trace)
        {
            let (scope_id, scope_label) = self.trace_scope();
            log::trace!(
                target: "cranpose::compose::emit",
                "creating node #{id} (gen={generation}) as {type_name} [scope_id={scope_id} scope_label={scope_label:?}]",
            );
        }
        self.mount_made_node(id);
        self.planned_node_parent(id)
    }

    #[cold]
    #[inline(never)]
    fn finish_non_inserted_slot_record(
        &self,
        id: NodeId,
        generation: u32,
        recorded: NodeSlotUpdate,
    ) {
        match recorded {
            NodeSlotUpdate::Inserted { .. } => {}
            NodeSlotUpdate::Replaced {
                old_id,
                old_generation,
                new_id,
                new_generation,
            } => {
                debug_assert_eq!(new_id, id, "replaced slot must record emitted node id");
                debug_assert_eq!(
                    new_generation, generation,
                    "replaced slot must record emitted generation"
                );
                self.queue_replaced_slot_node_removal(old_id, old_generation);
            }
            NodeSlotUpdate::Reused { .. } => {
                log::warn!(
                    target: "cranpose::compose::emit",
                    "slot writer reported reuse for newly emitted node #{id}",
                );
            }
        }
    }

    // Mounts node `id`, which the pass just made, under the frame it is made
    // in: a frame the pass made takes it as it is, and joins it when it
    // closes; any other frame attaches it as it attaches a kept node.
    fn mount_made_node(&self, id: NodeId) {
        let made_parent = {
            let mut parent_stack = self.parent_stack();
            parent_stack
                .top_mut()
                .filter(|top| top.frame.id != id)
                .and_then(|mut top| {
                    top.frame.last_made = Some(id);
                    (top.frame.attach_mode == ParentAttachMode::Made).then(|| {
                        top.join_made_child(id);
                        top.frame.id
                    })
                })
        };
        if made_parent.is_none() {
            self.attach_to_parent(id);
        }
        let mut applier = self.borrow_applier();
        let Ok(node) = applier.get_mut(id) else {
            return;
        };
        match made_parent {
            Some(parent) => node.mount_under(parent, id),
            None => {
                node.set_node_id(id);
                node.mount();
            }
        }
    }

    /// Emits a node of type `N` as a child of the current parent and returns its id. The first
    /// composition at this call site calls `init` to make the node. Later compositions reuse that
    /// node and do not call `init`.
    #[track_caller]
    pub fn emit_node<N: Node + 'static>(&self, init: impl FnOnce() -> N) -> NodeId {
        let source = crate::caller_location_key();
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.emit_node_inner::<N>(source, init)
        }
        #[cfg(target_arch = "wasm32")]
        {
            let mut init = Some(init);
            self.emit_node_dyn::<N>(source, &mut || take_once(&mut init)())
        }
    }

    #[inline]
    fn emit_node_inner<N: Node + 'static>(
        &self,
        source: crate::Key,
        init: impl FnOnce() -> N,
    ) -> NodeId {
        self.emit_node_with::<N, (), ()>(
            source,
            (),
            |(), applier, mount_parent| {
                let emitted = match applier {
                    EmitApplier::Memory(memory) => memory.create_typed(init, mount_parent),
                    EmitApplier::Generic(applier) => {
                        if let Some(memory) = applier.as_memory_applier_mut() {
                            memory.create_typed(init, mount_parent)
                        } else {
                            let id = applier.create(Box::new(init()));
                            EmittedNode {
                                id,
                                generation: applier.node_generation(id),
                                mounted_under: None,
                            }
                        }
                    }
                };
                (emitted, ())
            },
            noop_on_reuse::<N> as fn((), &mut N),
        )
        .0
    }

    #[cfg(target_arch = "wasm32")]
    #[inline(never)]
    fn emit_node_dyn<N: Node + 'static>(
        &self,
        source: crate::Key,
        init: &mut dyn FnMut() -> N,
    ) -> NodeId {
        self.emit_node_inner::<N>(source, init)
    }

    /// Emits a node of type `N` as `emit_node` does, reusing a pooled node when one exists. With
    /// no pooled `N`, `init` makes a bare one in a new box. `reset` then makes the pooled or bare
    /// node, which [`RecyclableShell`] names, this emit's node, where it lies.
    #[track_caller]
    pub fn emit_recyclable_node<N: Node + 'static>(
        &self,
        init: impl FnOnce() -> N,
        reset: impl FnOnce(&mut N, RecyclableShell),
    ) -> NodeId {
        let source = crate::caller_location_key();
        self.emit_recyclable_inner(
            source,
            (),
            |()| init(),
            |(), node, shell| reset(node, shell),
            noop_on_reuse::<N> as fn((), &mut N),
        )
        .0
    }

    /// Emits a recyclable node of type `N` and runs either `on_reuse` or `on_new` on it under the
    /// same applier borrow, passing `state` to whichever branch runs: `on_reuse` updates an
    /// existing node in place without a second lookup, while `on_new` initializes a fresh or
    /// pooled shell created by `init` when the pool is empty.
    ///
    /// Because `on_new` and `on_reuse` hold an active mutable reference directly into the
    /// applier's storage, they cannot compose or reenter the applier (doing so panics); callers
    /// that need follow-up composition or applier work should return an action `R` and run it
    /// after this call returns.
    #[track_caller]
    pub fn emit_recyclable_node_with<N: Node + 'static, S, R>(
        &self,
        state: S,
        init: impl FnOnce(&mut S) -> N,
        on_new: impl FnOnce(S, &mut N, RecyclableShell) -> R,
        on_reuse: impl FnOnce(S, &mut N) -> R,
    ) -> (NodeId, R) {
        let source = crate::caller_location_key();
        self.emit_recyclable_inner(source, state, init, on_new, on_reuse)
    }

    /// Stores a virtual node ([`Node::is_virtual`]) directly in the applier's typed storage when
    /// available, assigns its id, and returns that id.
    pub fn create_virtual_node_typed<N: Node + 'static>(&self, init: impl FnOnce() -> N) -> NodeId {
        let mut applier = self.borrow_applier();
        if let Some(memory) = applier.as_memory_applier_mut() {
            return memory.create_virtual_typed(init);
        }
        drop(applier);
        self.create_virtual_node(Box::new(init()))
    }

    #[inline]
    fn emit_recyclable_inner<N: Node + 'static, S, R>(
        &self,
        source: crate::Key,
        state: S,
        init: impl FnOnce(&mut S) -> N,
        on_new: impl FnOnce(S, &mut N, RecyclableShell) -> R,
        on_reuse: impl FnOnce(S, &mut N) -> R,
    ) -> (NodeId, R) {
        self.emit_node_with::<N, _, R>(
            source,
            (state, init, on_new, on_reuse),
            |(state, init, on_new, _), applier, mount_parent| match applier {
                EmitApplier::Memory(memory) => {
                    memory.emit_recyclable_typed(state, init, on_new, mount_parent)
                }
                EmitApplier::Generic(applier) => emit_recyclable_into_applier::<N, S, R>(
                    applier,
                    mount_parent,
                    state,
                    init,
                    on_new,
                ),
            },
            |(state, _, _, on_reuse), node| on_reuse(state, node),
        )
    }

    pub(crate) fn attach_to_parent(&self, id: NodeId) {
        if self.attach_to_current_parent(id) {
            return;
        }
        self.attach_without_parent_frame(id);
    }

    fn attach_to_current_parent(&self, id: NodeId) -> bool {
        let mut parent_stack = self.parent_stack();
        if let Some(mut top) = parent_stack.top_mut() {
            let parent_id = top.frame.id;
            let stale_root_parent = self.core.root.get() == Some(parent_id) && {
                let mut applier = self.borrow_applier();
                applier.get_mut(parent_id).is_err()
            };
            if stale_root_parent {
                parent_stack.pop();
                self.core.made_parent.set(parent_stack.top_made_parent());
                self.set_root(None);
            } else {
                if parent_id == id {
                    return true;
                }
                let joined = top.join_kept_child(id);
                self.core.made_parent.set(None);
                drop(parent_stack);

                // A child where the parent held it before is already attached
                // to the parent: its node needs no visit.
                if joined.attached_before {
                    debug_assert!(
                        self.borrow_applier()
                            .get_mut(id)
                            .map_or(true, |node| node.parent().is_none_or(|p| p == parent_id)),
                        "a parent's previous child must name no other parent"
                    );
                } else {
                    let mut applier = self.borrow_applier();
                    if let Ok(child_node) = applier.get_mut(id) {
                        child_node.set_parent_for_bubbling(parent_id);
                    }
                }
                if joined.attach_mode == ParentAttachMode::ImmediateAppend {
                    self.queue_command(Command::AttachChild {
                        parent_id,
                        child_id: id,
                        place: ChildPlace::Last,
                        bubble: DirtyBubble::LAYOUT_AND_MEASURE,
                    });
                }
                return true;
            }
        }
        false
    }

    fn attach_without_parent_frame(&self, id: NodeId) {
        let existing_parent = {
            let applier = self.borrow_applier();
            applier.get_ref(id).ok().and_then(Node::parent)
        };
        let _: Option<NodeId> = self.attach_reused_without_parent_frame(id, existing_parent);
    }

    /// Runs `f` on the node `id` as an `N`. Returns an error if the node does not exist or is not
    /// an `N`. Because `f` holds an active applier borrow, it cannot compose or reenter the
    /// applier (doing so panics).
    pub fn with_node_mut<N: Node + 'static, R>(
        &self,
        id: NodeId,
        f: impl FnOnce(&mut N) -> R,
    ) -> Result<R, NodeError> {
        if let Some(memory_host) = self.core.memory_applier.as_deref() {
            return memory_host.borrow_typed().with_node(id, f);
        }
        let mut applier = self.borrow_applier();
        if let Some(memory) = applier.as_memory_applier_mut() {
            return memory.with_node(id, f);
        }
        let node = applier.get_mut(id)?;
        let typed =
            node.as_any_mut()
                .downcast_mut::<N>()
                .ok_or_else(|| NodeError::TypeMismatch {
                    id,
                    expected: std::any::type_name::<N>(),
                })?;
        Ok(f(typed))
    }

    /// Makes the node `id` the parent of the nodes emitted next. Each call needs a matching
    /// `pop_parent`.
    pub fn push_parent(&self, id: NodeId) {
        let mut parent_stack = self.parent_stack();
        if parent_stack.try_push_made(id) {
            self.core.made_parent.set(Some(id));
            return;
        }
        let mut lent = parent_stack.lend_children();
        drop(parent_stack);
        self.list_held_children(id, &mut lent);
        let in_subcompose = !self.core.subcompose_stack.borrow().is_empty();
        let attach_mode = if in_subcompose || lent.holds_any() {
            ParentAttachMode::DeferredSync
        } else {
            ParentAttachMode::ImmediateAppend
        };
        self.parent_stack().push_holding(id, attach_mode, lent);
        self.core.made_parent.set(None);
    }

    fn list_held_children(&self, id: NodeId, lent: &mut LentChildren) {
        let applier = self.borrow_applier();
        let Ok(node) = applier.get_ref(id) else {
            return;
        };
        node.for_each_child(&mut |child| lent.hold(child));
    }

    /// Composes nothing under node `id`, which holds children when
    /// `holds_children`: the parent frame [`Composer::push_parent`] and
    /// [`Composer::pop_parent`] would open and close around nothing is left
    /// out where closing it would sync nothing, which is outside a
    /// subcomposition for a node that holds no children.
    pub fn compose_no_children(&self, id: NodeId, holds_children: bool) {
        if holds_children || !self.core.subcompose_stack.borrow().is_empty() {
            self.push_parent(id);
            self.pop_parent();
        }
    }

    /// Closes the parent opened by the matching `push_parent` and sets that node's children to the
    /// nodes emitted since.
    pub fn pop_parent(&self) {
        self.pop_parent_with(|memory, id, composed| {
            memory.join_made_children(id, composed);
        });
    }

    /// Closes the parent opened by the matching `push_parent` for a known node
    /// type `N`, joining freshly made children directly into its typed slab.
    pub fn pop_parent_typed<N: Node + 'static>(&self) {
        self.pop_parent_with(|memory, id, composed| {
            memory.join_made_children_typed::<N>(id, composed);
        });
    }

    #[inline]
    fn pop_parent_with(&self, join_made: impl FnOnce(&mut MemoryApplier, NodeId, &[NodeId])) {
        let mut parent_stack = self.parent_stack();
        let Some(top) = parent_stack.top_mut() else {
            return;
        };
        let id = top.frame.id;
        let composed = top.composed();
        if log::log_enabled!(target: "cranpose::compose::parent", log::Level::Trace) {
            self.trace_pop_parent(id, top.held(), composed);
        }
        match top.frame.attach_mode {
            ParentAttachMode::Made if !composed.is_empty() => {
                if let Some(memory_host) = self.core.memory_applier.as_deref() {
                    join_made(&mut memory_host.borrow_typed(), id, composed);
                } else {
                    join_made_children(&mut *self.borrow_applier(), id, composed);
                }
            }
            ParentAttachMode::DeferredSync => {
                self.pop_deferred_parent(id, top.held(), composed);
            }
            ParentAttachMode::Made | ParentAttachMode::ImmediateAppend => {}
        }
        parent_stack.pop();
        self.core.made_parent.set(parent_stack.top_made_parent());
    }

    #[cold]
    #[inline(never)]
    fn trace_pop_parent(&self, id: NodeId, held: &[NodeId], composed: &[NodeId]) {
        log::trace!(
            target: "cranpose::compose::parent",
            "pop_parent: node #{id}, held {held:?}, composed {composed:?}"
        );
    }

    #[cold]
    #[inline(never)]
    fn pop_deferred_parent(&self, id: NodeId, held: &[NodeId], composed: &[NodeId]) {
        let kept = !held.is_empty() && composed == held;
        self.queue_child_sync(id, (!kept).then_some(composed));
    }

    pub(crate) fn take_commands(&self) -> PassCommands {
        self.core.commands.take()
    }

    /// Applies any pending applier commands and runtime updates.
    ///
    /// This is useful during measure-time subcomposition to ensure newly created
    /// nodes are available for measurement before the full composition is committed.
    pub fn apply_pending_commands(&self) -> Result<(), NodeError> {
        if let Some(err) = self.take_latched_error() {
            let host = self.active_slots_host();
            self.park_disposals_after_error(&host);
            return Err(err);
        }
        if !self.core.commands.borrow().has_work() && !self.core.runtime.has_node_updates() {
            return Ok(());
        }
        let children_before = self.children_before_place()?;
        let mut commands = self.take_commands();
        let host = self.active_slots_host();
        let runtime_handle = self.runtime_handle();
        let result = commands.apply_batch(&crate::ApplyBatchContext {
            applier_host: &self.core.applier,
            shared_state: &self.core.shared_state,
            root_host: &host,
            outside_runtime: Some(&runtime_handle),
        });
        // The pass goes on queueing: hand it back the storage just applied.
        let mut queued = self.core.commands.borrow_mut();
        if !queued.has_work() {
            std::mem::swap(&mut *queued, &mut commands);
        }
        drop(queued);
        if let Some(children_before) = children_before {
            self.place_after_disposals(&children_before);
        }
        if result.is_err() && !host.has_active_pass() {
            host.abandon_after_apply_failure();
        }
        result
    }

    /// Queues `effect` to run after this pass has applied its node changes.
    pub fn register_side_effect(&self, effect: impl FnOnce() + 'static) {
        self.queue_side_effect(Box::new(effect));
    }

    /// Removes and returns the side effects queued during this pass.
    pub fn take_side_effects(&self) -> Vec<Box<dyn FnOnce()>> {
        std::mem::take(&mut *self.side_effects_mut())
    }

    pub(crate) fn root(&self) -> Option<NodeId> {
        self.core.root.get()
    }

    pub(crate) fn set_root(&self, node: Option<NodeId>) {
        self.core.root.set(node);
    }
}

#[cold]
#[inline(never)]
fn reuse_in_generic_applier<N: Node + 'static>(
    applier: &mut dyn Applier,
    id: NodeId,
    generation: u32,
) -> Option<&mut N> {
    if applier.node_generation(id) != generation {
        return None;
    }
    applier
        .get_mut(id)
        .ok()
        .and_then(|node| node.as_any_mut().downcast_mut::<N>())
}

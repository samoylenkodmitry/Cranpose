use std::any::TypeId;

use smallvec::SmallVec;

use crate::{
    Applier, CHILD_LIST_INLINE, ChildList, ChildPlace, Command, Composer, DirtyBubble,
    MutableState, Node, NodeError, NodeId, OwnedMutableState, ParentAttachMode, ParentFrame,
    PassCommands, RecyclableEmit, RecyclableShell, debug_scope_label, join_made_children,
    memory_applier::EmittedNode, slot::NodeSlotUpdate,
};

#[derive(Clone, Copy)]
enum ReusedParent {
    Attached(Option<NodeId>),
    WithoutFrame(Option<NodeId>),
}

#[cold]
#[inline(never)]
fn once_closure_reentered() -> ! {
    unreachable!()
}

#[inline]
fn take_once<T>(slot: &mut Option<T>) -> T {
    match slot.take() {
        Some(value) => value,
        None => once_closure_reentered(),
    }
}

#[expect(clippy::multiple_inherent_impl, reason = "one file per concern")]
impl Composer {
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
        insert_node: impl FnOnce(S, &mut dyn Applier, Option<NodeId>) -> (EmittedNode, R),
        on_reuse: impl FnOnce(S, &mut N) -> R,
    ) -> (NodeId, R) {
        let mut skip = 0;
        loop {
            let Some(found) =
                self.with_slot_session_mut(|slots| slots.peek_node_record_by_source(source, skip))
            else {
                return self.emit_new_node::<N, R>(source, |applier, mount_parent| {
                    insert_node(state, applier, mount_parent)
                });
            };
            let id = found.id;
            let stale_root = self.stale_root_parent_id();
            let mut applier = self.borrow_applier();
            if let Some(root_parent) = stale_root
                && applier.get_ref(root_parent).is_err()
            {
                self.pop_stale_root_parent();
            }
            let node = if let Some(memory) = applier.as_memory_applier_mut() {
                memory
                    .typed_mut_with_generation::<N>(id)
                    .and_then(|(node, generation)| (generation == found.generation).then_some(node))
            } else {
                reuse_in_generic_applier::<N>(&mut *applier, id, found.generation)
            };
            let Some(node) = node else {
                skip += 1;
                continue;
            };
            if log::log_enabled!(target: "cranpose::compose::emit", log::Level::Trace) {
                self.trace_reused_node::<N>(id);
            }
            let parent = self.attach_reused_node(id, node);
            let result = on_reuse(state, node);
            drop(applier);
            self.finish_reused_node(found, parent, source);
            return (id, result);
        }
    }

    #[cfg_attr(target_arch = "wasm32", inline(never))]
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
        let recorded =
            self.with_slot_session_mut(|slots| slots.adopt_node_record(found, parent_id, source));
        self.finish_adopted_slot_record(id, found.generation, recorded);
    }

    #[inline]
    fn stale_root_parent_id(&self) -> Option<NodeId> {
        let root = self.core.root.get()?;
        let top = self.parent_stack().last().map(|frame| frame.id)?;
        (top == root).then_some(root)
    }

    #[cold]
    #[inline(never)]
    fn pop_stale_root_parent(&self) {
        self.parent_stack().pop();
        self.set_root(None);
    }

    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    #[cfg_attr(target_arch = "wasm32", inline(never))]
    fn attach_reused_node(&self, id: NodeId, node: &mut dyn Node) -> ReusedParent {
        let mut parent_stack = self.parent_stack();
        if let Some(frame) = parent_stack.last_mut() {
            let parent_id = frame.id;
            let synthetic_root = frame.synthetic_root;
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
            if frame.attach_mode == ParentAttachMode::Made {
                frame.attach_mode = ParentAttachMode::DeferredSync;
            }
            let attach_mode = frame.attach_mode;
            let attached_before = frame.previous.get(frame.new_children.len()) == Some(&id);
            if matches!(attach_mode, ParentAttachMode::DeferredSync) {
                frame.new_children.push(id);
            }
            drop(parent_stack);

            if attached_before {
                debug_assert!(
                    node.parent().is_none_or(|p| p == parent_id),
                    "a parent's previous child must name no other parent"
                );
            } else {
                node.set_parent_for_bubbling(parent_id);
            }
            if matches!(attach_mode, ParentAttachMode::ImmediateAppend) {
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
        ReusedParent::WithoutFrame(node.parent())
    }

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
        match recorded {
            NodeSlotUpdate::Reused {
                id: recorded_id,
                generation,
            } => {
                debug_assert_eq!(recorded_id, id, "adopted slot must keep node id");
                debug_assert_eq!(
                    generation, expected_generation,
                    "adopted slot must keep node generation"
                );
            }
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
    #[inline]
    fn made_parent_hint(&self) -> Option<NodeId> {
        let parent_stack = self.core.parent_stack.borrow();
        parent_stack
            .last()
            .filter(|frame| frame.attach_mode == ParentAttachMode::Made)
            .map(|frame| frame.id)
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[inline(never)]
    fn emit_new_node<N: Node + 'static, R>(
        &self,
        source: crate::Key,
        insert_node: impl FnOnce(&mut dyn Applier, Option<NodeId>) -> (EmittedNode, R),
    ) -> (NodeId, R) {
        let trace_enabled = log::log_enabled!(target: "cranpose::compose::emit", log::Level::Trace);
        let made_parent = (!trace_enabled).then(|| self.made_parent_hint()).flatten();
        let (emitted, result) = {
            let mut applier = self.borrow_applier();
            insert_node(&mut *applier, made_parent)
        };
        let id = self.finish_emit_new_node(source, emitted, std::any::type_name::<N>());
        (id, result)
    }

    #[cfg(target_arch = "wasm32")]
    #[inline]
    fn emit_new_node<N: Node + 'static, R>(
        &self,
        source: crate::Key,
        insert_node: impl FnOnce(&mut dyn Applier, Option<NodeId>) -> (EmittedNode, R),
    ) -> (NodeId, R) {
        let mut insert_node = Some(insert_node);
        let mut outcome = None;
        let id = self.emit_new_node_dyn(
            source,
            std::any::type_name::<N>(),
            &mut |applier, made_parent| {
                let (emitted, result) = take_once(&mut insert_node)(applier, made_parent);
                outcome = Some(result);
                emitted
            },
        );
        (id, take_once(&mut outcome))
    }

    #[cfg(target_arch = "wasm32")]
    #[inline(never)]
    fn emit_new_node_dyn(
        &self,
        source: crate::Key,
        type_name: &'static str,
        insert_node: &mut dyn FnMut(&mut dyn Applier, Option<NodeId>) -> EmittedNode,
    ) -> NodeId {
        let trace_enabled = log::log_enabled!(target: "cranpose::compose::emit", log::Level::Trace);
        let made_parent = (!trace_enabled).then(|| self.made_parent_hint()).flatten();
        let emitted = {
            let mut applier = self.borrow_applier();
            insert_node(&mut *applier, made_parent)
        };
        self.finish_emit_new_node(source, emitted, type_name)
    }

    #[inline(never)]
    fn finish_emit_new_node(
        &self,
        source: crate::Key,
        emitted: EmittedNode,
        type_name: &'static str,
    ) -> NodeId {
        let (id, generation) = (emitted.id, emitted.generation);
        let parent_id = if let Some(parent) = emitted.mounted_under {
            let mut parent_stack = self.parent_stack();
            let attached = parent_stack
                .last_mut()
                .filter(|frame| frame.id == parent && frame.attach_mode == ParentAttachMode::Made)
                .map(|frame| {
                    frame.last_made = Some(id);
                    frame.new_children.push(id);
                    frame.id
                });
            drop(parent_stack);
            if attached.is_some() {
                Some(parent)
            } else {
                self.mount_made_node(id);
                self.planned_node_parent(id)
            }
        } else {
            if log::log_enabled!(target: "cranpose::compose::emit", log::Level::Trace) {
                let (scope_id, scope_label) = self.trace_scope();
                log::trace!(
                    target: "cranpose::compose::emit",
                    "creating node #{id} (gen={generation}) as {type_name} [scope_id={scope_id} scope_label={scope_label:?}]",
                );
            }
            self.mount_made_node(id);
            self.planned_node_parent(id)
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
        id
    }

    // Mounts node `id`, which the pass just made, under the frame it is made
    // in: a frame the pass made takes it as it is, and joins it when it
    // closes; any other frame attaches it as it attaches a kept node.
    fn mount_made_node(&self, id: NodeId) {
        let made_parent = {
            let mut parent_stack = self.parent_stack();
            parent_stack
                .last_mut()
                .filter(|frame| frame.id != id)
                .and_then(|frame| {
                    frame.last_made = Some(id);
                    (frame.attach_mode == ParentAttachMode::Made).then(|| {
                        frame.new_children.push(id);
                        frame.id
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
        self.emit_node_with::<N, _, ()>(
            source,
            init,
            |init, applier, mount_parent| {
                let emitted = if let Some(memory) = applier.as_memory_applier_mut() {
                    memory.create_typed(init, mount_parent)
                } else {
                    let id = applier.create(Box::new(init()));
                    EmittedNode {
                        id,
                        generation: applier.node_generation(id),
                        mounted_under: None,
                    }
                };
                (emitted, ())
            },
            |_, _| {},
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
        self.emit_recyclable_at(source, init, |node, emit| {
            if let RecyclableEmit::New(shell) = emit {
                reset(node, shell);
            }
        })
        .0
    }

    /// Emits a recyclable node of type `N` and runs `configure` on it under the same applier
    /// borrow: [`RecyclableEmit::Reused`] updates an existing node in place without a second
    /// lookup, while [`RecyclableEmit::New`] initializes a fresh or pooled shell.
    ///
    /// Because `configure` holds an active mutable reference directly into the applier's storage,
    /// it cannot compose or reenter the applier (doing so panics); callers that need follow-up
    /// composition or applier work should return an action `R` and run it after this call returns.
    #[track_caller]
    pub fn emit_recyclable_node_with<N: Node + 'static, R>(
        &self,
        init: impl FnOnce() -> N,
        configure: impl FnOnce(&mut N, RecyclableEmit) -> R,
    ) -> (NodeId, R) {
        let source = crate::caller_location_key();
        self.emit_recyclable_at(source, init, configure)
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
    fn emit_recyclable_inner<N: Node + 'static, R>(
        &self,
        source: crate::Key,
        init: impl FnOnce() -> N,
        configure: impl FnOnce(&mut N, RecyclableEmit) -> R,
    ) -> (NodeId, R) {
        self.emit_node_with::<N, _, R>(
            source,
            (init, configure),
            |(init, configure), applier, mount_parent| {
                let mut outcome = None;
                let emitted = emit_recyclable_into_applier::<N>(
                    applier,
                    mount_parent,
                    init,
                    |node, shell| {
                        outcome = Some(configure(node, RecyclableEmit::New(shell)));
                    },
                );
                (emitted, take_once(&mut outcome))
            },
            |(_, configure), node| configure(node, RecyclableEmit::Reused),
        )
    }

    #[cfg(target_arch = "wasm32")]
    #[inline(never)]
    fn emit_recyclable_dyn<N: Node + 'static>(
        &self,
        source: crate::Key,
        init: &mut dyn FnMut() -> N,
        configure: &mut dyn FnMut(&mut N, RecyclableEmit),
    ) -> NodeId {
        self.emit_recyclable_inner::<N, ()>(source, init, configure)
            .0
    }

    #[inline]
    fn emit_recyclable_at<N: Node + 'static, R>(
        &self,
        source: crate::Key,
        init: impl FnOnce() -> N,
        configure: impl FnOnce(&mut N, RecyclableEmit) -> R,
    ) -> (NodeId, R) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.emit_recyclable_inner::<N, R>(source, init, configure)
        }
        #[cfg(target_arch = "wasm32")]
        {
            let mut init = Some(init);
            let mut configure = Some(configure);
            let mut outcome = None;
            let id = self.emit_recyclable_dyn::<N>(
                source,
                &mut || take_once(&mut init)(),
                &mut |node, emit| {
                    outcome = Some(take_once(&mut configure)(node, emit));
                },
            );
            (id, take_once(&mut outcome))
        }
    }

    pub(crate) fn attach_to_parent(&self, id: NodeId) {
        if self.attach_to_current_parent(id) {
            return;
        }
        self.attach_without_parent_frame(id);
    }

    fn attach_to_current_parent(&self, id: NodeId) -> bool {
        let mut parent_stack = self.parent_stack();
        if let Some(parent_id) = parent_stack.last().map(|frame| frame.id) {
            let stale_root_parent = self.core.root.get() == Some(parent_id) && {
                let mut applier = self.borrow_applier();
                applier.get_mut(parent_id).is_err()
            };
            if stale_root_parent {
                parent_stack.pop();
                self.set_root(None);
            } else {
                let Some(frame) = parent_stack.last_mut() else {
                    return false;
                };
                if parent_id == id {
                    return true;
                }
                // A node the pass did not make joins a frame the pass made:
                // the frame syncs its children as a kept node's frame does.
                if frame.attach_mode == ParentAttachMode::Made {
                    frame.attach_mode = ParentAttachMode::DeferredSync;
                }
                let attach_mode = frame.attach_mode;
                // A child where the parent held it before is already attached
                // to the parent: its node needs no visit.
                let attached_before = frame.previous.get(frame.new_children.len()) == Some(&id);
                if matches!(attach_mode, ParentAttachMode::DeferredSync) {
                    frame.new_children.push(id);
                }
                drop(parent_stack);

                if attached_before {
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
                if matches!(attach_mode, ParentAttachMode::ImmediateAppend) {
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
        let made = self
            .parent_stack()
            .last_mut()
            .is_some_and(|frame| frame.last_made.take() == Some(id));
        if made {
            self.parent_stack().push(ParentFrame {
                id,
                previous: SmallVec::new(),
                new_children: ChildList::new(),
                attach_mode: ParentAttachMode::Made,
                synthetic_root: false,
                last_made: None,
            });
            return;
        }
        let in_subcompose = !self.core.subcompose_stack.borrow().is_empty();

        let previous = self.get_node_children(id);
        let attach_mode = if in_subcompose || !previous.is_empty() {
            ParentAttachMode::DeferredSync
        } else {
            ParentAttachMode::ImmediateAppend
        };
        // A pass mostly composes as many children as the node held: a list
        // past its inline room takes their room at once and does not grow
        // child by child.
        let new_children = if previous.len() > CHILD_LIST_INLINE {
            ChildList::with_capacity(previous.len())
        } else {
            ChildList::new()
        };

        self.parent_stack().push(ParentFrame {
            id,
            previous,
            new_children,
            attach_mode,
            synthetic_root: false,
            last_made: None,
        });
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
        let frame_opt = {
            let mut stack = self.parent_stack();
            stack.pop()
        };
        if let Some(frame) = frame_opt {
            let ParentFrame {
                id,
                previous,
                new_children,
                attach_mode,
                synthetic_root: _synthetic_root,
                last_made: _,
            } = frame;

            log::trace!(target: "cranpose::compose::parent", "pop_parent: node #{id}");
            log::trace!(
                target: "cranpose::compose::parent",
                "previous children: {previous:?}"
            );
            log::trace!(
                target: "cranpose::compose::parent",
                "new children: {new_children:?}"
            );
            match attach_mode {
                ParentAttachMode::Made => {
                    join_made_children(&mut *self.borrow_applier(), id, &new_children);
                }
                ParentAttachMode::DeferredSync => {
                    // Children composed as the parent held them need no sync
                    // of their list, only the parent's settling. An empty
                    // list still syncs: it removes what the parent took
                    // since, as a subcomposition's slot host may.
                    let kept = !previous.is_empty() && new_children == previous;
                    let expected_children = (!kept).then_some(new_children);
                    self.queue_command(Command::SyncChildren {
                        parent_id: id,
                        expected_children,
                    });
                }
                ParentAttachMode::ImmediateAppend => {}
            }
        }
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

#[inline]
fn emit_recyclable_into_applier<N: Node + 'static>(
    applier: &mut dyn Applier,
    mount_parent: Option<NodeId>,
    init: impl FnOnce() -> N,
    reset: impl FnOnce(&mut N, RecyclableShell),
) -> EmittedNode {
    if let Some(memory) = applier.as_memory_applier_mut() {
        return memory.emit_recyclable_typed(init, reset, mount_parent);
    }
    let mut init = Some(init);
    let mut reset = Some(reset);
    emit_recyclable_fallback(
        applier,
        &mut || take_once(&mut init)(),
        &mut |node, shell| {
            if let Some(f) = reset.take() {
                f(node, shell);
            }
        },
    )
}

#[cold]
#[inline(never)]
fn emit_recyclable_fallback<N: Node + 'static>(
    applier: &mut dyn Applier,
    init: &mut dyn FnMut() -> N,
    reset: &mut dyn FnMut(&mut N, RecyclableShell),
) -> EmittedNode {
    let key = TypeId::of::<N>();
    if let Some(mut recycled) = applier.take_recycled_node(key) {
        if let Some(typed) = recycled.node_mut().as_any_mut().downcast_mut::<N>() {
            reset(typed, RecyclableShell::Pooled);
            let (stable_id, node, origin) = recycled.into_parts();
            let insertion = applier.insert_recycled_node_or_create(stable_id, node);
            if let Some(error) = insertion.fallback_error.as_ref() {
                log::warn!(
                    target: "cranpose::compose::emit",
                    "discarding stale recycled stable id #{stable_id}: {error}",
                );
            }
            applier.set_recycled_node_origin(insertion.id, origin);
            return EmittedNode {
                id: insertion.id,
                generation: applier.node_generation(insertion.id),
                mounted_under: None,
            };
        }
        log::warn!(
            target: "cranpose::compose::emit",
            "discarding recycled node shell with mismatched type for {}",
            std::any::type_name::<N>(),
        );
    }

    // The box comes first, so `init` can make the node in it.
    let mut node = Box::write(Box::new_uninit(), init());
    applier.record_fresh_recyclable_creation(key);
    reset(&mut node, RecyclableShell::Fresh);
    let id = applier.create(node);
    EmittedNode {
        id,
        generation: applier.node_generation(id),
        mounted_under: None,
    }
}

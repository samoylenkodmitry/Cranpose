use std::any::TypeId;

use smallvec::SmallVec;

use crate::{
    Applier, CHILD_LIST_INLINE, ChildList, Command, CommandQueue, Composer, DirtyBubble,
    MutableState, Node, NodeError, NodeId, OwnedMutableState, ParentAttachMode, ParentFrame,
    RecyclableShell, debug_scope_label, join_made_children, memory_applier::EmittedNode,
    recompose::RecomposeChildCursor, slot::NodeSlotUpdate,
};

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
        let current_generation = self.borrow_applier().node_generation(old_id);
        if current_generation != old_generation {
            log::trace!(
                target: "cranpose::compose::emit",
                "skipping stale replacement cleanup for node #{old_id} (slot_generation={old_generation} current_generation={current_generation})",
            );
            return;
        }

        log::trace!(
            target: "cranpose::compose::emit",
            "removing replaced node #{old_id} (generation={old_generation})",
        );
        self.commands_mut().push(Command::RemoveNode { id: old_id });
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

    fn emit_node_with<N: Node + 'static>(
        &self,
        source: crate::Key,
        insert_node: impl FnOnce(&mut dyn Applier, Option<NodeId>) -> EmittedNode,
    ) -> NodeId {
        let adopted = {
            let mut skip = 0;
            loop {
                let Some(found) = self
                    .with_slot_session_mut(|slots| slots.peek_node_record_by_source(source, skip))
                else {
                    break None;
                };
                let (type_ok, gen_ok) = {
                    let mut applier = self.borrow_applier();
                    let gen_ok = applier.node_generation(found.id) == found.generation;
                    let type_ok = match applier.get_mut(found.id) {
                        Ok(node) => node.as_any_mut().downcast_ref::<N>().is_some(),
                        Err(_) => false,
                    };
                    (type_ok, gen_ok)
                };
                if type_ok && gen_ok {
                    break Some(found);
                }
                skip += 1;
            }
        };

        let Some(found) = adopted else {
            return self.emit_new_node::<N>(source, insert_node);
        };
        let id = found.id;
        if log::log_enabled!(target: "cranpose::compose::emit", log::Level::Trace) {
            self.trace_reused_node::<N>(id);
        }
        self.attach_to_parent(id);
        let parent_id = self.planned_node_parent(id);
        let recorded =
            self.with_slot_session_mut(|slots| slots.adopt_node_record(found, parent_id, source));
        match recorded {
            NodeSlotUpdate::Reused {
                id: recorded_id,
                generation,
            } => {
                debug_assert_eq!(recorded_id, id);
                debug_assert_eq!(generation, found.generation);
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
        id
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

    #[inline(never)]
    fn emit_new_node<N: Node + 'static>(
        &self,
        source: crate::Key,
        insert_node: impl FnOnce(&mut dyn Applier, Option<NodeId>) -> EmittedNode,
    ) -> NodeId {
        let trace_enabled = log::log_enabled!(target: "cranpose::compose::emit", log::Level::Trace);
        let made_parent = (!trace_enabled).then(|| self.made_parent_hint()).flatten();
        let emitted = {
            let mut applier = self.borrow_applier();
            insert_node(&mut *applier, made_parent)
        };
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
            if trace_enabled {
                let (scope_id, scope_label) = self.trace_scope();
                log::trace!(
                    target: "cranpose::compose::emit",
                    "creating node #{} (gen={}) as {} [scope_id={} scope_label={:?}]",
                    id,
                    generation,
                    std::any::type_name::<N>(),
                    scope_id,
                    scope_label,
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
                debug_assert_eq!(recorded_id, id);
                debug_assert_eq!(recorded_generation, generation);
            }
            NodeSlotUpdate::Replaced {
                old_id,
                old_generation,
                new_id,
                new_generation,
            } => {
                debug_assert_eq!(new_id, id);
                debug_assert_eq!(new_generation, generation);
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
        self.emit_node_with::<N>(source, |applier, mount_parent| {
            if let Some(memory) = applier.as_memory_applier_mut() {
                return memory.create_typed(init, mount_parent);
            }
            let id = applier.create(Box::new(init()));
            EmittedNode {
                id,
                generation: applier.node_generation(id),
                mounted_under: None,
            }
        })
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
        self.emit_node_with::<N>(source, |applier, mount_parent| {
            if let Some(memory) = applier.as_memory_applier_mut() {
                return memory.emit_recyclable_typed(init, reset, mount_parent);
            }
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
        })
    }

    fn skip_recompose_child(&self) {
        let cursor = match self.core.recompose_child_cursor.get() {
            RecomposeChildCursor::After { first, placed } => RecomposeChildCursor::After {
                first,
                placed: placed + 1,
            },
            RecomposeChildCursor::At(index) => RecomposeChildCursor::At(index + 1),
            RecomposeChildCursor::Unknown => return,
        };
        self.core.recompose_child_cursor.set(cursor);
    }

    fn next_recompose_insert_index(&self) -> Option<usize> {
        let RecomposeChildCursor::At(index) = self.resolve_recompose_child_cursor() else {
            return None;
        };
        self.core
            .recompose_child_cursor
            .set(RecomposeChildCursor::At(index + 1));
        Some(index)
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
                    self.commands_mut().push(Command::AttachChild {
                        parent_id,
                        child_id: id,
                        insert_index: None,
                        bubble: DirtyBubble::LAYOUT_AND_MEASURE,
                    });
                }
                return true;
            }
        }
        false
    }

    fn attach_without_parent_frame(&self, id: NodeId) {
        let in_subcompose = !self.subcompose_stack().is_empty();
        if in_subcompose {
            let has_parent = {
                let mut applier = self.borrow_applier();
                applier
                    .get_mut(id)
                    .is_ok_and(|node| node.parent().is_some())
            };

            if !has_parent {
                let mut subcompose_stack = self.subcompose_stack();
                if let Some(frame) = subcompose_stack.last_mut() {
                    frame.nodes.push(id);
                }
            }
            return;
        }

        if let Some(parent_hint) = self.core.recompose_parent_hint.get() {
            if parent_hint == id {
                debug_assert_ne!(
                    parent_hint, id,
                    "a node cannot be attached as its own parent"
                );
                return;
            }
            let parent_status = {
                let mut applier = self.borrow_applier();
                applier.get_mut(id).map_or(None, |node| node.parent())
            };
            match parent_status {
                Some(existing) if existing == parent_hint => {
                    self.skip_recompose_child();
                }
                None => {
                    let insert_index = self.next_recompose_insert_index();
                    self.commands_mut().push(Command::AttachChild {
                        parent_id: parent_hint,
                        child_id: id,
                        insert_index,
                        bubble: DirtyBubble::LAYOUT_AND_MEASURE,
                    });
                }
                Some(_) => {}
            }
            return;
        }

        let has_parent = {
            let mut applier = self.borrow_applier();
            applier
                .get_mut(id)
                .is_ok_and(|node| node.parent().is_some())
        };
        if has_parent {
            return;
        }

        self.set_root(Some(id));
    }

    /// Runs `f` on the node `id` as an `N`. Returns an error if the node does not exist or is not
    /// an `N`.
    pub fn with_node_mut<N: Node + 'static, R>(
        &self,
        id: NodeId,
        f: impl FnOnce(&mut N) -> R,
    ) -> Result<R, NodeError> {
        let mut applier = self.borrow_applier();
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
                    self.commands_mut().push(Command::SyncChildren {
                        parent_id: id,
                        expected_children,
                    });
                }
                ParentAttachMode::ImmediateAppend => {}
            }
        }
    }

    pub(crate) fn take_commands(&self) -> CommandQueue {
        std::mem::take(&mut *self.commands_mut())
    }

    #[inline]
    pub(crate) fn shared_state(&self) -> &crate::composer::ComposerRuntimeState {
        &self.core.shared_state
    }

    pub(crate) fn with_commands<R>(&self, f: impl FnOnce(&mut CommandQueue) -> R) -> R {
        f(&mut self.commands_mut())
    }

    /// Applies any pending applier commands and runtime updates.
    ///
    /// This is useful during measure-time subcomposition to ensure newly created
    /// nodes are available for measurement before the full composition is committed.
    pub fn apply_pending_commands(&self) -> Result<(), NodeError> {
        self.resolve_recompose_child_cursor();
        if self.core.commands.borrow().len() != 0 || self.core.runtime.has_updates() {
            let mut commands = self.take_commands();
            let runtime_handle = self.runtime_handle();
            let result = {
                let mut applier = self.borrow_applier();
                let mut result = commands.apply(&mut *applier);
                if result.is_ok() {
                    for update in runtime_handle.take_updates() {
                        if let Err(err) = update.apply(&mut *applier) {
                            result = Err(err);
                            break;
                        }
                    }
                }
                result
            };
            // The pass goes on queueing: hand it back the storage just applied.
            let mut queued = self.commands_mut();
            if queued.len() == 0 {
                std::mem::swap(&mut *queued, &mut commands);
            }
            drop(queued);
            if result.is_err() {
                let host = self.active_slots_host();
                if !host.has_active_pass() {
                    host.abandon_after_apply_failure();
                }
                return result;
            }
        }
        if self.core.shared_state.has_pending_disposal_hosts() {
            crate::composer::detach::flush_pending_host_disposals(
                &*self.core.applier,
                &self.core.shared_state,
                &self.core.slots,
                crate::composer::detach::HostDisposalFlush::Skip,
            )?;
        }
        Ok(())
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

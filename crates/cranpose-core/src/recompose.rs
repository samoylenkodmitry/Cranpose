use smallvec::SmallVec;

use crate::{
    ChildPlace, Command, Composer, ComposerCore, DirtyBubble, NodeError, NodeId, RecomposeScope,
    debug_scope_invalidation_sources, debug_scope_label,
    slot::{RootBefore, SlotWriteSession},
};

// Where the first root that the open group emits goes in `parent_hint`:
// before the first root that the group holds, or after what the composition
// emitted there before the group when it holds none.
fn place_of_open_group(slots: &SlotWriteSession<'_>, parent_hint: Option<NodeId>) -> ChildPlace {
    let Some(parent) = parent_hint else {
        return ChildPlace::Last;
    };
    match slots.open_group_first_root_node() {
        Some(first) => ChildPlace::Before(first),
        None => place_after_root_before(slots, parent),
    }
}

// Where the first root of the open group goes when it holds none yet.
#[cold]
#[inline(never)]
fn place_after_root_before(slots: &SlotWriteSession<'_>, parent: NodeId) -> ChildPlace {
    match slots.open_group_root_before(parent) {
        Some(RootBefore::Node(previous)) => ChildPlace::After(previous),
        Some(RootBefore::Nothing) => ChildPlace::First,
        None => ChildPlace::Last,
    }
}

#[expect(clippy::multiple_inherent_impl, reason = "one file per concern")]
impl Composer {
    fn begin_scope_group(&self, scope: &RecomposeScope) -> Option<ChildPlace> {
        let parent_hint = scope.parent_hint();
        let started = self.with_slot_session_mut(|slots| {
            slots
                .begin_recompose_at_scope(scope)
                .map(|group| (group, place_of_open_group(slots, parent_hint)))
        });
        log::trace!(
            target: "cranpose::compose::recompose",
            "scope_id={} label={:?} started_at={:?} sources={:?}",
            scope.id(),
            debug_scope_label(scope.id()),
            started.map(|(group, _)| group),
            debug_scope_invalidation_sources(scope.id()),
        );
        started.map(|(_, place)| place)
    }

    // The children ahead of the place of the next node, when it lies before
    // a node that the disposals of the batch may drop.
    pub(crate) fn children_before_place(&self) -> Result<Option<Vec<NodeId>>, NodeError> {
        let (ChildPlace::Before(next), Some(parent)) = (
            self.core.recompose_place.get(),
            self.core.recompose_parent_hint.get(),
        ) else {
            return Ok(None);
        };
        self.flush_pending_commands_large()?;
        let mut children = SmallVec::<[NodeId; 8]>::new();
        self.borrow_applier()
            .get_mut(parent)?
            .collect_owned_children_into(&mut children);
        Ok(children
            .iter()
            .position(|&child| child == next)
            .map(|index| children[..index].to_vec()))
    }

    // Names the place of the next node again after the disposals: after the
    // last of the children ahead of it that stayed.
    pub(crate) fn place_after_disposals(&self, children_before: &[NodeId]) {
        let Some(parent) = self.core.recompose_parent_hint.get() else {
            return;
        };
        let mut applier = self.borrow_applier();
        let place = applier.get_mut(parent).map_or(ChildPlace::Last, |parent| {
            children_before
                .iter()
                .rev()
                .find(|&&child| parent.owned_child_index(child).is_some())
                .map_or(ChildPlace::First, |&child| ChildPlace::After(child))
        });
        self.core.recompose_place.set(place);
    }

    // A derivation's callback derives its value again from the derived
    // state it holds and reads no slot: it runs without its group, with its
    // scope current for the states it reads to subscribe.
    fn rerun_derivation(&self, scope: &RecomposeScope) {
        self.scope_stack()
            .push(crate::composer::ScopeFrame::Made(scope.clone()));
        let saved_locals = self.replace_local_stack(scope.local_stack());
        scope.run_recompose(self);
        let _prev = self.replace_local_stack(saved_locals);
        self.scope_stack().pop();
        scope.mark_recomposed();
    }

    pub(crate) fn recompose_group(&self, scope: &RecomposeScope) {
        if !scope.is_effectively_active() {
            scope.defer_until_reactivated();
        } else if !scope.is_invalid() {
            scope.mark_recomposed();
        } else if scope.is_derivation() {
            self.rerun_derivation(scope);
        } else {
            self.recompose_content(scope);
        }
    }

    // Runs the body of an invalid scope again in its group.
    fn recompose_content(&self, scope: &RecomposeScope) {
        struct RecomposeGuard<'a> {
            composer: &'a Composer,
            scope: &'a RecomposeScope,
        }

        impl Drop for RecomposeGuard<'_> {
            fn drop(&mut self) {
                self.composer.close_recomposed_group(self.scope);
                log::trace!(
                    target: "cranpose::compose::recompose",
                    "scope_id={} label={:?} ended",
                    self.scope.id(),
                    debug_scope_label(self.scope.id()),
                );
                self.scope.mark_recomposed();
                self.composer.maybe_flush_large_commands();
            }
        }

        if let Some(place) = self.begin_scope_group(scope) {
            let parent_hint = scope.parent_hint();
            let previous_hint = self.core.recompose_parent_hint.replace(parent_hint);
            let previous_place = self.core.recompose_place.replace(place);
            let previous_moved_depth = self.core.branch_folds.replace_moved_depth(0);
            let previous_restarted = self.core.restarted_scope.replace(Some(scope.clone()));
            struct HintGuard<'a> {
                core: &'a ComposerCore,
                previous: Option<NodeId>,
                previous_place: ChildPlace,
                previous_moved_depth: u32,
                previous_restarted: Option<RecomposeScope>,
            }
            impl Drop for HintGuard<'_> {
                fn drop(&mut self) {
                    self.core.recompose_parent_hint.set(self.previous);
                    self.core.recompose_place.set(self.previous_place);
                    self.core
                        .branch_folds
                        .set_moved_depth(self.previous_moved_depth);
                    *self.core.restarted_scope.borrow_mut() = self.previous_restarted.take();
                }
            }
            let _hint_guard = HintGuard {
                core: &self.core,
                previous: previous_hint,
                previous_place,
                previous_moved_depth,
                previous_restarted,
            };
            {
                let mut stack = self.scope_stack();
                stack.push(crate::composer::ScopeFrame::Made(scope.clone()));
            }
            let guard = RecomposeGuard {
                composer: self,
                scope,
            };
            let saved_locals = self.replace_local_stack(scope.local_stack());
            let callback_ran = scope.run_recompose(self);
            log::trace!(
                target: "cranpose::compose::recompose",
                "scope_id={} label={:?} callback_ran={}",
                scope.id(),
                debug_scope_label(scope.id()),
                callback_ran,
            );
            if !callback_ran {
                if let Some(ancestor_scope) = scope.callback_promotion_target() {
                    ancestor_scope.invalidate();
                    scope.request_pending_recompose();
                } else {
                    self.request_root_render();
                }
                self.skip_current_group();
            }
            let _prev = self.replace_local_stack(saved_locals);
            drop(guard);
        } else {
            if let Some(ancestor_scope) = scope.callback_promotion_target() {
                ancestor_scope.invalidate();
            } else {
                self.request_root_render();
            }
            if let Some(parent_hint) = scope.parent_hint().or_else(|| self.root()) {
                self.queue_command(Command::BubbleDirty {
                    node_id: parent_hint,
                    bubble: DirtyBubble::LAYOUT_AND_MEASURE,
                });
            }
            scope.mark_recomposed();
        }
    }

    fn close_recomposed_group(&self, scope: &RecomposeScope) {
        let host = self.active_slots_host();
        let result = host.with_write_session(|slots| {
            let result = slots.finish_group_body_changes();
            slots.end_recompose();
            result
        });
        self.close_finished_group(&host, Some(scope), result);
    }
}

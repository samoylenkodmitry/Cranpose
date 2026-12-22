// Binds a parent's child records into `ChildSpanPool` and populates the
// pass-local `bound_children` slice in one thread-local access and one
// `PartsSlab`/`ChildSpanPool` borrow.

use cranpose_core::{MemoryApplier, NodeError, NodeId};

use super::{ChildList, ChildPass, LayoutChildBinding};
use crate::{
    layout::LayoutBuilderState,
    modifier::SharedParentData,
    subcompose_layout::SubcomposeLayoutNode,
    thread_state::{self, UiThreadState},
    widgets::nodes::{
        ChildSpan, ChildSpanEntry, ChildSpanPool, LayoutNode, PackedChildId, PartsHandle, PartsRef,
        PartsSlab, decode_entry,
    },
};

#[expect(
    clippy::multiple_inherent_impl,
    reason = "the bind of a parent's child records in their file"
)]
impl LayoutBuilderState {
    pub(in crate::layout) fn bind_layout_children<'a>(
        &self,
        applier: &mut MemoryApplier,
        parent: &PartsRef,
        child_ids: &[PackedChildId],
        bound_children: &'a mut Vec<PartsRef>,
        pass: ChildPass,
    ) -> Result<ChildList<'a>, NodeError> {
        let parent_handle = parent.handle();
        bound_children.clear();
        let mut dropped_data =
            std::mem::take(&mut self.frame_arena.borrow_mut().dropped_parent_data);
        dropped_data.clear();
        if child_ids.is_empty() {
            if let Some(old_span) = parent.slot().children.take() {
                thread_state::with_state(|state| {
                    let slab = state.parts_slab.borrow();
                    let mut pool = state.child_spans.borrow_mut();
                    release_span_entries(
                        parent_handle,
                        pool.entries(old_span),
                        state,
                        &slab,
                        &mut dropped_data,
                    );
                    pool.free(old_span);
                });
            }
            self.finish_dropped_parent_data(dropped_data);
            return Ok(ChildList::empty(parent_handle));
        }

        if bound_children.capacity() < child_ids.len() {
            let target = child_ids.len().next_power_of_two();
            bound_children.reserve_exact(target - bound_children.len());
        }

        let result = thread_state::with_state(|state| -> Result<bool, NodeError> {
            let slab = state.parts_slab.borrow();
            let mut pool = state.child_spans.borrow_mut();
            let span = pool.ensure_capacity(parent.child_span(), child_ids.len());
            parent.set_child_span(Some(span));

            if pool.len(span) == 0 {
                self.bind_fresh_children(
                    applier,
                    (parent, parent_handle, span, pass),
                    child_ids,
                    (state, &slab, &mut pool),
                    (bound_children, &mut dropped_data),
                )
            } else {
                self.bind_existing_children(
                    applier,
                    (parent, parent_handle, span, pass),
                    child_ids,
                    (state, &slab, &mut pool),
                    (bound_children, &mut dropped_data),
                )
            }
        });
        self.finish_dropped_parent_data(dropped_data);
        let any_parent_data = result?;
        let list = ChildList::from_bound(parent_handle, bound_children.as_slice());
        Ok(if any_parent_data {
            list.with_parent_data()
        } else {
            list
        })
    }

    #[inline]
    fn finish_dropped_parent_data(&self, mut dropped_data: Vec<SharedParentData>) {
        dropped_data.clear();
        let mut arena = self.frame_arena.borrow_mut();
        if dropped_data.capacity() > arena.dropped_parent_data.capacity() {
            arena.dropped_parent_data = dropped_data;
        }
    }

    #[inline]
    fn bind_live_child(
        &self,
        child_id: NodeId,
        binding: LayoutChildBinding,
        (parent_handle, pass): (PartsHandle, ChildPass),
        (state, slab): (&UiThreadState, &PartsSlab),
        (bound_children, dropped_data): (&mut Vec<PartsRef>, &mut Vec<SharedParentData>),
        any_parent_data: &mut bool,
    ) -> bool {
        let handle = binding.handle;
        let Some((chunk, child_slot)) = slab.live_chunk_and_slot(handle) else {
            return false;
        };
        child_slot.parts.bind_child(
            (child_id, handle.index()),
            binding,
            (parent_handle, pass),
            self,
            (state, slab),
            dropped_data,
        );
        *any_parent_data |= child_slot.parts.record().has_parent_data();
        bound_children.push(PartsSlab::pin_chunk(chunk, handle));
        true
    }

    fn bind_fresh_children(
        &self,
        applier: &mut MemoryApplier,
        (parent, parent_handle, span, pass): (&PartsRef, PartsHandle, ChildSpan, ChildPass),
        child_ids: &[PackedChildId],
        (state, slab, pool): (&UiThreadState, &PartsSlab, &mut ChildSpanPool),
        (bound_children, dropped_data): (&mut Vec<PartsRef>, &mut Vec<SharedParentData>),
    ) -> Result<bool, NodeError> {
        let mut bound = 0usize;
        let mut any_parent_data = false;
        for child in child_ids {
            let child_id = child.id();
            let Some(binding) = read_child_binding(applier, child_id)? else {
                continue;
            };
            let handle = binding.handle;
            if self.bind_live_child(
                child_id,
                binding,
                (parent_handle, pass),
                (state, slab),
                (bound_children, dropped_data),
                &mut any_parent_data,
            ) {
                pool.write_fresh_entry(span, bound, handle);
                bound += 1;
            }
        }
        if bound == 0 {
            parent.set_child_span(None);
            pool.free(span);
        } else {
            pool.set_len(span, bound);
        }
        Ok(any_parent_data)
    }

    fn bind_existing_children(
        &self,
        applier: &mut MemoryApplier,
        (parent, parent_handle, mut span, pass): (&PartsRef, PartsHandle, ChildSpan, ChildPass),
        child_ids: &[PackedChildId],
        (state, slab, pool): (&UiThreadState, &PartsSlab, &mut ChildSpanPool),
        (bound_children, dropped_data): (&mut Vec<PartsRef>, &mut Vec<SharedParentData>),
    ) -> Result<bool, NodeError> {
        let mut bound = 0usize;
        let mut any_parent_data = false;
        for child in child_ids {
            let child_id = child.id();
            if let Some(existing_handle) = pool.get(span, bound)
                && let Some((chunk, child_slot)) = slab.live_chunk_and_slot(existing_handle)
                && child_slot.parts.record().matches_node_id(child_id)
                && child_slot.parts.rebind_unchanged(parent_handle, pass, self)
            {
                any_parent_data |= child_slot.parts.record().has_parent_data();
                bound_children.push(PartsSlab::pin_chunk(chunk, existing_handle));
                bound += 1;
                continue;
            }
            let Some(binding) = read_child_binding(applier, child_id)? else {
                continue;
            };
            let handle = binding.handle;
            let updated_span = place_handle_at(pool, span, bound, handle);
            if updated_span != span {
                span = updated_span;
                parent.set_child_span(Some(span));
            }
            if self.bind_live_child(
                child_id,
                binding,
                (parent_handle, pass),
                (state, slab),
                (bound_children, dropped_data),
                &mut any_parent_data,
            ) {
                bound += 1;
            }
        }

        let current_len = pool.len(span);
        if bound < current_len {
            let tail = &pool.entries(span)[bound..];
            release_span_entries(parent_handle, tail, state, slab, dropped_data);
            if bound == 0 {
                parent.set_child_span(None);
                pool.free(span);
                return Ok(false);
            }
            pool.truncate(span, bound);
        }
        Ok(any_parent_data)
    }
}

fn read_child_binding(
    applier: &mut MemoryApplier,
    child_id: NodeId,
) -> Result<Option<LayoutChildBinding>, NodeError> {
    match applier.with_node::<LayoutNode, _>(child_id, |child| LayoutChildBinding {
        handle: child.parts_handle(),
        layout_node: true,
        parent_data: child.parent_data(),
    }) {
        Ok(binding) => Ok(Some(binding)),
        Err(NodeError::TypeMismatch { .. }) => {
            match applier.with_node::<SubcomposeLayoutNode, _>(child_id, |child| {
                LayoutChildBinding {
                    handle: child.parts_handle(),
                    layout_node: false,
                    parent_data: child.parent_data(),
                }
            }) {
                Ok(binding) => Ok(Some(binding)),
                Err(NodeError::TypeMismatch { .. } | NodeError::Missing { .. }) => Ok(None),
                Err(err) => Err(err),
            }
        }
        Err(NodeError::Missing { .. }) => Ok(None),
        Err(err) => Err(err),
    }
}

fn place_handle_at(
    pool: &mut ChildSpanPool,
    span: ChildSpan,
    position: usize,
    handle: PartsHandle,
) -> ChildSpan {
    let len = pool.len(span);
    if position == len {
        return pool.push(span, handle);
    }
    if pool.get(span, position) == Some(handle) {
        return span;
    }
    let existing = pool.entries(span)[position..]
        .iter()
        .position(|&pair| decode_entry(pair) == Some(handle))
        .map(|offset| position + offset);
    let (span, from) = match existing {
        Some(from) => (span, from),
        None => {
            let span = pool.push(span, handle);
            (span, len)
        }
    };
    pool.swap(span, position, from);
    span
}

fn release_span_entries(
    parent: PartsHandle,
    entries: &[ChildSpanEntry],
    state: &UiThreadState,
    slab: &PartsSlab,
    dropped_data: &mut Vec<SharedParentData>,
) {
    for &pair in entries {
        if let Some(child_handle) = decode_entry(pair)
            && let Some(child_slot) = slab.live_slot(child_handle)
            && child_slot.parts.record().parent() == Some(parent)
            && let Some(data) = child_slot.parts.record().release_taking_parent_data_in(
                child_handle.index(),
                state,
                slab,
            )
        {
            dropped_data.push(data);
        }
    }
}

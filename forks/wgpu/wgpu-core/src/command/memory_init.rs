use alloc::{
    sync::Arc,
    vec::{Drain, Vec},
};
use core::ops::Range;

use hashbrown::hash_map::Entry;

use crate::{
    device::{Device, DeviceError},
    init_tracker::*,
    resource::{
        DestroyedResourceError, ParentDevice, RawResourceAccess, Texture, TextureClearMode,
        Trackable,
    },
    snatch::SnatchGuard,
    track::{DeviceTracker, TextureTracker},
    FastHashMap,
};

use super::{
    clear_texture, ensure_zero_buffer_for_texture, BakedCommands, ClearError, CommandBuffer,
    CommandEncoderStatus,
};

/// Surface that was discarded by `StoreOp::Discard` of a preceding renderpass.
/// Any read access to this surface needs to be preceded by a texture initialization.
#[derive(Clone)]
pub(crate) struct TextureSurfaceDiscard {
    pub texture: Arc<Texture>,
    pub mip_level: u32,
    pub layer: u32,
}

pub(crate) type SurfacesInDiscardState = Vec<TextureSurfaceDiscard>;

#[derive(Default)]
pub(crate) struct CommandBufferTextureMemoryActions {
    /// The tracker actions that we need to be executed before the command
    /// buffer is executed.
    init_actions: Vec<TextureInitTrackerAction>,
    /// All the discards that haven't been followed by init again within the
    /// command buffer i.e. everything in this list resets the texture init
    /// state *after* the command buffer execution
    discards: Vec<TextureSurfaceDiscard>,
}

impl CommandBufferTextureMemoryActions {
    pub(crate) fn init_actions(&self) -> &[TextureInitTrackerAction] {
        &self.init_actions
    }

    pub(crate) fn discards(&self) -> &[TextureSurfaceDiscard] {
        &self.discards
    }

    pub(crate) fn drain_init_actions(&mut self) -> Drain<'_, TextureInitTrackerAction> {
        self.init_actions.drain(..)
    }

    pub(crate) fn has_discard_overlap(
        &self,
        texture: &Arc<Texture>,
        range: &TextureInitRange,
    ) -> bool {
        self.discards.iter().any(|discarded| {
            discarded.texture.is_equal(texture)
                && range.layer_range.contains(&discarded.layer)
                && range.mip_range.contains(&discarded.mip_level)
        })
    }

    pub(crate) fn discard(&mut self, discard: TextureSurfaceDiscard) {
        self.discards.push(discard);
    }

    // Registers a TextureInitTrackerAction.
    // Returns previously discarded surface that need to be initialized *immediately* now.
    // Only returns a non-empty list if action is MemoryInitKind::NeedsInitializedMemory.
    #[must_use]
    pub(crate) fn register_init_action(
        &mut self,
        action: &TextureInitTrackerAction,
    ) -> SurfacesInDiscardState {
        let mut immediately_necessary_clears = SurfacesInDiscardState::new();

        // Note that within a command buffer we may stack arbitrary memory init
        // actions on the same texture Since we react to them in sequence, they
        // are going to be dropped again at queue submit
        //
        // We don't need to add MemoryInitKind::NeedsInitializedMemory to
        // init_actions if a surface is part of the discard list. But that would
        // mean splitting up the action which is more than we'd win here.
        self.init_actions.extend(
            action
                .texture
                .initialization_status
                .read()
                .check_action(action),
        );

        // We expect very few discarded surfaces at any point in time which is
        // why a simple linear search is likely best. (i.e. most of the time
        // self.discards is empty!)
        let init_actions = &mut self.init_actions;
        self.discards.retain(|discarded_surface| {
            if discarded_surface.texture.is_equal(&action.texture)
                && action.range.layer_range.contains(&discarded_surface.layer)
                && action
                    .range
                    .mip_range
                    .contains(&discarded_surface.mip_level)
            {
                if let MemoryInitKind::NeedsInitializedMemory = action.kind {
                    immediately_necessary_clears.push(discarded_surface.clone());

                    // Mark surface as implicitly initialized (this is relevant
                    // because it might have been uninitialized prior to
                    // discarding
                    init_actions.push(TextureInitTrackerAction {
                        texture: discarded_surface.texture.clone(),
                        range: TextureInitRange {
                            mip_range: discarded_surface.mip_level
                                ..(discarded_surface.mip_level + 1),
                            layer_range: discarded_surface.layer..(discarded_surface.layer + 1),
                        },
                        kind: MemoryInitKind::ImplicitlyInitialized,
                    });
                }
                false
            } else {
                true
            }
        });

        immediately_necessary_clears
    }

    // Shortcut for register_init_action when it is known that the action is an
    // implicit init, not requiring any immediate resource init.
    pub(crate) fn register_implicit_init(
        &mut self,
        texture: &Arc<Texture>,
        range: TextureInitRange,
    ) {
        let must_be_empty = self.register_init_action(&TextureInitTrackerAction {
            texture: texture.clone(),
            range,
            kind: MemoryInitKind::ImplicitlyInitialized,
        });
        assert!(must_be_empty.is_empty());
    }
}

pub(crate) enum TextureInitError {
    Destroyed(DestroyedResourceError),
    Device(DeviceError),
}

#[cfg(test)]
static FAIL_ZERO_BUFFER_ALLOC: core::sync::atomic::AtomicBool =
    core::sync::atomic::AtomicBool::new(false);

#[cfg(test)]
pub(crate) fn should_fail_zero_buffer_alloc() -> bool {
    FAIL_ZERO_BUFFER_ALLOC.load(core::sync::atomic::Ordering::Acquire)
}

fn is_buffer_copy_init(action: &TextureInitTrackerAction) -> bool {
    matches!(action.kind, MemoryInitKind::NeedsInitializedMemory)
        && matches!(*action.texture.clear_mode.read(), TextureClearMode::BufferCopy)
}

enum PreflightEvent<'a> {
    Init(&'a TextureInitTrackerAction),
    Discard(&'a TextureSurfaceDiscard),
}

enum OwnedPreflightEvent {
    Init(TextureInitTrackerAction),
    Discard(TextureSurfaceDiscard),
}

impl OwnedPreflightEvent {
    fn as_ref(&self) -> PreflightEvent<'_> {
        match self {
            Self::Init(action) => PreflightEvent::Init(action),
            Self::Discard(discard) => PreflightEvent::Discard(discard),
        }
    }
}

#[cold]
fn subresource_needs_zero_buffer<'a>(
    status: &TextureInitTracker,
    texture: &Arc<Texture>,
    mip: u32,
    layer_range: Range<u32>,
    prev_rev: impl Iterator<Item = PreflightEvent<'a>> + Clone,
) -> bool {
    let mut cursor = layer_range.start;
    while cursor < layer_range.end {
        let mut limit = layer_range.end;
        let mut covered_end = None;
        for prev in prev_rev.clone() {
            match prev {
                PreflightEvent::Discard(discard)
                    if discard.texture.is_equal(texture) && discard.mip_level == mip =>
                {
                    if discard.layer == cursor {
                        return true;
                    }
                    if discard.layer > cursor && discard.layer < limit {
                        limit = discard.layer;
                    }
                }
                PreflightEvent::Init(action)
                    if action.texture.is_equal(texture)
                        && action.range.mip_range.contains(&mip)
                        && action.range.layer_range.contains(&cursor) =>
                {
                    covered_end = Some(action.range.layer_range.end.min(limit));
                    break;
                }
                _ => {}
            }
        }
        if let Some(end) = covered_end {
            cursor = end;
            continue;
        }
        match status.mips[mip as usize].check(cursor..limit) {
            Some(uninit) if uninit.start == cursor => return true,
            Some(uninit) => cursor = uninit.start,
            None => cursor = limit,
        }
    }
    false
}

#[cold]
fn action_needs_zero_buffer<'a>(
    action: &TextureInitTrackerAction,
    prev_rev: impl Iterator<Item = PreflightEvent<'a>> + Clone,
) -> bool {
    if !is_buffer_copy_init(action) {
        return false;
    }
    let status = action.texture.initialization_status.read();
    action.range.mip_range.clone().any(|mip| {
        subresource_needs_zero_buffer(
            &status,
            &action.texture,
            mip,
            action.range.layer_range.clone(),
            prev_rev.clone(),
        )
    })
}

#[cold]
fn actions_need_zero_buffer(actions: &[TextureInitTrackerAction]) -> bool {
    actions.iter().enumerate().any(|(idx, action)| {
        action_needs_zero_buffer(action, actions[..idx].iter().rev().map(PreflightEvent::Init))
    })
}

#[cold]
fn events_need_zero_buffer(events: &[OwnedPreflightEvent]) -> bool {
    events.iter().enumerate().any(|(idx, event)| match event {
        OwnedPreflightEvent::Init(action) => action_needs_zero_buffer(
            action,
            events[..idx].iter().rev().map(OwnedPreflightEvent::as_ref),
        ),
        OwnedPreflightEvent::Discard(_) => false,
    })
}

fn for_each_finished_memory_actions(
    command_buffers: &[Arc<CommandBuffer>],
    mut visit: impl FnMut(&CommandBufferTextureMemoryActions) -> bool,
) {
    for (index, cb) in command_buffers.iter().enumerate() {
        if command_buffers[..index]
            .iter()
            .any(|prev| Arc::ptr_eq(prev, cb))
        {
            break;
        }
        let CommandEncoderStatus::Finished(data) = &*cb.data.lock() else {
            break;
        };
        if !visit(&data.texture_memory_actions) {
            break;
        }
    }
}

// Ensures the lazy `zero_buffer` exists before `Queue::submit` drains any
// buffer/texture initialization tracker across multi-command-buffer submits.
pub(crate) fn ensure_zero_buffer_for_submission(
    device: &Device,
    command_buffers: &[Arc<CommandBuffer>],
) -> Result<(), DeviceError> {
    if device.has_zero_buffer() || command_buffers.len() <= 1 {
        return Ok(());
    }
    let mut may_need = false;
    for_each_finished_memory_actions(command_buffers, |memory_actions| {
        if memory_actions.init_actions().iter().any(is_buffer_copy_init) {
            may_need = true;
            return false;
        }
        true
    });
    if !may_need {
        return Ok(());
    }
    let mut combined = Vec::new();
    for_each_finished_memory_actions(command_buffers, |memory_actions| {
        combined.extend(
            memory_actions
                .init_actions()
                .iter()
                .cloned()
                .map(OwnedPreflightEvent::Init),
        );
        combined.extend(
            memory_actions
                .discards()
                .iter()
                .cloned()
                .map(OwnedPreflightEvent::Discard),
        );
        true
    });
    if events_need_zero_buffer(&combined) {
        let _ = device.zero_buffer()?;
    }
    Ok(())
}

#[cfg(all(
    test,
    feature = "wgsl",
    any(feature = "vulkan", feature = "metal", feature = "gles")
))]
#[path = "tests/memory_init_tests.rs"]
mod tests;

// Utility function that takes discarded surfaces from (several calls to)
// register_init_action and initializes them on the spot.
//
// Takes care of barriers as well!
pub(crate) fn fixup_discarded_surfaces(
    inits: SurfacesInDiscardState,
    encoder: &mut dyn hal::DynCommandEncoder,
    texture_tracker: &mut TextureTracker,
    device: &Device,
    snatch_guard: &SnatchGuard<'_>,
) -> Result<(), DeviceError> {
    if inits.is_empty() {
        return Ok(());
    }
    if !device.has_zero_buffer() {
        for init in &inits {
            ensure_zero_buffer_for_texture(device, &init.texture)?;
            if device.has_zero_buffer() {
                break;
            }
        }
    }
    for init in inits {
        match clear_texture(
            &init.texture,
            TextureInitRange {
                mip_range: init.mip_level..(init.mip_level + 1),
                layer_range: init.layer..(init.layer + 1),
            },
            encoder,
            texture_tracker,
            device,
            crate::command::ZeroBufferClear::Deferred,
            snatch_guard,
        ) {
            Ok(()) => {}
            Err(ClearError::Device(e)) => return Err(e),
            Err(error) => panic!("{error}"),
        }
    }
    Ok(())
}

impl BakedCommands {
    #[inline]
    pub(crate) fn ensure_zero_buffer(&self, device: &Device) -> Result<(), DeviceError> {
        let actions = self.texture_memory_actions.init_actions();
        if !device.has_zero_buffer() && !actions.is_empty() && actions_need_zero_buffer(actions) {
            let _ = device.zero_buffer()?;
        }
        Ok(())
    }

    // inserts all buffer initializations that are going to be needed for
    // executing the commands and updates resource init states accordingly
    pub(crate) fn initialize_buffer_memory(
        &mut self,
        device_tracker: &mut DeviceTracker,
        snatch_guard: &SnatchGuard<'_>,
    ) -> Result<(), DestroyedResourceError> {
        profiling::scope!("initialize_buffer_memory");

        // Gather init ranges for each buffer so we can collapse them.
        // It is not possible to do this at an earlier point since previously
        // executed command buffer change the resource init state.
        let mut uninitialized_ranges_per_buffer = FastHashMap::default();
        for buffer_use in self.buffer_memory_init_actions.drain(..) {
            let mut initialization_status = buffer_use.buffer.initialization_status.write();

            // align the end to 4
            let end_remainder = buffer_use.range.end % wgt::COPY_BUFFER_ALIGNMENT;
            let end = if end_remainder == 0 {
                buffer_use.range.end
            } else {
                buffer_use.range.end + wgt::COPY_BUFFER_ALIGNMENT - end_remainder
            };
            let uninitialized_ranges = initialization_status.drain(buffer_use.range.start..end);

            match buffer_use.kind {
                MemoryInitKind::ImplicitlyInitialized => {}
                MemoryInitKind::NeedsInitializedMemory => {
                    match uninitialized_ranges_per_buffer.entry(buffer_use.buffer.tracker_index()) {
                        Entry::Vacant(e) => {
                            e.insert((
                                buffer_use.buffer.clone(),
                                uninitialized_ranges.collect::<Vec<Range<wgt::BufferAddress>>>(),
                            ));
                        }
                        Entry::Occupied(mut e) => {
                            e.get_mut().1.extend(uninitialized_ranges);
                        }
                    }
                }
            }
        }

        for (buffer, mut ranges) in uninitialized_ranges_per_buffer.into_values() {
            // Collapse touching ranges.
            ranges.sort_by_key(|r| r.start);
            for i in (1..ranges.len()).rev() {
                // The memory init tracker made sure of this!
                assert!(ranges[i - 1].end <= ranges[i].start);
                if ranges[i].start == ranges[i - 1].end {
                    ranges[i - 1].end = ranges[i].end;
                    ranges.swap_remove(i); // Ordering not important at this point
                }
            }

            // Don't do use_replace since the buffer may already no longer have
            // a ref_count.
            //
            // However, we *know* that it is currently in use, so the tracker
            // must already know about it.
            let transition = device_tracker
                .buffers
                .set_single(&buffer, wgt::BufferUses::COPY_DST);

            let raw_buf = buffer.try_raw(snatch_guard)?;

            unsafe {
                self.encoder.raw.transition_buffers(
                    transition
                        .map(|pending| pending.into_hal(&buffer, snatch_guard))
                        .as_slice(),
                );
            }

            for range in ranges.iter() {
                assert!(
                    range.start % wgt::COPY_BUFFER_ALIGNMENT == 0,
                    "Buffer {:?} has an uninitialized range with a start \
                         not aligned to 4 (start was {})",
                    raw_buf,
                    range.start
                );
                assert!(
                    range.end % wgt::COPY_BUFFER_ALIGNMENT == 0,
                    "Buffer {:?} has an uninitialized range with an end \
                         not aligned to 4 (end was {})",
                    raw_buf,
                    range.end
                );

                unsafe {
                    self.encoder.raw.clear_buffer(raw_buf, range.clone());
                }
            }
        }
        Ok(())
    }

    // inserts all texture initializations that are going to be needed for
    // executing the commands and updates resource init states accordingly any
    // textures that are left discarded by this command buffer will be marked as
    // uninitialized
    pub(crate) fn initialize_texture_memory(
        &mut self,
        device_tracker: &mut DeviceTracker,
        device: &Device,
        snatch_guard: &SnatchGuard<'_>,
    ) -> Result<(), TextureInitError> {
        profiling::scope!("initialize_texture_memory");

        // `Queue::submit` ensures `zero_buffer` exists before mutating any tracker.
        let mut ranges: Vec<TextureInitRange> = Vec::new();
        for texture_use in self.texture_memory_actions.drain_init_actions() {
            let mut initialization_status = texture_use.texture.initialization_status.write();
            let use_range = texture_use.range;
            let affected_mip_trackers = initialization_status
                .mips
                .iter_mut()
                .enumerate()
                .skip(use_range.mip_range.start as usize)
                .take((use_range.mip_range.end - use_range.mip_range.start) as usize);

            match texture_use.kind {
                MemoryInitKind::ImplicitlyInitialized => {
                    for (_, mip_tracker) in affected_mip_trackers {
                        mip_tracker.drain(use_range.layer_range.clone());
                    }
                }
                MemoryInitKind::NeedsInitializedMemory => {
                    for (mip_level, mip_tracker) in affected_mip_trackers {
                        for layer_range in mip_tracker.drain(use_range.layer_range.clone()) {
                            ranges.push(TextureInitRange {
                                mip_range: (mip_level as u32)..(mip_level as u32 + 1),
                                layer_range,
                            });
                        }
                    }
                }
            }

            // TODO: Could we attempt some range collapsing here?
            for index in 0..ranges.len() {
                let clear_result = clear_texture(
                    &texture_use.texture,
                    ranges[index].clone(),
                    self.encoder.raw.as_mut(),
                    &mut device_tracker.textures,
                    device,
                    crate::command::ZeroBufferClear::Deferred,
                    snatch_guard,
                );

                match clear_result {
                    Ok(()) => {}
                    // A Texture can be destroyed between the command recording
                    // and now, this is out of our control so we have to handle
                    // it gracefully.
                    Err(ClearError::DestroyedResource(e)) => {
                        return Err(TextureInitError::Destroyed(e));
                    }
                    Err(ClearError::Device(e)) => {
                        return Err(TextureInitError::Device(e));
                    }
                    Err(error) => panic!("{error}"),
                }
            }
            ranges.clear();
        }

        // Now that all buffers/textures have the proper init state for before
        // cmdbuf start, we discard init states for textures it left discarded
        // after its execution.
        for surface_discard in self.texture_memory_actions.discards.iter() {
            surface_discard
                .texture
                .initialization_status
                .write()
                .discard(surface_discard.mip_level, surface_discard.layer);
        }

        Ok(())
    }

    pub(crate) fn process_deferred_query_set_resolves(
        &mut self,
        device: &Device,
        snatch_guard: &SnatchGuard<'_>,
    ) -> Result<(), DeviceError> {
        profiling::scope!("process_deferred_query_set_resolves");

        for mut resolve in self.deferred_query_set_resolves.drain(..).rev() {
            let raw_dst = resolve.dst_buffer.try_raw(snatch_guard).unwrap();
            let raw_query_set = resolve.query_set.try_raw(snatch_guard).unwrap();

            let raw_encoder = self.encoder.open_pass(crate::hal_label(
                Some("(wgpu internal) Deferred query set resolve"),
                device.instance_flags,
            ))?;

            let initialized_slots_guard = resolve.query_set.initialized_slots.lock();
            let initialized_slots =
                if let Some(query_set_writes) = resolve.query_set_writes.as_mut() {
                    query_set_writes.or(&initialized_slots_guard);
                    &*query_set_writes
                } else {
                    &*initialized_slots_guard
                };

            let mut start = resolve.start_query;
            while start < resolve.end_query {
                let is_initialized = initialized_slots[start as usize];
                let end = (start + 1..resolve.end_query)
                    .find(|&i| initialized_slots[i as usize] != is_initialized)
                    .unwrap_or(resolve.end_query);

                let byte_offset = resolve.destination_offset
                    + (start - resolve.start_query) as u64 * resolve.stride;
                let byte_len = (end - start) as u64 * resolve.stride;

                if is_initialized {
                    unsafe {
                        raw_encoder.copy_query_results(
                            raw_query_set,
                            start..end,
                            raw_dst,
                            byte_offset,
                            wgt::BufferSize::new_unchecked(resolve.stride),
                        );
                    }
                } else {
                    unsafe {
                        raw_encoder.clear_buffer(raw_dst, byte_offset..byte_offset + byte_len);
                    }
                }

                start = end;
            }
            drop(initialized_slots_guard);

            self.encoder.close_and_insert_at(resolve.insertion_point)?;
        }

        // Update query set initialization state.
        for query_set in self.trackers.query_sets.used_resources() {
            if let Some(slots) = self.query_set_writes.get(&query_set.tracker_index()) {
                let mut initialized = query_set.initialized_slots.lock();
                initialized.or(slots);
            }
        }

        Ok(())
    }
}

//! What a submission keeps while the GPU runs it (Cranpose fork).

use alloc::{boxed::Box, sync::Arc, vec::Vec};
use smallvec::SmallVec;

use crate::{
    command::{CommandBufferMutable, InnerCommandEncoder},
    device::queue::TempResource,
    ray_tracing_pipeline::ShaderBindingData,
    resource::{Blas, Buffer, Texture},
    track::{Tracker, TrackerIndex},
    FastHashMap,
};

/// A series of raw [`CommandBuffer`]s that have been submitted to a
/// queue, and the [`wgpu_hal::CommandEncoder`]s that built them, in the order
/// in which the GPU runs them.
///
/// [`CommandBuffer`]: hal::Api::CommandBuffer
/// [`wgpu_hal::CommandEncoder`]: hal::CommandEncoder
#[derive(Default)]
pub(crate) struct EncodersInFlight {
    /// The encoder of the writes made on the queue.
    pub(crate) writes: Option<Box<WritesInFlight>>,
    /// The user's encoders, each in the block that it recorded into. Most
    /// submissions have one.
    pub(crate) commands: SmallVec<[Box<CommandBufferMutable>; 2]>,
}

/// The encoder that `PendingWrites` recorded into and the resources that it
/// tracked.
pub(crate) struct WritesInFlight {
    pub(crate) encoder: InnerCommandEncoder,
    pub(crate) temp_resources: Vec<TempResource>,
    pub(crate) buffers: FastHashMap<TrackerIndex, Arc<Buffer>>,
    pub(crate) textures: FastHashMap<TrackerIndex, Arc<Texture>>,
    pub(crate) blas_s: FastHashMap<TrackerIndex, Arc<Blas>>,
    /// Only need to keep these live while the writes wait.
    pub(crate) _shader_binding_data: Vec<Arc<ShaderBindingData>>,
}

impl EncodersInFlight {
    pub(crate) fn command_buffers(&self) -> impl Iterator<Item = &dyn hal::DynCommandBuffer> {
        let writes = self.writes.iter().map(|writes| &writes.encoder);
        let commands = self.commands.iter().map(|commands| &commands.encoder);
        writes
            .chain(commands)
            .flat_map(|encoder| encoder.list.iter().map(|buffer| buffer.as_ref()))
    }

    /// The temporary resources of the encoder that runs last.
    pub(crate) fn temp_resources_mut(&mut self) -> Option<&mut Vec<TempResource>> {
        let writes = &mut self.writes;
        self.commands
            .last_mut()
            .map(|commands| &mut commands.temp_resources)
            .or_else(|| writes.as_mut().map(|writes| &mut writes.temp_resources))
    }

    /// Whether the user's commands or the queue's writes use a resource.
    pub(crate) fn uses(
        &self,
        commands: impl Fn(&Tracker) -> bool,
        writes: impl FnOnce(&WritesInFlight) -> bool,
    ) -> bool {
        self.writes.as_deref().is_some_and(writes)
            || self.commands.iter().any(|held| commands(&held.trackers))
    }
}

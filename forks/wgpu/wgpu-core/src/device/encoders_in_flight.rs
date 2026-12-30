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

/// The encoders of a submission: most have one, and one more with the writes
/// made on the queue.
pub(crate) type EncodersInFlight = SmallVec<[EncoderInFlight; 2]>;

/// A series of raw [`CommandBuffer`]s that have been submitted to a
/// queue, and the [`wgpu_hal::CommandEncoder`] that built them.
///
/// [`CommandBuffer`]: hal::Api::CommandBuffer
/// [`wgpu_hal::CommandEncoder`]: hal::CommandEncoder
pub(crate) enum EncoderInFlight {
    /// The user's encoder, in the block that it recorded into.
    Commands(Box<CommandBufferMutable>),
    /// The encoder of the writes made on the queue.
    Writes(Box<WritesInFlight>),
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

impl EncoderInFlight {
    pub(crate) fn encoder(&self) -> &InnerCommandEncoder {
        match self {
            Self::Commands(commands) => &commands.encoder,
            Self::Writes(writes) => &writes.encoder,
        }
    }

    pub(crate) fn temp_resources_mut(&mut self) -> &mut Vec<TempResource> {
        match self {
            Self::Commands(commands) => &mut commands.temp_resources,
            Self::Writes(writes) => &mut writes.temp_resources,
        }
    }

    /// Whether the user's commands or the queue's writes use a resource.
    pub(crate) fn uses(
        &self,
        commands: impl FnOnce(&Tracker) -> bool,
        writes: impl FnOnce(&WritesInFlight) -> bool,
    ) -> bool {
        match self {
            Self::Commands(held) => commands(&held.trackers),
            Self::Writes(held) => writes(held),
        }
    }
}

//! # Command Encoding
//!
//! TODO: High-level description of command encoding.
//!
//! The convention in this module is that functions accepting a [`&mut dyn
//! hal::DynCommandEncoder`] are low-level helpers and may assume the encoder is
//! in the open state, ready to encode commands. Encoders that are not open
//! should be nested within some other container that provides additional
//! state tracking, like [`InnerCommandEncoder`].

// The command loop mentions every encoder. On WebGL a page should link
// one of these only when it records the command. Trace replay can supply
// any command without recording it first.
#[cfg(webgl)]
macro_rules! link_on_record {
    ($(#[$attr:meta])* $vis:vis fn $name:ident($($arg:ident: $ty:ty),* $(,)?) -> $result:ty $body:block) => {
        $vis fn $name($($arg: $ty),*) -> $result {
            $name::encoder()($($arg),*)
        }

        pub(super) mod $name {
            use super::*;

            type Encode = fn($($ty),*) -> $result;
            static ENCODER: wgpu_sync::OnceRef<'static, Encode> = wgpu_sync::OnceRef::new();

            pub(in crate::command) fn link() {
                $(#[$attr])*
                fn encode($($arg: $ty),*) -> $result $body
                static FUNCTION: Encode = encode;
                ENCODER.get_or_init(|| &FUNCTION);
            }

            pub(super) fn encoder() -> Encode {
                *ENCODER.get().expect("recording links the encoder")
            }
        }
    };
}

mod allocator;
mod bind;
mod bundle;
mod clear;
mod compute;
mod compute_command;
mod draw;
mod encoder;
mod encoder_command;
mod memory_init;
mod pass;
mod pass_lists;
mod query;
mod ray_tracing;
mod ray_tracing_pass;
mod ray_tracing_pass_commands;
mod render;
mod render_command;
mod timestamp_writes;
mod transfer;
mod transition_resources;

use alloc::{
    borrow::{Cow, ToOwned as _},
    boxed::Box,
    string::String,
    sync::Arc,
    vec::Vec,
};
use core::convert::Infallible;
use core::mem::{self, ManuallyDrop};
use core::{ops, panic};

use arrayvec::ArrayVec;
use smallvec::SmallVec;

#[cfg(feature = "serde")]
pub(crate) use self::encoder_command::serde_object_reference_struct;
#[cfg(any(feature = "trace", feature = "replay"))]
#[doc(hidden)]
pub use self::encoder_command::PointerReferences;
// This module previously did `pub use *` for some of the submodules. When that
// was removed, every type that was previously public via `use *` was listed
// here. Some types (in particular `CopySide`) may be exported unnecessarily.
pub use self::{
    bundle::{
        CreateRenderBundleError, ExecutionError, RenderBundle, RenderBundleDescriptor,
        RenderBundleEncoder, RenderBundleEncoderDescriptor, RenderBundleError,
        RenderBundleErrorInner,
    },
    clear::ClearError,
    compute::{
        ComputeBasePass, ComputePass, ComputePassDescriptor, ComputePassError,
        ComputePassErrorInner, DispatchError,
    },
    compute_command::ArcComputeCommand,
    draw::{DrawError, Rect, RenderCommandError},
    encoder_command::{ArcCommand, ArcReferences, Command, ReferenceType},
    query::{QueryError, QueryUseError, ResolveError, SimplifiedQueryType},
    ray_tracing_pass::{
        RayTracingBasePass, RayTracingPass, RayTracingPassDescriptor, RayTracingPassError,
        RayTracingPassErrorInner, TraceRayError,
    },
    ray_tracing_pass_commands::ArcRayTracingCommand,
    render::{
        AttachmentError, AttachmentErrorLocation, ColorAttachmentError, ColorAttachments, LoadOp,
        PassChannel, RenderBasePass, RenderPass, RenderPassColorAttachment,
        RenderPassDepthStencilAttachment, RenderPassError, RenderPassErrorInner,
        ResolvedPassChannel, ResolvedRenderPassDepthStencilAttachment,
        ResolvedRenderPassDescriptor, StoreOp,
    },
    render_command::ArcRenderCommand,
    transfer::{CopySide, TransferError},
    transition_resources::TransitionResourcesError,
};
pub(crate) use self::{
    clear::{clear_texture, ensure_zero_buffer_for_texture, ZeroBufferClear},
    encoder::EncodingState,
    memory_init::CommandBufferTextureMemoryActions,
    ray_tracing_pass::max_trace_rays_dimensions,
    render::{get_dst_stride_of_indirect_args, get_src_stride_of_indirect_args, VertexState},
    transfer::{
        validate_linear_texture_data, validate_texture_buffer_copy,
        validate_texture_copy_dst_format, validate_texture_copy_range, CopyRange,
    },
};

pub(crate) use allocator::CommandAllocator;
pub(crate) use pass_lists::PassLists;

/// cbindgen:ignore
pub use self::{
    compute_command::ComputeCommand, ray_tracing_pass_commands::RayTracingCommand,
    render_command::RenderCommand,
};

pub use timestamp_writes::PassTimestampWrites;

use crate::binding_model::{BindGroup, BindingError};
use crate::device::queue::TempResource;
use crate::device::{Device, DeviceError, MissingFeatures};
use crate::lock::{rank, Mutex};
use crate::snatch::SnatchGuard;

use crate::init_tracker::BufferInitTrackerAction;
use crate::ray_tracing::{AsAction, BuildAccelerationStructureError};
use crate::resource::{
    DestroyedResourceError, InvalidOrDestroyedResourceError, InvalidResourceError, Labeled,
    ParentDevice as _, QuerySet,
};
use crate::track::{DeviceTracker, ResourceUsageCompatibilityError, Tracker, UsageScope};
use crate::{api_log, resource_log, Label};
use crate::{hal_label, LabelHelpers};

use wgt::error::{ErrorType, WebGpuError};

use thiserror::Error;

pub(crate) struct EncoderErrorState {
    error: EncoderError,

    #[cfg(feature = "trace")]
    trace_commands: Option<Vec<Command<PointerReferences>>>,
}

/// Construct an `EncoderErrorState` with only a `CommandEncoderError` (without
/// any traced commands).
///
/// This is used in cases where pass begin/end were mismatched, if the same
/// encoder was finished multiple times, or in the status of a command buffer
/// (in which case the commands were already saved to the trace). In some of
/// these cases there may be commands that could be saved to the trace, but if
/// the application is that confused about using encoders, it's not clear
/// whether it's worth the effort to try and preserve the commands.
fn make_error_state<E: Into<EncoderError>>(error: E) -> CommandEncoderStatus {
    CommandEncoderStatus::Error(EncoderErrorState {
        error: error.into(),

        #[cfg(feature = "trace")]
        trace_commands: None,
    })
}

/// The current state of a command or pass encoder.
///
/// In the WebGPU spec, the state of an encoder (open, locked, or ended) is
/// orthogonal to the validity of the encoder. However, this enum does not
/// represent the state of an invalid encoder.
pub(crate) enum CommandEncoderStatus {
    /// Ready to record commands. An encoder's initial state.
    ///
    /// Command building methods like [`CommandEncoder::clear_buffer`] and
    /// [`ComputePass::end`] require the encoder to be in this
    /// state.
    ///
    /// This corresponds to WebGPU's "open" state.
    /// See <https://www.w3.org/TR/webgpu/#encoder-state-open>
    /// Ready to record commands, or locked by an active render/compute pass
    /// when `locked` is true.
    ///
    /// Storing the lock bit inline lets pass begin/end toggle the lock in place
    /// without moving `CommandBufferMutable`. It stays in one block from the
    /// first command to the end of the submission (Cranpose fork).
    Recording {
        inner: Box<CommandBufferMutable>,
        locked: bool,
    },

    Consumed,

    /// Command recording is complete, and the buffer is ready for submission.
    ///
    /// [`CommandEncoder::finish`] transitions a
    /// `CommandBuffer` from the `Recording` state into this state.
    ///
    /// [`Queue::submit`] requires that command buffers are
    /// in this state.
    ///
    /// This corresponds to WebGPU's "ended" state.
    /// See <https://www.w3.org/TR/webgpu/#encoder-state-ended>
    ///
    /// [`Queue::submit`]: crate::device::queue::Queue::submit
    Finished(Box<CommandBufferMutable>),

    /// The command encoder is invalid.
    ///
    /// The error that caused the invalidation is stored here, and will
    /// be raised by `CommandEncoder.finish()`.
    Error(EncoderErrorState),
}

impl CommandEncoderStatus {
    #[doc(hidden)]
    fn replay(&mut self, commands: Vec<Command<ArcReferences>>) {
        let Self::Recording {
            inner: cmd_buf_data,
            locked: false,
        } = self
        else {
            panic!("encoder should be in the recording state");
        };
        cmd_buf_data.commands.extend(commands);
    }

    /// Ends the recording and returns its commands, for another encoder.
    fn take_commands(&mut self) -> Result<Vec<Command<ArcReferences>>, EncoderError> {
        match self {
            Self::Recording {
                inner,
                locked: false,
            } => {
                let ahead = mem::take(&mut inner.commands_ahead);
                let commands = joined(ahead, mem::take(&mut inner.commands));
                *self = Self::Consumed;
                Ok(commands)
            }
            Self::Recording { locked: true, .. } => {
                *self = make_error_state(EncoderStateError::Locked);
                Err(EncoderStateError::Locked.into())
            }
            Self::Consumed | Self::Finished(_) => Err(EncoderStateError::Ended.into()),
            Self::Error(state) => Err(state.error.clone()),
        }
    }

    /// Records `first` ahead of the commands recorded so far.
    fn insert_first(&mut self, first: Result<Vec<Command<ArcReferences>>, EncoderError>) {
        match (self, first) {
            (
                Self::Recording {
                    inner,
                    locked: false,
                },
                Ok(commands),
            ) => {
                let ahead = mem::take(&mut inner.commands_ahead);
                inner.commands_ahead = joined(commands, ahead);
            }
            (Self::Error(_), _) => {}
            (status, Err(error)) => {
                status.invalidate(error);
            }
            (status, Ok(_)) => {
                status.invalidate(EncoderStateError::Locked);
            }
        }
    }

    /// Push a command provided by a closure onto the encoder.
    ///
    /// If the encoder is in the [`Self::Recording`] state, calls the closure to
    /// obtain a command, and pushes it onto the encoder. If the closure returns
    /// an error, stores that error in the encoder for later reporting when
    /// `finish()` is called. Returns `Ok(())` even if the closure returned an
    /// error.
    ///
    /// If the encoder is not in the [`Self::Recording`] state, the closure will
    /// not be called and nothing will be recorded. The encoder will be
    /// invalidated (if it is not already). If the error is a [validation error
    /// that should be raised immediately][ves], returns it in `Err`, otherwise,
    /// returns `Ok(())`.
    ///
    /// [ves]: https://www.w3.org/TR/webgpu/#abstract-opdef-validate-the-encoder-state
    fn push_with<F: FnOnce() -> Result<ArcCommand, E>, E: Clone + Into<CommandEncoderError>>(
        &mut self,
        f: F,
    ) -> Result<(), EncoderStateError> {
        match self {
            Self::Recording {
                inner: cmd_buf_data,
                locked: false,
            } => {
                cmd_buf_data.encoder.api.set(EncodingApi::Wgpu);
                match f() {
                    Ok(cmd) => {
                        if cmd_buf_data.commands.is_empty() {
                            cmd_buf_data.commands.reserve(8);
                        }
                        cmd_buf_data.commands.push(cmd);
                    }
                    Err(err) => {
                        self.invalidate(err);
                    }
                }
                Ok(())
            }
            Self::Recording { locked: true, .. } => {
                // Invalidate the encoder and do not record anything, but do not
                // return an immediate validation error.
                self.invalidate(EncoderStateError::Locked);
                Ok(())
            }
            // Encoder is ended. Invalidate the encoder, do not record anything,
            // and return an immediate validation error.
            Self::Finished(_) => Err(self.refuse(EncoderStateError::Ended)),
            Self::Consumed => Err(EncoderStateError::Ended),
            // Encoder is already invalid. Do not record anything, but do not
            // return an immediate validation error.
            Self::Error(_) => Ok(()),
        }
    }

    /// Call a closure with the inner command buffer structure.
    ///
    /// If the encoder is in the [`Self::Recording`] state, calls the provided
    /// closure. If the closure returns an error, stores that error in the
    /// encoder for later reporting when `finish()` is called. Returns `Ok(())`
    /// even if the closure returned an error.
    ///
    /// If the encoder is not in the [`Self::Recording`] state, the closure will
    /// not be called. The encoder will be invalidated (if it is not already).
    /// If the error is a [validation error that should be raised
    /// immediately][ves], returns it in `Err`, otherwise, returns `Ok(())`.
    ///
    /// [ves]: https://www.w3.org/TR/webgpu/#abstract-opdef-validate-the-encoder-state
    fn with_buffer<
        F: FnOnce(&mut CommandBufferMutable) -> Result<(), E>,
        E: Into<EncoderError>,
    >(
        &mut self,
        api: EncodingApi,
        f: F,
    ) -> Result<(), EncoderStateError> {
        match self {
            Self::Recording {
                inner,
                locked: false,
            } => {
                inner.encoder.api.set(api);
                RecordingGuard { inner: self }.record(f);
                Ok(())
            }
            Self::Recording { locked: true, .. } => {
                // Invalidate the encoder and do not record anything, but do not
                // return an immediate validation error.
                self.invalidate(EncoderStateError::Locked);
                Ok(())
            }
            // Encoder is ended. Invalidate the encoder, do not record anything,
            // and return an immediate validation error.
            Self::Finished(_) => Err(self.refuse(EncoderStateError::Ended)),
            Self::Consumed => Err(EncoderStateError::Ended),
            // Encoder is already invalid. Do not record anything, but do not
            // return an immediate validation error.
            Self::Error(_) => Ok(()),
        }
    }

    /// Special version of record used by `command_encoder_as_hal_mut`. This
    /// differs from the regular version in two ways:
    ///
    /// 1. The recording closure is infallible.
    /// 2. The recording closure takes `Option<&mut CommandBufferMutable>`, and
    ///    in the case that the encoder is not in a valid state for recording, the
    ///    closure is still called, with `None` as its argument.
    pub(crate) fn record_as_hal_mut<T, F: FnOnce(Option<&mut CommandBufferMutable>) -> T>(
        &mut self,
        f: F,
    ) -> T {
        match self {
            Self::Recording {
                inner,
                locked: false,
            } => {
                inner.encoder.api.set(EncodingApi::Raw);
                RecordingGuard { inner: self }.record_as_hal_mut(f)
            }
            Self::Recording { locked: true, .. } => {
                self.invalidate(EncoderStateError::Locked);
                f(None)
            }
            Self::Finished(_) => {
                self.invalidate(EncoderStateError::Ended);
                f(None)
            }
            Self::Consumed => f(None),
            Self::Error(_) => f(None),
        }
    }

    /// Locks the encoder while a render or compute pass is open.
    ///
    /// Render or compute passes call this on start. At the end of the pass,
    /// they call [`Self::unlock_encoder`] to reopen the [`CommandBuffer`].
    fn lock_encoder(&mut self) -> Result<(), EncoderStateError> {
        match self {
            Self::Recording { locked, .. } if !*locked => {
                *locked = true;
                Ok(())
            }
            Self::Recording { .. } => Err(self.refuse(EncoderStateError::Locked)),
            Self::Finished(_) | Self::Consumed => {
                // Attempting to open a pass on a finished encoder raises a
                // validation error but does not invalidate the encoder. This is
                // related to https://github.com/gpuweb/gpuweb/issues/5207.
                Err(EncoderStateError::Ended)
            }
            Self::Error(_) => Err(EncoderStateError::Invalid),
        }
    }

    /// Unlocks the encoder so recording can resume.
    ///
    /// This function is the unlocking counterpart to [`Self::lock_encoder`]. It
    /// is only valid to call this function while the encoder is locked.
    ///
    /// If the encoder is in another state and a validation error should be
    /// raised immediately, returns it in `Err`, otherwise stores the error in
    /// the encoder and returns `Ok(())`.
    fn unlock_encoder(&mut self) -> Result<(), EncoderStateError> {
        match self {
            Self::Recording { locked, .. } if *locked => {
                *locked = false;
                Ok(())
            }
            Self::Recording { .. } => Err(self.refuse(EncoderStateError::Unlocked)),
            Self::Finished(_) | Self::Consumed => Err(EncoderStateError::Ended),
            Self::Error(_) => {
                // Encoder is already invalid. The error will be reported by
                // `CommandEncoder.finish`.
                Ok(())
            }
        }
    }

    fn finish(&mut self) -> Self {
        // Replace our state with `Consumed`, and return either the inner
        // state or an error, to be transferred to the command buffer.
        match mem::replace(self, Self::Consumed) {
            Self::Recording {
                inner,
                locked: false,
            } => {
                // Raw encoding leaves the encoder open in `command_encoder_as_hal_mut`.
                // Otherwise, nothing should have opened it yet.
                if inner.encoder.api != EncodingApi::Raw {
                    assert!(!inner.encoder.is_open);
                }
                Self::Finished(inner)
            }
            Self::Recording {
                mut inner,
                locked: true,
            } => {
                inner.release_anv_clear_tickets();
                make_error_state(EncoderStateError::Locked)
            }
            Self::Consumed => make_error_state(EncoderStateError::Ended),
            Self::Finished(mut inner) => {
                inner.release_anv_clear_tickets();
                make_error_state(EncoderStateError::Ended)
            }
            st @ Self::Error(_) => st,
        }
    }

    /// Invalidate the command encoder due to an error.
    ///
    /// The error `err` is stored so that it can be reported when the encoder is
    /// finished. If tracing is enabled, the traced commands are also stored.
    ///
    /// Since we do not track the state of an invalid encoder, it is not
    /// necessary to unlock an encoder that has been invalidated.
    fn invalidate(&mut self, err: impl Into<EncoderError>) {
        self.invalidate_with(err.into());
    }

    /// Invalidates the encoder with a state error, and returns that error to be
    /// raised at once.
    fn refuse(&mut self, err: EncoderStateError) -> EncoderStateError {
        self.invalidate(err.clone());
        err
    }

    fn release_anv_clear_tickets(&mut self) {
        if let Self::Recording { inner: data, .. } | Self::Finished(data) = self {
            data.release_anv_clear_tickets();
        }
    }

    fn invalidate_with(&mut self, error: EncoderError) {
        self.release_anv_clear_tickets();
        #[cfg(feature = "trace")]
        let trace_commands = match self {
            Self::Recording {
                inner: cmd_buf_data,
                locked: false,
            } => Some(
                cmd_buf_data
                    .take_commands()
                    .map(crate::device::trace::IntoTrace::into_trace)
                    .collect(),
            ),
            _ => None,
        };

        api_log!("Invalidating command encoder: {error:?}");
        *self = Self::Error(EncoderErrorState {
            error,
            #[cfg(feature = "trace")]
            trace_commands,
        });
    }
}

/// A guard to enforce error reporting, for a [`CommandBuffer`] in the [`Recording`] state.
///
/// An [`RecordingGuard`] holds a mutable reference to a [`CommandEncoderStatus`] that
/// has been verified to be in the [`Recording`] state. The [`RecordingGuard`] dereferences
/// mutably to the [`CommandBufferMutable`] that the status holds.
///
/// Dropping an [`RecordingGuard`] sets the [`CommandBuffer`]'s state to
/// [`CommandEncoderStatus::Error`]. If your use of the guard was
/// successful, call its [`mark_successful`] method to dispose of it.
///
/// [`Recording`]: CommandEncoderStatus::Recording
/// [`mark_successful`]: Self::mark_successful
pub(crate) struct RecordingGuard<'a> {
    inner: &'a mut CommandEncoderStatus,
}

impl<'a> RecordingGuard<'a> {
    pub(crate) fn mark_successful(self) {
        mem::forget(self)
    }

    fn record<
        F: FnOnce(&mut CommandBufferMutable) -> Result<(), E>,
        E: Into<EncoderError>,
    >(
        mut self,
        f: F,
    ) {
        match f(&mut self) {
            Ok(()) => self.mark_successful(),
            Err(err) => {
                self.inner.invalidate(err);
            }
        }
    }

    /// Special version of record used by `command_encoder_as_hal_mut`. This
    /// version takes an infallible recording closure.
    pub(crate) fn record_as_hal_mut<T, F: FnOnce(Option<&mut CommandBufferMutable>) -> T>(
        mut self,
        f: F,
    ) -> T {
        let res = f(Some(&mut self));
        self.mark_successful();
        res
    }
}

impl<'a> Drop for RecordingGuard<'a> {
    fn drop(&mut self) {
        if matches!(*self.inner, CommandEncoderStatus::Error(_)) {
            // Don't overwrite an error that is already present.
            return;
        }
        self.inner.invalidate(EncoderStateError::Invalid);
    }
}

impl<'a> ops::Deref for RecordingGuard<'a> {
    type Target = CommandBufferMutable;

    fn deref(&self) -> &Self::Target {
        match &*self.inner {
            CommandEncoderStatus::Recording {
                inner: command_buffer_mutable,
                locked: false,
            } => command_buffer_mutable,
            _ => unreachable!(),
        }
    }
}

impl<'a> ops::DerefMut for RecordingGuard<'a> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        match self.inner {
            CommandEncoderStatus::Recording {
                inner: command_buffer_mutable,
                locked: false,
            } => command_buffer_mutable,
            _ => unreachable!(),
        }
    }
}

pub struct CommandEncoder {
    pub(crate) device: Arc<Device>,

    pub(crate) label: String,

    /// The mutable state of this command encoder.
    pub(crate) data: Mutex<CommandEncoderStatus>,
}

crate::impl_resource_type!(CommandEncoder);
crate::impl_labeled!(CommandEncoder);
crate::impl_parent_device!(CommandEncoder);
crate::impl_storage_item!(CommandEncoder);

impl Drop for CommandEncoder {
    #[allow(trivial_casts)]
    fn drop(&mut self) {
        profiling::scope!("CommandEncoder::drop");
        api_log!("CommandEncoder::drop {:?}", self as *const _);
        resource_log!("Drop {}", self.error_ident());
        self.data.lock().release_anv_clear_tickets();
    }
}

/// The encoding API being used with a `CommandEncoder`.
///
/// Mixing APIs on the same encoder is not allowed.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum EncodingApi {
    // The regular wgpu encoding APIs are being used.
    Wgpu,

    // The raw hal encoding API is being used.
    Raw,

    // Neither encoding API has been called yet.
    Undecided,

    // The encoder is used internally by wgpu.
    InternalUse,
}

impl EncodingApi {
    pub(crate) fn set(&mut self, api: EncodingApi) {
        match *self {
            EncodingApi::Undecided => {
                *self = api;
            }
            self_api if self_api != api => {
                panic!("Mixing the wgpu encoding API with the raw encoding API is not permitted");
            }
            _ => {}
        }
    }
}

/// The room for the command buffers of an encoder: one before a pass, the pass
/// and one after it for the few passes of a frame (Cranpose fork).
const COMMAND_BUFFERS: usize = 8;

/// The room on the stack for the barriers before a pass or a submission
/// (Cranpose fork).
pub(crate) const BARRIERS: usize = 4;

// A shadow pass takes one offset or four. Keep as many as fit in
// the two words that a spilled list uses for its pointer and length.
const INLINE_OFFSETS: usize = size_of::<[usize; 2]>() / size_of::<wgt::DynamicOffset>();
type DynamicOffsets = SmallVec<[wgt::DynamicOffset; INLINE_OFFSETS]>;

/// A raw [`CommandEncoder`][rce], and the raw [`CommandBuffer`][rcb]s built from it.
///
/// Each wgpu-core [`CommandBuffer`] owns an instance of this type, which is
/// where the commands are actually stored.
///
/// This holds a `Vec` of raw [`CommandBuffer`][rcb]s, not just one. We are not
/// always able to record commands in the order in which they must ultimately be
/// submitted to the queue, but raw command buffers don't permit inserting new
/// commands into the middle of a recorded stream. However, hal queue submission
/// accepts a series of command buffers at once, so we can simply break the
/// stream up into multiple buffers, and then reorder the buffers. See
/// [`InnerCommandEncoder::close_and_swap`] for a specific example of this.
///
/// [rce]: hal::Api::CommandEncoder
/// [rcb]: hal::Api::CommandBuffer
pub(crate) struct InnerCommandEncoder {
    /// The underlying `wgpu_hal` [`CommandEncoder`].
    ///
    /// Successfully executed command buffers' encoders are saved in a
    /// [`CommandAllocator`] for recycling.
    ///
    /// [`CommandEncoder`]: hal::Api::CommandEncoder
    /// [`CommandAllocator`]: crate::command::CommandAllocator
    pub(crate) raw: ManuallyDrop<Box<dyn hal::DynCommandEncoder>>,

    /// All the raw command buffers for our owning [`CommandBuffer`], in
    /// submission order.
    ///
    /// These command buffers were all constructed with `raw`. The
    /// [`wgpu_hal::CommandEncoder`] trait forbids these from outliving `raw`,
    /// and requires that we provide all of these when we call
    /// [`raw.reset_all()`][CE::ra], so the encoder and its buffers travel
    /// together.
    ///
    /// [CE::ra]: hal::CommandEncoder::reset_all
    /// [`wgpu_hal::CommandEncoder`]: hal::CommandEncoder
    pub(crate) list: SmallVec<[Box<dyn hal::DynCommandBuffer>; COMMAND_BUFFERS]>,

    pub(crate) device: Arc<Device>,

    /// True if `raw` is in the "recording" state.
    ///
    /// See the documentation for [`wgpu_hal::CommandEncoder`] for
    /// details on the states `raw` can be in.
    ///
    /// [`wgpu_hal::CommandEncoder`]: hal::CommandEncoder
    pub(crate) is_open: bool,

    /// Open command buffers of `raw` that wait while it records another one:
    /// the last commands before a pass, or the pass itself while the
    /// transitions before it are recorded. Each comes after all of `list`.
    pub(crate) aside: ArrayVec<Box<dyn hal::DynCommandBuffer>, 1>,

    /// Tracks which API is being used to encode commands.
    ///
    /// Mixing the wgpu encoding API with access to the raw hal encoder via
    /// `as_hal_mut` is not supported. this field tracks which API is being used
    /// in order to detect and reject invalid usage.
    pub(crate) api: EncodingApi,

    pub(crate) label: Cow<'static, str>,
}

impl InnerCommandEncoder {
    /// Finish the current command buffer and insert it just before
    /// the last element in [`self.list`][l].
    ///
    /// On return, the underlying hal encoder is closed.
    ///
    /// What is this for?
    ///
    /// The `wgpu_hal` contract requires that each render or compute pass's
    /// commands be preceded by calls to [`transition_buffers`] and
    /// [`transition_textures`], to put the resources the pass operates on in
    /// the appropriate state. Unfortunately, we don't know which transitions
    /// are needed until we're done recording the pass itself. Rather than
    /// iterating over the pass twice, we note the necessary transitions as we
    /// record its commands, finish the raw command buffer for the actual pass,
    /// record a new raw command buffer for the transitions, and jam that buffer
    /// in just before the pass's. This is the function that jams in the
    /// transitions' command buffer.
    ///
    /// # Panics
    ///
    /// - If the encoder is not open.
    ///
    /// # Warning
    ///
    /// Any [`DeferredQuerySetResolve::insertion_point`] pointing to the
    /// last element will be invalidated.
    ///
    /// [l]: InnerCommandEncoder::list
    /// [`transition_buffers`]: hal::CommandEncoder::transition_buffers
    /// [`transition_textures`]: hal::CommandEncoder::transition_textures
    /// [`DeferredQuerySetResolve::insertion_point`]: query::DeferredQuerySetResolve::insertion_point
    fn close_and_swap(&mut self) -> Result<(), DeviceError> {
        self.close_and_insert_at(self.list.len() - 1)
    }

    /// Finish the current command buffer and insert it at the beginning
    /// of [`self.list`][l].
    ///
    /// On return, the underlying hal encoder is closed.
    ///
    /// # Panics
    ///
    /// - If the encoder is not open.
    ///
    /// # Warning
    ///
    /// All existing [`DeferredQuerySetResolve::insertion_point`] values
    /// will be invalidated.
    ///
    /// [l]: InnerCommandEncoder::list
    /// [`DeferredQuerySetResolve::insertion_point`]: query::DeferredQuerySetResolve::insertion_point
    pub(crate) fn close_and_push_front(&mut self) -> Result<(), DeviceError> {
        self.close_and_insert_at(0)
    }

    /// Finish the current command buffer and insert it at the given index
    /// in [`self.list`][l].
    ///
    /// On return, the underlying hal encoder is closed.
    ///
    /// # Panics
    ///
    /// - If the encoder is not open.
    ///
    /// # Warning
    ///
    /// Any [`DeferredQuerySetResolve::insertion_point`] value that is
    /// >= `index` will be invalidated.
    ///
    /// [l]: InnerCommandEncoder::list
    /// [`DeferredQuerySetResolve::insertion_point`]: query::DeferredQuerySetResolve::insertion_point
    pub(crate) fn close_and_insert_at(&mut self, index: usize) -> Result<(), DeviceError> {
        assert!(self.is_open);
        self.is_open = false;

        let cmd_buf =
            unsafe { self.raw.end_encoding() }.map_err(|e| self.device.handle_hal_error(e))?;
        self.list.insert(index, cmd_buf);

        Ok(())
    }

    /// Finish the current command buffer, and push it onto
    /// the end of [`self.list`][l].
    ///
    /// On return, the underlying hal encoder is closed.
    ///
    /// # Panics
    ///
    /// - If the encoder is not open.
    ///
    /// [l]: InnerCommandEncoder::list
    pub(crate) fn close(&mut self) -> Result<(), DeviceError> {
        assert!(self.is_open);
        self.is_open = false;

        let cmd_buf =
            unsafe { self.raw.end_encoding() }.map_err(|e| self.device.handle_hal_error(e))?;
        self.list.push(cmd_buf);

        Ok(())
    }

    /// Finish the current command buffer, if any, and add it to the
    /// end of [`self.list`][l].
    ///
    /// If we have opened this command encoder, finish its current
    /// command buffer, and push it onto the end of [`self.list`][l].
    /// If this command buffer is closed, do nothing.
    ///
    /// On return, the underlying hal encoder is closed.
    ///
    /// [l]: InnerCommandEncoder::list
    pub(crate) fn close_if_open(&mut self) -> Result<(), DeviceError> {
        if self.is_open {
            self.is_open = false;
            let cmd_buf =
                unsafe { self.raw.end_encoding() }.map_err(|e| self.device.handle_hal_error(e))?;
            self.list.push(cmd_buf);
        }

        Ok(())
    }

    /// If the command encoder is not open, begin recording a new command buffer.
    ///
    /// If the command encoder was already open, does nothing.
    ///
    /// In both cases, returns a reference to the raw encoder.
    fn open_if_closed(&mut self) -> Result<&mut dyn hal::DynCommandEncoder, DeviceError> {
        if !self.is_open {
            let hal_label = hal_label(Some(&*self.label), self.device.instance_flags);
            unsafe { self.raw.begin_encoding(hal_label) }
                .map_err(|e| self.device.handle_hal_error(e))?;
            self.is_open = true;
        }

        Ok(self.raw.as_mut())
    }

    /// Begin recording a new command buffer, if we haven't already.
    ///
    /// The underlying hal encoder is put in the "recording" state.
    pub(crate) fn open(&mut self) -> Result<&mut dyn hal::DynCommandEncoder, DeviceError> {
        if !self.is_open {
            let hal_label = hal_label(Some(&*self.label), self.device.instance_flags);
            unsafe { self.raw.begin_encoding(hal_label) }
                .map_err(|e| self.device.handle_hal_error(e))?;
            self.is_open = true;
        }

        Ok(self.raw.as_mut())
    }

    /// Ends the recording into the open command buffer, if any, for another one
    /// to follow it. A backend that records several at once keeps it open for
    /// the transitions of a pass, or for more commands after them.
    pub(crate) fn put_aside(&mut self) -> Result<(), DeviceError> {
        if self.is_open && self.raw.sets_aside() {
            self.is_open = false;
            self.aside.push(unsafe { self.raw.set_aside() });
        }
        self.close_if_open()
    }

    /// Records on in the command buffer put aside, if any. Otherwise the
    /// encoder stays closed.
    pub(crate) fn take_up(&mut self) {
        assert!(!self.is_open);
        if let Some(buffer) = self.aside.pop() {
            unsafe { self.raw.take_up(buffer) };
            self.is_open = true;
        }
    }

    /// Opens the command buffer for what has to run before the open one, a
    /// pass: the one put aside before it, or a new one.
    fn open_before(
        &mut self,
        label: Option<&str>,
    ) -> Result<&mut dyn hal::DynCommandEncoder, DeviceError> {
        assert!(self.is_open);
        if !self.raw.sets_aside() {
            self.close()?;
            return self.open_pass(label);
        }
        if let Some(before) = self.aside.last_mut() {
            unsafe { self.raw.swap_aside(before.as_mut()) };
            return Ok(self.raw.as_mut());
        }
        self.aside.push(unsafe { self.raw.set_aside() });
        self.is_open = false;
        self.open_pass(label)
    }

    /// Closes the command buffer of [`Self::open_before`]. The one after it is
    /// open again where the backend records several at once.
    fn close_before(&mut self) -> Result<(), DeviceError> {
        if !self.raw.sets_aside() {
            return self.close_and_swap();
        }
        let mut before = self.aside.pop().expect("the pass waits aside");
        unsafe { self.raw.swap_aside(before.as_mut()) };
        unsafe { self.raw.end_aside(before.as_mut()) }
            .map_err(|e| self.device.handle_hal_error(e))?;
        self.list.push(before);
        Ok(())
    }

    /// Begin recording a new command buffer for a render or compute pass, with
    /// its own label.
    ///
    /// The underlying hal encoder is put in the "recording" state.
    ///
    /// # Panics
    ///
    /// - If the encoder is already open.
    pub(crate) fn open_transit(
        &mut self,
        instance_flags: wgt::InstanceFlags,
    ) -> Result<&mut dyn hal::DynCommandEncoder, DeviceError> {
        if !self.is_open {
            self.open_pass(hal_label(Some("(wgpu internal) Transit"), instance_flags))?;
        }
        Ok(self.raw.as_mut())
    }

    pub(crate) fn open_pass(
        &mut self,
        label: Option<&str>,
    ) -> Result<&mut dyn hal::DynCommandEncoder, DeviceError> {
        assert!(!self.is_open);

        let hal_label = hal_label(label, self.device.instance_flags);
        unsafe { self.raw.begin_encoding(hal_label) }
            .map_err(|e| self.device.handle_hal_error(e))?;
        self.is_open = true;

        Ok(self.raw.as_mut())
    }
}

impl Drop for InnerCommandEncoder {
    fn drop(&mut self) {
        while self.is_open || !self.aside.is_empty() {
            if self.is_open {
                unsafe { self.raw.discard_encoding() };
                self.is_open = false;
            }
            self.take_up();
        }
        unsafe {
            self.raw.reset_all(&mut self.list.drain(..));
        }
        // SAFETY: We are in the Drop impl and we don't use self.raw anymore after this point.
        let raw = unsafe { ManuallyDrop::take(&mut self.raw) };
        self.device.command_allocator.release_encoder(raw);
    }
}

/// The mutable state of a [`CommandBuffer`].
pub struct CommandBufferMutable {
    /// The [`wgpu_hal::Api::CommandBuffer`]s we've built so far, and the encoder
    /// they belong to.
    ///
    /// [`wgpu_hal::Api::CommandBuffer`]: hal::Api::CommandBuffer
    pub(crate) encoder: InnerCommandEncoder,

    /// All the resources that the commands recorded so far have referred to.
    pub(crate) trackers: Tracker,

    /// The regions of buffers and textures these commands will read and write.
    ///
    /// This is used to determine which portions of which
    /// buffers/textures we actually need to initialize. If we're
    /// definitely going to write to something before we read from it,
    /// we don't need to clear its contents.
    buffer_memory_init_actions: Vec<BufferInitTrackerAction>,
    texture_memory_actions: CommandBufferTextureMemoryActions,

    as_actions: Vec<AsAction>,
    pub(crate) temp_resources: Vec<TempResource>,

    indirect_draw_validation_resources: crate::indirect_validation::DrawResources,

    /// Commands of other encoders that run ahead of `commands`. They have a list
    /// of their own, so a frame moves neither list to join them.
    commands_ahead: Vec<Command<ArcReferences>>,
    pub(crate) commands: Vec<Command<ArcReferences>>,

    /// If tracing, `command_encoder_finish` replaces the `Arc`s in `commands`
    /// with integer pointers, and moves them into `trace_commands`.
    #[cfg(feature = "trace")]
    pub(crate) trace_commands: Option<Vec<Command<PointerReferences>>>,

    /// Tracks which query slots have been written by commands in this encoder.
    pub(crate) query_set_writes: query::QuerySetWrites,
    /// Query set resolves that had to be deferred to submit time.
    pub(crate) deferred_query_set_resolves: Vec<query::DeferredQuerySetResolve>,

    /// Whether a submission validated this finished buffer where it lies and
    /// will take it to process it. A later place in the same batch finds it
    /// submitted.
    submission_claimed: bool,
}

type ArcCommands = alloc::vec::IntoIter<ArcCommand>;

fn joined(mut first: Vec<ArcCommand>, mut last: Vec<ArcCommand>) -> Vec<ArcCommand> {
    if first.is_empty() {
        return last;
    }
    first.append(&mut last);
    first
}

impl CommandBufferMutable {
    /// Takes the recorded commands in the order in which they run.
    fn take_commands(&mut self) -> core::iter::Chain<ArcCommands, ArcCommands> {
        let ahead = mem::take(&mut self.commands_ahead);
        ahead.into_iter().chain(mem::take(&mut self.commands))
    }

    fn release_anv_clear_tickets(&mut self) {
        for command in self.commands_ahead.iter_mut().chain(&mut self.commands) {
            if let ArcCommand::RunRenderPass {
                anv_clear_ticket, ..
            } = command
            {
                if let Some(ticket) = anv_clear_ticket.take() {
                    self.encoder
                        .device
                        .raw()
                        .release_anv_pass_clear_ticket(ticket);
                }
            }
        }
    }
}

impl CommandBufferMutable {
    /// Lets go of what only the submission needed. The rest lives until the GPU
    /// has run the commands.
    pub(crate) fn shed_submitted(&mut self) {
        self.buffer_memory_init_actions = Vec::new();
        self.texture_memory_actions = Default::default();
        self.as_actions = Vec::new();
        self.query_set_writes = Default::default();
        self.deferred_query_set_resolves = Vec::new();
    }
}

/// A buffer of commands to be submitted to the GPU for execution.
///
/// Once a command buffer is submitted to the queue, its [`CommandBufferMutable`]
/// is taken and becomes the property of the submission queue.
pub struct CommandBuffer {
    pub(crate) device: Arc<Device>,
    /// The `label` from the descriptor used to create the resource.
    label: String,

    /// The mutable state of this command buffer.
    pub(crate) data: Mutex<CommandEncoderStatus>,
}

impl Drop for CommandBuffer {
    #[allow(trivial_casts)]
    fn drop(&mut self) {
        profiling::scope!("CommandBuffer::drop");
        api_log!("CommandBuffer::drop {:?}", self as *const _);
        resource_log!("Drop {}", self.error_ident());
    }
}

impl CommandEncoder {
    pub(crate) fn new(
        encoder: Box<dyn hal::DynCommandEncoder>,
        device: &Arc<Device>,
        label: &Label,
    ) -> Self {
        CommandEncoder {
            device: device.clone(),
            label: label.to_string(),
            data: Mutex::new(
                rank::COMMAND_BUFFER_DATA,
                CommandEncoderStatus::Recording {
                    inner: Box::new(CommandBufferMutable {
                        encoder: InnerCommandEncoder {
                            raw: ManuallyDrop::new(encoder),
                            list: SmallVec::new(),
                            device: device.clone(),
                            is_open: false,
                            aside: ArrayVec::new(),
                            api: EncodingApi::Undecided,
                            label: label.to_string().into(),
                        },
                        trackers: Tracker::new(
                            device.ordered_buffer_usages,
                            device.ordered_texture_usages,
                        ),
                        buffer_memory_init_actions: Default::default(),
                        texture_memory_actions: Default::default(),
                        as_actions: Default::default(),
                        temp_resources: Default::default(),
                        indirect_draw_validation_resources:
                            crate::indirect_validation::DrawResources::new(device.clone()),
                        commands_ahead: Vec::new(),
                        commands: Vec::new(),
                        query_set_writes: Default::default(),
                        deferred_query_set_resolves: Default::default(),
                        submission_claimed: false,
                        #[cfg(feature = "trace")]
                        trace_commands: if device.trace.lock().is_some() {
                            Some(Vec::new())
                        } else {
                            None
                        },
                    }),
                    locked: false,
                },
            ),
        }
    }

    pub(crate) fn new_invalid(
        device: &Arc<Device>,
        label: &Label,
        err: CommandEncoderError,
    ) -> Arc<Self> {
        Arc::new(CommandEncoder {
            device: device.clone(),
            label: label.to_string(),
            data: Mutex::new(rank::COMMAND_BUFFER_DATA, make_error_state(err)),
        })
    }

    pub(crate) fn validate_pass_timestamp_writes<E>(
        device: &Device,
        timestamp_writes: &PassTimestampWrites<Arc<QuerySet>>,
    ) -> Result<PassTimestampWrites, E>
    where
        E: From<TimestampWritesError>
            + From<QueryUseError>
            + From<DeviceError>
            + From<MissingFeatures>
            + From<InvalidResourceError>,
    {
        let &PassTimestampWrites {
            ref query_set,
            beginning_of_pass_write_index,
            end_of_pass_write_index,
        } = timestamp_writes;

        device.require_features(wgt::Features::TIMESTAMP_QUERY)?;

        query_set.check_is_valid()?;
        query_set.same_device(device)?;

        for idx in [beginning_of_pass_write_index, end_of_pass_write_index]
            .into_iter()
            .flatten()
        {
            query_set.validate_query(SimplifiedQueryType::Timestamp, idx, None)?;
        }

        if let Some((begin, end)) = beginning_of_pass_write_index.zip(end_of_pass_write_index) {
            if begin == end {
                return Err(TimestampWritesError::IndicesEqual { idx: begin }.into());
            }
        }

        if beginning_of_pass_write_index
            .or(end_of_pass_write_index)
            .is_none()
        {
            return Err(TimestampWritesError::IndicesMissing.into());
        }

        Ok(PassTimestampWrites {
            query_set: query_set.clone(),
            beginning_of_pass_write_index,
            end_of_pass_write_index,
        })
    }

    pub(crate) fn merge_tracker_without_barriers(
        base: &mut Tracker,
        head: &Tracker,
        snatch_guard: &SnatchGuard,
    ) {
        base.buffers.set_from_tracker(&head.buffers);
        base.textures.set_from_tracker(&head.textures);
        base.buffers.drain_transitions(snatch_guard).for_each(drop);
        drop(base.textures.drain_transitions(snatch_guard));
    }

    pub(crate) fn merge_scope_without_barriers(
        base: &mut Tracker,
        head: &UsageScope,
        snatch_guard: &SnatchGuard,
    ) {
        base.buffers.set_from_usage_scope(&head.buffers);
        base.textures.set_from_usage_scope(&head.textures);
        base.buffers.drain_transitions(snatch_guard).for_each(drop);
        drop(base.textures.drain_transitions(snatch_guard));
    }

    pub(crate) fn insert_barriers_from_tracker(
        raw: &mut dyn hal::DynCommandEncoder,
        base: &mut Tracker,
        head: &Tracker,
        snatch_guard: &SnatchGuard,
    ) {
        profiling::scope!("insert_barriers");

        base.buffers.set_from_tracker(&head.buffers);
        base.textures.set_from_tracker(&head.textures);

        Self::drain_barriers(raw, base, snatch_guard);
    }

    pub(crate) fn insert_barriers_from_scope(
        raw: &mut dyn hal::DynCommandEncoder,
        base: &mut Tracker,
        head: &UsageScope,
        snatch_guard: &SnatchGuard,
    ) {
        profiling::scope!("insert_barriers");

        base.buffers.set_from_usage_scope(&head.buffers);
        base.textures.set_from_usage_scope(&head.textures);

        Self::drain_barriers(raw, base, snatch_guard);
    }

    pub(crate) fn drain_barriers(
        raw: &mut dyn hal::DynCommandEncoder,
        base: &mut Tracker,
        snatch_guard: &SnatchGuard,
    ) {
        profiling::scope!("drain_barriers");

        let buffer_barriers = base
            .buffers
            .drain_transitions(snatch_guard)
            .collect::<SmallVec<[_; BARRIERS]>>();
        let texture_barriers = base
            .textures
            .drain_transitions(snatch_guard)
            .collect::<SmallVec<[_; BARRIERS]>>();

        unsafe {
            raw.transition_buffers(&buffer_barriers);
            raw.transition_textures(&texture_barriers);
        }
    }

    pub(crate) fn insert_barriers_from_device_tracker(
        raw: &mut dyn hal::DynCommandEncoder,
        base: &mut DeviceTracker,
        head: &Tracker,
        snatch_guard: &SnatchGuard,
    ) {
        profiling::scope!("insert_barriers_from_device_tracker");

        let buffer_barriers = base
            .buffers
            .set_from_tracker_and_drain_transitions(&head.buffers, snatch_guard)
            .collect::<SmallVec<[_; BARRIERS]>>();

        let texture_barriers = base
            .textures
            .set_from_tracker_and_drain_transitions(&head.textures, snatch_guard)
            .collect::<SmallVec<[_; BARRIERS]>>();

        unsafe {
            raw.transition_buffers(&buffer_barriers);
            raw.transition_textures(&texture_barriers);
        }
    }

    /// Encodes the recorded commands. Each command kind but the render pass
    /// encodes in a function of its own (`#[inline(never)]`): inlined, every
    /// kind joined the one function each submission runs, and a WebAssembly
    /// page compiles a function whole at its first call, so its first frame
    /// compiled compute, copy, query and ray tracing encoding it never ran.
    fn encode_commands(
        device: &Arc<Device>,
        cmd_buf_data: &mut CommandBufferMutable,
    ) -> Result<(), CommandEncoderError> {
        device.check_is_valid()?;
        let snatch_guard = device.snatchable_lock.read();
        let mut debug_scope_depth = 0;

        if cmd_buf_data.encoder.api == EncodingApi::Raw {
            // Should have panicked on the first call that switched APIs,
            // but lets be sure.
            assert!(cmd_buf_data.commands_ahead.is_empty());
            assert!(cmd_buf_data.commands.is_empty());
        }


        #[cfg(feature = "trace")]
        if device.trace.lock().is_some() {
            cmd_buf_data.trace_commands = Some(
                cmd_buf_data
                    .commands_ahead
                    .iter()
                    .chain(&cmd_buf_data.commands)
                    .map(crate::device::trace::IntoTrace::to_trace)
                    .collect(),
            );
        }

        struct CommandTicketGuard<'a> {
            device: &'a Device,
            commands: core::iter::Chain<ArcCommands, ArcCommands>,
        }
        impl Drop for CommandTicketGuard<'_> {
            fn drop(&mut self) {
                for command in &mut self.commands {
                    if let ArcCommand::RunRenderPass {
                        anv_clear_ticket: Some(ticket),
                        ..
                    } = command
                    {
                        self.device.raw().release_anv_pass_clear_ticket(ticket);
                    }
                }
            }
        }

        let mut command_guard = CommandTicketGuard {
            device,
            commands: cmd_buf_data.take_commands(),
        };
        while let Some(command) = command_guard.commands.next() {
            if matches!(
                command,
                ArcCommand::RunRenderPass { .. }
                    | ArcCommand::RunComputePass { .. }
                    | ArcCommand::ResolveQuerySet { .. }
                    | ArcCommand::RunRayTracingPass { .. }
            ) {
                // Compute passes and render passes can accept either an
                // open or closed encoder. Resolving query sets needs to
                // potentially close and open the encoder. This state
                // object holds an `InnerCommandEncoder`. See the
                // documentation of [`EncodingState`].
                let mut state = EncodingState {
                    device,
                    raw_encoder: &mut cmd_buf_data.encoder,
                    tracker: &mut cmd_buf_data.trackers,
                    buffer_memory_init_actions: &mut cmd_buf_data.buffer_memory_init_actions,
                    texture_memory_actions: &mut cmd_buf_data.texture_memory_actions,
                    as_actions: &mut cmd_buf_data.as_actions,
                    temp_resources: &mut cmd_buf_data.temp_resources,
                    indirect_draw_validation_resources: &mut cmd_buf_data
                        .indirect_draw_validation_resources,
                    snatch_guard: &snatch_guard,
                    debug_scope_depth: &mut debug_scope_depth,
                    query_set_writes: &mut cmd_buf_data.query_set_writes,
                    deferred_query_set_resolves: &mut cmd_buf_data.deferred_query_set_resolves,
                };

                match command {
                    ArcCommand::RunRenderPass {
                        pass,
                        color_attachments,
                        depth_stencil_attachment,
                        timestamp_writes,
                        occlusion_query_set,
                        multiview_mask,
                        anv_clear_ticket,
                    } => {
                        api_log!(
                            "Begin encoding render pass with '{}' label",
                            pass.label.as_deref().unwrap_or("")
                        );
                        let res = render::encode_render_pass(
                            &mut state,
                            pass,
                            color_attachments,
                            depth_stencil_attachment,
                            timestamp_writes,
                            occlusion_query_set,
                            multiview_mask,
                            anv_clear_ticket,
                        );
                        match res.as_ref() {
                            Err(err) => {
                                api_log!("Finished encoding render pass ({err:?})")
                            }
                            Ok(_) => {
                                api_log!("Finished encoding render pass (success)")
                            }
                        }
                        res?;
                    }
                    ArcCommand::RunComputePass {
                        pass,
                        timestamp_writes,
                    } => {
                        api_log!(
                            "Begin encoding compute pass with '{}' label",
                            pass.label.as_deref().unwrap_or("")
                        );
                        let res = compute::encode_compute_pass(&mut state, pass, timestamp_writes);
                        match res.as_ref() {
                            Err(err) => {
                                api_log!("Finished encoding compute pass ({err:?})")
                            }
                            Ok(_) => {
                                api_log!("Finished encoding compute pass (success)")
                            }
                        }
                        res?;
                    }
                    ArcCommand::ResolveQuerySet {
                        query_set,
                        start_query,
                        query_count,
                        destination,
                        destination_offset,
                    } => {
                        query::resolve_query_set(
                            &mut state,
                            query_set,
                            start_query,
                            query_count,
                            destination,
                            destination_offset,
                        )?;
                    }
                    ArcCommand::RunRayTracingPass { pass } => {
                        // Without the `ray-tracing` feature, no device has a feature
                        // that records a ray tracing pass, and the encoder is left out
                        // of the build.
                        if !cfg!(feature = "ray-tracing") {
                            return Err(MissingFeatures(
                                wgt::Features::EXPERIMENTAL_RAY_TRACING_PIPELINES,
                            )
                            .into());
                        }
                        api_log!(
                            "Begin encoding ray tracing pass with '{}' label",
                            pass.label.as_deref().unwrap_or("")
                        );
                        let res = ray_tracing_pass::encode_ray_tracing_pass(&mut state, pass);
                        match res.as_ref() {
                            Err(err) => {
                                api_log!("Finished encoding ray tracing pass ({err:?})")
                            }
                            Ok(_) => {
                                api_log!("Finished encoding ray tracing pass (success)")
                            }
                        }
                        res?;
                    }
                    _ => unreachable!(),
                }
            } else {
                // All the other non-pass encoding routines assume the
                // encoder is open, so open it if necessary. This state
                // object holds an `&mut dyn hal::DynCommandEncoder`. By
                // convention, a bare HAL encoder reference in
                // [`EncodingState`] must always be an open encoder.
                let raw_encoder = cmd_buf_data.encoder.open_if_closed()?;
                let mut state = EncodingState {
                    device,
                    raw_encoder,
                    tracker: &mut cmd_buf_data.trackers,
                    buffer_memory_init_actions: &mut cmd_buf_data.buffer_memory_init_actions,
                    texture_memory_actions: &mut cmd_buf_data.texture_memory_actions,
                    as_actions: &mut cmd_buf_data.as_actions,
                    temp_resources: &mut cmd_buf_data.temp_resources,
                    indirect_draw_validation_resources: &mut cmd_buf_data
                        .indirect_draw_validation_resources,
                    snatch_guard: &snatch_guard,
                    debug_scope_depth: &mut debug_scope_depth,
                    query_set_writes: &mut cmd_buf_data.query_set_writes,
                    deferred_query_set_resolves: &mut cmd_buf_data.deferred_query_set_resolves,
                };
                match command {
                    ArcCommand::CopyBufferToBuffer {
                        src,
                        src_offset,
                        dst,
                        dst_offset,
                        size,
                    } => {
                        transfer::copy_buffer_to_buffer(
                            &mut state, &src, src_offset, &dst, dst_offset, size,
                        )?;
                    }
                    ArcCommand::CopyBufferToTexture { src, dst, size } => {
                        transfer::copy_buffer_to_texture(&mut state, &src, &dst, &size)?;
                    }
                    ArcCommand::CopyTextureToBuffer { src, dst, size } => {
                        transfer::copy_texture_to_buffer(&mut state, &src, &dst, &size)?;
                    }
                    ArcCommand::CopyTextureToTexture { src, dst, size } => {
                        transfer::copy_texture_to_texture(&mut state, &src, &dst, &size)?;
                    }
                    ArcCommand::ClearBuffer { dst, offset, size } => {
                        clear::clear_buffer(&mut state, dst, offset, size)?;
                    }
                    ArcCommand::ClearTexture {
                        dst,
                        subresource_range,
                    } => {
                        clear::clear_texture_cmd(&mut state, dst, &subresource_range)?;
                    }
                    ArcCommand::WriteTimestamp {
                        query_set,
                        query_index,
                    } => {
                        query::write_timestamp(&mut state, query_set, query_index)?;
                    }
                    ArcCommand::PushDebugGroup(label) => {
                        push_debug_group(&mut state, &label)?;
                    }
                    ArcCommand::PopDebugGroup => {
                        pop_debug_group(&mut state)?;
                    }
                    ArcCommand::InsertDebugMarker(label) => {
                        insert_debug_marker(&mut state, &label)?;
                    }
                    ArcCommand::BuildAccelerationStructures { blas, tlas } => {
                        if !cfg!(feature = "ray-tracing") {
                            return Err(
                                MissingFeatures(wgt::Features::EXPERIMENTAL_RAY_QUERY).into()
                            );
                        }
                        ray_tracing::build_acceleration_structures(&mut state, blas, tlas)?;
                    }
                    ArcCommand::TransitionResources {
                        buffer_transitions,
                        texture_transitions,
                    } => {
                        transition_resources::transition_resources(
                            &mut state,
                            buffer_transitions,
                            texture_transitions,
                        )?;
                    }
                    ArcCommand::RunComputePass { .. }
                    | ArcCommand::RunRenderPass { .. }
                    | ArcCommand::ResolveQuerySet { .. }
                    | ArcCommand::RunRayTracingPass { .. } => {
                        unreachable!()
                    }
                }
            }
        }

        if debug_scope_depth > 0 {
            Err(CommandEncoderError::DebugGroupError(
                DebugGroupError::MissingPop,
            ))?;
        }

        // Close the encoder, unless it was closed already by a render or compute pass
        // or its last command buffer stays open for the end of a submission.
        cmd_buf_data.encoder.put_aside()?;

        // Note: if we want to stop tracking the swapchain texture view,
        // this is the place to do it.

        Ok(())
    }

    /// Finishes a command encoder, creating a command buffer and returning errors that were
    /// deferred until now.
    fn finish_inner(
        self: &Arc<Self>,
        desc: &wgt::CommandBufferDescriptor<Label>,
    ) -> (Arc<CommandBuffer>, Option<EncoderError>) {
        profiling::scope!("CommandEncoder::finish");

        let status = self.data.lock().finish();

        let res = match status {
            CommandEncoderStatus::Finished(mut cmd_buf_data) => {
                match Self::encode_commands(&self.device, &mut cmd_buf_data) {
                    Ok(()) => Ok(cmd_buf_data),
                    Err(error) => Err(EncoderErrorState {
                        error: error.into(),
                        #[cfg(feature = "trace")]
                        trace_commands: mem::take(&mut cmd_buf_data.trace_commands),
                    }),
                }
            }
            CommandEncoderStatus::Error(error_state) => Err(error_state),
            _ => unreachable!(),
        };

        let (data, error) = match res {
            Err(EncoderErrorState {
                error,
                #[cfg(feature = "trace")]
                trace_commands,
            }) => {
                // Normally, commands are added to the trace when submitted, but
                // since this command buffer won't be submitted, add it to the
                // trace now.
                #[cfg(feature = "trace")]
                if let Some(trace) = self.device.trace.lock().as_mut() {
                    use alloc::string::ToString;

                    trace.add(crate::device::trace::Action::FailedCommands {
                        commands: trace_commands,
                        failed_at_submit: None,
                        error: error.to_string(),
                    });
                }

                if matches!(&error, EncoderError::First(first) if first.is_destroyed_error()) {
                    // Errors related to destroyed resources are not reported until the
                    // command buffer is submitted.
                    (make_error_state(error), None)
                } else {
                    (make_error_state(error.clone()), Some(error))
                }
            }

            Ok(data) => (CommandEncoderStatus::Finished(data), None),
        };

        let cmd_buf = Arc::new(CommandBuffer {
            device: self.device.clone(),
            label: desc.label.to_string(),
            data: Mutex::new(rank::COMMAND_BUFFER_DATA, data),
        });

        (cmd_buf, error)
    }

    /// Ends `first` and records its commands ahead of the commands that this
    /// encoder holds, so both go to the GPU in one command buffer.
    pub fn record_first(&self, first: &Self) {
        let commands = first.data.lock().take_commands();
        self.data.lock().insert_first(commands);
    }

    pub fn finish(
        self: &Arc<Self>,
        desc: &wgt::CommandBufferDescriptor<Label>,
    ) -> Arc<CommandBuffer> {
        let (cmd_buf, error) = self.finish_inner(desc);
        if let Some(error) = error {
            self.device
                .handle_error(error, Some(self.label()), "CommandEncoder::finish");
        }
        cmd_buf
    }
}

impl CommandBuffer {
    /// Replay commands from a trace.
    ///
    /// This is exposed for the `player` crate only. It is not a public API.
    /// It is not guaranteed to apply all of the validation that the original
    /// entrypoints provide.
    #[doc(hidden)]
    pub fn from_trace(device: &Arc<Device>, commands: Vec<Command<ArcReferences>>) -> Arc<Self> {
        #[cfg(webgl)]
        {
            clear::clear_buffer::link();
            clear::clear_texture_cmd::link();
            compute::encode_compute_pass::link();
            query::resolve_query_set::link();
            render::execute_bundle::link();
            transfer::copy_buffer_to_texture::link();
            transition_resources::transition_resources::link();
        }
        let encoder = device.create_command_encoder(&wgt::CommandEncoderDescriptor { label: None });
        let mut cmd_enc_status = encoder.data.lock();
        cmd_enc_status.replay(commands);
        drop(cmd_enc_status);

        encoder.finish(&wgt::CommandBufferDescriptor { label: None })
    }

    /// Validates the finished buffer for a submission where it lies, under
    /// its lock, and claims it for that submission: a later place in the
    /// batch finds it submitted. The buffer's
    /// recorded state moves once, when [`Self::take_claimed`] takes it to be
    /// processed, instead of into a list of the batch and out again.
    ///
    /// The outer error is the buffer's own state: one an encoder error left,
    /// which the buffer gives up for the submitted state, or the submitted
    /// state itself. The inner result is `validate`'s.
    pub(crate) fn validate_for_submission<E>(
        &self,
        validate: impl FnOnce(&mut CommandBufferMutable) -> Result<(), E>,
    ) -> Result<Result<(), E>, EncoderError> {
        use CommandEncoderStatus as St;
        let mut status = self.data.lock();
        match &mut *status {
            St::Finished(data) if !data.submission_claimed => {
                data.submission_claimed = true;
                Ok(validate(data))
            }
            St::Finished(_) => Err(EncoderStateError::Submitted.into()),
            St::Error(_) => {
                let given_up =
                    mem::replace(&mut *status, make_error_state(EncoderStateError::Submitted));
                drop(status);
                let St::Error(EncoderErrorState { error, .. }) = given_up else {
                    unreachable!("the buffer was in the error state")
                };
                Err(error)
            }
            St::Recording { .. } | St::Consumed => unreachable!(),
        }
    }

    /// Takes the buffer that [`Self::validate_for_submission`] claimed for
    /// this submission, to be processed, and leaves it submitted.
    pub(crate) fn take_claimed(&self) -> Box<CommandBufferMutable> {
        use CommandEncoderStatus as St;
        let taken = mem::replace(
            &mut *self.data.lock(),
            make_error_state(EncoderStateError::Submitted),
        );
        match taken {
            St::Finished(data) => data,
            _ => unreachable!("a claimed buffer stays finished until its submission takes it"),
        }
    }

    /// Leaves the buffer submitted, as a submission that failed leaves every
    /// buffer of its batch.
    pub(crate) fn leave_submitted(&self) {
        let given_up = mem::replace(
            &mut *self.data.lock(),
            make_error_state(EncoderStateError::Submitted),
        );
        drop(given_up);
    }

    /// Leaves the buffer submitted unless the batch claimed it at an earlier
    /// place, which the failed submission leaves submitted after.
    pub(crate) fn leave_submitted_unless_claimed(&self) {
        use CommandEncoderStatus as St;
        let mut status = self.data.lock();
        if matches!(&*status, St::Finished(data) if data.submission_claimed) {
            return;
        }
        let given_up = mem::replace(&mut *status, make_error_state(EncoderStateError::Submitted));
        drop(status);
        drop(given_up);
    }
}

crate::impl_resource_type!(CommandBuffer);
crate::impl_labeled!(CommandBuffer);
crate::impl_parent_device!(CommandBuffer);
crate::impl_storage_item!(CommandBuffer);

/// A stream of commands for a render pass or compute pass.
///
/// This also contains side tables referred to by certain commands,
/// like dynamic offsets for [`SetBindGroup`] or string data for
/// [`InsertDebugMarker`].
///
/// Render passes use `BasePass<RenderCommand>`, whereas compute
/// passes use `BasePass<ComputeCommand>`.
///
/// [`SetBindGroup`]: RenderCommand::SetBindGroup
/// [`InsertDebugMarker`]: RenderCommand::InsertDebugMarker
#[doc(hidden)]
#[derive(Debug, Clone)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct BasePass<C, E> {
    pub label: Option<String>,

    /// If the pass is invalid, contains the error that caused the invalidation.
    ///
    /// If the pass is valid, this is `None`.
    ///
    /// Passes are serialized into traces. but we don't support doing so for
    /// passes containing errors. These serde attributes allow `E` to be
    /// `Infallible`.
    #[cfg_attr(feature = "serde", serde(skip, default = "Option::default"))]
    pub error: Option<E>,

    /// The stream of commands.
    ///
    /// The commands are moved out of this vector when the pass is ended (i.e.
    /// at the same time that `parent` is taken out of the
    /// `ComputePass`/`RenderPass`).
    pub commands: Vec<C>,

    /// Dynamic offsets consumed by [`SetBindGroup`] commands in `commands`.
    ///
    /// Each successive `SetBindGroup` consumes the next
    /// [`num_dynamic_offsets`] values from this list.
    pub dynamic_offsets: DynamicOffsets,

    /// Strings used by debug instructions.
    ///
    /// Each successive [`PushDebugGroup`] or [`InsertDebugMarker`]
    /// instruction consumes the next `len` bytes from this vector.
    pub string_data: Vec<u8>,
}

impl<C: Clone, E: Clone> BasePass<C, E> {
    fn new(label: &Label) -> Self {
        Self {
            label: label.as_deref().map(str::to_owned),
            error: None,
            commands: Vec::new(),
            dynamic_offsets: DynamicOffsets::new(),
            string_data: Vec::new(),
        }
    }

    fn new_invalid(label: &Label, err: E) -> Self {
        Self {
            label: label.as_deref().map(str::to_owned),
            error: Some(err),
            commands: Vec::new(),
            dynamic_offsets: DynamicOffsets::new(),
            string_data: Vec::new(),
        }
    }

    /// Takes the commands from the pass, or returns an error if the pass is
    /// invalid.
    ///
    /// This is called when the pass is ended, at the same time that the
    /// `parent` member of the `ComputePass` or `RenderPass` containing the pass
    /// is taken.
    fn take(&mut self) -> Result<BasePass<C, Infallible>, E> {
        match self.error.take() {
            Some(err) => Err(err),
            None => Ok(BasePass {
                label: self.label.clone(),
                error: None,
                commands: mem::take(&mut self.commands),
                dynamic_offsets: mem::take(&mut self.dynamic_offsets),
                string_data: mem::take(&mut self.string_data),
            }),
        }
    }
}

/// Checks the state of a [`compute::ComputePass`] or [`render::RenderPass`] and
/// evaluates to a mutable reference to the [`BasePass`], if the pass is open and
/// valid.
///
/// If the pass is ended or not valid, **returns from the invoking function**,
/// like the `?` operator.
///
/// If the pass is ended (i.e. the application is attempting to record a command
/// on a finished pass), returns `Err(EncoderStateError::Ended)` from the
/// invoking function, for immediate propagation as a validation error.
///
/// If the pass is open but invalid (i.e. a previous command encountered an
/// error), returns `Ok(())` from the invoking function. The pass should already
/// have stored the previous error, which will be transferred to the parent
/// encoder when the pass is ended, and then raised as a validation error when
/// `finish()` is called for the parent).
///
/// Although in many cases the functionality of `pass_base!` could be achieved
/// by combining a helper method on the passes with the `pass_try!` macro,
/// taking the mutable reference to the base pass in a macro avoids borrowing
/// conflicts when a reference to some other member of the pass struct is
/// needed simultaneously with the base pass reference.
macro_rules! pass_base {
    ($pass:expr, $scope:expr $(,)?) => {
        match (&$pass.parent, &$pass.base.error) {
            // Pass is ended
            (&None, _) => return Err(EncoderStateError::Ended).map_pass_err($scope),
            // Pass is invalid
            (&Some(_), &Some(_)) => return Ok(()),
            // Pass is open and valid
            (&Some(_), &None) => &mut $pass.base,
        }
    };
}
pub(crate) use pass_base;

/// Handles the error case in an expression of type `Result<T, E>`.
///
/// This macro operates like the `?` operator (or, in early Rust versions, the
/// `try!` macro, hence the name `pass_try`). **When there is an error, the
/// macro returns from the invoking function.** However, `Ok(())`, and not the
/// error itself, is returned. The error is stored in the pass and will later be
/// transferred to the parent encoder when the pass ends, and then raised as a
/// validation error when `finish()` is called for the parent.
///
/// `pass_try!` also calls [`MapPassErr::map_pass_err`] to annotate the error
/// with the command being encoded at the time it occurred.
macro_rules! pass_try {
    ($base:expr, $scope:expr, $res:expr $(,)?) => {
        match $res.map_pass_err($scope) {
            Ok(val) => val,
            Err(err) => {
                $base.error.get_or_insert(err);
                return Ok(());
            }
        }
    };
}
pub(crate) use pass_try;

/// Errors related to the state of a command or pass encoder.
///
/// The exact behavior of these errors may change based on the resolution of
/// <https://github.com/gpuweb/gpuweb/issues/5207>.
#[macro_rules_attribute::apply(error_debug!)]
#[derive(Clone, Error)]
#[non_exhaustive]
pub enum EncoderStateError {
    /// Used internally by wgpu functions to indicate the encoder already
    /// contained an error. This variant should usually not be seen by users of
    /// the API, since an effort should be made to provide the caller with a
    /// more specific reason for the encoder being invalid.
    #[error("Encoder is invalid")]
    Invalid,

    /// Returned immediately when an attempt is made to encode a command using
    /// an encoder that has already finished.
    #[error("Encoding must not have ended")]
    Ended,

    /// Returned by a subsequent call to `encoder.finish()`, if there was an
    /// attempt to open a second pass on the encoder while it was locked for
    /// a first pass (i.e. the first pass was still open).
    ///
    /// Note: only command encoders can be locked (not pass encoders).
    #[error("Encoder is locked by a previously created render/compute pass. Before recording any new commands, the pass must be ended.")]
    Locked,

    /// Returned when attempting to end a pass if the parent encoder is not
    /// locked. This can only happen if pass begin/end calls are mismatched.
    #[error(
        "Encoder is not currently locked. A pass can only be ended while the encoder is locked."
    )]
    Unlocked,

    /// The command buffer has already been submitted.
    ///
    /// Although command encoders and command buffers are distinct WebGPU
    /// objects, we use `CommandEncoderStatus` for both.
    #[error("This command buffer has already been submitted.")]
    Submitted,
}

impl WebGpuError for EncoderStateError {
    fn webgpu_error_type(&self) -> ErrorType {
        match self {
            EncoderStateError::Invalid
            | EncoderStateError::Ended
            | EncoderStateError::Locked
            | EncoderStateError::Unlocked
            | EncoderStateError::Submitted => ErrorType::Validation,
        }
    }
}

#[derive(Clone, Debug, Error)]
#[non_exhaustive]
pub enum CommandEncoderError {
    #[error(transparent)]
    State(#[from] EncoderStateError),
    #[error(transparent)]
    Device(#[from] DeviceError),
    #[error(transparent)]
    InvalidResource(#[from] InvalidResourceError),
    #[error(transparent)]
    DestroyedResource(#[from] DestroyedResourceError),
    #[error(transparent)]
    ResourceUsage(#[from] ResourceUsageCompatibilityError),
    #[error(transparent)]
    DebugGroupError(#[from] DebugGroupError),
    #[error(transparent)]
    MissingFeatures(#[from] MissingFeatures),
    #[error(transparent)]
    Transfer(#[from] TransferError),
    #[error(transparent)]
    Clear(#[from] ClearError),
    #[error(transparent)]
    Query(#[from] QueryError),
    #[cfg(feature = "ray-tracing")]
    #[error(transparent)]
    BuildAccelerationStructure(#[from] BuildAccelerationStructureError),
    #[error(transparent)]
    TransitionResources(#[from] TransitionResourcesError),
    #[error(transparent)]
    ComputePass(#[from] ComputePassError),
    #[error(transparent)]
    RenderPass(#[from] RenderPassError),
    #[cfg(feature = "ray-tracing")]
    #[error(transparent)]
    RayTracingPass(#[from] RayTracingPassError),
}

// Without the `ray-tracing` feature no device has a feature that these need, so
// the errors' texts and copies stay out of the build.
#[cfg(not(feature = "ray-tracing"))]
impl From<BuildAccelerationStructureError> for CommandEncoderError {
    fn from(err: BuildAccelerationStructureError) -> Self {
        match err {
            BuildAccelerationStructureError::Device(e) => Self::Device(e),
            BuildAccelerationStructureError::EncoderState(e) => Self::State(e),
            BuildAccelerationStructureError::MissingFeatures(e) => Self::MissingFeatures(e),
            _ => MissingFeatures(wgt::Features::EXPERIMENTAL_RAY_QUERY).into(),
        }
    }
}

#[cfg(not(feature = "ray-tracing"))]
impl From<RayTracingPassError> for CommandEncoderError {
    fn from(err: RayTracingPassError) -> Self {
        match *err.inner {
            RayTracingPassErrorInner::Device(e) => Self::Device(e),
            RayTracingPassErrorInner::EncoderState(e) => Self::State(e),
            RayTracingPassErrorInner::MissingFeatures(e) => Self::MissingFeatures(e),
            _ => MissingFeatures(wgt::Features::EXPERIMENTAL_RAY_TRACING_PIPELINES).into(),
        }
    }
}

impl From<InvalidOrDestroyedResourceError> for CommandEncoderError {
    fn from(err: InvalidOrDestroyedResourceError) -> Self {
        match err {
            InvalidOrDestroyedResourceError::InvalidResource(e) => Self::InvalidResource(e),
            InvalidOrDestroyedResourceError::DestroyedResource(e) => Self::DestroyedResource(e),
        }
    }
}

/// The first error of an encoder. The encoder's `finish` reports it, and the
/// submission of its command buffer reports it again.
#[derive(Clone, Debug, Error)]
pub enum EncoderError {
    /// Every encoder that ends or that a pass locks holds one, so it takes no
    /// block of its own.
    #[error(transparent)]
    State(EncoderStateError),
    #[error(transparent)]
    First(Arc<CommandEncoderError>),
}

impl<E: Into<CommandEncoderError>> From<E> for EncoderError {
    fn from(error: E) -> Self {
        match error.into() {
            CommandEncoderError::State(state) => Self::State(state),
            error => Self::First(Arc::new(error)),
        }
    }
}

impl WebGpuError for EncoderError {
    fn webgpu_error_type(&self) -> ErrorType {
        match self {
            Self::State(state) => state.webgpu_error_type(),
            Self::First(error) => error.webgpu_error_type(),
        }
    }
}

impl CommandEncoderError {
    fn is_destroyed_error(&self) -> bool {
        matches!(
            self,
            Self::DestroyedResource(_)
                | Self::Clear(ClearError::DestroyedResource(_))
                | Self::Query(QueryError::DestroyedResource(_))
                | Self::ComputePass(ComputePassError {
                    inner: ComputePassErrorInner::DestroyedResource(_),
                    ..
                })
        ) || if let Self::RenderPass(pass_error) = self {
            matches!(
                pass_error.inner.as_ref(),
                RenderPassErrorInner::DestroyedResource(_)
                    | RenderPassErrorInner::RenderCommand(RenderCommandError::DestroyedResource(_))
                    | RenderPassErrorInner::RenderCommand(RenderCommandError::BindingError(
                        BindingError::DestroyedResource(_),
                    ))
            )
        } else {
            false
        }
    }
}

impl WebGpuError for CommandEncoderError {
    fn webgpu_error_type(&self) -> ErrorType {
        match self {
            Self::Device(e) => e.webgpu_error_type(),
            Self::InvalidResource(e) => e.webgpu_error_type(),
            Self::DebugGroupError(e) => e.webgpu_error_type(),
            Self::MissingFeatures(e) => e.webgpu_error_type(),
            Self::State(e) => e.webgpu_error_type(),
            Self::DestroyedResource(e) => e.webgpu_error_type(),
            Self::Transfer(e) => e.webgpu_error_type(),
            Self::Clear(e) => e.webgpu_error_type(),
            Self::Query(e) => e.webgpu_error_type(),
            #[cfg(feature = "ray-tracing")]
            Self::BuildAccelerationStructure(e) => e.webgpu_error_type(),
            Self::TransitionResources(e) => e.webgpu_error_type(),
            Self::ResourceUsage(e) => e.webgpu_error_type(),
            Self::ComputePass(e) => e.webgpu_error_type(),
            Self::RenderPass(e) => e.webgpu_error_type(),
            #[cfg(feature = "ray-tracing")]
            Self::RayTracingPass(e) => e.webgpu_error_type(),
        }
    }
}

#[macro_rules_attribute::apply(error_debug!)]
#[derive(Clone, Error)]
#[non_exhaustive]
pub enum DebugGroupError {
    #[error("Cannot pop debug group, because number of pushed debug groups is zero")]
    InvalidPop,
    #[error("A debug group was not popped before the encoder was finished")]
    MissingPop,
}

impl WebGpuError for DebugGroupError {
    fn webgpu_error_type(&self) -> ErrorType {
        match self {
            Self::InvalidPop | Self::MissingPop => ErrorType::Validation,
        }
    }
}

#[macro_rules_attribute::apply(error_debug!)]
#[derive(Clone, Error)]
#[non_exhaustive]
pub enum TimestampWritesError {
    #[error(
        "begin and end indices of pass timestamp writes are both set to {idx}, which is not allowed"
    )]
    IndicesEqual { idx: u32 },
    #[error("no begin or end indices were specified for pass timestamp writes, expected at least one to be set")]
    IndicesMissing,
}

impl WebGpuError for TimestampWritesError {
    fn webgpu_error_type(&self) -> ErrorType {
        match self {
            Self::IndicesEqual { .. } | Self::IndicesMissing => ErrorType::Validation,
        }
    }
}

impl CommandEncoder {
    fn push_debug_group_inner(self: &Arc<Self>, label: &str) -> Result<(), EncoderStateError> {
        profiling::scope!("CommandEncoder::push_debug_group");
        api_log!("CommandEncoder::push_debug_group {label}");

        let mut cmd_buf_data = self.data.lock();

        cmd_buf_data.push_with(|| -> Result<_, CommandEncoderError> {
            Ok(ArcCommand::PushDebugGroup(label.to_owned()))
        })
    }

    pub fn push_debug_group(self: &Arc<Self>, label: &str) {
        if let Err(err) = self.push_debug_group_inner(label) {
            self.device
                .handle_error(err, Some(self.label()), "CommandEncoder::push_debug_group");
        }
    }

    fn insert_debug_marker_inner(self: &Arc<Self>, label: &str) -> Result<(), EncoderStateError> {
        profiling::scope!("CommandEncoder::insert_debug_marker");
        api_log!("CommandEncoder::insert_debug_marker {label}");

        let mut cmd_buf_data = self.data.lock();

        cmd_buf_data.push_with(|| -> Result<_, CommandEncoderError> {
            Ok(ArcCommand::InsertDebugMarker(label.to_owned()))
        })
    }

    pub fn insert_debug_marker(self: &Arc<Self>, label: &str) {
        if let Err(err) = self.insert_debug_marker_inner(label) {
            self.device.handle_error(
                err,
                Some(self.label()),
                "CommandEncoder::insert_debug_marker",
            );
        }
    }

    fn pop_debug_group_inner(self: &Arc<Self>) -> Result<(), EncoderStateError> {
        profiling::scope!("CommandEncoder::pop_debug_marker");
        api_log!("CommandEncoder::pop_debug_group");

        let mut cmd_buf_data = self.data.lock();

        cmd_buf_data
            .push_with(|| -> Result<_, CommandEncoderError> { Ok(ArcCommand::PopDebugGroup) })
    }

    pub fn pop_debug_group(self: &Arc<Self>) {
        if let Err(err) = self.pop_debug_group_inner() {
            self.device
                .handle_error(err, Some(self.label()), "CommandEncoder::pop_debug_group");
        }
    }
}

#[inline(never)]
pub(crate) fn push_debug_group(
    state: &mut EncodingState,
    label: &str,
) -> Result<(), CommandEncoderError> {
    *state.debug_scope_depth += 1;

    if !state
        .device
        .instance_flags
        .contains(wgt::InstanceFlags::DISCARD_HAL_LABELS)
    {
        unsafe { state.raw_encoder.begin_debug_marker(label) };
    }

    Ok(())
}

#[inline(never)]
pub(crate) fn insert_debug_marker(
    state: &mut EncodingState,
    label: &str,
) -> Result<(), CommandEncoderError> {
    if !state
        .device
        .instance_flags
        .contains(wgt::InstanceFlags::DISCARD_HAL_LABELS)
    {
        unsafe { state.raw_encoder.insert_debug_marker(label) };
    }

    Ok(())
}

#[inline(never)]
pub(crate) fn pop_debug_group(state: &mut EncodingState) -> Result<(), CommandEncoderError> {
    if *state.debug_scope_depth == 0 {
        return Err(DebugGroupError::InvalidPop.into());
    }
    *state.debug_scope_depth -= 1;

    if !state
        .device
        .instance_flags
        .contains(wgt::InstanceFlags::DISCARD_HAL_LABELS)
    {
        unsafe { state.raw_encoder.end_debug_marker() };
    }

    Ok(())
}

#[derive(Debug, Copy, Clone)]
struct StateChange<T> {
    last_state: Option<T>,
}

impl<T: Clone + PartialEq_> StateChange<T> {
    const fn new() -> Self {
        Self { last_state: None }
    }

    fn set_and_check_redundant(&mut self, new_state: &T) -> bool {
        let already_set = self.last_state.as_ref().is_some_and(|s| s.eq(new_state));
        if !already_set {
            self.last_state = Some(new_state.clone());
        }
        already_set
    }

    fn reset(&mut self) {
        self.last_state = None;
    }
}

impl<T: Clone + PartialEq_> Default for StateChange<T> {
    fn default() -> Self {
        Self::new()
    }
}

trait PartialEq_ {
    fn eq(&self, other: &Self) -> bool;
}

impl<T> PartialEq_ for Arc<T> {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(self, other)
    }
}

impl<T: PartialEq_> PartialEq_ for Option<T> {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Some(a), Some(b)) => a.eq(b),
            (None, None) => true,
            _ => false,
        }
    }
}

#[derive(Debug)]
struct BindGroupStateChange {
    last_states: [StateChange<Option<Arc<BindGroup>>>; hal::MAX_BIND_GROUPS],
}

impl BindGroupStateChange {
    fn new() -> Self {
        Self {
            last_states: [const { StateChange::new() }; hal::MAX_BIND_GROUPS],
        }
    }

    fn set_and_check_redundant(
        &mut self,
        bind_group: &Option<Arc<BindGroup>>,
        index: u32,
        dynamic_offsets: &mut DynamicOffsets,
        offsets: &[wgt::DynamicOffset],
    ) -> bool {
        // For now never deduplicate bind groups with dynamic offsets.
        if offsets.is_empty() {
            // If this get returns None, that means we're well over the limit,
            // so let the call through to get a proper error
            if let Some(current_bind_group) = self.last_states.get_mut(index as usize) {
                // Bail out if we're binding the same bind group.
                if current_bind_group.set_and_check_redundant(bind_group) {
                    return true;
                }
            }
        } else {
            // We intentionally remove the memory of this bind group if we have dynamic offsets,
            // such that if you try to bind this bind group later with _no_ dynamic offsets it
            // tries to bind it again and gives a proper validation error.
            if let Some(current_bind_group) = self.last_states.get_mut(index as usize) {
                current_bind_group.reset();
            }
            dynamic_offsets.extend_from_slice(offsets);
        }
        false
    }
    fn reset(&mut self) {
        self.last_states = [const { StateChange::new() }; hal::MAX_BIND_GROUPS];
    }
}

impl Default for BindGroupStateChange {
    fn default() -> Self {
        Self::new()
    }
}

/// Helper to attach [`PassErrorScope`] to errors.
trait MapPassErr<T> {
    fn map_pass_err(self, scope: PassErrorScope) -> T;
}

impl<T, E, F> MapPassErr<Result<T, F>> for Result<T, E>
where
    E: MapPassErr<F>,
{
    #[inline]
    fn map_pass_err(self, scope: PassErrorScope) -> Result<T, F> {
        self.map_err(|err| err.map_pass_err(scope))
    }
}

impl MapPassErr<PassStateError> for EncoderStateError {
    fn map_pass_err(self, scope: PassErrorScope) -> PassStateError {
        PassStateError { scope, inner: self }
    }
}

#[derive(Clone, Copy, Debug)]
pub enum DrawKind {
    Draw,
    DrawIndirect,
    MultiDrawIndirect,
    MultiDrawIndirectCount,
}

/// The type of draw command(indexed or not, or mesh shader)
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DrawCommandFamily {
    Draw,
    DrawIndexed,
    DrawMeshTasks,
}

/// A command that can be recorded in a pass or bundle.
///
/// This is used to provide context for errors during command recording.
/// [`MapPassErr`] is used as a helper to attach a `PassErrorScope` to
/// an error.
///
/// The [`PassErrorScope::Bundle`] and [`PassErrorScope::Pass`] variants
/// are used when the error occurs during the opening or closing of the
/// pass or bundle.
#[macro_rules_attribute::apply(error_debug!)]
#[derive(Clone, Copy, Error)]
pub enum PassErrorScope {
    // TODO: Extract out the 2 error variants below so that we can always
    // include the ResourceErrorIdent of the pass around all inner errors
    #[error("In a bundle parameter")]
    Bundle,
    #[error("In a pass parameter")]
    Pass,
    #[error("In a set_bind_group command")]
    SetBindGroup,
    #[error("In a set_pipeline command")]
    SetPipelineRender,
    #[error("In a set_pipeline command")]
    SetPipelineCompute,
    #[error("In a set_pipeline command")]
    SetPipelineRayTracing,
    #[error("In a set_immediates command")]
    SetImmediate,
    #[error("In a set_vertex_buffer command")]
    SetVertexBuffer,
    #[error("In a set_index_buffer command")]
    SetIndexBuffer,
    #[error("In a set_blend_constant command")]
    SetBlendConstant,
    #[error("In a set_stencil_reference command")]
    SetStencilReference,
    #[error("In a set_viewport command")]
    SetViewport,
    #[error("In a set_scissor_rect command")]
    SetScissorRect,
    #[error("In a draw command, kind: {kind:?}")]
    Draw {
        kind: DrawKind,
        family: DrawCommandFamily,
    },
    #[error("In a write_timestamp command")]
    WriteTimestamp,
    #[error("In a begin_occlusion_query command")]
    BeginOcclusionQuery,
    #[error("In a end_occlusion_query command")]
    EndOcclusionQuery,
    #[error("In a begin_pipeline_statistics_query command")]
    BeginPipelineStatisticsQuery,
    #[error("In a end_pipeline_statistics_query command")]
    EndPipelineStatisticsQuery,
    #[error("In a transition_resources command")]
    TransitionResources,
    #[error("In a execute_bundle command")]
    ExecuteBundle,
    #[error("In a dispatch command, indirect:{indirect}")]
    Dispatch { indirect: bool },
    #[error("In a push_debug_group command")]
    PushDebugGroup,
    #[error("In a pop_debug_group command")]
    PopDebugGroup,
    #[error("In a insert_debug_marker command")]
    InsertDebugMarker,
    #[error("In a trace rays command, indirect:{indirect}")]
    TraceRays { indirect: bool },
}

/// Variant of `EncoderStateError` that includes the pass scope.
#[macro_rules_attribute::apply(error_debug!)]
#[derive(Clone, Error)]
#[error("{scope}")]
pub struct PassStateError {
    pub scope: PassErrorScope,
    #[source]
    pub(super) inner: EncoderStateError,
}

impl WebGpuError for PassStateError {
    fn webgpu_error_type(&self) -> ErrorType {
        let Self { scope: _, inner } = self;
        inner.webgpu_error_type()
    }
}

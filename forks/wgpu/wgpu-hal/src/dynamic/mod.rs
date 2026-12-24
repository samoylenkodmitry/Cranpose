mod adapter;
mod command;
mod compute_pipeline;
mod device;
mod instance;
mod queue;
mod surface;

pub use adapter::{DynAdapter, DynOpenDevice};
pub use command::DynCommandEncoder;
pub use compute_pipeline::DynComputePipeline;
pub use device::DynDevice;
pub use instance::{DynExposedAdapter, DynInstance};
pub use queue::DynQueue;
pub use surface::{DynAcquiredSurfaceTexture, DynSurface};

use alloc::boxed::Box;
use core::{
    any::{Any, TypeId},
    fmt,
};

use wgt::WasmNotSendSync;

use crate::{
    AccelerationStructureAABBs, AccelerationStructureEntries, AccelerationStructureInstances,
    AccelerationStructureTriangleIndices, AccelerationStructureTriangleTransform,
    AccelerationStructureTriangles, BufferBinding, ExternalTextureBinding, ProgrammableStage,
    TextureBinding,
};

/// Base trait for all resources, allows downcasting via [`Any`].
pub trait DynResource: Any + WasmNotSendSync + 'static {
    fn as_any(&self) -> &dyn Any;
    fn as_any_mut(&mut self) -> &mut dyn Any;
}

/// Utility macro for implementing `DynResource` for a list of types.
macro_rules! impl_dyn_resource {
    ($($type:ty),*) => {
        $(
            impl crate::DynResource for $type {
                fn as_any(&self) -> &dyn ::core::any::Any {
                    self
                }

                fn as_any_mut(&mut self) -> &mut dyn ::core::any::Any {
                    self
                }
            }
        )*
    };
}
pub(crate) use impl_dyn_resource;

/// Extension trait for `DynResource` used by implementations of various dynamic resource traits.
trait DynResourceExt {
    /// # Panics
    ///
    /// - Panics if `self` is not downcastable to `T`.
    fn expect_downcast_ref<T: DynResource>(&self) -> &T;

    /// Unboxes a `Box<dyn DynResource>` to a concrete type.
    ///
    /// # Safety
    ///
    /// - `self` must be the correct concrete type.
    unsafe fn unbox<T: DynResource + 'static>(self: Box<Self>) -> T;
}

impl<R: DynResource + ?Sized> DynResourceExt for R {
    fn expect_downcast_ref<'a, T: DynResource>(&'a self) -> &'a T {
        self.as_any()
            .downcast_ref()
            .expect("Resource doesn't have the expected backend type.")
    }

    unsafe fn unbox<T: DynResource + 'static>(self: Box<Self>) -> T {
        debug_assert!(
            <Self as Any>::type_id(self.as_ref()) == TypeId::of::<T>(),
            "Resource doesn't have the expected type, expected {:?}, got {:?}",
            TypeId::of::<T>(),
            <Self as Any>::type_id(self.as_ref())
        );

        let casted_ptr = Box::into_raw(self).cast::<T>();
        // SAFETY: This is adheres to the safety contract of `Box::from_raw` because:
        //
        // - We are casting the value of a previously `Box`ed value, which guarantees:
        //   - `casted_ptr` is not null.
        //   - `casted_ptr` is valid for reads and writes, though by itself this does not mean
        //     valid reads and writes for `T` (read on for that).
        // - We don't change the allocator.
        // - The contract of `Box::from_raw` requires that an initialized and aligned `T` is stored
        //   within `casted_ptr`.
        *unsafe { Box::from_raw(casted_ptr) }
    }
}

/// `{:?}` of a resource behind one of these traits prints the name of the trait.
/// The table of each backend's type would otherwise hold the derived `Debug` of
/// the type and of all below it, and an app carries that code.
macro_rules! debug_by_name {
    ($($resource:ident),* $(,)?) => {$(
        impl fmt::Debug for dyn $resource {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(stringify!($resource))
            }
        }
    )*};
}

debug_by_name!(
    DynAccelerationStructure,
    DynBindGroup,
    DynBindGroupLayout,
    DynBuffer,
    DynCommandBuffer,
    DynCommandEncoder,
    DynComputePipeline,
    DynFence,
    DynPipelineCache,
    DynPipelineLayout,
    DynQuerySet,
    DynRayTracingPipeline,
    DynRenderPipeline,
    DynSampler,
    DynShaderModule,
    DynSurfaceTexture,
    DynTexture,
    DynTextureView,
);

pub trait DynAccelerationStructure: DynResource {}
pub trait DynBindGroup: DynResource {}
pub trait DynBindGroupLayout: DynResource {}
pub trait DynBuffer: DynResource {}
pub trait DynCommandBuffer: DynResource {}
pub trait DynFence: DynResource {}
pub trait DynPipelineCache: DynResource {}
pub trait DynPipelineLayout: DynResource {}
pub trait DynQuerySet: DynResource {}
pub trait DynRenderPipeline: DynResource {}
pub trait DynRayTracingPipeline: DynResource {}
pub trait DynSampler: DynResource {}
pub trait DynShaderModule: DynResource {}
pub trait DynSurfaceTexture: DynResource + core::borrow::Borrow<dyn DynTexture> {
    /// Which of the surface's presentable images this texture is: the same
    /// value each time the surface hands that image out again, until it is
    /// configured anew. `None` where the backend cannot tell its images
    /// apart.
    fn image_id(&self) -> Option<u64> {
        None
    }

    /// Whether no submission has waited for this texture's acquisition yet,
    /// on a backend whose presentation waits for one.
    fn awaits_acquire(&self) -> bool {
        false
    }
}
pub trait DynTexture: DynResource {}
pub trait DynTextureView: DynResource {}

impl<'a, S> BufferBinding<'a, dyn DynBuffer, S> {
    pub fn expect_downcast<B: DynBuffer>(self) -> BufferBinding<'a, B, S> {
        BufferBinding {
            buffer: self.buffer.expect_downcast_ref(),
            offset: self.offset,
            size: self.size,
        }
    }
}

impl<'a> TextureBinding<'a, dyn DynTextureView> {
    pub fn expect_downcast<T: DynTextureView>(self) -> TextureBinding<'a, T> {
        TextureBinding {
            view: self.view.expect_downcast_ref(),
            usage: self.usage,
        }
    }
}

impl<'a> ExternalTextureBinding<'a, dyn DynBuffer, dyn DynTextureView> {
    pub fn expect_downcast<B: DynBuffer, T: DynTextureView>(
        self,
    ) -> ExternalTextureBinding<'a, B, T> {
        let planes = self.planes.map(|plane| plane.expect_downcast());
        let params = self.params.expect_downcast();
        ExternalTextureBinding { planes, params }
    }
}

impl<'a> ProgrammableStage<'a, dyn DynShaderModule> {
    fn expect_downcast<T: DynShaderModule>(self) -> ProgrammableStage<'a, T> {
        ProgrammableStage {
            module: self.module.expect_downcast_ref(),
            entry_point: self.entry_point,
            constants: self.constants,
            zero_initialize_workgroup_memory: self.zero_initialize_workgroup_memory,
        }
    }
}

impl<'a> AccelerationStructureEntries<'a, dyn DynBuffer> {
    fn expect_downcast<B: DynBuffer>(&self) -> AccelerationStructureEntries<'a, B> {
        match self {
            AccelerationStructureEntries::Instances(instances) => {
                AccelerationStructureEntries::Instances(AccelerationStructureInstances {
                    buffer: instances.buffer.map(|b| b.expect_downcast_ref()),
                    offset: instances.offset,
                    count: instances.count,
                })
            }
            AccelerationStructureEntries::Triangles(triangles) => {
                AccelerationStructureEntries::Triangles(
                    triangles
                        .iter()
                        .map(|t| AccelerationStructureTriangles {
                            vertex_buffer: t.vertex_buffer.map(|b| b.expect_downcast_ref()),
                            vertex_format: t.vertex_format,
                            first_vertex: t.first_vertex,
                            vertex_count: t.vertex_count,
                            vertex_stride: t.vertex_stride,
                            indices: t.indices.as_ref().map(|i| {
                                AccelerationStructureTriangleIndices {
                                    buffer: i.buffer.map(|b| b.expect_downcast_ref()),
                                    format: i.format,
                                    offset: i.offset,
                                    count: i.count,
                                }
                            }),
                            transform: t.transform.as_ref().map(|t| {
                                AccelerationStructureTriangleTransform {
                                    buffer: t.buffer.expect_downcast_ref(),
                                    offset: t.offset,
                                }
                            }),
                            flags: t.flags,
                        })
                        .collect(),
                )
            }
            AccelerationStructureEntries::AABBs(entries) => AccelerationStructureEntries::AABBs(
                entries
                    .iter()
                    .map(|e| AccelerationStructureAABBs {
                        buffer: e.buffer.map(|b| b.expect_downcast_ref()),
                        offset: e.offset,
                        count: e.count,
                        stride: e.stride,
                        flags: e.flags,
                    })
                    .collect(),
            ),
        }
    }
}

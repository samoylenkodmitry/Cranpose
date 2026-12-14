// Per-device cache of compiled GPU pipelines shared across every renderer
// opened on the same `wgpu::Device` (such as multiple desktop windows).

use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use cranpose_ui_graphics::FxHashMap;

use crate::{
    instant_triangles::InstantBindings, lazy_resource::LazyGpuResource, render::ShapePipelineKey,
    run_store::RunBufferMode,
};

type FixedPipelineKey = (wgpu::TextureFormat, &'static str);
type ShapeSlotKey = (wgpu::TextureFormat, RunBufferMode, ShapePipelineKey);

#[derive(Default)]
pub(crate) struct SharedDevicePipelines {
    fixed: Mutex<FxHashMap<FixedPipelineKey, LazyGpuResource<wgpu::RenderPipeline>>>,
    shapes: Mutex<FxHashMap<ShapeSlotKey, Arc<OnceLock<wgpu::RenderPipeline>>>>,
    output_converters: Mutex<FxHashMap<wgpu::TextureFormat, LazyGpuResource<wgpu::RenderPipeline>>>,
    arc_trig_fill: Mutex<FxHashMap<RunBufferMode, LazyGpuResource<wgpu::ComputePipeline>>>,
    instant_bindings: Arc<OnceLock<InstantBindings>>,
}

impl SharedDevicePipelines {
    pub(crate) fn fixed_pipeline(
        &self,
        format: wgpu::TextureFormat,
        label: &'static str,
    ) -> LazyGpuResource<wgpu::RenderPipeline> {
        let mut fixed = self.fixed.lock().unwrap_or_else(PoisonError::into_inner);
        fixed
            .entry((format, label))
            .or_insert_with(|| LazyGpuResource::new(label))
            .clone()
    }

    pub(crate) fn shape_pipeline(
        &self,
        format: wgpu::TextureFormat,
        mode: RunBufferMode,
        key: ShapePipelineKey,
    ) -> Arc<OnceLock<wgpu::RenderPipeline>> {
        let mut shapes = self.shapes.lock().unwrap_or_else(PoisonError::into_inner);
        Arc::clone(
            shapes
                .entry((format, mode, key))
                .or_insert_with(|| Arc::new(OnceLock::new())),
        )
    }

    pub(crate) fn output_converter(
        &self,
        format: wgpu::TextureFormat,
    ) -> LazyGpuResource<wgpu::RenderPipeline> {
        let mut converters = self
            .output_converters
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        converters
            .entry(format)
            .or_insert_with(|| LazyGpuResource::new("output-conversion"))
            .clone()
    }

    pub(crate) fn arc_trig_fill(
        &self,
        mode: RunBufferMode,
    ) -> LazyGpuResource<wgpu::ComputePipeline> {
        let mut fill = self
            .arc_trig_fill
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        fill.entry(mode)
            .or_insert_with(|| LazyGpuResource::new("Arc Trig Fill Pipeline"))
            .clone()
    }

    pub(crate) fn instant_bindings(&self) -> Arc<OnceLock<InstantBindings>> {
        Arc::clone(&self.instant_bindings)
    }
}

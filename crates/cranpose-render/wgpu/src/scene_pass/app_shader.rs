// The pipelines of the app shaders a scene draws with: volumes' and shaded
// surfaces'.

use std::sync::{Arc, Weak};

use cranpose_ui_graphics::space::Multisample;

use super::sample_slot;
use crate::{
    lazy_resource::LazyGpuResource,
    pipeline_compiler::{CompileLane, CompilerSend, PipelineCompiler},
    pipeline_recorder::PipelineRecorder,
    shader_cache::BuiltAppShader,
};

// The pipelines of one app shader, kept while anyone holds the shader, one
// for each of its `N` variants.
pub(crate) struct AppShader<const N: usize> {
    pub(super) source: Weak<str>,
    pub(super) module: LazyGpuResource<Option<BuiltAppShader>>,
    // The variants' pipelines for each sample count, in the order of
    // `super::SAMPLES`.
    pipelines: [[ShaderPipeline; N]; 2],
}

// A volume shader's pipelines, one for each [`super::VolumeVariant`].
pub(crate) type VolumeShader = AppShader<4>;
// A shaded surface's shader's pipelines, one for each [`super::ShadedVariant`].
pub(crate) type ShadedShader = AppShader<7>;

impl<const N: usize> AppShader<N> {
    pub(super) fn new(
        shader: &Arc<str>,
        module: &'static str,
        labels: [[&'static str; N]; 2],
    ) -> Self {
        Self {
            source: Arc::downgrade(shader),
            module: LazyGpuResource::new(module),
            pipelines: labels.map(|labels| labels.map(ShaderPipeline::new)),
        }
    }

    // The pipeline of the variant numbered `variant`.
    pub(crate) fn pipeline(&self, variant: usize, samples: Multisample) -> &ShaderPipeline {
        &self.pipelines[sample_slot(samples)][variant]
    }

    // Whether the built shader guarantees opaque output when content alpha is 1;
    // `None` while the shader module has not finished building.
    pub(crate) fn alpha_preserved(&self) -> Option<bool> {
        self.module
            .get()
            .map(|built| built.as_ref().is_some_and(|shader| shader.preserves_alpha))
    }

    // Whether the built shader guarantees opaque output when content alpha is 1.
    pub(crate) fn preserves_alpha(&self) -> bool {
        self.alpha_preserved().unwrap_or(false)
    }
}

// The kept pipelines of `shader` among `kept`.
pub(super) fn kept_shader<'k, const N: usize>(
    kept: &'k [AppShader<N>],
    shader: &Arc<str>,
) -> Option<&'k AppShader<N>> {
    kept_shader_index(kept, shader).map(|index| &kept[index])
}

// The index of `shader` among `kept`.
pub(super) fn kept_shader_index<const N: usize>(
    kept: &[AppShader<N>],
    shader: &Arc<str>,
) -> Option<usize> {
    // A weak handle keeps the shader's memory, so no other shader takes its
    // address while the pipelines are kept.
    kept.iter()
        .position(|kept| std::ptr::addr_eq(kept.source.as_ptr(), Arc::as_ptr(shader)))
}

// One of an app shader's pipelines; `None` once built when the shader
// does not build.
pub(crate) struct ShaderPipeline {
    resource: LazyGpuResource<Option<wgpu::RenderPipeline>>,
}

impl ShaderPipeline {
    fn new(label: &'static str) -> Self {
        Self {
            resource: LazyGpuResource::new(label),
        }
    }

    pub(super) fn resource(&self) -> &LazyGpuResource<Option<wgpu::RenderPipeline>> {
        &self.resource
    }

    // Queues `job` on the warm-up lane ahead of visibility unless already
    // built or queued.
    pub(crate) fn warm<J>(
        &self,
        compiler: &PipelineCompiler,
        backend: wgpu::Backend,
        job: impl FnOnce() -> J,
    ) where
        J: FnOnce() -> Option<wgpu::RenderPipeline> + CompilerSend + 'static,
    {
        if !compiler.takes_warm_ups() || self.resource.is_demand_queued() {
            return;
        }
        self.resource
            .queue_lazy(compiler, CompileLane::WarmUp, backend, job);
    }

    // The pipeline once built and linked, or `None` while it compiles: a
    // missing one is queued on the demand lane, and built here only when no
    // compiler manages builds (inline tests or parallel WebGPU).
    pub(crate) fn when_ready<J>(
        &self,
        (recorder, compiler, backend): (&PipelineRecorder, &PipelineCompiler, wgpu::Backend),
        job: impl FnOnce() -> J,
    ) -> Option<&Option<wgpu::RenderPipeline>>
    where
        J: FnOnce() -> Option<wgpu::RenderPipeline> + CompilerSend + 'static,
    {
        if let Some(built) = self.resource.get() {
            let ready = (!compiler.is_active() && backend == wgpu::Backend::Gl)
                || built.as_ref().is_none_or(wgpu::RenderPipeline::await_ready);
            return ready.then_some(built);
        }
        if !compiler.is_active() {
            let built = self.resource.for_draw(recorder, backend, job());
            let ready = backend == wgpu::Backend::Gl
                || built.as_ref().is_none_or(wgpu::RenderPipeline::await_ready);
            return ready.then_some(built);
        }
        self.resource
            .queue_lazy(compiler, CompileLane::Required, backend, job);
        None
    }

    pub(crate) fn pending(&self) -> crate::lazy_resource::Pending<Option<wgpu::RenderPipeline>> {
        self.resource.pending()
    }
}

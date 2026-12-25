use std::sync::Arc;
#[cfg(not(target_arch = "wasm32"))]
use std::sync::atomic::AtomicBool;
#[cfg(test)]
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use cranpose_ui_graphics::{FxHashMap, PrecompiledShader};

#[cfg(not(target_arch = "wasm32"))]
use crate::device_pipeline_cache::{PendingModuleGuard, SharedRuntimeShaders, WarmClaimGuard};
use crate::{
    lazy_resource::LazyGpuResource,
    pipeline_compiler::{CompileLane, PipelineCompiler, QueueState},
};

#[derive(Clone)]
pub(super) struct PipelineFactory {
    pub(super) device: wgpu::Device,
    pub(super) pipeline_cache: Option<wgpu::PipelineCache>,
    pub(super) layout: wgpu::PipelineLayout,
    pub(super) format: wgpu::TextureFormat,
    pub(super) backend: wgpu::Backend,
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) shared: Arc<SharedRuntimeShaders>,
    #[cfg(test)]
    pub(super) counters: Arc<BuildCounters>,
}

impl PipelineFactory {
    pub(super) fn module(
        &self,
        source: &str,
        source_hash: u64,
    ) -> Option<super::validation::RuntimeShaderModule> {
        #[cfg(test)]
        self.counters.modules.fetch_add(1, Relaxed);
        #[cfg(not(target_arch = "wasm32"))]
        crate::pipeline_disk_cache::note_runtime_module_created();
        let started = web_time::Instant::now();
        let module = super::validation::create_runtime_shader_module(
            &self.device,
            source,
            source_hash,
            self.backend,
        );
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(built) = module.as_ref() {
            self.shared.record_facts(source_hash, built.facts);
        }
        log::info!(
            "[module] {source_hash:x} {} bytes {:.1}ms on {}",
            source.len(),
            started.elapsed().as_secs_f64() * 1000.0,
            std::thread::current().name().unwrap_or("unnamed thread"),
        );
        module
    }

    pub(super) fn pending_module_guard(&self, key: PipelineKey) -> impl Drop {
        #[cfg(not(target_arch = "wasm32"))]
        {
            PendingModuleGuard::new(
                Arc::clone(&self.shared),
                (key.source, key.overrides, key.forced, self.format),
            )
        }
        #[cfg(target_arch = "wasm32")]
        {
            struct NoopGuard;
            impl Drop for NoopGuard {
                fn drop(&mut self) {}
            }
            let _ = key;
            NoopGuard
        }
    }
}

#[cfg(test)]
#[derive(Default)]
pub(super) struct BuildCounters {
    pub(super) modules: AtomicUsize,
    pub(super) pipelines: AtomicUsize,
}

pub(super) struct ShaderSource {
    pub(super) text: Arc<str>,
    pub(super) precompiled: Option<Arc<PrecompiledShader>>,
    pub(super) module: Option<LazyGpuResource<Option<super::validation::RuntimeShaderModule>>>,
    pub(super) facts: Option<super::validation::ModuleFacts>,
    // The compiler epoch in which a job of this source was last queued.
    pub(super) queued_epoch: u64,
}

impl ShaderSource {
    pub(super) fn from_parts(text: &str, precompiled: Option<Arc<PrecompiledShader>>) -> Self {
        let facts = precompiled
            .as_ref()
            .map(|pre| super::validation::ModuleFacts {
                position_independent: pre.position_independent,
                sizes_input: pre.sizes_input,
                operations: pre.operations,
            });
        Self {
            text: Arc::from(text),
            precompiled,
            module: None,
            facts,
            queued_epoch: 0,
        }
    }

    pub(super) fn shared_module(
        &mut self,
        shared: &SharedRuntimeStore,
        source_hash: u64,
        label: &'static str,
    ) -> LazyGpuResource<Option<super::validation::RuntimeShaderModule>> {
        self.module
            .get_or_insert_with(|| shared.module(source_hash, label))
            .clone()
    }
}

// Bundles the driver cache with the device-wide runtime shader and fixed pipeline tables on native targets.
#[derive(Clone)]
pub(crate) struct PipelineCacheTarget {
    pub(crate) cache: Option<wgpu::PipelineCache>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) shared: Arc<SharedRuntimeShaders>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) device_pipelines: Arc<crate::shared_device_pipelines::SharedDevicePipelines>,
}

impl PipelineCacheTarget {
    pub(crate) fn of(
        #[cfg_attr(
            target_arch = "wasm32",
            expect(
                unused_variables,
                reason = "web keeps runtime shader tables per renderer"
            )
        )]
        device: &Arc<wgpu::Device>,
        cache: Option<wgpu::PipelineCache>,
    ) -> Self {
        #[cfg(not(target_arch = "wasm32"))]
        let device_cache = crate::device_pipeline_cache::DevicePipelineCache::of(device);
        Self {
            cache,
            #[cfg(not(target_arch = "wasm32"))]
            shared: Arc::clone(&device_cache.runtime_shaders),
            #[cfg(not(target_arch = "wasm32"))]
            device_pipelines: Arc::clone(&device_cache.device_pipelines),
        }
    }

    pub(crate) fn fixed_pipeline(
        &self,
        format: wgpu::TextureFormat,
        label: &'static str,
    ) -> crate::fixed_pipeline::FixedPipeline {
        #[cfg(not(target_arch = "wasm32"))]
        {
            crate::fixed_pipeline::FixedPipeline::shared(&self.device_pipelines, format, label)
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = format;
            crate::fixed_pipeline::FixedPipeline::new(label)
        }
    }

    pub(crate) fn fixed_array<const N: usize>(
        &self,
        format: wgpu::TextureFormat,
        labels: [&'static str; N],
    ) -> [crate::fixed_pipeline::FixedPipeline; N] {
        labels.map(|label| self.fixed_pipeline(format, label))
    }

    pub(crate) fn instant_pipelines(
        &self,
        device: &wgpu::Device,
        backend: wgpu::Backend,
        layouts: (&wgpu::BindGroupLayout, &wgpu::BindGroupLayout),
        format: wgpu::TextureFormat,
    ) -> Option<crate::instant_triangles::InstantPipelines> {
        #[cfg(target_arch = "wasm32")]
        let _ = format;
        crate::instant_triangles::InstantPipelines::for_backend(
            device,
            backend,
            layouts,
            #[cfg(not(target_arch = "wasm32"))]
            (&self.device_pipelines, format),
        )
    }

    pub(crate) fn scene_pass(&self, format: wgpu::TextureFormat) -> crate::scene_pass::ScenePass {
        #[cfg(not(target_arch = "wasm32"))]
        {
            crate::scene_pass::ScenePass::with_shared(&self.device_pipelines, format)
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = format;
            crate::scene_pass::ScenePass::default()
        }
    }

    pub(crate) fn shape_factory(
        &self,
        device: &Arc<wgpu::Device>,
        format: wgpu::TextureFormat,
        shader: crate::shared_shader::SharedShader,
        mode: crate::run_store::RunBufferMode,
    ) -> crate::shape_pipelines::ShapePipelineFactory {
        crate::shape_pipelines::ShapePipelineFactory {
            device: Arc::clone(device),
            cache: self.cache.clone(),
            format,
            shader,
            mode,
            #[cfg(not(target_arch = "wasm32"))]
            shared_pipelines: Arc::clone(&self.device_pipelines),
        }
    }

    pub(crate) fn arc_trig_fill_pipeline(
        &self,
        mode: crate::run_store::RunBufferMode,
    ) -> LazyGpuResource<wgpu::ComputePipeline> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.device_pipelines.arc_trig_fill(mode)
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = mode;
            LazyGpuResource::new("Arc Trig Fill Pipeline")
        }
    }

    #[cfg(test)]
    pub(crate) fn unshared(cache: Option<wgpu::PipelineCache>) -> Self {
        Self {
            cache,
            #[cfg(not(target_arch = "wasm32"))]
            shared: Arc::default(),
            #[cfg(not(target_arch = "wasm32"))]
            device_pipelines: Arc::default(),
        }
    }
}

pub(super) struct SharedRuntimeStore {
    #[cfg(not(target_arch = "wasm32"))]
    shared: Arc<SharedRuntimeShaders>,
    #[cfg(target_arch = "wasm32")]
    precompiled: FxHashMap<u64, LazyGpuResource<Option<wgpu::ShaderModule>>>,
}

impl SharedRuntimeStore {
    pub(super) fn new(
        #[cfg_attr(
            target_arch = "wasm32",
            expect(
                unused_variables,
                reason = "web keeps runtime shader tables per renderer"
            )
        )]
        target: &PipelineCacheTarget,
    ) -> Self {
        Self {
            #[cfg(not(target_arch = "wasm32"))]
            shared: Arc::clone(&target.shared),
            #[cfg(target_arch = "wasm32")]
            precompiled: FxHashMap::default(),
        }
    }

    pub(super) fn facts(&self, source_hash: u64) -> Option<super::validation::ModuleFacts> {
        #[cfg(not(target_arch = "wasm32"))]
        return self.shared.facts(source_hash);
        #[cfg(target_arch = "wasm32")]
        {
            let _ = source_hash;
            None
        }
    }

    pub(super) fn module(
        &self,
        source_hash: u64,
        label: &'static str,
    ) -> LazyGpuResource<Option<super::validation::RuntimeShaderModule>> {
        #[cfg(not(target_arch = "wasm32"))]
        return self.shared.module(source_hash, label);
        #[cfg(target_arch = "wasm32")]
        {
            let _ = source_hash;
            LazyGpuResource::new(label)
        }
    }

    pub(super) fn retain_module_if_unbuilt(
        &self,
        key: PipelineKey,
        format: wgpu::TextureFormat,
        module: &LazyGpuResource<Option<super::validation::RuntimeShaderModule>>,
    ) {
        #[cfg(not(target_arch = "wasm32"))]
        self.shared
            .retain_module_if_unbuilt((key.source, key.overrides, key.forced, format), module);
        #[cfg(target_arch = "wasm32")]
        let _ = (key, format, module);
    }

    pub(super) fn precompiled_slot(
        &mut self,
        lib_key: u64,
        label: &'static str,
    ) -> LazyGpuResource<Option<wgpu::ShaderModule>> {
        #[cfg(not(target_arch = "wasm32"))]
        return self.shared.precompiled_module(lib_key, label);
        #[cfg(target_arch = "wasm32")]
        self.precompiled
            .entry(lib_key)
            .or_insert_with(|| LazyGpuResource::new(label))
            .clone()
    }

    pub(super) fn is_ready(&self, key: PipelineKey, format: wgpu::TextureFormat) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        return self
            .shared
            .is_ready((key.source, key.overrides, key.forced, format));
        #[cfg(target_arch = "wasm32")]
        {
            let _ = (key, format);
            false
        }
    }

    pub(super) fn slot_mut<'a>(
        &self,
        pipelines: &'a mut FxHashMap<PipelineKey, PipelineSlot>,
        key: PipelineKey,
        format: wgpu::TextureFormat,
    ) -> &'a mut PipelineSlot {
        #[cfg(not(target_arch = "wasm32"))]
        {
            pipelines.entry(key).or_insert_with(|| {
                let entry = self
                    .shared
                    .pipeline((key.source, key.overrides, key.forced, format));
                PipelineSlot::with_shared(entry.resource, entry.warm_queued)
            })
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = format;
            pipelines.entry(key).or_insert_with(PipelineSlot::new)
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(super) struct PipelineKey {
    pub(super) source: u64,
    pub(super) overrides: u64,
    pub(super) forced: u64,
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) type PipelineIdentity = (u64, u64);

impl PipelineKey {
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn identity(self) -> PipelineIdentity {
        (self.source, self.overrides)
    }

    pub(super) fn general(self) -> Self {
        Self {
            overrides: 0,
            ..self
        }
    }

    pub(super) fn is_general(self) -> bool {
        self == self.general()
    }
}

pub(super) struct PipelineSlot {
    pub(super) resource: LazyGpuResource<Option<wgpu::RenderPipeline>>,
    #[cfg(not(target_arch = "wasm32"))]
    warm_queued: Arc<AtomicBool>,
    pub(super) queued_epoch: u64,
    pub(super) demanded_epoch: u64,
    // An earlier start drew with it, so the browser holds its program.
    #[cfg(all(target_arch = "wasm32", feature = "gl-templates"))]
    pub(super) recorded: bool,
}

impl PipelineSlot {
    #[cfg(target_arch = "wasm32")]
    pub(super) fn new() -> Self {
        Self {
            resource: LazyGpuResource::new("runtime-shader"),
            queued_epoch: 0,
            demanded_epoch: 0,
            #[cfg(feature = "gl-templates")]
            recorded: false,
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn with_shared(
        resource: LazyGpuResource<Option<wgpu::RenderPipeline>>,
        warm_queued: Arc<AtomicBool>,
    ) -> Self {
        Self {
            resource,
            warm_queued,
            queued_epoch: 0,
            demanded_epoch: 0,
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn try_claim_warm(&self) -> Option<WarmClaimGuard> {
        if self.resource.get().is_some() {
            return None;
        }
        WarmClaimGuard::try_acquire(&self.warm_queued, &self.resource)
    }

    pub(super) fn is_ready(&self) -> bool {
        self.resource
            .get()
            .is_some_and(|built| built.as_ref().is_none_or(wgpu::RenderPipeline::await_ready))
    }

    // Whether the slot's own program is there or comes next: a frame asked for
    // it or the browser holds it. An app's warm-up alone can wait.
    #[cfg(all(target_arch = "wasm32", feature = "gl-templates"))]
    pub(super) fn comes_next(&self) -> bool {
        self.resource.get().is_some()
            || self.recorded
            || (self.queued_epoch != 0 && self.demanded_epoch == self.queued_epoch)
    }

    pub(super) fn mark_queued(&mut self, epoch: u64, lane: CompileLane) {
        self.queued_epoch = epoch;
        if matches!(lane, CompileLane::Demanded | CompileLane::Covered) {
            self.demanded_epoch = epoch;
        }
    }

    pub(super) fn should_queue(
        compiler: &PipelineCompiler,
        existing: Option<&Self>,
        lane: CompileLane,
    ) -> bool {
        let (queued, demanded) = existing.map_or((0, 0), |s| (s.queued_epoch, s.demanded_epoch));
        match compiler.warm_queue_state(queued) {
            QueueState::BuildInline => false,
            QueueState::Enqueue => true,
            QueueState::InFlight => {
                matches!(lane, CompileLane::Demanded | CompileLane::Covered) && demanded != queued
            }
        }
    }
}

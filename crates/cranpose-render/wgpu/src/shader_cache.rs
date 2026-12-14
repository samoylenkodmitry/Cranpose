#[cfg(test)]
use std::sync::atomic::Ordering::Relaxed;
use std::{
    hash::{Hash, Hasher},
    sync::Arc,
};

#[cfg(not(target_arch = "wasm32"))]
use cranpose_ui_graphics::runtime_shader_overrides_hash;
use cranpose_ui_graphics::{
    DrawSpecialization, FxHashMap, FxHashSet, PrecompiledShader, RuntimeShader,
    runtime_shader_source_hash,
};
pub(crate) use slot::PipelineCacheTarget;
use slot::{PipelineFactory, ShaderSource, SharedRuntimeStore};
pub(crate) use validation::{ModuleFacts, RuntimeShaderModule};

use crate::{
    lazy_resource::LazyGpuResource,
    pipeline_compiler::{CompileLane, PipelineCompiler, QueueState},
    pipeline_records::ShaderPipelineRecord,
};

pub(crate) fn shader_specialization_enabled() -> bool {
    !cranpose_core::DIAGNOSTICS
        .no_shader_specialization
        .equals("1")
}

/// How the pipeline a lookup returned fits the draw: the specialization it
/// asked for, the shader's general pipeline because the draw asked for
/// nothing more, or a first screen's stand-in, folded only to what its
/// materials share, while the specialization compiles. Both land on the
/// specialization's bytes, shading every feature it folded away.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ShaderPipelineFit {
    Specialized,
    General,
    Fallback,
}

const MODULE_LABEL: &str = "runtime-shader module";

struct PipelineJob {
    factory: PipelineFactory,
    source: Arc<str>,
    key: PipelineKey,
    module: LazyGpuResource<Option<RuntimeShaderModule>>,
    precompiled: Option<crate::precompiled_shaders::PrecompiledJob>,
    #[cfg(not(target_arch = "wasm32"))]
    warm_recorder: Option<crate::pipeline_recorder::PipelineRecorder>,
    constants: Vec<(&'static str, f64)>,
}

impl PipelineJob {
    fn build(self) -> Option<wgpu::RenderPipeline> {
        let Self {
            factory,
            source,
            key,
            module,
            precompiled,
            #[cfg(not(target_arch = "wasm32"))]
            warm_recorder,
            constants,
        } = self;
        let _pending_module = factory.pending_module_guard(key);
        let label = format!(
            "runtime-shader source={:016x} overrides={:016x} forced={:016x} constants={}",
            key.source,
            key.overrides,
            key.forced,
            constants.len(),
        );
        let color = wgpu::ColorTargetState {
            format: factory.format,
            blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
            write_mask: wgpu::ColorWrites::ALL,
        };
        let pipeline = {
            let prebuilt = precompiled.and_then(|pre| {
                pre.build_pipeline(
                    &factory.device,
                    factory.pipeline_cache.as_ref(),
                    &factory.layout,
                    factory.backend,
                    &label,
                    color.clone(),
                )
            });
            match prebuilt {
                Some(pipeline) => pipeline,
                None => {
                    if source.is_empty() {
                        return None;
                    }
                    let module = module
                        .get_or_init(factory.backend, || factory.module(&source, key.source))
                        .as_ref()?;
                    validation::build_wgsl_pipeline(
                        &factory.device,
                        factory.pipeline_cache.as_ref(),
                        &factory.layout,
                        &label,
                        module,
                        &constants,
                        color,
                    )
                }
            }
        };
        #[cfg(test)]
        factory.counters.pipelines.fetch_add(1, Relaxed);
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(recorder) = warm_recorder {
            recorder.note_warmed_shader(key.source, key.overrides, &constants);
        }
        Some(pipeline)
    }
}

/// The compiled pipelines of every runtime shader a frame has drawn or a
/// warm-up named, keyed by source, override set and draw. Specializations
/// compile on the background compiler while the shader's general pipeline
/// draws in their place; a general pipeline the frame needs before its
/// warm-up finished is waited for, or built on the spot when none was
/// queued.
pub(crate) struct ShaderPipelineCache {
    factory: PipelineFactory,
    compiler: PipelineCompiler,
    sources: FxHashMap<u64, ShaderSource>,
    facts_cache: FxHashMap<u64, ModuleFacts>,
    shared: SharedRuntimeStore,
    pipelines: FxHashMap<PipelineKey, PipelineSlot>,
    forced: Vec<&'static str>,
    forced_hash: u64,
    // The sources whose module a job or a draw asked for since their module
    // was last let go.
    modules_out: Vec<u64>,
    /// The shared stand-ins of the last launch's first screen.
    stand_ins: Vec<StandIn>,
    /// The recorded pipelines a stand-in covers, queued once the first frame
    /// is drawn.
    after_first_frame: Vec<(PipelineKey, Vec<(&'static str, f64)>)>,
    /// The pipelines draws asked for, each noted once for the next launches.
    noted: FxHashSet<PipelineKey>,
    /// The pipelines this build's launches drew, which the loaded driver
    /// cache holds: a draw builds one in its frame as a cache hit.
    #[cfg(not(target_arch = "wasm32"))]
    cached: FxHashSet<PipelineIdentity>,
    recorder: crate::pipeline_recorder::PipelineRecorder,
}

impl ShaderPipelineCache {
    // `bind_group_layouts` are the effect's texture and uniform groups, in
    // that order.
    pub(crate) fn new(
        device: &wgpu::Device,
        compiler: PipelineCompiler,
        pipeline_cache: PipelineCacheTarget,
        backend: wgpu::Backend,
        format: wgpu::TextureFormat,
        bind_group_layouts: [&wgpu::BindGroupLayout; 2],
        recorder: crate::pipeline_recorder::PipelineRecorder,
    ) -> Self {
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Effect Pipeline Layout"),
            bind_group_layouts: &bind_group_layouts.map(Some),
            immediate_size: 0,
        });
        let shared = SharedRuntimeStore::new(&pipeline_cache);
        Self {
            factory: PipelineFactory {
                device: device.clone(),
                pipeline_cache: pipeline_cache.cache,
                layout,
                format,
                backend,
                #[cfg(not(target_arch = "wasm32"))]
                shared: Arc::clone(&pipeline_cache.shared),
                #[cfg(test)]
                counters: Arc::default(),
            },
            compiler,
            sources: FxHashMap::default(),
            facts_cache: FxHashMap::default(),
            shared,
            pipelines: FxHashMap::default(),
            forced: Vec::new(),
            forced_hash: 0,
            modules_out: Vec::new(),
            stand_ins: Vec::new(),
            after_first_frame: Vec::new(),
            noted: FxHashSet::default(),
            #[cfg(not(target_arch = "wasm32"))]
            cached: FxHashSet::default(),
            recorder,
        }
    }

    pub(crate) fn set_forced_flags(&mut self, flags: impl Iterator<Item = &'static str>) {
        let mut forced: Vec<&'static str> = flags.collect();
        forced.sort_unstable();
        if forced == self.forced {
            return;
        }
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        forced.hash(&mut hasher);
        self.forced_hash = if forced.is_empty() {
            0
        } else {
            hasher.finish()
        };
        self.forced = forced;
    }

    fn key(&self, shader: &RuntimeShader, specialization: DrawSpecialization<'_>) -> PipelineKey {
        PipelineKey {
            source: shader.source_hash(),
            overrides: if shader_specialization_enabled() {
                specialization.overrides_hash()
            } else {
                0
            },
            forced: self.forced_hash,
        }
    }

    fn job(
        &mut self,
        shader: &RuntimeShader,
        specialization: DrawSpecialization<'_>,
        key: PipelineKey,
    ) -> PipelineJob {
        let entry = self.ensure_source(key.source, shader.source(), shader.precompiled().cloned());
        if entry.precompiled.is_none()
            && let Some(pre) = shader.precompiled()
        {
            entry.precompiled = Some(Arc::clone(pre));
            entry.facts.get_or_insert(ModuleFacts {
                position_independent: pre.position_independent,
                sizes_input: pre.sizes_input,
            });
        }
        let constants = if key.overrides == 0 {
            Vec::new()
        } else {
            specialization.overrides().to_vec()
        };
        self.source_job(key, constants)
    }

    // The job building `key` from its registered source with `constants`,
    // the overrides the key's hash names.
    fn source_job(
        &mut self,
        key: PipelineKey,
        mut constants: Vec<(&'static str, f64)>,
    ) -> PipelineJob {
        self.note_module_out(key.source);
        let source = self
            .sources
            .get_mut(&key.source)
            .expect("registered shader");
        validation::force_declared_flags(&self.forced, &source.text, &mut constants);
        let module = source.shared_module(&self.shared, key.source, MODULE_LABEL);
        let (text, precompiled_ref) = (Arc::clone(&source.text), source.precompiled.clone());
        let precompiled = crate::precompiled_shaders::prepare_job(
            &self.factory.device,
            self.factory.backend,
            |lib_key| {
                self.shared
                    .precompiled_slot(lib_key, "runtime-shader precompiled")
            },
            (key.source, key.overrides, key.forced),
            precompiled_ref.as_ref(),
        );
        if precompiled.is_none() {
            self.shared
                .retain_module_if_unbuilt(key, self.factory.format, &module);
        }
        PipelineJob {
            factory: self.factory.clone(),
            source: text,
            key,
            module,
            precompiled,
            #[cfg(not(target_arch = "wasm32"))]
            warm_recorder: None,
            constants,
        }
    }

    pub(crate) fn position_independent(&mut self, shader: &RuntimeShader) -> bool {
        shader.position_independent() || self.facts(shader).position_independent
    }

    // Whether `shader` asks the size of its input texture: a layer that
    // it alone draws takes a transparent input of one texel where it does
    // not.
    pub(crate) fn sizes_input(&mut self, shader: &RuntimeShader) -> bool {
        self.facts(shader).sizes_input
    }

    fn facts(&mut self, shader: &RuntimeShader) -> ModuleFacts {
        let hash = shader.source_hash();
        if let Some(&known) = self.facts_cache.get(&hash) {
            return known;
        }
        let known =
            crate::precompiled_shaders::lookup_precompiled_facts(hash, shader.precompiled())
                .or_else(|| self.shared.facts(hash))
                .unwrap_or_else(|| {
                    self.ensure_source(hash, shader.source(), shader.precompiled().cloned());
                    let Some(source) = self.sources.get_mut(&hash) else {
                        return ModuleFacts::UNKNOWN;
                    };
                    if let Some(known) = source.facts {
                        return known;
                    }
                    let known = source
                        .module
                        .get_or_insert_with(|| self.shared.module(hash, MODULE_LABEL))
                        .for_draw(&self.recorder, self.factory.backend, || {
                            self.factory.module(&source.text, hash)
                        })
                        .as_ref()
                        .map_or(ModuleFacts::UNKNOWN, |module| module.facts);
                    source.facts = Some(known);
                    self.note_module_out(hash);
                    known
                });
        self.facts_cache.insert(hash, known);
        known
    }

    fn note_module_out(&mut self, source: u64) {
        if !self.modules_out.contains(&source) {
            self.modules_out.push(source);
        }
    }

    // Ends a frame: sources whose module is built drop it. A later build parses
    // the source again.
    pub(crate) fn end_frame(&mut self) {
        let sources = &mut self.sources;
        self.modules_out.retain(|hash| {
            let Some(source) = sources.get_mut(hash) else {
                return false;
            };
            match source.module.as_ref().and_then(LazyGpuResource::get) {
                // a queued job makes it
                None => source.module.is_some(),
                Some(Some(module)) => {
                    source.facts.get_or_insert(module.facts);
                    source.module = None;
                    false
                }
                // an invalid source holds nothing and stays known
                Some(None) => false,
            }
        });
    }

    fn ensure_source(
        &mut self,
        source_hash: u64,
        text: &str,
        precompiled: Option<Arc<PrecompiledShader>>,
    ) -> &mut ShaderSource {
        self.sources
            .entry(source_hash)
            .or_insert_with(|| ShaderSource::from_parts(text, precompiled))
    }

    fn slot_mut(&mut self, key: PipelineKey) -> &mut PipelineSlot {
        self.shared
            .slot_mut(&mut self.pipelines, key, self.factory.format)
    }

    fn slot(&mut self, key: PipelineKey) -> LazyGpuResource<Option<wgpu::RenderPipeline>> {
        self.slot_mut(key).resource.clone()
    }

    fn queued_epoch(&self, key: PipelineKey) -> u64 {
        self.pipelines.get(&key).map_or(0, |slot| slot.queued_epoch)
    }

    fn ready(&self, key: PipelineKey) -> bool {
        self.pipelines.get(&key).map_or_else(
            || self.shared.is_ready(key, self.factory.format),
            PipelineSlot::is_ready,
        )
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn claim_if_unbuilt(
        &mut self,
        key: PipelineKey,
        lane: CompileLane,
    ) -> Option<Option<crate::device_pipeline_cache::WarmClaimGuard>> {
        let slot = self.slot_mut(key);
        if slot.resource.get().is_some() {
            return None;
        }
        if lane == CompileLane::WarmUp {
            Some(Some(slot.try_claim_warm()?))
        } else {
            Some(None)
        }
    }

    fn request(
        &mut self,
        shader: &RuntimeShader,
        specialization: DrawSpecialization<'_>,
        key: PipelineKey,
        lane: CompileLane,
    ) {
        if !PipelineSlot::should_queue(&self.compiler, self.pipelines.get(&key), lane) {
            return;
        }
        #[cfg(not(target_arch = "wasm32"))]
        let Some(warm_claim) = self.claim_if_unbuilt(key, lane) else {
            return;
        };
        #[cfg(not(target_arch = "wasm32"))]
        let mut job = self.job(shader, specialization, key);
        #[cfg(target_arch = "wasm32")]
        let job = self.job(shader, specialization, key);
        #[cfg(target_arch = "wasm32")]
        if lane == CompileLane::WarmUp {
            self.make_module_ahead(key.source, job.precompiled.clone());
        }
        #[cfg(not(target_arch = "wasm32"))]
        if lane == CompileLane::WarmUp && key.forced == 0 {
            job.warm_recorder = Some(self.recorder.clone());
        }
        let slot = self
            .shared
            .slot_mut(&mut self.pipelines, key, self.factory.format);
        let assigned = slot
            .resource
            .queue(&self.compiler, lane, self.factory.backend, move || {
                #[cfg(not(target_arch = "wasm32"))]
                let _warm_claim = warm_claim;
                job.build()
            });
        slot.mark_queued(assigned, lane);
    }

    // On WebGPU, makes a warm-up's shader module in the page's idle periods
    // ahead of the warm-ups' compiles, which run one at a time.
    #[cfg(target_arch = "wasm32")]
    fn make_module_ahead(
        &mut self,
        source_hash: u64,
        precompiled: Option<crate::precompiled_shaders::PrecompiledJob>,
    ) {
        if let Some(pre) = precompiled {
            let (device, backend) = (self.factory.device.clone(), self.factory.backend);
            self.compiler.make_module_ahead(move || {
                let _ = pre.module(&device, backend);
            });
            return;
        }
        let shared = &self.shared;
        let Some(source) = self.sources.get_mut(&source_hash) else {
            return;
        };
        if std::mem::replace(&mut source.module_ahead, true) {
            return;
        }
        let module = source.shared_module(shared, source_hash, MODULE_LABEL);
        let (factory, text) = (self.factory.clone(), Arc::clone(&source.text));
        self.compiler.make_module_ahead(move || {
            module.get_or_init(factory.backend, || factory.module(&text, source_hash));
        });
    }

    pub(crate) fn warm(&mut self, shader: &RuntimeShader) {
        if !self.compiler.takes_warm_ups() {
            return;
        }
        let specialization = shader.draw_specialization(0);
        let key = self.key(shader, specialization);
        self.request(shader, specialization, key, CompileLane::WarmUp);
    }

    pub(crate) fn get_or_create(
        &mut self,
        shader: &RuntimeShader,
        specialization: DrawSpecialization<'_>,
    ) -> Option<(&wgpu::RenderPipeline, ShaderPipelineFit)> {
        let key = self.key(shader, specialization);
        self.note_drawn(specialization, key);
        let (build, fit, stand_in) = self.choose(shader, specialization, key);
        if !self.ready(build) {
            self.build_now(shader, specialization, build, stand_in);
        }
        self.slot_mut(build)
            .resource
            .get()
            .and_then(Option::as_ref)
            .map(|pipeline| (pipeline, fit))
    }

    fn is_ready_without_queueing_state(&self, key: PipelineKey) -> bool {
        self.compiler.queue_state(self.queued_epoch(key)) == QueueState::BuildInline
    }

    pub(crate) fn is_ready_without_queueing(
        &self,
        shader: &RuntimeShader,
        specialization: DrawSpecialization<'_>,
    ) -> bool {
        let key = self.key(shader, specialization);
        if self.is_ready_without_queueing_state(key) {
            #[cfg(target_arch = "wasm32")]
            if self.factory.backend == wgpu::Backend::BrowserWebGpu {
                return self.ready(key);
            }
            return true;
        }
        if self.ready(key) || self.cached_or_prebuilt(shader, key) {
            return true;
        }
        if specialization.exact()
            && key != key.general()
            && let Some(index) = self.stand_in_for(key, specialization)
        {
            return self.ready(self.stand_ins[index].key);
        }
        false
    }

    // Whether `shader`'s pipeline (or its shared stand-in) is already queued
    // on the background compiler, so asking to draw it does not start a new
    // compile.
    pub(crate) fn is_queued(
        &self,
        shader: &RuntimeShader,
        specialization: DrawSpecialization<'_>,
    ) -> bool {
        if !self.compiler.is_active() {
            return false;
        }
        let key = self.key(shader, specialization);
        if self.compiler.is_in_flight(self.queued_epoch(key)) {
            return true;
        }
        if specialization.exact()
            && key != key.general()
            && let Some(index) = self.stand_in_for(key, specialization)
        {
            return self
                .compiler
                .is_in_flight(self.queued_epoch(self.stand_ins[index].key));
        }
        false
    }

    /// Whether drawing `shader` now finds a pipeline built: its
    /// own or a first screen's stand-in. When neither is, its own is asked
    /// for, unless a stand-in covers it.
    pub(crate) fn missing_to_draw(
        &mut self,
        shader: &RuntimeShader,
        specialization: DrawSpecialization<'_>,
    ) -> Option<crate::pending_pipelines::PendingPipeline> {
        use crate::pending_pipelines::PendingPipeline;
        let pending_for = |cache: &Self, key: PipelineKey| {
            cache
                .pipelines
                .get(&key)
                .map_or_else(PendingPipeline::any_landing, |slot| {
                    PendingPipeline::optional(&slot.resource, slot.queued_epoch)
                })
        };
        let key = self.key(shader, specialization);
        if let Some(slot) = self.pipelines.get(&key)
            && let Some(built) = slot.resource.get()
        {
            return (!built.as_ref().is_none_or(wgpu::RenderPipeline::await_ready))
                .then(|| PendingPipeline::optional(&slot.resource, slot.queued_epoch));
        }
        if self.is_ready_without_queueing_state(key) {
            #[cfg(target_arch = "wasm32")]
            if self.factory.backend == wgpu::Backend::BrowserWebGpu {
                if !self
                    .pipelines
                    .get(&key)
                    .is_some_and(|s| s.resource.get().is_some())
                {
                    self.build_now(shader, specialization, key, None);
                }
                return (!self.ready(key)).then(|| pending_for(self, key));
            }
            return None;
        }
        if self.cached_or_prebuilt(shader, key) {
            return None;
        }
        if specialization.exact()
            && key != key.general()
            && let Some(index) = self.stand_in_for(key, specialization)
        {
            let stand_in = self.stand_ins[index].key;
            return (!self.ready(stand_in)).then(|| pending_for(self, stand_in));
        }
        self.demand(shader, specialization, key);
        Some(pending_for(self, key))
    }

    #[cfg(test)]
    pub(crate) fn ready_to_draw(
        &mut self,
        shader: &RuntimeShader,
        specialization: DrawSpecialization<'_>,
    ) -> bool {
        self.missing_to_draw(shader, specialization).is_none()
    }

    fn cached_or_prebuilt(&self, shader: &RuntimeShader, key: PipelineKey) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        let prebuilt = crate::pipeline_disk_cache::has_prebuilt_metal_pipeline(
            &self.factory.device,
            self.factory.backend,
            shader,
            key.overrides,
            key.forced,
        );
        #[cfg(target_arch = "wasm32")]
        let prebuilt = {
            let _ = shader;
            false
        };
        prebuilt || self.cached(key)
    }

    // Whether the loaded driver cache holds `key`.
    fn cached(&self, key: PipelineKey) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        return key.forced == 0 && self.cached.contains(&key.identity());
        #[cfg(target_arch = "wasm32")]
        {
            let _ = key;
            false
        }
    }

    /// Asks for `key` on the demand lane, unless a stand-in covers it until
    /// the first frame is drawn.
    fn demand(
        &mut self,
        shader: &RuntimeShader,
        specialization: DrawSpecialization<'_>,
        key: PipelineKey,
    ) {
        if !self
            .after_first_frame
            .iter()
            .any(|(later, _)| *later == key)
        {
            self.request(shader, specialization, key, CompileLane::Demanded);
        }
    }

    /// The pipeline that draws `key` now, how it fits, and the stand-in it
    /// is when it is one.
    fn choose(
        &mut self,
        shader: &RuntimeShader,
        specialization: DrawSpecialization<'_>,
        key: PipelineKey,
    ) -> (PipelineKey, ShaderPipelineFit, Option<usize>) {
        let own_fit = if key.is_general() {
            ShaderPipelineFit::General
        } else {
            ShaderPipelineFit::Specialized
        };
        // A pipeline the driver cache holds builds from it: a stand-in would
        // compile from nothing.
        if self.ready(key)
            || key == key.general()
            || self.is_ready_without_queueing_state(key)
            || !specialization.exact()
            || self.cached_or_prebuilt(shader, key)
        {
            return (key, own_fit, None);
        }
        self.demand(shader, specialization, key);
        // A shared stand-in, queued ahead of the recorded pipelines, draws a
        // first screen while its materials' own pipelines compile. A draw
        // that did not ask whether it is ready waits for it, already queued
        // and shared, rather than start a compile of its own.
        match self.stand_in_for(key, specialization) {
            Some(index) => (
                self.stand_ins[index].key,
                ShaderPipelineFit::Fallback,
                Some(index),
            ),
            None => (key, own_fit, None),
        }
    }

    /// Builds `build` on this thread, or waits for the job building it.
    fn build_now(
        &mut self,
        shader: &RuntimeShader,
        specialization: DrawSpecialization<'_>,
        build: PipelineKey,
        stand_in: Option<usize>,
    ) {
        let job = match stand_in {
            Some(index) => {
                let stand_in = &self.stand_ins[index];
                self.source_job(stand_in.key, stand_in.constants.clone())
            }
            None => self.job(shader, specialization, build),
        };
        let backend = self.factory.backend;
        self.slot(build)
            .for_draw(&self.recorder, backend, || job.build());
    }

    fn note_drawn(&mut self, specialization: DrawSpecialization<'_>, key: PipelineKey) {
        if key.forced != 0 || !self.noted.insert(key) {
            return;
        }
        let first_screen = self.recorder.in_first_screen();
        let record = crate::pipeline_recorder::shader_record(
            key.source,
            key.overrides,
            specialization.overrides(),
        );
        self.recorder.note_shader(record, first_screen);
    }

    // Builds recorded first-screen framework shader pipelines ahead of Frame 0
    // (on WebGPU via `createRenderPipelineAsync`, on WebGL via GLSL templates).
    #[inline(never)]
    pub(crate) fn build_first_screen_ahead(
        &mut self,
        records: &[&ShaderPipelineRecord],
        sources: &[&'static str],
    ) {
        for (key, constants) in self.decode_recorded_sources_slice(records, sources) {
            if self.pipelines.contains_key(&key) {
                continue;
            }
            let job = self.source_job(key, constants);
            self.slot(key)
                .for_draw(&self.recorder, self.factory.backend, || job.build());
        }
    }

    // Queues on the warm-up lane every recorded framework shader pipeline.
    pub(crate) fn warm_up_compiler(&self) -> &PipelineCompiler {
        &self.compiler
    }

    #[inline(never)]
    pub(crate) fn warm_recorded(
        &mut self,
        records: &[&ShaderPipelineRecord],
        sources: &[&'static str],
    ) {
        for (key, constants) in self.decode_records_slice(records, sources) {
            self.queue_warm_up(key, constants);
        }
    }

    // First-screen pipelines behind a shared stand-in per source when materials share exact folds.
    #[cfg(not(target_arch = "wasm32"))]
    #[inline(never)]
    pub(crate) fn warm_first_screen(
        &mut self,
        records: &[&ShaderPipelineRecord],
        sources: &[&'static str],
    ) {
        let recorded = self.decode_records_slice(records, sources);
        // What the driver cache holds builds in milliseconds: no stand-in.
        let (cached, recorded): (Vec<_>, Vec<_>) =
            recorded.into_iter().partition(|(key, _)| self.cached(*key));
        for (key, constants) in cached {
            self.queue_warm_up(key, constants);
        }
        let mut groups: Vec<(StandIn, usize)> = Vec::new();
        for (key, constants) in &recorded {
            match groups
                .iter_mut()
                .find(|(group, _)| group.key == key.general())
            {
                Some((group, members)) => {
                    group.constants.retain(|&shared| holds(constants, shared));
                    *members += 1;
                }
                None => groups.push((
                    StandIn {
                        key: key.general(),
                        constants: constants.clone(),
                    },
                    1,
                )),
            }
        }
        for (mut stand_in, members) in groups {
            if members < 2 || stand_in.constants.is_empty() {
                continue;
            }
            stand_in.key.overrides =
                runtime_shader_overrides_hash(stand_in.constants.iter().copied());
            self.queue_warm_up_with(stand_in.key, stand_in.constants.clone(), None);
            self.stand_ins.push(stand_in);
        }
        for (key, constants) in recorded {
            let covered = self.stand_ins.iter().any(|stand_in| {
                stand_in.key.general() == key.general()
                    && stand_in
                        .constants
                        .iter()
                        .all(|&shared| holds(&constants, shared))
            });
            if covered {
                self.after_first_frame.push((key, constants));
            } else {
                self.queue_warm_up(key, constants);
            }
        }
    }

    /// Trusts the loaded driver cache with the pipelines `records` names,
    /// which this build's launches drew: their draws build them in the frame.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn trust_cached<'a>(
        &mut self,
        records: impl IntoIterator<Item = &'a ShaderPipelineRecord>,
    ) {
        self.cached.extend(
            records
                .into_iter()
                .map(|record| (record.source, record.overrides)),
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn has_cached_shaders(&self) -> bool {
        !self.cached.is_empty()
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn queue_after_first_frame(&mut self) {
        for (key, constants) in std::mem::take(&mut self.after_first_frame) {
            self.queue_warm_up(key, constants);
        }
    }

    fn decode_records_slice(
        &mut self,
        records: &[&ShaderPipelineRecord],
        sources: &[&'static str],
    ) -> Vec<(PipelineKey, Vec<(&'static str, f64)>)> {
        if !self.compiler.builds_ahead() {
            return Vec::new();
        }
        self.decode_recorded_sources_slice(records, sources)
    }

    #[inline(never)]
    fn decode_recorded_sources_slice(
        &mut self,
        records: &[&ShaderPipelineRecord],
        sources: &[&'static str],
    ) -> Vec<(PipelineKey, Vec<(&'static str, f64)>)> {
        if self.forced_hash != 0 {
            return Vec::new();
        }
        let sources: smallvec::SmallVec<[(u64, &'static str); 8]> = sources
            .iter()
            .copied()
            .map(|text| (runtime_shader_source_hash(text), text))
            .collect();
        let mut decoded = Vec::new();
        for &record in records {
            let Some(&(_, text)) = sources.iter().find(|(hash, _)| *hash == record.source) else {
                continue;
            };
            let Some(constants) = validation::recorded_constants(record, text) else {
                continue;
            };
            let key = PipelineKey {
                source: record.source,
                overrides: record.overrides,
                forced: 0,
            };
            self.ensure_source(key.source, text, None);
            decoded.push((key, constants));
        }
        decoded
    }

    fn queue_warm_up(&mut self, key: PipelineKey, constants: Vec<(&'static str, f64)>) {
        #[cfg(not(target_arch = "wasm32"))]
        let warm_recorder = Some(self.recorder.clone());
        self.queue_warm_up_with(
            key,
            constants,
            #[cfg(not(target_arch = "wasm32"))]
            warm_recorder,
        );
    }

    fn queue_warm_up_with(
        &mut self,
        key: PipelineKey,
        constants: Vec<(&'static str, f64)>,
        #[cfg(not(target_arch = "wasm32"))] warm_recorder: Option<
            crate::pipeline_recorder::PipelineRecorder,
        >,
    ) {
        if self
            .pipelines
            .get(&key)
            .is_some_and(|s| s.resource.get().is_some())
        {
            return;
        }
        if !PipelineSlot::should_queue(
            &self.compiler,
            self.pipelines.get(&key),
            CompileLane::WarmUp,
        ) {
            return;
        }
        #[cfg(not(target_arch = "wasm32"))]
        let Some(warm_claim) = self.slot_mut(key).try_claim_warm() else {
            return;
        };
        #[cfg_attr(
            target_arch = "wasm32",
            expect(unused_mut, reason = "no warm recorder on wasm")
        )]
        let mut job = self.source_job(key, constants);
        #[cfg(not(target_arch = "wasm32"))]
        {
            job.warm_recorder = warm_recorder;
        }
        let slot = self
            .shared
            .slot_mut(&mut self.pipelines, key, self.factory.format);
        let assigned = slot.resource.queue(
            &self.compiler,
            CompileLane::WarmUp,
            self.factory.backend,
            move || {
                #[cfg(not(target_arch = "wasm32"))]
                let _warm_claim = warm_claim;
                job.build()
            },
        );
        slot.mark_queued(assigned, CompileLane::WarmUp);
    }

    fn stand_in_for(
        &self,
        key: PipelineKey,
        specialization: DrawSpecialization<'_>,
    ) -> Option<usize> {
        self.stand_ins.iter().position(|stand_in| {
            stand_in.key.general() == key.general()
                && stand_in.key != key
                && stand_in
                    .constants
                    .iter()
                    .all(|&shared| holds(specialization.overrides(), shared))
        })
    }
}

struct StandIn {
    key: PipelineKey,
    constants: Vec<(&'static str, f64)>,
}

mod slot;
mod validation;
#[cfg(not(target_arch = "wasm32"))]
use slot::PipelineIdentity;
use slot::{PipelineKey, PipelineSlot};
use validation::holds;
#[cfg(test)]
use validation::validate_runtime_shader_source;
pub(crate) use validation::{
    BuiltAppShader, create_shaded_shader_module, create_volume_shader_module,
};

#[cfg(test)]
#[path = "tests/shader_cache_tests.rs"]
mod tests;

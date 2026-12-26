#[cfg(test)]
use std::sync::atomic::Ordering::Relaxed;
use std::{
    hash::{Hash, Hasher},
    sync::Arc,
};

use cranpose_ui_graphics::{
    FxHashMap, FxHashSet, PrecompiledShader, RuntimeShader, runtime_shader_source_hash,
};
pub(crate) use slot::PipelineCacheTarget;
use slot::{PipelineFactory, ShaderSource, SharedRuntimeStore};
pub(crate) use validation::{ModuleFacts, RuntimeShaderModule};

use crate::{
    draw_cost::{DrawSplit, HeavyDraws},
    lazy_resource::LazyGpuResource,
    pending_pipelines::PendingPipeline,
    pipeline_compiler::{CompileLane, CompilerSend, PipelineCompiler, QueueState},
    pipeline_records::ShaderPipelineRecord,
    render::TargetRect,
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
/// specialization's bytes, shading every feature it folded away. A glass that
/// takes on another look draws with its last program until the new one lands.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ShaderPipelineFit {
    Specialized,
    General,
    Fallback,
    LastLook,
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
                    validation::build_wgsl_pipeline(
                        &factory,
                        &label,
                        &source,
                        || {
                            module
                                .get_or_init(factory.backend, || {
                                    factory.module(&source, key.source)
                                })
                                .as_ref()
                        },
                        &constants,
                        color,
                    )?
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
    // The sources a frame planned layers with before their facts were known.
    planned_blind: Vec<u64>,
    /// The shared stand-ins of the last launch's first screen.
    stand_ins: Vec<StandIn>,
    /// The recorded pipelines a stand-in covers, queued once the first frame
    /// is drawn.
    after_first_frame: Vec<(PipelineKey, Vec<(&'static str, f64)>)>,
    /// The pipelines draws asked for, each noted once for the next launches.
    noted: FxHashSet<PipelineKey>,
    last_looks: LastLooks,
    pub(crate) heavy_draws: HeavyDraws,
    // The looks that no frame could draw yet and no build was asked for.
    #[cfg(all(target_arch = "wasm32", feature = "gl-templates"))]
    waiting: Vec<cranpose_ui_graphics::look_program::LookProgram>,
    /// The pipelines this build's launches drew, which the loaded driver
    /// cache holds: a draw builds one in its frame as a cache hit.
    #[cfg(not(target_arch = "wasm32"))]
    cached: FxHashSet<PipelineIdentity>,
    #[cfg(target_arch = "wasm32")]
    pending_first_screen: Vec<ShaderPipelineRecord>,
    #[cfg(target_arch = "wasm32")]
    pending_recorded: Vec<ShaderPipelineRecord>,
    #[cfg(target_arch = "wasm32")]
    seen_source_count: usize,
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
            planned_blind: Vec::new(),
            stand_ins: Vec::new(),
            after_first_frame: Vec::new(),
            noted: FxHashSet::default(),
            last_looks: LastLooks::default(),
            heavy_draws: HeavyDraws::new(recorder.clone()),
            #[cfg(all(target_arch = "wasm32", feature = "gl-templates"))]
            waiting: Vec::new(),
            #[cfg(not(target_arch = "wasm32"))]
            cached: FxHashSet::default(),
            #[cfg(target_arch = "wasm32")]
            pending_first_screen: Vec::new(),
            #[cfg(target_arch = "wasm32")]
            pending_recorded: Vec::new(),
            #[cfg(target_arch = "wasm32")]
            seen_source_count: 0,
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

    fn key(&self, shader: &RuntimeShader) -> PipelineKey {
        PipelineKey {
            source: shader.source_hash(),
            overrides: if shader_specialization_enabled() {
                shader.overrides_hash()
            } else {
                0
            },
            forced: self.forced_hash,
        }
    }

    fn job(&mut self, shader: &RuntimeShader, key: PipelineKey) -> PipelineJob {
        let entry = self.ensure_source(key.source, shader.source(), shader.precompiled().cloned());
        if entry.precompiled.is_none()
            && let Some(pre) = shader.precompiled()
        {
            entry.precompiled = Some(Arc::clone(pre));
            entry.facts.get_or_insert(ModuleFacts {
                position_independent: pre.position_independent,
                sizes_input: pre.sizes_input,
                operations: pre.operations,
            });
        }
        let constants = if key.overrides == 0 {
            Vec::new()
        } else {
            shader.overrides().to_vec()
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

    // `UNKNOWN` for a source whose module compiles away from the frame: the
    // frame after it is parsed reads its facts, and draws its layers.
    fn facts(&mut self, shader: &RuntimeShader) -> ModuleFacts {
        if let Some(known) = self.known_facts(shader) {
            return known;
        }
        self.plan_blind(shader.source_hash());
        ModuleFacts::UNKNOWN
    }

    fn plan_blind(&mut self, source: u64) {
        if !self.planned_blind.contains(&source) {
            self.planned_blind.push(source);
        }
    }

    // Whether this frame planned a layer of `shader` without its facts.
    pub(crate) fn is_planned_blind(&self, shader: &RuntimeShader) -> bool {
        self.planned_blind.contains(&shader.source_hash())
    }

    fn known_facts(&mut self, shader: &RuntimeShader) -> Option<ModuleFacts> {
        let hash = shader.source_hash();
        if let Some(&known) = self.facts_cache.get(&hash) {
            return Some(known);
        }
        let known =
            crate::precompiled_shaders::lookup_precompiled_facts(hash, shader.precompiled())
                .or_else(|| self.shared.facts(hash))
                .or_else(|| self.module_facts(hash, shader))?;
        self.facts_cache.insert(hash, known);
        Some(known)
    }

    fn module_facts(&mut self, hash: u64, shader: &RuntimeShader) -> Option<ModuleFacts> {
        self.ensure_source(hash, shader.source(), shader.precompiled().cloned());
        let source = self.sources.get_mut(&hash)?;
        if source.facts.is_some() {
            return source.facts;
        }
        // A frame that has to build the pipeline itself parses the module anyway.
        let module = if self.compiler.queue_state(source.queued_epoch) == QueueState::BuildInline {
            source
                .module
                .get_or_insert_with(|| self.shared.module(hash, MODULE_LABEL))
                .for_draw(&self.recorder, self.factory.backend, || {
                    self.factory.module(&source.text, hash)
                })
        } else {
            source.module.as_ref()?.get()?
        };
        let known = module
            .as_ref()
            .map_or(ModuleFacts::UNKNOWN, |module| module.facts);
        source.facts = Some(known);
        self.note_module_out(hash);
        Some(known)
    }

    fn note_module_out(&mut self, source: u64) {
        if !self.modules_out.contains(&source) {
            self.modules_out.push(source);
        }
    }

    // Ends a frame: sources whose module is built drop it. A later build parses
    // the source again.
    pub(crate) fn end_frame(&mut self) {
        self.last_looks.end_frame();
        self.planned_blind.clear();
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

    fn request(&mut self, shader: &RuntimeShader, key: PipelineKey, lane: CompileLane) {
        if !PipelineSlot::should_queue(&self.compiler, self.pipelines.get(&key), lane) {
            return;
        }
        #[cfg(not(target_arch = "wasm32"))]
        let Some(warm_claim) = self.claim_if_unbuilt(key, lane) else {
            return;
        };
        #[cfg(not(target_arch = "wasm32"))]
        let mut job = self.job(shader, key);
        #[cfg(target_arch = "wasm32")]
        let job = self.job(shader, key);
        #[cfg(not(target_arch = "wasm32"))]
        if lane == CompileLane::WarmUp && key.forced == 0 {
            job.warm_recorder = Some(self.recorder.clone());
        }
        self.queue_job(key, lane, move || {
            #[cfg(not(target_arch = "wasm32"))]
            let _warm_claim = warm_claim;
            job.build()
        });
    }

    fn queue_job(
        &mut self,
        key: PipelineKey,
        lane: CompileLane,
        build: impl FnOnce() -> Option<wgpu::RenderPipeline> + CompilerSend + 'static,
    ) {
        let slot = self
            .shared
            .slot_mut(&mut self.pipelines, key, self.factory.format);
        let epoch = slot
            .resource
            .queue(&self.compiler, lane, self.factory.backend, build);
        slot.mark_queued(epoch, lane);
        if let Some(source) = self.sources.get_mut(&key.source) {
            source.queued_epoch = epoch;
        }
    }

    pub(crate) fn warm(&mut self, shader: &RuntimeShader) {
        if !self.compiler.takes_warm_ups() {
            return;
        }
        let key = self.key(shader);
        self.request(shader, key, CompileLane::WarmUp);
    }

    pub(crate) fn get_or_create(
        &mut self,
        shader: &RuntimeShader,
    ) -> Option<(&wgpu::RenderPipeline, ShaderPipelineFit)> {
        let key = self.key(shader);
        let first = self.note_drawn(shader, key);
        let (build, fit, stand_in) = self.choose(shader, key);
        if !self.ready(build) {
            self.build_now(shader, build, stand_in);
        }
        if first {
            self.note_cost(shader);
        }
        self.slot_mut(build)
            .resource
            .get()
            .and_then(Option::as_ref)
            .map(|pipeline| (pipeline, fit))
    }

    // Whether the GPU takes too long for one submit over a draw of `shader`
    // with `size` pixels. Such a shader draws alone: no pass that others share
    // could end a submit in its middle.
    pub(crate) fn is_heavy(&mut self, shader: &RuntimeShader, size: (u32, u32)) -> bool {
        self.note_cost(shader);
        self.heavy_draws.is_heavy(shader.source_hash(), size)
    }

    // Whether a draw of a shader that was drawn before could split.
    #[inline]
    pub(crate) fn may_split(&self) -> bool {
        self.heavy_draws.may_split()
    }

    // How the draw of `shader` over `area` splits, where the GPU takes too
    // long for it. The shader's pipeline came from `get_or_create`.
    #[inline]
    pub(crate) fn split(&self, shader: &RuntimeShader, area: TargetRect) -> Option<DrawSplit> {
        self.heavy_draws.split(shader.source_hash(), area)
    }

    // Notes at the first sight of `shader` what it costs a pixel. A shader
    // whose module is not made yet waits for it, unless its pipeline draws
    // without: such a one counts as heavy.
    fn note_cost(&mut self, shader: &RuntimeShader) {
        let source = shader.source_hash();
        if self.heavy_draws.is_noted(source) {
            return;
        }
        let mut own = crate::effect_renderer::framework_shader_sources();
        let operations = if own.any(|source| source == shader.source()) {
            None
        } else if let Some(facts) = self.known_facts(shader) {
            Some(facts.operations)
        } else if self.is_ready_without_queueing(shader) {
            Some(ModuleFacts::UNKNOWN.operations)
        } else {
            self.plan_blind(source);
            return;
        };
        self.heavy_draws.note_shader(source, operations);
    }

    // Takes up what earlier launches learned from the app's heavy draws.
    pub(crate) fn resume_draw_costs(&self, earlier: Vec<u8>) {
        self.heavy_draws.resume(earlier);
    }

    fn is_ready_without_queueing_state(&self, key: PipelineKey) -> bool {
        self.compiler.queue_state(self.queued_epoch(key)) == QueueState::BuildInline
    }

    pub(crate) fn is_ready_without_queueing(&self, shader: &RuntimeShader) -> bool {
        let key = self.key(shader);
        if self.holds_key(key) {
            return false;
        }
        if self.is_ready_without_queueing_state(key) {
            #[cfg(target_arch = "wasm32")]
            if self.factory.backend == wgpu::Backend::BrowserWebGpu {
                return self.ready(key);
            }
            return true;
        }
        if self.ready(key) || self.has_prebuilt_metal_pipeline(shader, key) {
            return true;
        }
        if shader.specialization_exact()
            && key != key.general()
            && let Some(index) = self.stand_in_for(key, shader)
        {
            let stand_in = self.stand_ins[index].key;
            return self.ready(stand_in) && !self.holds_key(stand_in);
        }
        false
    }

    fn holds_key(&self, key: PipelineKey) -> bool {
        self.compiler.holds_pipelines()
            && (self.compiler.holding_effects()
                || self
                    .pipelines
                    .get(&key)
                    .is_some_and(|slot| self.compiler.holds_pipeline(slot.resource.slot_addr())))
    }

    // Whether `shader`'s pipeline (or its shared stand-in) is already queued
    // on the background compiler, so asking to draw it does not start a new
    // compile.
    pub(crate) fn is_queued(&self, shader: &RuntimeShader) -> bool {
        if !self.compiler.is_active() {
            return false;
        }
        let key = self.key(shader);
        #[cfg(all(target_arch = "wasm32", feature = "gl-templates"))]
        if self.waits(key) {
            return true;
        }
        if self.compiler.is_in_flight(self.queued_epoch(key)) {
            return true;
        }
        if shader.specialization_exact()
            && key != key.general()
            && let Some(index) = self.stand_in_for(key, shader)
        {
            return self
                .compiler
                .is_in_flight(self.queued_epoch(self.stand_ins[index].key));
        }
        false
    }

    fn pending_for(&self, key: PipelineKey) -> PendingPipeline {
        self.pipelines
            .get(&key)
            .map_or_else(PendingPipeline::any_landing, |slot| {
                PendingPipeline::optional(&slot.resource, slot.queued_epoch)
            })
    }

    /// Whether drawing `shader` now finds a pipeline built: its
    /// own or a first screen's stand-in. When neither is, its own is asked
    /// for on `lane`, unless a stand-in covers it.
    pub(crate) fn missing_to_draw(
        &mut self,
        shader: &RuntimeShader,
        lane: CompileLane,
    ) -> Option<PendingPipeline> {
        let missing = self.missing_pipeline(shader, lane);
        if missing.is_some() || !self.is_planned_blind(shader) {
            return missing;
        }
        // The shader landed since this frame planned its layer without the
        // facts. That plan draws with pipelines that no later frame needs, so
        // the next frame draws the layer.
        self.known_facts(shader)?;
        let key = self.key(shader);
        let (drawn, ..) = self.choose(shader, key);
        let slot = self.slot_mut(drawn);
        Some(PendingPipeline::optional(&slot.resource, slot.queued_epoch))
    }

    fn missing_pipeline(
        &mut self,
        shader: &RuntimeShader,
        lane: CompileLane,
    ) -> Option<PendingPipeline> {
        let key = self.key(shader);
        if self.last_looks.in_place_of(key).is_some() {
            return Some(self.pending_for(key));
        }
        let held = self.holds_key(key);
        if let Some(slot) = self.pipelines.get(&key)
            && let Some(built) = slot.resource.get()
        {
            return (held || !built.as_ref().is_none_or(wgpu::RenderPipeline::await_ready))
                .then(|| PendingPipeline::optional(&slot.resource, slot.queued_epoch));
        }
        if !held && self.is_ready_without_queueing_state(key) {
            #[cfg(target_arch = "wasm32")]
            if self.factory.backend == wgpu::Backend::BrowserWebGpu {
                if !self
                    .pipelines
                    .get(&key)
                    .is_some_and(|s| s.resource.get().is_some())
                {
                    self.build_now(shader, key, None);
                }
                return (!self.ready(key)).then(|| self.pending_for(key));
            }
            return None;
        }
        if !held && self.has_prebuilt_metal_pipeline(shader, key) {
            return None;
        }
        if shader.specialization_exact()
            && key != key.general()
            && let Some(index) = self.stand_in_for(key, shader)
        {
            let stand_in = self.stand_ins[index].key;
            return (self.holds_key(stand_in) || !self.ready(stand_in))
                .then(|| self.pending_for(stand_in));
        }
        #[cfg(all(target_arch = "wasm32", feature = "gl-templates"))]
        if self.waits_with_others(shader, key, lane) {
            return Some(self.pending_for(key));
        }
        self.demand(shader, key, lane);
        Some(self.pending_for(key))
    }

    #[cfg(test)]
    pub(crate) fn ready_to_draw(&mut self, shader: &RuntimeShader) -> bool {
        self.missing_to_draw(shader, CompileLane::Demanded)
            .is_none()
    }

    fn has_prebuilt_metal_pipeline(&self, shader: &RuntimeShader, key: PipelineKey) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        {
            crate::pipeline_disk_cache::has_prebuilt_metal_pipeline(
                &self.factory.device,
                self.factory.backend,
                shader,
                key.overrides,
                key.forced,
            )
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = (shader, key);
            false
        }
    }

    // Whether the loaded driver cache holds `key`.
    #[cfg(not(target_arch = "wasm32"))]
    fn cached(&self, key: PipelineKey) -> bool {
        key.forced == 0 && self.cached.contains(&key.identity())
    }

    /// Asks for `key` on `lane`, unless a stand-in covers it until
    /// the first frame is drawn.
    fn demand(&mut self, shader: &RuntimeShader, key: PipelineKey, lane: CompileLane) {
        if !self
            .after_first_frame
            .iter()
            .any(|(later, _)| *later == key)
        {
            self.request(shader, key, lane);
        }
    }

    /// The pipeline that draws `key` now, how it fits, and the stand-in it
    /// is when it is one.
    fn choose(
        &mut self,
        shader: &RuntimeShader,
        key: PipelineKey,
    ) -> (PipelineKey, ShaderPipelineFit, Option<usize>) {
        if let Some(drawn) = self.last_looks.in_place_of(key) {
            return (drawn, ShaderPipelineFit::LastLook, None);
        }
        let own_fit = if key.is_general() {
            ShaderPipelineFit::General
        } else {
            ShaderPipelineFit::Specialized
        };
        if self.ready(key)
            || key == key.general()
            || self.is_ready_without_queueing_state(key)
            || !shader.specialization_exact()
            || self.has_prebuilt_metal_pipeline(shader, key)
        {
            return (key, own_fit, None);
        }
        self.demand(shader, key, CompileLane::Demanded);
        // A shared stand-in, queued ahead of the recorded pipelines, draws a
        // first screen while its materials' own pipelines compile. A draw
        // that did not ask whether it is ready waits for it, already queued
        // and shared, rather than start a compile of its own.
        match self.stand_in_for(key, shader) {
            Some(index) => (
                self.stand_ins[index].key,
                ShaderPipelineFit::Fallback,
                Some(index),
            ),
            None => (key, own_fit, None),
        }
    }

    /// Builds `build` on this thread, or waits for the job building it.
    fn build_now(&mut self, shader: &RuntimeShader, build: PipelineKey, stand_in: Option<usize>) {
        let job = match stand_in {
            Some(index) => {
                let stand_in = &self.stand_ins[index];
                self.source_job(stand_in.key, stand_in.constants.clone())
            }
            None => self.job(shader, build),
        };
        let backend = self.factory.backend;
        self.slot(build)
            .for_draw(&self.recorder, backend, || job.build());
    }

    // Whether this is the first draw of `key`.
    fn note_drawn(&mut self, shader: &RuntimeShader, key: PipelineKey) -> bool {
        if !self.noted.insert(key) {
            return false;
        }
        if key.forced == 0 {
            let first_screen = self.recorder.in_first_screen();
            let record = crate::pipeline_recorder::shader_record(
                key.source,
                key.overrides,
                shader.overrides(),
            );
            self.recorder.note_shader(record, first_screen);
        }
        true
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
        #[cfg(all(target_arch = "wasm32", feature = "gl-templates"))]
        {
            self.slot_mut(key).recorded = true;
        }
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
        self.queue_job(key, CompileLane::WarmUp, move || {
            #[cfg(not(target_arch = "wasm32"))]
            let _warm_claim = warm_claim;
            job.build()
        });
    }

    fn stand_in_for(&self, key: PipelineKey, shader: &RuntimeShader) -> Option<usize> {
        self.stand_ins.iter().position(|stand_in| {
            stand_in.key.general() == key.general()
                && stand_in.key != key
                && stand_in
                    .constants
                    .iter()
                    .all(|&shared| holds(shader.overrides(), shared))
        })
    }
}

struct StandIn {
    key: PipelineKey,
    constants: Vec<(&'static str, f64)>,
}

mod last_looks;
mod slot;
mod validation;
#[cfg(all(target_arch = "wasm32", feature = "gl-templates"))]
mod waiting_looks;
mod warm_up;
pub(crate) use last_looks::LastLook;
use last_looks::LastLooks;
#[cfg(not(target_arch = "wasm32"))]
use slot::PipelineIdentity;
use slot::{PipelineKey, PipelineSlot};
use validation::holds;
pub(crate) use validation::{
    BuiltAppShader, create_shaded_shader_module, create_volume_shader_module,
};

#[cfg(test)]
#[path = "tests/shader_cache_tests.rs"]
mod tests;

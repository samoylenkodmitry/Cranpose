#[cfg(test)]
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::{
    hash::{Hash, Hasher},
    sync::Arc,
};

use cranpose_ui_graphics::{
    DrawSpecialization, FxHashMap, FxHashSet, PrecompiledShader, RuntimeShader,
};
#[cfg(not(target_arch = "wasm32"))]
use cranpose_ui_graphics::{runtime_shader_overrides_hash, runtime_shader_source_hash};

#[cfg(not(target_arch = "wasm32"))]
use crate::pipeline_records::ShaderPipelineRecord;
use crate::{
    lazy_resource::LazyGpuResource,
    pipeline_compiler::{CompileLane, PipelineCompiler},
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

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
struct PipelineKey {
    source: u64,
    overrides: u64,
    forced: u64,
}

/// A pipeline as a record names it: its source and overrides.
#[cfg(not(target_arch = "wasm32"))]
type PipelineIdentity = (u64, u64);

impl PipelineKey {
    #[cfg(not(target_arch = "wasm32"))]
    fn identity(self) -> PipelineIdentity {
        (self.source, self.overrides)
    }

    /// The key of every material's pipeline for this source.
    fn general(self) -> Self {
        Self {
            overrides: 0,
            ..self
        }
    }

    fn is_general(self) -> bool {
        self == self.general()
    }
}

struct ShaderSource {
    text: Arc<str>,
    precompiled: Option<Arc<PrecompiledShader>>,
    module: LazyGpuResource<Option<RuntimeShaderModule>>,
    facts: Option<ModuleFacts>,
    #[cfg(target_arch = "wasm32")]
    module_ahead: bool,
}

impl ShaderSource {
    fn new(text: &str) -> Self {
        Self {
            text: Arc::from(text),
            precompiled: None,
            module: LazyGpuResource::new(MODULE_LABEL),
            facts: None,
            #[cfg(target_arch = "wasm32")]
            module_ahead: false,
        }
    }

    fn from_shader(shader: &RuntimeShader) -> Self {
        let precompiled = shader.precompiled().cloned();
        let facts = precompiled.as_ref().map(|pre| ModuleFacts {
            position_independent: pre.position_independent,
            sizes_input: pre.sizes_input,
        });
        Self {
            text: Arc::from(shader.source()),
            precompiled,
            module: LazyGpuResource::new(MODULE_LABEL),
            facts,
            #[cfg(target_arch = "wasm32")]
            module_ahead: false,
        }
    }
}

const MODULE_LABEL: &str = "runtime-shader module";

// Whether a pipeline of `backend` lets go of its shader modules once it is
// made (the wgpu fork's rule): there a module the cache keeps holds its
// naga IR for nothing, a megabyte or more for a large shader.
fn pipelines_drop_modules(backend: wgpu::Backend) -> bool {
    matches!(backend, wgpu::Backend::Vulkan | wgpu::Backend::Metal)
}

#[derive(Clone)]
struct PipelineFactory {
    device: wgpu::Device,
    pipeline_cache: Option<wgpu::PipelineCache>,
    layout: wgpu::PipelineLayout,
    format: wgpu::TextureFormat,
    backend: wgpu::Backend,
    #[cfg(test)]
    counters: Arc<BuildCounters>,
}

impl PipelineFactory {
    fn module(&self, source: &str, source_hash: u64) -> Option<RuntimeShaderModule> {
        #[cfg(test)]
        self.counters.modules.fetch_add(1, Relaxed);
        let started = web_time::Instant::now();
        let module = create_runtime_shader_module(&self.device, source, source_hash, self.backend);
        log::info!(
            "[module] {source_hash:x} {} bytes {:.1}ms on {}",
            source.len(),
            started.elapsed().as_secs_f64() * 1000.0,
            std::thread::current().name().unwrap_or("unnamed thread"),
        );
        module
    }
}

#[cfg(test)]
#[derive(Default)]
struct BuildCounters {
    modules: AtomicUsize,
    pipelines: AtomicUsize,
}

struct PipelineJob {
    factory: PipelineFactory,
    source: Arc<str>,
    key: PipelineKey,
    module: LazyGpuResource<Option<RuntimeShaderModule>>,
    precompiled: Option<crate::pipeline_disk_cache::PrecompiledJob>,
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
            constants,
        } = self;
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
        if constants.is_empty()
            && let Some(pre) = precompiled
            && let Some(raw_module) = pre.module(&factory.device, factory.backend)
        {
            #[cfg(test)]
            factory.counters.pipelines.fetch_add(1, Relaxed);
            return Some(crate::shared_shader::create_fullscreen_strip_pipeline(
                &factory.device,
                factory.pipeline_cache.as_ref(),
                &label,
                "RuntimeShader Effect Pipeline",
                &factory.layout,
                crate::shared_shader::StripStages {
                    vertex: (raw_module, pre.precompiled.vertex_entry.as_ref()),
                    fragment: (raw_module, pre.precompiled.fragment_entry.as_ref()),
                    constants: &[],
                },
                (color, None),
            ));
        }
        if source.is_empty() {
            return None;
        }
        let module = module
            .get_or_init(factory.backend, || factory.module(&source, key.source))
            .as_ref()?;
        #[cfg(test)]
        factory.counters.pipelines.fetch_add(1, Relaxed);
        Some(crate::shared_shader::create_fullscreen_strip_pipeline(
            &factory.device,
            factory.pipeline_cache.as_ref(),
            &label,
            "RuntimeShader Effect Pipeline",
            &factory.layout,
            crate::shared_shader::StripStages {
                vertex: (&module.module, crate::render::FULLSCREEN_VS),
                fragment: (&module.module, "effect_fs"),
                constants: &constants,
            },
            (color, None),
        ))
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
    precompiled_modules: FxHashMap<u64, LazyGpuResource<Option<wgpu::ShaderModule>>>,
    pipelines: FxHashMap<PipelineKey, LazyGpuResource<Option<wgpu::RenderPipeline>>>,
    /// Pipelines a frame has asked for, queued on the demanded lane even
    /// when a warm-up of theirs already waits on the other.
    demanded: FxHashSet<PipelineKey>,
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
    #[cfg(not(target_arch = "wasm32"))]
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
        pipeline_cache: Option<wgpu::PipelineCache>,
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
        Self {
            factory: PipelineFactory {
                device: device.clone(),
                pipeline_cache,
                layout,
                format,
                backend,
                #[cfg(test)]
                counters: Arc::default(),
            },
            compiler,
            sources: FxHashMap::default(),
            precompiled_modules: FxHashMap::default(),
            pipelines: FxHashMap::default(),
            demanded: FxHashSet::default(),
            forced: Vec::new(),
            forced_hash: 0,
            modules_out: Vec::new(),
            stand_ins: Vec::new(),
            after_first_frame: Vec::new(),
            #[cfg(not(target_arch = "wasm32"))]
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

    fn force_declared_flags(
        forced: &[&'static str],
        source: &str,
        constants: &mut Vec<(&'static str, f64)>,
    ) {
        for flag in forced {
            if !source.contains(&format!("override {flag}:")) {
                continue;
            }
            match constants.iter_mut().find(|(name, _)| name == flag) {
                Some(constant) => constant.1 = 1.0,
                None => constants.push((flag, 1.0)),
            }
        }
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
        let entry = self
            .sources
            .entry(key.source)
            .or_insert_with(|| ShaderSource::from_shader(shader));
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
        let (text, module, precompiled_ref) = {
            let source = &self.sources[&key.source];
            Self::force_declared_flags(&self.forced, &source.text, &mut constants);
            (
                Arc::clone(&source.text),
                source.module.clone(),
                source.precompiled.clone(),
            )
        };
        let precompiled = if constants.is_empty()
            && let Some(pre) = precompiled_ref
            && let Some(lib_key) = crate::pipeline_disk_cache::passthrough_module_key(
                &self.factory.device,
                self.factory.backend,
                &pre,
            ) {
            let shared = self
                .precompiled_modules
                .entry(lib_key)
                .or_insert_with(|| LazyGpuResource::new("runtime-shader precompiled"))
                .clone();
            Some(crate::pipeline_disk_cache::PrecompiledJob {
                precompiled: pre,
                module: shared,
            })
        } else {
            None
        };
        PipelineJob {
            factory: self.factory.clone(),
            source: text,
            key,
            module,
            precompiled,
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
        if let Some(pre) = shader.precompiled() {
            return ModuleFacts {
                position_independent: pre.position_independent,
                sizes_input: pre.sizes_input,
            };
        }
        let hash = shader.source_hash();
        let source = self
            .sources
            .entry(hash)
            .or_insert_with(|| ShaderSource::from_shader(shader));
        if let Some(known) = source.facts {
            return known;
        }
        let known = source
            .module
            .for_draw(&self.recorder, self.factory.backend, || {
                self.factory.module(&source.text, hash)
            })
            .as_ref()
            .map_or(ModuleFacts::UNKNOWN, |module| module.facts);
        source.facts = Some(known);
        self.note_module_out(hash);
        known
    }

    fn note_module_out(&mut self, source: u64) {
        if pipelines_drop_modules(self.factory.backend) && !self.modules_out.contains(&source) {
            self.modules_out.push(source);
        }
    }

    // Ends a frame: the sources whose module is made let it go, where
    // pipelines let theirs go. A later build parses the source again.
    pub(crate) fn end_frame(&mut self) {
        let sources = &mut self.sources;
        self.modules_out.retain(|hash| {
            let Some(source) = sources.get_mut(hash) else {
                return false;
            };
            match source.module.get() {
                // a queued job makes it
                None => true,
                Some(Some(module)) => {
                    let facts = module.facts;
                    source.facts.get_or_insert(facts);
                    source.module = LazyGpuResource::new(MODULE_LABEL);
                    false
                }
                // an invalid source holds nothing and stays known
                Some(None) => false,
            }
        });
    }

    fn slot(&mut self, key: PipelineKey) -> LazyGpuResource<Option<wgpu::RenderPipeline>> {
        self.pipelines
            .entry(key)
            .or_insert_with(|| LazyGpuResource::new("runtime-shader"))
            .clone()
    }

    fn ready(&self, key: PipelineKey) -> bool {
        self.pipelines.get(&key).is_some_and(|slot| {
            slot.get()
                .is_some_and(|built| built.as_ref().is_none_or(wgpu::RenderPipeline::await_ready))
        })
    }

    fn request(
        &mut self,
        shader: &RuntimeShader,
        specialization: DrawSpecialization<'_>,
        key: PipelineKey,
        lane: CompileLane,
    ) {
        let queued = self.pipelines.contains_key(&key);
        let first_demand = lane == CompileLane::Demanded && self.demanded.insert(key);
        if queued && !first_demand {
            return;
        }
        let job = self.job(shader, specialization, key);
        #[cfg(target_arch = "wasm32")]
        if lane == CompileLane::WarmUp {
            self.make_module_ahead(key.source);
        }
        self.slot(key)
            .queue(&self.compiler, lane, self.factory.backend, || job.build());
    }

    // On WebGPU, makes a warm-up's shader module in the page's idle periods
    // ahead of the warm-ups' compiles, which run one at a time: a module is
    // page-thread work (naga, for an app's own shader) and no compile in the
    // browser. A Galaxy Tab S7+ made one in the first frame of a tap 4 s
    // after the Liquid UI tab opened, its warm-up still waiting.
    #[cfg(target_arch = "wasm32")]
    fn make_module_ahead(&mut self, source_hash: u64) {
        let Some(source) = self.sources.get_mut(&source_hash) else {
            return;
        };
        if std::mem::replace(&mut source.module_ahead, true) {
            return;
        }
        let factory = self.factory.clone();
        let text = Arc::clone(&source.text);
        let module = source.module.clone();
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
        #[cfg(not(target_arch = "wasm32"))]
        self.note_drawn(specialization, key);
        let (build, fit, stand_in) = self.choose(shader, specialization, key);
        if !self.ready(build) {
            self.build_now(shader, specialization, build, stand_in);
        }
        self.pipelines[&build]
            .get()
            .and_then(Option::as_ref)
            .map(|pipeline| (pipeline, fit))
    }

    // Whether drawing `shader` now finds a built or driver-cached pipeline
    // without queueing a new background compile.
    pub(crate) fn is_ready_without_queueing(
        &self,
        shader: &RuntimeShader,
        specialization: DrawSpecialization<'_>,
    ) -> bool {
        let key = self.key(shader, specialization);
        if !self.compiler.is_active() {
            #[cfg(target_arch = "wasm32")]
            if self.factory.backend == wgpu::Backend::BrowserWebGpu {
                return self.ready(key);
            }
            return true;
        }
        if self.ready(key) || self.cached(key) {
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
        if self.pipelines.contains_key(&key) {
            return true;
        }
        if specialization.exact()
            && key != key.general()
            && let Some(index) = self.stand_in_for(key, specialization)
        {
            return self.pipelines.contains_key(&self.stand_ins[index].key);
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
                .map_or_else(PendingPipeline::any_landing, PendingPipeline::optional)
        };
        if !self.compiler.is_active() {
            #[cfg(target_arch = "wasm32")]
            if self.factory.backend == wgpu::Backend::BrowserWebGpu {
                let key = self.key(shader, specialization);
                if !self.pipelines.get(&key).is_some_and(|s| s.get().is_some()) {
                    self.build_now(shader, specialization, key, None);
                }
                return (!self.ready(key)).then(|| pending_for(self, key));
            }
            return None;
        }
        let key = self.key(shader, specialization);
        if let Some(slot) = self.pipelines.get(&key)
            && let Some(built) = slot.get()
        {
            return (!built.as_ref().is_none_or(wgpu::RenderPipeline::await_ready))
                .then(|| PendingPipeline::optional(slot));
        }
        if self.cached(key) {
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

    /// Whether the loaded driver cache holds `key`, so its draw builds it as
    /// a cache hit.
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
            || !self.compiler.is_active()
            || !specialization.exact()
            || self.cached(key)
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

    /// Notes `key`'s first draw for the next launches, as the first screen's
    /// while that comes up.
    #[cfg(not(target_arch = "wasm32"))]
    fn note_drawn(&mut self, specialization: DrawSpecialization<'_>, key: PipelineKey) {
        if key.forced != 0 || !self.noted.insert(key) {
            return;
        }
        let first_screen = self.recorder.in_first_screen();
        let record = ShaderPipelineRecord {
            source: key.source,
            overrides: key.overrides,
            constants: if key.overrides == 0 {
                Vec::new()
            } else {
                specialization
                    .overrides()
                    .iter()
                    .map(|&(name, value)| (name.to_owned(), value))
                    .collect()
            },
        };
        self.recorder.note_shader(record, first_screen);
    }

    /// Queues on the warm-up lane every pipeline `records` names whose shader
    /// source is one of `sources`, built as the draw that recorded it built
    /// it, so a launch's frames find the last launches' pipelines ready.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn warm_recorded<'a>(
        &mut self,
        records: impl IntoIterator<Item = &'a ShaderPipelineRecord>,
        sources: impl IntoIterator<Item = &'static str>,
    ) {
        for (key, constants) in self.decode_records(records, sources) {
            self.queue_warm_up(key, constants);
        }
    }

    /// [`Self::warm_recorded`] for the pipelines the last launch drew its
    /// first screen with, behind a stand-in per shader source and draw part
    /// that several of them share. A stand-in folds only the
    /// overrides all of those share. Every override of the framework's own
    /// shaders is an exact fold on its own, so any subset of a material's
    /// folds draws that material's bytes (for an arbitrary shader, an exact
    /// set says nothing of its subsets: only `sources`, the framework's own,
    /// get stand-ins). A stand-in compiles in about the time of one of them. The pipelines a stand-in covers wait for
    /// [`Self::queue_after_first_frame`]: a Mali driver compiles largely one
    /// pipeline at a time, so compiled beside the first frame they would hold
    /// the pipelines it draws with.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn warm_first_screen<'a>(
        &mut self,
        records: impl IntoIterator<Item = &'a ShaderPipelineRecord>,
        sources: impl IntoIterator<Item = &'static str>,
    ) {
        let recorded = self.decode_records(records, sources);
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
            self.queue_warm_up(stand_in.key, stand_in.constants.clone());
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

    /// Queues the recorded pipelines a stand-in drew the first frame for.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn queue_after_first_frame(&mut self) {
        for (key, constants) in std::mem::take(&mut self.after_first_frame) {
            self.queue_warm_up(key, constants);
        }
    }

    /// The pipelines `records` names whose shader source is one of
    /// `sources`, with the overrides each compiled with.
    #[cfg(not(target_arch = "wasm32"))]
    fn decode_records<'a>(
        &mut self,
        records: impl IntoIterator<Item = &'a ShaderPipelineRecord>,
        sources: impl IntoIterator<Item = &'static str>,
    ) -> Vec<(PipelineKey, Vec<(&'static str, f64)>)> {
        if !self.compiler.is_active() || self.forced_hash != 0 {
            return Vec::new();
        }
        let sources: smallvec::SmallVec<[(u64, &'static str); 8]> = sources
            .into_iter()
            .map(|text| (runtime_shader_source_hash(text), text))
            .collect();
        let mut decoded = Vec::new();
        for record in records {
            let Some(&(_, text)) = sources.iter().find(|(hash, _)| *hash == record.source) else {
                continue;
            };
            let Some(recorded) = recorded_key(record, text) else {
                continue;
            };
            self.sources
                .entry(recorded.0.source)
                .or_insert_with(|| ShaderSource::new(text));
            decoded.push(recorded);
        }
        decoded
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn queue_warm_up(&mut self, key: PipelineKey, constants: Vec<(&'static str, f64)>) {
        if self.pipelines.contains_key(&key) {
            return;
        }
        let job = self.source_job(key, constants);
        self.slot(key).queue(
            &self.compiler,
            CompileLane::WarmUp,
            self.factory.backend,
            || job.build(),
        );
    }

    /// The stand-in that draws `key` with the bytes of its own pipeline:
    /// same source and part, its overrides among the draw's.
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

/// Whether `overrides` fix `name` to the same value.
fn holds(overrides: &[(&'static str, f64)], (name, value): (&'static str, f64)) -> bool {
    overrides
        .iter()
        .any(|&(own, fixed)| own == name && fixed.to_bits() == value.to_bits())
}

/// A pipeline several recorded materials share, see
/// [`ShaderPipelineCache::warm_first_screen`].
struct StandIn {
    key: PipelineKey,
    constants: Vec<(&'static str, f64)>,
}

/// The key `record` names and the overrides it compiled with, spelled as
/// `text` declares them, or `None` when `text` no longer declares one.
#[cfg(not(target_arch = "wasm32"))]
fn recorded_key(
    record: &ShaderPipelineRecord,
    text: &'static str,
) -> Option<(PipelineKey, Vec<(&'static str, f64)>)> {
    let constants = record
        .constants
        .iter()
        .map(|(name, value)| Some((validation::declared_override(text, name)?, *value)))
        .collect::<Option<Vec<_>>>()?;
    let key = PipelineKey {
        source: record.source,
        overrides: record.overrides,
        forced: 0,
    };
    Some((key, constants))
}

mod validation;
#[cfg(test)]
use validation::validate_runtime_shader_source;
pub(crate) use validation::{
    BuiltAppShader, create_shaded_shader_module, create_volume_shader_module,
};
use validation::{ModuleFacts, RuntimeShaderModule, create_runtime_shader_module};

#[cfg(test)]
#[path = "tests/shader_cache_tests.rs"]
mod tests;

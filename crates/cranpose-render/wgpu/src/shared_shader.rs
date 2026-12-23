use std::borrow::Cow;
#[cfg(not(target_arch = "wasm32"))]
use std::sync::{
    Arc, Condvar, Mutex, OnceLock, PoisonError, Weak,
    atomic::{AtomicBool, Ordering},
};

#[cfg(not(target_arch = "wasm32"))]
use crate::folded_stage_cache::{
    FoldedStageCache, clear_folded_stage_caches, has_folded_stage_caches,
};
use crate::lazy_resource::LazyGpuResource;
#[cfg(not(target_arch = "wasm32"))]
use crate::precompiled_stages::DeviceFixedModules;

#[cfg(not(target_arch = "wasm32"))]
static STAGES_FOLDED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

#[cfg(not(target_arch = "wasm32"))]
static STAGES_FLATTENED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The pipeline stages this process built specialized and folded, each
/// carrying only the code its override constants keep.
pub fn shader_stages_folded() -> u64 {
    #[cfg(not(target_arch = "wasm32"))]
    {
        STAGES_FOLDED.load(Ordering::Relaxed)
    }
    #[cfg(target_arch = "wasm32")]
    {
        0
    }
}

/// The folded stages this process also flattened: every call inlined and
/// every struct variable split into its members.
pub fn shader_stages_flattened() -> u64 {
    #[cfg(not(target_arch = "wasm32"))]
    {
        STAGES_FLATTENED.load(Ordering::Relaxed)
    }
    #[cfg(target_arch = "wasm32")]
    {
        0
    }
}

// A pipeline's two stages, their entry-point names inside those modules, and
// the override constants it is built with.
pub(crate) struct Stages<'c> {
    pub(crate) vertex: wgpu::ShaderModule,
    pub(crate) vertex_entry: Cow<'c, str>,
    pub(crate) vertex_constants: &'c [(&'c str, f64)],
    pub(crate) fragment: wgpu::ShaderModule,
    pub(crate) fragment_entry: Cow<'c, str>,
    pub(crate) constants: &'c [(&'c str, f64)],
}

impl Stages<'_> {
    // These stages at their resolved entry points. Strip vertex shaders take no
    // pipeline override constants.
    pub(crate) fn strip(&self) -> StripStages<'_> {
        StripStages {
            vertex: (&self.vertex, self.vertex_entry.as_ref()),
            fragment: (&self.fragment, self.fragment_entry.as_ref()),
            fragment_constants: self.constants,
        }
    }

    pub(crate) fn vertex_state<'a>(
        &'a self,
        buffers: &'a [Option<wgpu::VertexBufferLayout<'a>>],
    ) -> wgpu::VertexState<'a> {
        wgpu::VertexState {
            module: &self.vertex,
            entry_point: Some(self.vertex_entry.as_ref()),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers,
        }
    }

    pub(crate) fn fragment_state<'a>(
        &'a self,
        targets: &'a [Option<wgpu::ColorTargetState>],
    ) -> wgpu::FragmentState<'a> {
        wgpu::FragmentState {
            module: &self.fragment,
            entry_point: Some(self.fragment_entry.as_ref()),
            compilation_options: wgpu::PipelineCompilationOptions {
                constants: self.constants,
                ..Default::default()
            },
            targets,
        }
    }
}

// One compute stage module and its entry-point symbol inside that module.
pub(crate) struct ComputeStage<'c> {
    pub(crate) module: wgpu::ShaderModule,
    pub(crate) entry: Cow<'c, str>,
}

// A strip pipeline's two stages, each a module and its entry point, and the
// override constants the fragment entry point reads.
#[derive(Clone, Copy)]
pub(crate) struct StripStages<'a> {
    pub(crate) vertex: (&'a wgpu::ShaderModule, &'a str),
    pub(crate) fragment: (&'a wgpu::ShaderModule, &'a str),
    pub(crate) fragment_constants: &'a [(&'a str, f64)],
}

#[cfg(not(target_arch = "wasm32"))]
type ParsedModule = (naga::Module, naga::valid::ModuleInfo);

#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
enum ParsedState {
    #[default]
    Empty,
    Parsing,
    Ready(Arc<ParsedModule>),
    Failed,
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
struct ParsedCache {
    state: Mutex<ParsedState>,
    ready: Condvar,
}

#[cfg(not(target_arch = "wasm32"))]
struct ParseReset<'a> {
    cache: &'a ParsedCache,
    armed: bool,
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for ParseReset<'_> {
    fn drop(&mut self) {
        if self.armed {
            let mut state = self
                .cache
                .state
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if matches!(*state, ParsedState::Parsing) {
                *state = ParsedState::Empty;
            }
            drop(state);
            self.cache.ready.notify_all();
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
static PARSED_CACHES: Mutex<Vec<Weak<ParsedCache>>> = Mutex::new(Vec::new());
#[cfg(not(target_arch = "wasm32"))]
static HAS_PARSED: AtomicBool = AtomicBool::new(false);

#[cfg(not(target_arch = "wasm32"))]
fn register_parsed_cache(cache: &Arc<ParsedCache>) {
    let weak = Arc::downgrade(cache);
    let mut caches = PARSED_CACHES.lock().unwrap_or_else(PoisonError::into_inner);
    caches.retain(|entry| entry.strong_count() > 0);
    if !caches.iter().any(|entry| Weak::ptr_eq(entry, &weak)) {
        caches.push(weak);
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn has_parsed_cache() -> bool {
    HAS_PARSED.load(Ordering::Acquire)
        || has_folded_stage_caches()
        || crate::precompiled_stages::has_cached_modules()
}

#[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
#[doc(hidden)]
pub fn parsed_shaders_held() -> bool {
    has_parsed_cache()
}

// Drops every parsed module and folded stage cache, each after its lock and
// before the next: an idle compiler clears them in the middle of frames, so it
// allocates nothing. Holding the list's lock across the caches keeps the
// order of registration, which takes no cache's lock.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn clear_parsed_cache() {
    HAS_PARSED.store(false, Ordering::SeqCst);
    let mut caches = PARSED_CACHES.lock().unwrap_or_else(PoisonError::into_inner);
    caches.retain(|entry| {
        let Some(cache) = entry.upgrade() else {
            return false;
        };
        let mut state = cache.state.lock().unwrap_or_else(PoisonError::into_inner);
        let ready = matches!(*state, ParsedState::Ready(_)).then(|| std::mem::take(&mut *state));
        drop(state);
        drop(ready);
        true
    });
    drop(caches);
    clear_folded_stage_caches();
    crate::precompiled_stages::clear_cached_modules();
}

#[cfg(not(target_arch = "wasm32"))]
fn parse_wgsl(label: &str, source: &str) -> Option<ParsedModule> {
    let module = naga::front::wgsl::parse_str(source)
        .inspect_err(|error| {
            log::error!("[shader-fold] {label} does not parse: {error}");
        })
        .ok()?;
    let info = naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::all(),
    )
    .validate(&module)
    .inspect_err(|error| {
        log::error!("[shader-fold] {label} does not validate: {error:?}");
    })
    .ok()?;
    Some((module, info))
}

#[cfg(not(target_arch = "wasm32"))]
impl ParsedCache {
    fn get_or_parse(
        self: &Arc<Self>,
        label: &str,
        load_source: impl FnOnce() -> Cow<'static, str>,
    ) -> Option<Arc<ParsedModule>> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            match &*state {
                ParsedState::Ready(parsed) => return Some(Arc::clone(parsed)),
                ParsedState::Failed => return None,
                ParsedState::Parsing => {
                    state = self
                        .ready
                        .wait(state)
                        .unwrap_or_else(PoisonError::into_inner);
                }
                ParsedState::Empty => {
                    *state = ParsedState::Parsing;
                    break;
                }
            }
        }
        drop(state);
        let mut reset = ParseReset {
            cache: self,
            armed: true,
        };
        let source = load_source();
        let parsed = parse_wgsl(label, &source).map(Arc::new);
        let next = match &parsed {
            Some(entry) => ParsedState::Ready(Arc::clone(entry)),
            None => ParsedState::Failed,
        };
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        *state = next;
        reset.armed = false;
        drop(state);
        self.ready.notify_all();
        if parsed.is_some() {
            register_parsed_cache(self);
            HAS_PARSED.store(true, Ordering::SeqCst);
        }
        parsed
    }
}

// A shader module's code: its WGSL, optional static source hash for
// build-time precompiled lookup, and on the web the GLSL templates of its
// entry points, which a WebGL device builds its pipelines from without
// running naga on the page.
#[derive(Clone, Copy)]
pub(crate) struct ShaderCode {
    wgsl: fn() -> Cow<'static, str>,
    source_hash: Option<u64>,
    #[cfg(all(target_arch = "wasm32", feature = "gl-templates"))]
    built_in: Option<BuiltIn>,
}

// A built-in module's name among the framework shaders, and the templates
// the build script wrote of it (`crate::gl_templates`).
#[cfg(all(target_arch = "wasm32", feature = "gl-templates"))]
#[derive(Clone, Copy)]
pub(crate) struct BuiltIn {
    pub(crate) name: &'static str,
    pub(crate) glsl: &'static [wgpu::hal::GlslTemplate],
}

impl ShaderCode {
    /// WGSL alone: written at run time, so no template covers it.
    pub(crate) const fn wgsl(wgsl: fn() -> Cow<'static, str>) -> Self {
        Self {
            wgsl,
            source_hash: None,
            #[cfg(all(target_arch = "wasm32", feature = "gl-templates"))]
            built_in: None,
        }
    }

    // Static built-in WGSL module with a compile-time source hash for
    // precompiled stage lookup.
    #[cfg(not(all(target_arch = "wasm32", feature = "gl-templates")))]
    pub(crate) const fn static_wgsl(wgsl: fn() -> Cow<'static, str>, source_hash: u64) -> Self {
        Self {
            wgsl,
            source_hash: Some(source_hash),
        }
    }

    // A built-in module: its WGSL, its static source hash, its name and its templates.
    #[cfg(all(target_arch = "wasm32", feature = "gl-templates"))]
    pub(crate) const fn built_in(
        wgsl: fn() -> Cow<'static, str>,
        source_hash: u64,
        built_in: BuiltIn,
    ) -> Self {
        Self {
            wgsl,
            source_hash: Some(source_hash),
            built_in: Some(built_in),
        }
    }

    /// The module of the templates, on a WebGL device.
    #[cfg(all(target_arch = "wasm32", feature = "gl-templates"))]
    fn template_module(
        &self,
        device: &wgpu::Device,
        backend: wgpu::Backend,
        label: &str,
    ) -> Option<wgpu::ShaderModule> {
        let built_in = self.built_in.filter(|_| backend == wgpu::Backend::Gl)?;
        device.create_shader_module_glsl_templates(Some(label), built_in.glsl)
    }

    // The module of a built-in shader that needs no pipeline constants and no
    // layout of `SharedShader`.
    pub(crate) fn device_module(&self, device: &wgpu::Device, label: &str) -> wgpu::ShaderModule {
        #[cfg(all(target_arch = "wasm32", feature = "gl-templates"))]
        if let Some(module) = self.template_module(device, device.adapter_info().backend, label) {
            return module;
        }
        device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some(label),
            source: wgpu::ShaderSource::Wgsl((self.wgsl)()),
        })
    }

    fn wgsl_module(
        &self,
        device: &wgpu::Device,
        label: &str,
        source: Cow<'static, str>,
    ) -> wgpu::ShaderModule {
        crate::render::pipeline_builds::record_fixed_wgsl_module();
        device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some(label),
            source: wgpu::ShaderSource::Wgsl(source),
        })
    }
}

/// One WGSL shader and the pipeline layout of every pipeline built from it.
/// The module is parsed once, by the first build that needs it, on whichever
/// thread: each pipeline keeps its module alive, and a module with override
/// constants keeps its parsed shader, so a module per pipeline would hold a
/// parse per variant. On a native device a pipeline with constants instead
/// takes its two stages specialized and folded from one naga parse (see
/// [`Self::stages`]): each holds only the code its constants keep.
#[derive(Clone)]
pub(crate) struct SharedShader {
    device: wgpu::Device,
    backend: wgpu::Backend,
    label: &'static str,
    code: ShaderCode,
    module: LazyGpuResource<wgpu::ShaderModule>,
    #[cfg(not(target_arch = "wasm32"))]
    parsed: Arc<ParsedCache>,
    #[cfg(not(target_arch = "wasm32"))]
    folded_stages: Arc<FoldedStageCache>,
    #[cfg(not(target_arch = "wasm32"))]
    dynamic_source: Arc<OnceLock<(u64, Cow<'static, str>)>>,
    #[cfg(not(target_arch = "wasm32"))]
    fixed_modules: Arc<DeviceFixedModules>,
    #[cfg(vulkan_spirv_cache)]
    spirv_cache: Option<Arc<crate::spirv_disk_cache::SpirvStageCache>>,
    #[cfg(vulkan_spirv_cache)]
    vulkan_bindings: Option<Arc<naga::back::spv::BindingMap>>,
    layout: wgpu::PipelineLayout,
}

impl SharedShader {
    pub(crate) fn new(
        device: &wgpu::Device,
        backend: wgpu::Backend,
        label: &'static str,
        code: ShaderCode,
        bind_group_layouts: &[Option<&wgpu::BindGroupLayout>],
    ) -> Self {
        Self {
            device: device.clone(),
            backend,
            label,
            code,
            module: LazyGpuResource::new(label),
            #[cfg(not(target_arch = "wasm32"))]
            parsed: Arc::default(),
            #[cfg(not(target_arch = "wasm32"))]
            folded_stages: Arc::default(),
            #[cfg(not(target_arch = "wasm32"))]
            dynamic_source: Arc::new(OnceLock::new()),
            #[cfg(not(target_arch = "wasm32"))]
            fixed_modules: DeviceFixedModules::of(device),
            #[cfg(vulkan_spirv_cache)]
            spirv_cache: crate::spirv_disk_cache::SpirvStageCache::for_device(device),
            #[cfg(vulkan_spirv_cache)]
            vulkan_bindings: None,
            layout: device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(label),
                bind_group_layouts,
                immediate_size: 0,
            }),
        }
    }

    fn load_wgsl_source(&self) -> Cow<'static, str> {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some((_, source)) = self.dynamic_source.get() {
            return source.clone();
        }
        (self.code.wgsl)()
    }

    fn precompiled_source_hash(&self) -> Option<u64> {
        if let Some(hash) = self.code.source_hash {
            return Some(hash);
        }
        if !crate::precompiled_stages::has_registered_stages() {
            return None;
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let (hash, _) = self.dynamic_source.get_or_init(|| {
                let source = (self.code.wgsl)();
                let hash = cranpose_ui_graphics::runtime_shader_source_hash(&source);
                (hash, source)
            });
            Some(*hash)
        }
        #[cfg(target_arch = "wasm32")]
        {
            let source = (self.code.wgsl)();
            Some(cranpose_ui_graphics::runtime_shader_source_hash(&source))
        }
    }

    fn stage_module(
        &self,
        stage: &cranpose_ui_graphics::PrecompiledStage,
    ) -> Option<wgpu::ShaderModule> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.fixed_modules.module(self.backend, stage)
        }
        #[cfg(target_arch = "wasm32")]
        {
            crate::precompiled_stages::create_webgpu_stage_module(&self.device, self.backend, stage)
        }
    }

    #[cfg(vulkan_spirv_cache)]
    fn spirv_source_hash(&self) -> u64 {
        if let Some(hash) = self.code.source_hash {
            return hash;
        }
        let (hash, _) = self.dynamic_source.get_or_init(|| {
            let source = (self.code.wgsl)();
            let hash = cranpose_ui_graphics::runtime_shader_source_hash(&source);
            (hash, source)
        });
        *hash
    }

    fn precompiled_stages<'c>(
        &self,
        (vertex, vertex_constants): (&'c str, &[(&str, f64)]),
        (fragment, fragment_constants): (&'c str, &[(&str, f64)]),
    ) -> Option<Stages<'c>> {
        let source_hash = self.precompiled_source_hash()?;
        let vs_hash = cranpose_ui_graphics::canonical_shader_overrides_hash(vertex_constants);
        let fs_hash = cranpose_ui_graphics::canonical_shader_overrides_hash(fragment_constants);
        let vs = crate::precompiled_stages::lookup_precompiled_stage(
            self.backend,
            source_hash,
            vs_hash,
            vertex,
        )?;
        let fs = crate::precompiled_stages::lookup_precompiled_stage(
            self.backend,
            source_hash,
            fs_hash,
            fragment,
        )?;
        let vertex_module = self.stage_module(&vs)?;
        let fragment_module = if vs.library_hash == fs.library_hash {
            vertex_module.clone()
        } else {
            self.stage_module(&fs)?
        };
        Some(Stages {
            vertex: vertex_module,
            vertex_entry: vs.compiled_entry.clone(),
            vertex_constants: &[],
            fragment: fragment_module,
            fragment_entry: fs.compiled_entry.clone(),
            constants: &[],
        })
    }

    fn precompiled_compute_stage<'c>(&self, entry: &'c str) -> Option<ComputeStage<'c>> {
        let source_hash = self.precompiled_source_hash()?;
        let stage = crate::precompiled_stages::lookup_precompiled_stage(
            self.backend,
            source_hash,
            0,
            entry,
        )?;
        let module = self.stage_module(&stage)?;
        Some(ComputeStage {
            module,
            entry: stage.compiled_entry.clone(),
        })
    }

    /// The shader's module, made on the first call.
    pub(crate) fn module(&self) -> &wgpu::ShaderModule {
        self.module.get_or_init(self.backend, || {
            #[cfg(all(target_arch = "wasm32", feature = "gl-templates"))]
            if let Some(module) = self
                .code
                .template_module(&self.device, self.backend, self.label)
            {
                return module;
            }
            let source = self.load_wgsl_source();
            self.code.wgsl_module(&self.device, self.label, source)
        })
    }

    // Declares each bind group's WGSL binding indices for shaders with sparse
    // layouts so cached Vulkan SPIR-V matches `wgpu-hal` descriptor compaction.
    pub(crate) fn with_vulkan_bindings(
        self,
        #[cfg_attr(
            not(vulkan_spirv_cache),
            expect(
                unused_variables,
                reason = "Vulkan SPIR-V cache binding compaction only"
            )
        )]
        groups: &[(u32, &[u32])],
    ) -> Self {
        #[cfg(vulkan_spirv_cache)]
        {
            Self {
                vulkan_bindings: Some(Arc::new(crate::spirv_disk_cache::binding_map_from_groups(
                    groups,
                ))),
                ..self
            }
        }
        #[cfg(not(vulkan_spirv_cache))]
        {
            self
        }
    }

    pub(crate) fn layout(&self) -> &wgpu::PipelineLayout {
        &self.layout
    }

    // The two stages of a pipeline with `constants`, whose entry points are
    // `vertex` and `fragment`. On native devices this checks precompiled
    // `.metallib`, SPIR-V, or registered external stages first, then folds and
    // flattens each stage on its own (see `cranpose_shader_passes::fold`).
    // On WebGL a program of the page's first-screen GLSL holds both alike
    // (`crate::first_screen_glsl`). Elsewhere, or where naga refuses the
    // shader, both share the module, which the device specializes.
    pub(crate) fn stages<'c>(
        &self,
        (vertex, fragment): (&'c str, &'c str),
        constants: &'c [(&'c str, f64)],
    ) -> Stages<'c> {
        self.stages_split((vertex, constants), (fragment, constants), constants)
    }

    // Two pipeline stages whose vertex and fragment override constants are
    // scoped independently so identical vertex stages deduplicate across
    // fragment-only variants.
    pub(crate) fn stages_split<'c>(
        &self,
        (vertex, vertex_constants): (&'c str, &'c [(&'c str, f64)]),
        (fragment, fragment_constants): (&'c str, &'c [(&'c str, f64)]),
        all_constants: &'c [(&'c str, f64)],
    ) -> Stages<'c> {
        #[cfg(all(target_arch = "wasm32", feature = "gl-templates"))]
        if let Some(built_in) = self.code.built_in
            && self.backend == wgpu::Backend::Gl
            // Constant-free WebGL shaders keep sharing one template module until measured.
            && !all_constants.is_empty()
        {
            if let Some(list) = crate::first_screen_glsl::listing() {
                list(built_in.name, (vertex, fragment), all_constants);
            }
            if let Some(module) =
                crate::first_screen_glsl::program(built_in.name, (vertex, fragment), all_constants)
                    .and_then(|program| {
                        self.device
                            .create_shader_module_glsl_templates(Some(self.label), program)
                    })
            {
                return Stages {
                    vertex: module.clone(),
                    vertex_entry: Cow::Borrowed(vertex),
                    vertex_constants: &[],
                    fragment: module,
                    fragment_entry: Cow::Borrowed(fragment),
                    constants: &[],
                };
            }
        }
        #[cfg(not(all(target_arch = "wasm32", feature = "gl-templates")))]
        let _: &[(&str, f64)] = all_constants;
        if let Some(stages) =
            self.precompiled_stages((vertex, vertex_constants), (fragment, fragment_constants))
        {
            return stages;
        }
        #[cfg(not(target_arch = "wasm32"))]
        if self.should_fold()
            && let Some((vertex_module, fragment_module)) = self
                .folded(
                    naga::ShaderStage::Vertex,
                    vertex,
                    vertex_constants,
                    #[cfg(vulkan_spirv_cache)]
                    None,
                )
                .zip(self.folded(
                    naga::ShaderStage::Fragment,
                    fragment,
                    fragment_constants,
                    #[cfg(vulkan_spirv_cache)]
                    None,
                ))
        {
            return Stages {
                vertex: vertex_module,
                vertex_entry: Cow::Borrowed(vertex),
                vertex_constants: &[],
                fragment: fragment_module,
                fragment_entry: Cow::Borrowed(fragment),
                constants: &[],
            };
        }
        let module = self.module().clone();
        Stages {
            vertex: module.clone(),
            vertex_entry: Cow::Borrowed(vertex),
            vertex_constants,
            fragment: module,
            fragment_entry: Cow::Borrowed(fragment),
            constants: fragment_constants,
        }
    }

    // One compute stage module, precompiled or folded and flattened on native
    // backends when enabled, using `groups` for Vulkan descriptor compaction
    // when the compute pipeline's layout differs from `self.layout()`.
    pub(crate) fn compute_stage_with_bindings<'c>(
        &self,
        entry: &'c str,
        #[cfg_attr(
            not(vulkan_spirv_cache),
            expect(
                unused_variables,
                reason = "Vulkan SPIR-V cache binding compaction only"
            )
        )]
        groups: &[(u32, &[u32])],
    ) -> ComputeStage<'c> {
        if let Some(stage) = self.precompiled_compute_stage(entry) {
            return stage;
        }
        #[cfg(not(target_arch = "wasm32"))]
        if self.should_fold()
            && let Some(module) = self.folded(
                naga::ShaderStage::Compute,
                entry,
                &[],
                #[cfg(vulkan_spirv_cache)]
                Some(groups),
            )
        {
            return ComputeStage {
                module,
                entry: Cow::Borrowed(entry),
            };
        }
        ComputeStage {
            module: self.module().clone(),
            entry: Cow::Borrowed(entry),
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn should_fold(&self) -> bool {
        // Custom `wgpu` backends match offline-compiled blobs by verbatim WGSL source.
        self.backend != wgpu::Backend::Noop
            && !cranpose_core::DIAGNOSTICS.no_shader_fold.equals("1")
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn parsed(&self) -> Option<Arc<ParsedModule>> {
        self.parsed
            .get_or_parse(self.label, || self.load_wgsl_source())
    }

    // The `stage` of entry point `entry` with `constants`, deduplicated in
    // memory across concurrent variant builds and served from the Vulkan
    // persisted SPIR-V stage cache when available.
    #[cfg(not(target_arch = "wasm32"))]
    fn folded(
        &self,
        stage: naga::ShaderStage,
        entry: &str,
        constants: &[(&str, f64)],
        #[cfg(vulkan_spirv_cache)] binding_groups: Option<&[(u32, &[u32])]>,
    ) -> Option<wgpu::ShaderModule> {
        let overrides_hash = cranpose_ui_graphics::canonical_shader_overrides_hash(constants);
        self.folded_stages
            .get_or_build(stage, entry, overrides_hash, || {
                self.build_folded_stage(
                    stage,
                    entry,
                    constants,
                    #[cfg(vulkan_spirv_cache)]
                    overrides_hash,
                    #[cfg(vulkan_spirv_cache)]
                    binding_groups,
                )
            })
    }

    #[cfg(vulkan_spirv_cache)]
    fn vulkan_binding_map(
        &self,
        binding_groups: Option<&[(u32, &[u32])]>,
    ) -> Option<naga::back::spv::BindingMap> {
        if let Some(groups) = binding_groups {
            return Some(crate::spirv_disk_cache::binding_map_from_groups(groups));
        }
        if let Some(explicit) = &self.vulkan_bindings {
            return Some((**explicit).clone());
        }
        let parsed = self.parsed()?;
        crate::spirv_disk_cache::dense_binding_map_from_module(&parsed.0)
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn build_folded_stage(
        &self,
        stage: naga::ShaderStage,
        entry: &str,
        constants: &[(&str, f64)],
        #[cfg(vulkan_spirv_cache)] overrides_hash: u64,
        #[cfg(vulkan_spirv_cache)] binding_groups: Option<&[(u32, &[u32])]>,
    ) -> Option<wgpu::ShaderModule> {
        let flatten = !cranpose_core::DIAGNOSTICS.no_shader_flatten.equals("1");
        #[cfg(vulkan_spirv_cache)]
        if flatten
            && self.backend == wgpu::Backend::Vulkan
            && let Some(spirv_cache) = &self.spirv_cache
            && let Some(shader) =
                spirv_cache.lookup_module(self.spirv_source_hash(), stage, entry, overrides_hash)
        {
            return Some(shader);
        }

        let mut module = self.specialized(stage, entry, constants)?;
        if flatten {
            match cranpose_shader_passes::flatten(&mut module) {
                Ok(()) => {
                    naga::compact::compact(&mut module, naga::compact::KeepUnused::No);
                    #[cfg(vulkan_spirv_cache)]
                    if self.backend == wgpu::Backend::Vulkan
                        && let Some(spirv_cache) = &self.spirv_cache
                        && let Some(binding_map) = self.vulkan_binding_map(binding_groups)
                        && let Some(shader) = spirv_cache.compile_and_store(
                            self.spirv_source_hash(),
                            stage,
                            entry,
                            overrides_hash,
                            &module,
                            binding_map,
                        )
                    {
                        STAGES_FOLDED.fetch_add(1, Ordering::Relaxed);
                        STAGES_FLATTENED.fetch_add(1, Ordering::Relaxed);
                        return Some(shader);
                    }
                    if let Some(shader) = self.created(module) {
                        STAGES_FOLDED.fetch_add(1, Ordering::Relaxed);
                        STAGES_FLATTENED.fetch_add(1, Ordering::Relaxed);
                        return Some(shader);
                    }
                    log::error!(
                        "[shader-flatten] {} {entry}: wgpu refused the flattened stage",
                        self.label
                    );
                }
                Err(error) => {
                    log::debug!(
                        "[shader-flatten] {} {entry} stays folded: {}",
                        self.label,
                        error.0
                    );
                }
            }
            // The passes left the module part flattened.
            module = self.specialized(stage, entry, constants)?;
        }
        naga::compact::compact(&mut module, naga::compact::KeepUnused::No);
        STAGES_FOLDED.fetch_add(1, Ordering::Relaxed);
        Some(
            self.device
                .create_shader_module(wgpu::ShaderModuleDescriptor {
                    label: Some(self.label),
                    source: wgpu::ShaderSource::Naga(Cow::Owned(module)),
                }),
        )
    }

    /// The `stage` of entry point `entry` specialized by `constants` and
    /// folded (see [`cranpose_shader_passes::fold`]).
    #[cfg(not(target_arch = "wasm32"))]
    fn specialized(
        &self,
        stage: naga::ShaderStage,
        entry: &str,
        constants: &[(&str, f64)],
    ) -> Option<naga::Module> {
        let parsed = self.parsed()?;
        let (module, info) = &*parsed;
        let constants: naga::back::PipelineConstants = constants
            .iter()
            .map(|&(name, value)| (name.to_string(), value))
            .collect();
        let (specialized, _) = naga::back::pipeline_constants::process_overrides(
            module,
            info,
            Some((stage, entry)),
            &constants,
        )
        .inspect_err(|error| {
            log::error!(
                "[shader-fold] {} {entry} does not specialize: {error:?}",
                self.label
            );
        })
        .ok()?;
        let mut folded = specialized.into_owned();
        cranpose_shader_passes::fold(&mut folded);
        Some(folded)
    }

    /// The shader module of `module`, or `None` where wgpu's validation
    /// refuses it: wgpu validates a naga module as it creates it, and an
    /// error scope keeps that error from the device.
    #[cfg(not(target_arch = "wasm32"))]
    fn created(&self, module: naga::Module) -> Option<wgpu::ShaderModule> {
        crate::device_error_sentry::validated(&self.device, || {
            self.device
                .create_shader_module(wgpu::ShaderModuleDescriptor {
                    label: Some(self.label),
                    source: wgpu::ShaderSource::Naga(Cow::Owned(module)),
                })
        })
        .inspect_err(|error| {
            if let Some(error) = error {
                log::error!("[shader-flatten] {}: {error}", self.label);
            }
        })
        .ok()
    }
}

#[cfg(test)]
#[path = "tests/shared_shader_tests.rs"]
mod tests;

/// A pipeline that draws one full-screen triangle strip from `fullscreen_vs`
/// into a single color target, the shape every effect and composite pass
/// shares; the stages' constants fix the shader's override constants.
pub(crate) fn create_fullscreen_strip_pipeline(
    device: &wgpu::Device,
    cache: Option<&wgpu::PipelineCache>,
    log_label: &str,
    label: &'static str,
    layout: &wgpu::PipelineLayout,
    stages: StripStages<'_>,
    (target, depth_stencil): (wgpu::ColorTargetState, Option<wgpu::DepthStencilState>),
) -> wgpu::RenderPipeline {
    let StripStages {
        vertex: (vertex_module, vertex_entry),
        fragment: (fragment_module, fragment_entry),
        fragment_constants,
    } = stages;
    crate::render::create_render_pipeline_logged(
        device,
        cache,
        log_label,
        wgpu::RenderPipelineDescriptor {
            label: Some(label),
            layout: Some(layout),
            vertex: wgpu::VertexState {
                module: vertex_module,
                entry_point: Some(vertex_entry),
                buffers: &[],
                // Strip vertex entries reference no override constants; Safari
                // WebGPU rejects pipelines when unreferenced keys are passed.
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: fragment_module,
                entry_point: Some(fragment_entry),
                targets: &[Some(target)],
                compilation_options: wgpu::PipelineCompilationOptions {
                    constants: fragment_constants,
                    ..wgpu::PipelineCompilationOptions::default()
                },
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleStrip,
                strip_index_format: None,
                front_face: wgpu::FrontFace::Ccw,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        },
    )
}

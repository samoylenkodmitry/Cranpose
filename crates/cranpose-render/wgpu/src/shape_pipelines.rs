use std::sync::{
    Arc, OnceLock,
    atomic::{AtomicBool, Ordering},
};

use cranpose_core::collections::map::HashMap;
use cranpose_ui_graphics::RecordSegment;
use smallvec::SmallVec;

use crate::{
    lazy_resource::Pending,
    pipeline_compiler::{CompileLane, CompilerSend, CompilerSync, PipelineCompiler},
    render::{ShapePipelineKey, create_shape_pipeline},
    run_store::{PathLayout, RunBufferMode},
    shared_shader::SharedShader,
};

#[derive(Clone)]
pub(crate) struct ShapePipelineFactory {
    pub(crate) device: Arc<wgpu::Device>,
    pub(crate) cache: Option<wgpu::PipelineCache>,
    pub(crate) format: wgpu::TextureFormat,
    pub(crate) shader: SharedShader,
    pub(crate) mode: RunBufferMode,
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) shared_pipelines: Arc<crate::shared_device_pipelines::SharedDevicePipelines>,
}

/// Builds the value a key names, on whichever thread asks.
pub(crate) trait KeyedBuild: CompilerSend + CompilerSync + 'static {
    type Output: CompilerSend + CompilerSync + 'static;

    fn build(&self, key: ShapePipelineKey) -> Self::Output;

    fn shared_slot(&self, _key: ShapePipelineKey) -> Arc<OnceLock<Self::Output>> {
        Arc::new(OnceLock::new())
    }

    // Whether inserted pipeline handles may still be compiling asynchronously
    // until `landed` / `await_ready` report completion.
    fn checks_readiness(&self, backend: wgpu::Backend) -> bool {
        backend == wgpu::Backend::BrowserWebGpu
    }

    /// Whether `output` draws: a pipeline the browser still compiles in the
    /// background does not yet.
    fn landed(_output: &Self::Output) -> bool {
        true
    }

    // Marks an in-flight browser pipeline as awaited when it is not yet ready,
    // returning `true` once it has settled so failed builds stop redrawing.
    fn await_ready(output: &Self::Output) -> bool {
        Self::landed(output)
    }

    // Whether background builds must run one at a time between frames to
    // avoid stalling frame presentation (WebKit WebGPU).
    fn serializes_builds(&self) -> bool {
        false
    }
}

impl KeyedBuild for ShapePipelineFactory {
    type Output = wgpu::RenderPipeline;

    fn checks_readiness(&self, backend: wgpu::Backend) -> bool {
        backend == wgpu::Backend::BrowserWebGpu || self.device.has_parallel_shader_compile()
    }

    fn landed(pipeline: &wgpu::RenderPipeline) -> bool {
        pipeline.is_ready()
    }

    fn await_ready(pipeline: &wgpu::RenderPipeline) -> bool {
        pipeline.await_ready()
    }

    fn serializes_builds(&self) -> bool {
        self.device.serializes_background_compiles()
    }

    fn build(&self, key: ShapePipelineKey) -> wgpu::RenderPipeline {
        create_shape_pipeline(
            &self.device,
            self.cache.as_ref(),
            self.format,
            &self.shader,
            key,
            self.mode,
        )
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn shared_slot(&self, key: ShapePipelineKey) -> Arc<OnceLock<Self::Output>> {
        self.shared_pipelines
            .shape_pipeline(self.format, self.mode, key)
    }
}

pub(crate) fn backend_uses_stand_ins(backend: wgpu::Backend) -> bool {
    backend == wgpu::Backend::BrowserWebGpu
}

// WebGL2 links pipelines synchronously on the main thread, so a draw whose
// exact clip variant is unbuilt reuses an already-built wider clip variant
// (`Tested` or `Rounded`) instead of linking another program mid-frame.
pub(crate) fn backend_reuses_clip_superset(backend: wgpu::Backend) -> bool {
    backend == wgpu::Backend::Gl
}

pub(crate) struct ShapePipelines<B: KeyedBuild = ShapePipelineFactory> {
    slots: Slots<B>,
    /// Whether draws take the universal pipeline until their specialized one
    /// compiled in the background, which they build only once
    /// [`Self::build_in_background`] says the browser compiles there: see
    /// [`Self::ensure`].
    stands_in: bool,
    // Whether an unbuilt clip variant reuses an already-built wider clip
    // variant instead of compiling a narrower clip program inline.
    reuses_clip_superset: bool,
    // Whether pipeline readiness must be latched in preparation before draw.
    checks_readiness: bool,
    /// Whether pipelines built now compile in the browser's background.
    background_builds: bool,
    // Whether specialized builds wait for idle periods one at a time instead
    // of launching all at once at frame end.
    serializes_builds: bool,
    /// Whether the compiler's threads build every missing pipeline while
    /// its draws take fallback triangles, instead of the frame building it.
    draws_when_ready: bool,
    recorder: crate::pipeline_recorder::PipelineRecorder,
    // The specialized pipelines built to compile in the background that had
    // not landed at the last look.
    compiling: SmallVec<[ShapePipelineKey; 8]>,
    // How many looks found such pipelines landed.
    landings: u64,
}

impl<B: KeyedBuild> ShapePipelines<B> {
    /// Pipelines from `factory`. Those `first_screen` names, the ones the
    /// last launch drew its first screen with, start building on the
    /// compiler's warm-up lane at once, so the first frame finds them ready.
    pub(crate) fn new(
        factory: B,
        backend: wgpu::Backend,
        compiler: &PipelineCompiler,
        first_screen: impl IntoIterator<Item = ShapePipelineKey>,
        recorder: crate::pipeline_recorder::PipelineRecorder,
    ) -> Self {
        let serializes_builds = factory.serializes_builds();
        let checks_readiness = factory.checks_readiness(backend);
        let mut slots = Slots::new(compiler, factory);
        for key in first_screen {
            slots.warm(key.drawn_with());
        }
        Self {
            slots,
            stands_in: backend_uses_stand_ins(backend),
            reuses_clip_superset: backend_reuses_clip_superset(backend),
            checks_readiness,
            background_builds: false,
            serializes_builds,
            draws_when_ready: compiler.is_active(),
            recorder,
            compiling: SmallVec::new(),
            landings: 0,
        }
    }

    /// Builds the specialized pipelines draws want from now on: the browser
    /// compiles what the device creates in the background
    /// (`wgpu::Device::compile_pipelines_in_background`).
    pub(crate) fn build_in_background(&mut self) {
        if !self.background_builds {
            self.background_builds = true;
            // The frames before stood in for these. A frame that keeps their
            // stand-ins draws none of them again to want them.
            self.build_wanted();
        }
    }

    // Counts a landing when a specialized pipeline built to compile in the
    // background landed since the last look. No draw waits for one: the
    // universal pipeline stands in, so no pass leaves a draw out for the
    // browser to report its landing.
    pub(crate) fn count_landings(&mut self) {
        let compiling = self.compiling.len();
        let slots = &mut self.slots;
        self.compiling
            .retain(|key| !slots.refresh_ready(*key, B::landed));
        if self.compiling.len() != compiling {
            self.landings += 1;
        }
    }

    pub(crate) fn landings(&self) -> u64 {
        self.landings
    }

    pub(crate) fn begin_frame(&mut self) {
        // Until the browser compiles in the background, the wants wait for
        // it with the stand-ins drawn on screen. Serialized browsers drain
        // them one at a time in idle periods instead of per-frame batches.
        if self.background_builds && !self.serializes_builds {
            self.slots.begin_frame();
        }
    }

    // Queues `key`'s build on the warm-up lane unless already queued or built.
    pub(crate) fn warm_with(&mut self, key: ShapePipelineKey, compiler: &PipelineCompiler) {
        self.slots
            .warm_on_with(key.drawn_with(), CompileLane::WarmUp, compiler);
    }

    // Queues `key`'s build on the demanded lane, returning it while it is
    // still to land.
    pub(crate) fn demand(&mut self, key: ShapePipelineKey) -> Option<Pending<B::Output>> {
        self.slots.warm_on(key.drawn_with(), CompileLane::Demanded)
    }

    /// Builds the specialized pipelines the frame's draws stood in for, once
    /// the browser compiles them in the background.
    pub(crate) fn build_wanted(&mut self) {
        if self.background_builds && !self.serializes_builds {
            let compiling = &mut self.compiling;
            self.slots.build_wanted(|key| compiling.push(key));
        }
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) fn build_next_wanted(&mut self) -> bool {
        if !self.background_builds || !self.serializes_builds {
            return false;
        }
        let compiling = &mut self.compiling;
        self.slots.build_next_wanted(|key| compiling.push(key))
    }

    /// Builds `key`'s pipeline here unless it is built, ahead of any draw;
    /// where draws stand in, the general pipeline that stands in for it.
    pub(crate) fn build_ahead(&mut self, key: ShapePipelineKey) {
        let key = if self.stands_in {
            key.universal()
        } else {
            key.drawn_with()
        };
        self.slots.build(key);
    }

    // The built wider clip variant that draws an unbuilt `key`, on a backend
    // that reuses them; any other backend pays one flag test.
    fn built_clip_superset(&self, key: ShapePipelineKey) -> Option<ShapePipelineKey> {
        if !self.reuses_clip_superset || self.slots.get(key).is_some() {
            return None;
        }
        key.clip_supersets()
            .into_iter()
            .flatten()
            .find(|superset| self.slots.get(*superset).is_some())
    }

    fn ready_clip_superset(&self, key: ShapePipelineKey) -> Option<ShapePipelineKey> {
        if !self.reuses_clip_superset {
            return None;
        }
        key.clip_supersets()
            .into_iter()
            .flatten()
            .find(|superset| self.slot_for_draw(*superset).is_some())
    }

    /// Readies `key`'s pipeline for a draw. Where the compiler's threads
    /// run, a missing one is queued and its draws take fallback triangles
    /// until it lands; elsewhere the frame builds it here. Returns whether the
    /// key awaits background compilation.
    pub(crate) fn ensure(&mut self, drawn: ShapePipelineKey) -> bool {
        let key = drawn.drawn_with();
        if let Some(superset) = self.built_clip_superset(key) {
            return self.ensure(superset);
        }
        let need = self.slots.need(key);
        if need.first {
            self.recorder
                .note_shape(key.to_bits(), self.recorder.in_first_screen());
        }
        if self.draws_when_ready && self.slots.holds_key(key) {
            if !need.ready {
                drop(self.slots.warm_on(key, CompileLane::WarmUp));
            }
            return true;
        }
        if need.ready
            && (!self.checks_readiness || need.landed || self.slots.refresh_ready(key, B::landed))
        {
            return false;
        }
        if self.draws_when_ready && self.slots.warm_on(key, CompileLane::WarmUp).is_some() {
            // Behind the frame's image, glyph, shadow and composite
            // pipelines, which have no fallback.
            return true;
        }
        // In the browser every specialized pipeline the first screen draws
        // with compiles beside the others before it shows: one universal
        // pipeline stands in until each specialized build finishes in the
        // background.
        let target = if self.stands_in && drawn != drawn.universal() {
            self.slots.want(key);
            drawn.universal()
        } else {
            key
        };
        if self.slots.get(target).is_none() {
            self.recorder.during_demand(|| {
                self.slots.build(target);
            });
        }
        if self.checks_readiness && !self.slots.refresh_ready(target, B::await_ready) {
            if target != key && need.ready {
                let _: bool = self.slots.refresh_ready(key, B::await_ready);
            }
            return true;
        }
        false
    }

    #[inline]
    fn slot_for_draw(&self, key: ShapePipelineKey) -> Option<&B::Output> {
        if self.draws_when_ready && self.slots.holds_key(key) {
            return None;
        }
        if self.checks_readiness {
            self.slots.ready(key)
        } else {
            self.slots.get(key)
        }
    }

    // The pipeline built for `key`, or one of a wider clip that draws its
    // records with the same pixels.
    #[inline]
    fn own(&self, key: ShapePipelineKey) -> Option<&B::Output> {
        let key = key.drawn_with();
        if let Some(pipeline) = self.slot_for_draw(key) {
            return Some(pipeline);
        }
        self.slot_for_draw(self.ready_clip_superset(key)?)
    }

    // How a frame lays out the paths that it draws with `key`. Readies the key
    // where another pipeline may stand in for it, so the frame's draws find
    // what this answer found.
    #[inline]
    pub(crate) fn path_layout(&mut self, key: ShapePipelineKey) -> PathLayout {
        if self.stands_in {
            self.awaited_path_layout(key)
        } else {
            PathLayout::Sides
        }
    }

    fn awaited_path_layout(&mut self, key: ShapePipelineKey) -> PathLayout {
        if self.own(key).is_some() {
            return PathLayout::Sides;
        }
        self.ensure(key);
        if self.own(key).is_none() && self.slot_for_draw(key.universal()).is_some() {
            PathLayout::Records
        } else {
            PathLayout::Sides
        }
    }

    // The pipeline that draws `key`'s records, and whether it stands in for the
    // key's own. Paths have `layout`: the key's own pipeline draws them from
    // their sides alone, and one that stands in from records alone.
    pub(crate) fn get(
        &self,
        key: ShapePipelineKey,
        layout: PathLayout,
    ) -> Option<(&B::Output, bool)> {
        let records_of_paths =
            self.stands_in && layout == PathLayout::Records && key.variant.draws_paths();
        if !records_of_paths && let Some(pipeline) = self.own(key) {
            return Some((pipeline, false));
        }
        if layout == PathLayout::Sides && key.variant.draws_paths() {
            return None;
        }
        self.stand_in(key).map(|pipeline| (pipeline, true))
    }

    // The pipeline of more kinds that draws `key`'s records in place of its own.
    fn stand_in(&self, key: ShapePipelineKey) -> Option<&B::Output> {
        let stand_in = if self.stands_in {
            key.universal()
        } else {
            key.general()
        };
        (stand_in != key)
            .then(|| self.slot_for_draw(stand_in))
            .flatten()
    }

    // Whether a pipeline draws `key`'s records this frame, or its paths as
    // [`Self::path_layout`] lays them out.
    pub(crate) fn can_draw(&self, key: ShapePipelineKey) -> bool {
        self.own(key).is_some()
            || ((self.stands_in || !key.variant.draws_paths()) && self.stand_in(key).is_some())
    }

    pub(crate) fn stands_in(&self) -> bool {
        self.stands_in
    }

    pub(crate) fn is_exact_ready(&self, key: ShapePipelineKey) -> bool {
        let key = key.drawn_with();
        if self.draws_when_ready && self.slots.holds_key(key) {
            return false;
        }
        let inline_build = !self.draws_when_ready
            || self
                .slots
                .compiler
                .queue_state(self.slots.queued_epoch(key))
                == crate::pipeline_compiler::QueueState::BuildInline;
        if inline_build && !self.stands_in {
            return true;
        }
        self.slots
            .get(key)
            .is_some_and(|pipeline| !self.stands_in || B::landed(pipeline))
    }

    pub(crate) fn pending(&self, drawn: ShapePipelineKey) -> Option<Pending<B::Output>> {
        let key = drawn.drawn_with();
        if let Some(superset) = self.built_clip_superset(key) {
            return self.slots.pending(superset);
        }
        if self.stands_in
            && self.slot_for_draw(key).is_none()
            && let Some(universal) = self.slots.pending(drawn.universal())
        {
            return Some(universal);
        }
        self.slots.pending(key)
    }
}

/// The shape pipelines a stretch of draws needs: a pass gathers them as it
/// batches its runs and prepares each once before it records its draws,
/// instead of looking every run's keys up as it goes.
#[derive(Default)]
pub(crate) struct PipelineDemand(SmallVec<[DemandedPaint; 8]>);

// The pipelines that a draw needs.
#[derive(Clone, Copy)]
pub(crate) struct DemandedPaint {
    pub(crate) key: ShapePipelineKey,
    // Whether the draw holds an opaque fill whose interior a pass with a
    // depth buffer lays down first, with a pipeline of its own.
    pub(crate) occluders: bool,
}

impl DemandedPaint {
    pub(crate) fn of(key: ShapePipelineKey, segment: &RecordSegment) -> Self {
        Self {
            key,
            occluders: segment.occluders,
        }
    }

    #[inline]
    fn interior(self) -> Option<ShapePipelineKey> {
        if self.occluders {
            self.key.interior()
        } else {
            None
        }
    }
}

impl PipelineDemand {
    pub(crate) fn add(&mut self, paint: DemandedPaint) {
        match self.0.iter_mut().find(|added| added.key == paint.key) {
            Some(added) => added.occluders |= paint.occluders,
            None => self.0.push(paint),
        }
    }

    // Each pipeline, in the order it was added.
    pub(crate) fn keys(&self) -> impl Iterator<Item = ShapePipelineKey> + '_ {
        self.0
            .iter()
            .flat_map(|paint| std::iter::once(paint.key).chain(paint.interior()))
    }

    // Hands `take` each pipeline, in the order it was added, and leaves the
    // demand empty. Every pass takes its demand, so this is a plain loop.
    #[inline]
    pub(crate) fn take_each(&mut self, mut take: impl FnMut(ShapePipelineKey)) {
        for paint in &self.0 {
            take(paint.key);
            if let Some(interior) = paint.interior() {
                take(interior);
            }
        }
        self.0.clear();
    }
}

/// What a draw's first look at a key found.
pub(crate) struct Need {
    /// Its value is built.
    pub(crate) ready: bool,
    /// A frame may draw with its value.
    landed: bool,
    /// No draw needed the key before.
    pub(crate) first: bool,
}

// A key in the one word that the table hashes and compares.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct PackedKey(u64);

impl From<ShapePipelineKey> for PackedKey {
    #[inline]
    fn from(key: ShapePipelineKey) -> Self {
        Self(key.to_bits())
    }
}

type Entries<T> = HashMap<PackedKey, Entry<T>>;

struct Entry<T> {
    value: Arc<OnceLock<T>>,
    needed: bool,
    ready: bool,
    queued_epoch: u64,
}

impl<T> Entry<T> {
    fn need(&mut self) -> Need {
        Need {
            ready: self.value.get().is_some(),
            landed: self.ready,
            first: !std::mem::replace(&mut self.needed, true),
        }
    }
}

/// Values by key, each built once by whichever thread asks first: a job on
/// the background compiler, or the frame that needs it. A frame asking for
/// a value a job is building waits for that build rather than starting a
/// second.
pub(crate) struct Slots<B: KeyedBuild> {
    entries: Entries<B::Output>,
    builder: Arc<B>,
    compiler: PipelineCompiler,
    wanted: PipelineDemand,
    stopped: Arc<AtomicBool>,
}

impl<B: KeyedBuild> Slots<B> {
    pub(crate) fn new(compiler: &PipelineCompiler, builder: B) -> Self {
        Self {
            entries: HashMap::default(),
            builder: Arc::new(builder),
            compiler: compiler.clone(),
            wanted: PipelineDemand::default(),
            stopped: Arc::new(AtomicBool::new(false)),
        }
    }

    fn entry<'a>(
        entries: &'a mut Entries<B::Output>,
        builder: &B,
        key: ShapePipelineKey,
    ) -> &'a mut Entry<B::Output> {
        entries.entry(key.into()).or_insert_with(|| Entry {
            value: builder.shared_slot(key),
            needed: false,
            ready: false,
            queued_epoch: 0,
        })
    }

    fn queued_epoch(&self, key: ShapePipelineKey) -> u64 {
        self.entries
            .get(&key.into())
            .map_or(0, |entry| entry.queued_epoch)
    }

    fn holds_key(&self, key: ShapePipelineKey) -> bool {
        self.compiler.holds_pipelines()
            && self.entries.get(&key.into()).is_some_and(|entry| {
                self.compiler
                    .holds_pipeline(Arc::as_ptr(&entry.value) as usize)
            })
    }

    /// Records that a draw needs `key`.
    pub(crate) fn need(&mut self, key: ShapePipelineKey) -> Need {
        if let Some(entry) = self.entries.get_mut(&key.into()) {
            return entry.need();
        }
        Self::entry(&mut self.entries, &self.builder, key).need()
    }

    /// Queues `key`'s build on the warm-up lane, ahead of any draw, unless it
    /// is already queued or built.
    pub(crate) fn warm(&mut self, key: ShapePipelineKey) {
        self.warm_on(key, CompileLane::WarmUp);
    }

    /// Queues `key`'s build on `lane` unless it is already queued or built,
    /// or no compiler runs; the value while it is still to land.
    pub(crate) fn warm_on(
        &mut self,
        key: ShapePipelineKey,
        lane: CompileLane,
    ) -> Option<Pending<B::Output>> {
        warm_entry(
            &mut self.entries,
            &self.builder,
            &self.stopped,
            &self.compiler,
            key,
            lane,
        )
    }

    pub(crate) fn warm_on_with(
        &mut self,
        key: ShapePipelineKey,
        lane: CompileLane,
        compiler: &PipelineCompiler,
    ) -> Option<Pending<B::Output>> {
        warm_entry(
            &mut self.entries,
            &self.builder,
            &self.stopped,
            compiler,
            key,
            lane,
        )
    }

    /// Builds `key`'s value here unless a job already built it, or waits
    /// for the job building it.
    pub(crate) fn build(&mut self, key: ShapePipelineKey) {
        Self::entry(&mut self.entries, &self.builder, key)
            .value
            .get_or_init(|| self.builder.build(key));
    }

    pub(crate) fn get(&self, key: ShapePipelineKey) -> Option<&B::Output> {
        self.entries.get(&key.into())?.value.get()
    }

    pub(crate) fn refresh_ready(
        &mut self,
        key: ShapePipelineKey,
        check: fn(&B::Output) -> bool,
    ) -> bool {
        let Some(entry) = self.entries.get_mut(&key.into()) else {
            return false;
        };
        if !entry.ready && entry.value.get().is_some_and(check) {
            entry.ready = true;
        }
        entry.ready
    }

    #[inline]
    pub(crate) fn ready(&self, key: ShapePipelineKey) -> Option<&B::Output> {
        let entry = self.entries.get(&key.into())?;
        entry.ready.then(|| entry.value.get()).flatten()
    }

    pub(crate) fn pending(&self, key: ShapePipelineKey) -> Option<Pending<B::Output>> {
        self.entries
            .get(&key.into())
            .map(|entry| Pending::new(Arc::clone(&entry.value), entry.queued_epoch))
    }

    pub(crate) fn want(&mut self, key: ShapePipelineKey) {
        self.wanted.add(DemandedPaint {
            key,
            occluders: false,
        });
    }

    // Builds here every pipeline draws wanted, handing `built` each key it
    // built now.
    pub(crate) fn build_wanted(&mut self, mut built: impl FnMut(ShapePipelineKey)) {
        self.wanted.take_each(|key| {
            let value = &Self::entry(&mut self.entries, &self.builder, key).value;
            if value.get().is_none() {
                value.get_or_init(|| self.builder.build(key));
                built(key);
            }
        });
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) fn build_next_wanted(&mut self, mut built: impl FnMut(ShapePipelineKey)) -> bool {
        while let Some(DemandedPaint { key, .. }) = self.wanted.0.pop() {
            let value = &Self::entry(&mut self.entries, &self.builder, key).value;
            if value.get().is_none() {
                value.get_or_init(|| self.builder.build(key));
                built(key);
                return true;
            }
        }
        false
    }

    /// Forgets the wants of a frame that ended before queuing them.
    pub(crate) fn begin_frame(&mut self) {
        self.wanted.0.clear();
    }
}

fn warm_entry<B: KeyedBuild>(
    entries: &mut Entries<B::Output>,
    builder: &Arc<B>,
    stopped: &Arc<AtomicBool>,
    compiler: &PipelineCompiler,
    key: ShapePipelineKey,
    lane: CompileLane,
) -> Option<Pending<B::Output>> {
    use crate::pipeline_compiler::QueueState;
    let entry = Slots::<B>::entry(entries, builder, key);
    if entry.value.get().is_some() {
        return None;
    }
    let state = if lane == CompileLane::WarmUp {
        compiler.warm_queue_state(entry.queued_epoch)
    } else {
        compiler.queue_state(entry.queued_epoch)
    };
    let value = Arc::clone(&entry.value);
    match state {
        QueueState::BuildInline => return None,
        QueueState::InFlight => {}
        QueueState::Enqueue => {
            let builder = Arc::clone(builder);
            let stopped = Arc::clone(stopped);
            let building = Arc::clone(&value);
            entry.queued_epoch = compiler.enqueue(lane, move || {
                #[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
                crate::pipeline_compiler::CompileHoldPoint::Shape.wait();
                if !stopped.load(Ordering::Acquire) {
                    building.get_or_init(|| builder.build(key));
                }
            });
        }
    }
    Some(Pending::new(value, entry.queued_epoch))
}

impl<B: KeyedBuild> Drop for Slots<B> {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Release);
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "tests/shape_pipelines_slots_tests.rs"]
mod slots_tests;

#[cfg(test)]
#[path = "tests/shape_pipelines_tests.rs"]
mod tests;

#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "tests/shape_pipelines_stand_in_tests.rs"]
mod stand_in_tests;

// A WebGPU page creates every render pipeline through
// `createRenderPipelineAsync` (`wgpu::Device::compile_pipelines_in_background`).
// Created one after another through `createRenderPipeline`, the twelve
// pipelines of the gauntlet's first frame held Chrome's GPU process for 0.85
// to 0.96 s on an Apple M5 with no Metal shader cached. Through
// `createRenderPipelineAsync` the same twelve compiled side by side in 0.21
// to 0.25 s. A frame leaves out the draws of a pipeline that has not
// compiled yet. The page draws again once that pipeline landed.
//
// The first screen's pipelines, recorded by an earlier run of the app (see
// `FIRST_SCREEN_PIPELINES`), start to compile as the renderer starts: of the
// sets recorded on this backend, the one drawn at the canvas size nearest
// this one's. On WebGL Chrome's GPU process links each program one at a
// time, about 40 ms on a Mate 20 X. It would otherwise sit idle while the
// page composes, then link all thirteen of the gauntlet's while its first
// frame waits: that frame ended at 1.11-1.21 s with them built at start,
// 1.45-1.57 s without. On WebGPU the browser compiles them while the page
// composes.
//
// The first frame shows only once it drew whole. Chrome hands the page a
// pipeline compiled during the first composition only after the page sent
// its GPU process a call. While pipelines compile, the first frame sends
// one and waits for the answer: without it the frame right after a long
// first composition finds none of them. On the still wall at tier 20 in
// Chrome on an Apple M3 Pro, a first frame drawn without the wait left out
// pipelines that had compiled during the first composition. The page then
// drew it a second time, 100 ms later. With the wait the answer came 0.5 to
// 2.5 ms after the call. The first frame then drew whole.
//
// A first frame that left out a draw clears its image to the color a frame
// clears to before it draws, which the canvas showed before. No frame draws
// until the left-out pipelines landed. The frame drawn then shows at once,
// without waiting for the next animation frame and the update that runs
// first.

use std::{
    borrow::Cow,
    cell::{Cell, RefCell},
    rc::Rc,
    sync::Arc,
};

use cranpose_render_common::Renderer as _;
use cranpose_render_wgpu::WgpuRenderer;

use super::backend_preference::{WebBackendPreference, is_core_webgpu_pipeline, leave_webgpu};

// The pipelines the app's first screen drew with in a recording run of an
// earlier build of the same app (`__cranposeRecordFirstScreen`). The build
// embeds them from the file named by `CRANPOSE_FIRST_SCREEN_PIPELINES`. A
// build that names no file embeds none.
const FIRST_SCREEN_PIPELINES: &[u8] =
    include_bytes!(concat!(env!("OUT_DIR"), "/first_screen_pipelines.bin"));

// The global a recording run sets before the page loads, and the globals
// the page then leaves its first screen's pipelines and WebGL stages in.
const RECORD_REQUEST: &str = "__cranposeRecordFirstScreen";
const RECORDED: &str = "__cranposeFirstScreenPipelines";
const RECORDED_STAGES: &str = "__cranposeFirstScreenStages";

// What the renderer draws with.
pub(crate) struct GpuTarget {
    pub(crate) target: cranpose_render_wgpu::GpuTarget,
    pub(crate) atlas_viewport_bounds: cranpose_render_wgpu::AtlasViewportBounds,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    // No frame drew yet.
    Cold,
    // The first frame waits until the page holds the pipelines compiled so
    // far.
    Delivering,
    // No frame showed whole yet: a frame that leaves out a draw shows none
    // of itself.
    Unshown,
    // The last frame showed none of itself: no frame draws until the
    // pipelines left out of it landed.
    Waiting,
    // A frame showed whole.
    Shown,
}

impl Stage {
    // Moves `stage` from the wait `from` to `Unshown`. A device recovery
    // that came during the wait put the first screen behind the page.
    fn leave(stage: &RefCell<Self>, from: Self) {
        let mut stage = stage.borrow_mut();
        if *stage == from {
            *stage = Self::Unshown;
        }
    }
}

// Builds the first screen's recorded pipelines as the page starts. Keeps the
// first frame from showing until it drew whole. Draws again once the
// pipelines left out of a frame landed.
pub(crate) struct PipelineLanding {
    // The device the pipelines are for; a device recovery replaces it.
    target: RefCell<GpuTarget>,
    // The canvas's size at the start, in logical pixels.
    viewport: (u32, u32),
    stage: Rc<RefCell<Stage>>,
    // Whether this is a recording run whose first screen is still to be
    // left in `RECORDED`.
    recording: Cell<bool>,
    // Whether a frame of this device that left out no draw presented yet. On WebGL an earlier
    // one shows without the draws whose programs still link.
    drew_whole: Cell<bool>,
    // The WebGL programs of the app's own shaders that the first picture of a
    // recording run drew with.
    own_programs: RefCell<String>,
    // The `id` of the canvas whose context the page's snippet may make ahead
    // of the app (`first_screen_glsl`), or empty.
    canvas_id: String,
    // Whether this launch already persisted its first-screen pipelines to
    // browser IndexedDB for faster reloads.
    saved_first_screen: Cell<bool>,
    // Whether the one-shot post-first-screen persistence timer was scheduled.
    save_timer_armed: Cell<bool>,
    // Cached multi-viewport first-screen bytes last read from or written to IndexedDB.
    cached_first_screen: RefCell<Vec<u8>>,
    // Cached post-first-screen pipeline bytes last read from or written to IndexedDB.
    cached_visited: RefCell<Vec<u8>>,
    // Whether `cached_visited` was already queued for idle warm-up on this device.
    visited_warmed: Cell<bool>,
    // Pipeline recorder revision last checked for visited-screen persistence.
    saved_revision: Cell<u64>,
    // Whether pipelines left out of a frame landed since the last frame.
    landed: Rc<Cell<bool>>,
    // Whether the first visible frame has already triggered post-present hooks.
    first_visible_presented: Cell<bool>,
    preference: WebBackendPreference,
    // Whether a rejected core WebGPU pipeline already triggered fallback.
    fallback_triggered: Rc<Cell<bool>>,
}

pub(super) fn recording_requested() -> bool {
    js_sys::Reflect::get(&js_sys::global(), &RECORD_REQUEST.into())
        .is_ok_and(|requested| requested.is_truthy())
}

impl PipelineLanding {
    pub(super) fn new(
        target: GpuTarget,
        viewport: (u32, u32),
        preference: WebBackendPreference,
        canvas_id: String,
    ) -> Self {
        let recording = recording_requested();
        if recording {
            cranpose_render_wgpu::list_first_screen_stages();
            cranpose_render_wgpu::list_first_picture_programs();
        }
        Self {
            target: RefCell::new(target),
            viewport,
            stage: Rc::new(RefCell::new(Stage::Shown)),
            recording: Cell::new(recording),
            drew_whole: Cell::new(false),
            own_programs: RefCell::default(),
            canvas_id,
            saved_first_screen: Cell::new(false),
            save_timer_armed: Cell::new(false),
            cached_first_screen: RefCell::new(Vec::new()),
            cached_visited: RefCell::new(Vec::new()),
            visited_warmed: Cell::new(false),
            saved_revision: Cell::new(0),
            landed: Rc::default(),
            first_visible_presented: Cell::new(false),
            preference,
            fallback_triggered: Rc::default(),
        }
    }

    pub(crate) fn check_failed_pipelines(&self) -> bool {
        let (device, backend) = {
            let target = self.target.borrow();
            (
                Arc::clone(&target.target.device),
                target.target.adapter_backend,
            )
        };
        trigger_core_pipeline_fallback(&device, backend, self.preference, &self.fallback_triggered)
    }

    // Installs the first renderer, finishes the overlapped IndexedDB cache read,
    // and starts compiling the first screen's pipelines beside the page's start.
    pub(super) async fn start(
        &self,
        renderer: &mut WgpuRenderer,
        pending_cache: Option<super::gpu_cache::PendingGpuCache>,
    ) {
        self.install(renderer);
        let backend = self.target.borrow().target.adapter_backend;
        if backend == wgpu::Backend::Gl {
            self.start_gl(renderer, pending_cache).await;
            return;
        }
        if let Some(blobs) = self.load_cached_blobs(backend, pending_cache).await {
            self.apply_cached_blobs(renderer, blobs);
        }
        if !self
            .target
            .borrow()
            .target
            .device
            .compile_pipelines_in_background()
        {
            return;
        }
        *self.stage.borrow_mut() = Stage::Cold;
        renderer.begin_first_frame();
        let built = self.build_first_screen(renderer);
        super::first_screen_webgpu::asked_for_first_screen();
        if !built {
            return;
        }
        // Chrome sends WebGPU calls to its GPU process at a microtask
        // checkpoint: yielding once lets it compile them while the page
        // composes its first screen.
        let yielded = js_sys::Promise::resolve(&wasm_bindgen::JsValue::UNDEFINED);
        let _ = wasm_bindgen_futures::JsFuture::from(yielded).await;
    }

    async fn load_cached_blobs(
        &self,
        backend: wgpu::Backend,
        pending_cache: Option<super::gpu_cache::PendingGpuCache>,
    ) -> Option<super::gpu_cache::CachedBlobs> {
        if self.recording.get() {
            return None;
        }
        let pending = match pending_cache {
            Some(pending) if pending.backend() == backend => pending,
            _ => super::gpu_cache::begin_load(backend),
        };
        Some(pending.finish().await)
    }

    fn apply_cached_blobs(
        &self,
        renderer: &mut WgpuRenderer,
        blobs: super::gpu_cache::CachedBlobs,
    ) {
        if let Some(bytes) = blobs.kept_pixels.as_deref() {
            renderer.load_kept_pixels(bytes);
        }
        if let Some(bytes) = blobs.first_screen {
            *self.cached_first_screen.borrow_mut() = bytes;
        }
        if let Some(bytes) = blobs.visited {
            *self.cached_visited.borrow_mut() = bytes;
        }
    }

    async fn start_gl(
        &self,
        renderer: &mut WgpuRenderer,
        pending_cache: Option<super::gpu_cache::PendingGpuCache>,
    ) {
        super::first_screen_glsl::take().await;
        // Kick off embedded WebGL program links before waiting on IndexedDB so
        // Chrome's GPU process links while any cache read completes in parallel.
        let embedded = self.embedded_first_screen();
        if !embedded.is_empty() {
            renderer.build_first_screen_pipelines(&embedded, self.viewport);
        }
        super::first_screen_glsl::built();
        let Some(blobs) = self
            .load_cached_blobs(wgpu::Backend::Gl, pending_cache)
            .await
        else {
            return;
        };
        if let Some(bytes) = blobs.first_screen.as_deref()
            && !WgpuRenderer::first_screen_pipelines_covered(
                &embedded,
                bytes,
                wgpu::Backend::Gl,
                self.viewport,
            )
        {
            renderer.build_first_screen_pipelines(bytes, self.viewport);
        }
        self.apply_cached_blobs(renderer, blobs);
    }

    fn embedded_first_screen(&self) -> Cow<'_, [u8]> {
        if FIRST_SCREEN_PIPELINES.is_empty() {
            Cow::Owned(super::first_screen_glsl::recorded_pipelines())
        } else {
            Cow::Borrowed(FIRST_SCREEN_PIPELINES)
        }
    }

    fn build_first_screen(&self, renderer: &mut WgpuRenderer) -> bool {
        let cached_first = self.cached_first_screen.borrow();
        let embedded = self.embedded_first_screen();
        // The records of an earlier start stand for its first screen, and the
        // page compiled the embedded one already.
        if !cached_first.is_empty() && super::first_screen_webgpu::answers() {
            renderer.build_first_screen_pipelines(&embedded, self.viewport);
        }
        let records: Cow<'_, [u8]> = if cached_first.is_empty() {
            embedded
        } else if embedded.is_empty() {
            Cow::Borrowed(cached_first.as_slice())
        } else {
            // The start's own records stand last: they win where the embedded
            // ones are as near, and another build's end the reading.
            let mut combined = Vec::with_capacity(embedded.len() + cached_first.len());
            combined.extend_from_slice(&embedded);
            combined.extend_from_slice(&cached_first);
            Cow::Owned(combined)
        };
        if records.is_empty() {
            return false;
        }
        renderer.build_first_screen_pipelines(&records, self.viewport);
        true
    }

    // Installs a new GPU renderer on the target.
    pub(crate) fn install(&self, renderer: &mut WgpuRenderer) {
        let target = self.target.borrow();
        renderer.set_atlas_viewport_bounds(Some(target.atlas_viewport_bounds));
        renderer.init_gpu(target.target.clone());
        renderer.begin_first_picture();
    }

    // Hands the landing the device that replaced a lost one. The first
    // screen is behind it then.
    pub(crate) fn recovered(&self, target: GpuTarget) {
        *self.target.borrow_mut() = target;
        *self.stage.borrow_mut() = Stage::Shown;
        self.drew_whole.set(false);
        self.visited_warmed.set(false);
    }

    // Queues previously visited screens and one-shot background probes only
    // after the first visible frame presents.
    pub(crate) fn warm_visited_after_first_present(&self, renderer: &mut WgpuRenderer) {
        if !self.first_visible_presented.replace(true) {
            crate::gpu_memory_budget::refresh(renderer);
            super::first_screen_glsl::refresh_webgpu_probe();
        }
        if !self.drew_whole.get() && !renderer.awaits_pipelines() {
            self.drew_whole.set(true);
            renderer.showed_first_picture();
            super::first_screen_glsl::drawn();
            super::first_screen_webgpu::drawn();
            if self.recording.get() {
                *self.own_programs.borrow_mut() =
                    cranpose_render_wgpu::first_picture_programs(self.viewport, &self.canvas_id);
            }
        }
        if self.recording.get() || self.visited_warmed.replace(true) {
            return;
        }
        let visited = self.cached_visited.borrow();
        if visited.is_empty() {
            return;
        }
        if self.target.borrow().target.adapter_backend == wgpu::Backend::BrowserWebGpu {
            renderer.compile_pipelines_in_background();
        }
        renderer.warm_visited_pipelines(&visited);
    }

    // Whether a frame may draw: not while the first frame waits for the
    // pipelines compiled so far, nor while a frame that showed none of
    // itself waits for the pipelines left out of it.
    pub(crate) fn may_draw(&self) -> bool {
        !self.fallback_triggered.get()
            && !matches!(*self.stage.borrow(), Stage::Delivering | Stage::Waiting)
    }

    // Whether the first frame, about to draw while pipelines compile, waits.
    // It waits until the page holds the pipelines compiled so far, then
    // draws through `draw_now`.
    pub(crate) fn yields_first_frame(&self, draw_now: &Rc<dyn Fn()>) -> bool {
        if self.check_failed_pipelines() {
            return true;
        }
        let mut stage = self.stage.borrow_mut();
        if *stage != Stage::Cold {
            return false;
        }
        let (device, backend) = {
            let target = self.target.borrow();
            (
                Arc::clone(&target.target.device),
                target.target.adapter_backend,
            )
        };
        let Some(delivered) = device.deliver_background_pipelines() else {
            *stage = Stage::Unshown;
            return false;
        };
        *stage = Stage::Delivering;
        let waiting = Rc::clone(&self.stage);
        let draw_now = Rc::clone(draw_now);
        let preference = self.preference;
        let fallback_triggered = Rc::clone(&self.fallback_triggered);
        super::task::spawn(async move {
            delivered.await;
            if trigger_core_pipeline_fallback(&device, backend, preference, &fallback_triggered) {
                return;
            }
            Stage::leave(&waiting, Stage::Delivering);
            draw_now();
        });
        true
    }

    // Prepares the frame about to draw with `renderer`. A frame drawn before
    // one showed whole builds the pipelines a later frame needs after its
    // own. The frames after it build the specialized pipelines that their
    // draws stood in for.
    pub(crate) fn begin_frame(&self, renderer: &mut WgpuRenderer) {
        self.leave_recorded(renderer);
        match *self.stage.borrow() {
            Stage::Cold | Stage::Unshown => renderer.begin_first_frame(),
            Stage::Shown => renderer.compile_pipelines_in_background(),
            Stage::Delivering | Stage::Waiting => {}
        }
        if self.landed.take() {
            renderer.background_pipelines_landed();
        }
    }

    // Persists the first screen's pipelines once it settles: into JS globals
    // during a recording run, or into browser IndexedDB for faster reloads.
    fn leave_recorded(&self, renderer: &mut WgpuRenderer) {
        if !self.recording.get() && self.saved_first_screen.get() {
            self.persist_visited(renderer);
            return;
        }
        let Some(records) = renderer.first_screen_pipelines() else {
            return;
        };
        if !self.recording.get() {
            self.saved_first_screen.set(true);
            let backend = self.target.borrow().target.adapter_backend;
            let embedded = self.embedded_first_screen();
            let covered_by_embedded = self.cached_first_screen.borrow().is_empty()
                && !embedded.is_empty()
                && WgpuRenderer::first_screen_pipelines_covered(
                    &embedded,
                    &records,
                    backend,
                    self.viewport,
                );
            if !covered_by_embedded {
                let merged = WgpuRenderer::merge_first_screen_pipelines(
                    &self.cached_first_screen.borrow(),
                    &records,
                );
                let changed = !merged.is_empty() && merged != *self.cached_first_screen.borrow();
                if changed {
                    super::gpu_cache::save_first_screen(backend, &merged);
                    *self.cached_first_screen.borrow_mut() = merged;
                }
            }
            self.persist_visited(renderer);
            return;
        }
        self.recording.set(false);
        let global = js_sys::global();
        // Left before the pipelines, which the recording run waits for.
        let stages = self.recorded_stages(renderer, &records);
        let _ = js_sys::Reflect::set(&global, &RECORDED_STAGES.into(), &stages.into());
        let records = js_sys::Uint8Array::from(records.as_slice());
        if js_sys::Reflect::set(&global, &RECORDED.into(), &records).is_err() {
            log::warn!(
                "[pipeline-records] the first screen's pipelines could not be left in {RECORDED}"
            );
        }
    }

    // The WebGL stages of a recording run whose first screen drew with the
    // pipelines in `records`. The run built more than those, as the rest of a
    // blur's family for a later screen: a page that linked them ahead of its
    // first frame would keep that frame waiting. So a new renderer builds from
    // `records` as a start does, and only its stages take the canvas's size.
    fn recorded_stages(&self, renderer: &mut WgpuRenderer, records: &[u8]) -> String {
        let mut stages = cranpose_render_wgpu::first_screen_stages(None, &self.canvas_id);
        if !stages.is_empty() {
            cranpose_render_wgpu::list_first_screen_stages();
            self.install(renderer);
            renderer.build_first_screen_pipelines(records, self.viewport);
            stages +=
                &cranpose_render_wgpu::first_screen_stages(Some(self.viewport), &self.canvas_id);
            stages += &self.own_programs.borrow();
        }
        stages
    }

    fn persist_visited(&self, renderer: &WgpuRenderer) {
        let revision = renderer.pipeline_record_revision();
        if revision == self.saved_revision.get() {
            return;
        }
        let existing = self.cached_visited.borrow();
        let merged = renderer.visited_pipelines(&existing);
        let changed = merged
            .as_deref()
            .is_some_and(|bytes| bytes != existing.as_slice());
        drop(existing);
        self.saved_revision.set(revision);
        if changed && let Some(merged) = merged {
            let backend = self.target.borrow().target.adapter_backend;
            super::gpu_cache::save_visited(backend, &merged);
            *self.cached_visited.borrow_mut() = merged;
        }
    }

    // Persists any newly settled first-screen pipeline records and offscreen
    // shader pixel outputs into browser IndexedDB so reloads start warm.
    pub(crate) fn persist_caches(&self, renderer: &mut WgpuRenderer) {
        self.leave_recorded(renderer);
        if self.recording.get() {
            return;
        }
        if let Some(snapshot) = renderer.take_kept_pixels_snapshot() {
            let backend = self.target.borrow().target.adapter_backend;
            super::gpu_cache::save_kept_pixels(backend, &snapshot);
        }
    }

    // Arms a delayed persistence pass, and another one until the first screen
    // has ended, so a still page with no further user input still saves its
    // records to IndexedDB.
    pub(crate) fn schedule_quiet_cache_save(
        self: &Rc<Self>,
        app: &std::rc::Weak<RefCell<cranpose_app_shell::AppShell<super::renderer::WebRenderer>>>,
    ) {
        if self.recording.get()
            || self.saved_first_screen.get()
            || self.save_timer_armed.replace(true)
        {
            return;
        }
        let Some(window) = super::frame_host::window() else {
            return;
        };
        let landing = Rc::clone(self);
        let app = std::rc::Weak::clone(app);
        let callback = wasm_bindgen::closure::Closure::once_into_js(move || {
            landing.save_timer_armed.set(false);
            if let Some(live) = app.upgrade()
                && let Ok(mut app_mut) = live.try_borrow_mut()
                && let Some(renderer) = app_mut.renderer().as_wgpu()
            {
                landing.persist_caches(renderer);
                // The first screen lasts longer where it drew placeholders.
                landing.schedule_quiet_cache_save(&app);
            }
        });
        let _ = window.set_timeout_with_callback_and_timeout_and_arguments_0(
            wasm_bindgen::JsCast::unchecked_ref(&callback),
            2_500,
        );
    }

    // Ends the frame just drawn, before its image presents. Returns whether
    // the frame shows none of itself: a frame that left out draws before a
    // frame showed whole. Once the left-out pipelines landed, the page draws
    // again: at once through `draw_now` after a frame that showed none of
    // itself, else through `redraw`. A recording run asks `redraw` for
    // frames until it left its first screen: a screen that holds still would
    // draw no frame after the first screen ended.
    pub(crate) fn end_frame(&self, redraw: &Rc<dyn Fn()>, draw_now: &Rc<dyn Fn()>) -> bool {
        if self.recording.get() {
            // Asked after this frame: the browser drops a frame asked during one.
            let redraw = Rc::clone(redraw);
            super::task::spawn(async move { redraw() });
        }
        if self.check_failed_pipelines() {
            return true;
        }
        let (device, backend) = {
            let target = self.target.borrow();
            (
                Arc::clone(&target.target.device),
                target.target.adapter_backend,
            )
        };
        let compiling = device.take_background_pipelines();
        let mut stage = self.stage.borrow_mut();
        let unshown = matches!(*stage, Stage::Cold | Stage::Unshown);
        let hides = unshown && compiling.is_some();
        if unshown {
            *stage = if hides { Stage::Waiting } else { Stage::Shown };
        }
        if let Some(compiling) = compiling {
            let landed = Rc::clone(&self.landed);
            let waiting = Rc::clone(&self.stage);
            let again = Rc::clone(if hides { draw_now } else { redraw });
            let preference = self.preference;
            let fallback_triggered = Rc::clone(&self.fallback_triggered);
            super::task::spawn(async move {
                compiling.await;
                if trigger_core_pipeline_fallback(&device, backend, preference, &fallback_triggered)
                {
                    return;
                }
                landed.set(true);
                Stage::leave(&waiting, Stage::Waiting);
                again();
            });
        }
        hides
    }
}

fn trigger_core_pipeline_fallback(
    device: &wgpu::Device,
    backend: wgpu::Backend,
    preference: WebBackendPreference,
    triggered: &Cell<bool>,
) -> bool {
    if triggered.get() {
        return true;
    }
    if backend != wgpu::Backend::BrowserWebGpu || preference != WebBackendPreference::Auto {
        return false;
    }
    let failed = device.take_failed_background_pipelines();
    let Some(label) = failed.iter().find(|label| is_core_webgpu_pipeline(label)) else {
        return false;
    };
    triggered.set(true);
    leave_webgpu(label);
    true
}

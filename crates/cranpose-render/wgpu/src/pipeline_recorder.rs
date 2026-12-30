//! The pipelines a renderer draws with, recorded for the next launches of
//! the app: the pipeline cache file keeps them, and a later launch builds
//! them ahead of the draws that need them. A web page's records ship with
//! the page instead (see [`crate::WgpuRenderer::first_screen_pipelines`]).

#[cfg(not(target_arch = "wasm32"))]
use std::sync::atomic::AtomicBool;
use std::sync::{
    Arc, Mutex, MutexGuard, PoisonError,
    atomic::{AtomicU64, Ordering},
};

use web_time::{Duration, Instant};

use crate::pipeline_records::{Recorded, RecordedPipelines, ShaderPipelineRecord};

/// How long after a renderer's first frame its draws are its first screen's.
pub(crate) const FIRST_SCREEN_SPAN: Duration = Duration::from_secs(2);

/// A renderer's record of the pipelines it draws with, shared by the parts
/// that build pipelines and the watcher that writes the cache file.
#[derive(Clone, Default)]
pub(crate) struct PipelineRecorder {
    state: Arc<RecorderState>,
}

#[derive(Default)]
struct RecorderState {
    drawn: Mutex<Drawn>,
    #[cfg(not(target_arch = "wasm32"))]
    warmed_shaders: Mutex<Vec<ShaderPipelineRecord>>,
    #[cfg(not(target_arch = "wasm32"))]
    has_warmed_shaders: AtomicBool,
    first_screen: Mutex<FirstScreen>,
    #[cfg(not(target_arch = "wasm32"))]
    frame_drawn: AtomicBool,
    #[cfg(not(target_arch = "wasm32"))]
    has_previous: AtomicBool,
    // How many times the records changed.
    revision: AtomicU64,
}

/// When the first screen started: with the first frame, moved later by every
/// pipeline a draw then waited to build and by every frame that drew a
/// placeholder, so a slow compile does not end it.
#[derive(Default)]
struct FirstScreen {
    started: Option<Instant>,
    /// The size of the target the first frame drew to, in logical pixels: a
    /// phone and a desktop window with as many device pixels lay out
    /// otherwise.
    viewport: (u32, u32),
    /// Whether each pipeline that it draws with for the first time starts its
    /// span again: a run that records it for other launches may draw it slowly.
    until_settled: bool,
    /// Whether the last frame drew a placeholder.
    drew_placeholder: bool,
    over: bool,
}

impl FirstScreen {
    /// Whether the first screen ended; once ended it stays so. In a run that
    /// records it for other launches it outlasts a placeholder, however long the
    /// next frame takes.
    fn over(&mut self) -> bool {
        let waits = self.until_settled && self.drew_placeholder;
        self.over |= !waits
            && self.started.is_some_and(|started| {
                now().saturating_duration_since(started) > FIRST_SCREEN_SPAN
            });
        self.over
    }

    /// Starts its span again, unless it ended.
    fn hold(&mut self) {
        if !self.over() {
            self.started = Some(now());
        }
    }
}

// The time of an installed `FirstScreenClock`.
#[cfg(feature = "test-support")]
static TEST_TIME: Mutex<Option<Instant>> = Mutex::new(None);

#[cfg(feature = "test-support")]
fn test_time() -> MutexGuard<'static, Option<Instant>> {
    TEST_TIME.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(feature = "test-support")]
fn now() -> Instant {
    test_time().unwrap_or_else(Instant::now)
}

#[cfg(not(feature = "test-support"))]
fn now() -> Instant {
    Instant::now()
}

/// A test clock for the first screen's recording window: the two seconds
/// after a renderer's first frame, whose draws the renderer records as its
/// first screen's. It stands still until a test advances it, so the speed of
/// the machine does not end a first screen.
#[cfg(feature = "test-support")]
pub struct FirstScreenClock {
    _private: (),
}

#[cfg(feature = "test-support")]
impl FirstScreenClock {
    /// Stops the first-screen clock at the present until dropped.
    pub fn install() -> Self {
        *test_time() = Some(Instant::now());
        Self { _private: () }
    }

    /// Advances the first-screen recording clock by `delta`.
    pub fn advance(&self, delta: Duration) {
        if let Some(time) = &mut *test_time() {
            *time += delta;
        }
    }
}

#[cfg(feature = "test-support")]
impl Drop for FirstScreenClock {
    fn drop(&mut self) {
        *test_time() = None;
    }
}

/// The pipelines a renderer drew with, each list in the order first drawn,
/// and whether its first screen drew with each.
pub(crate) type Drawn = RecordedPipelines<&'static str>;

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a target's side is a positive whole number of pixels"
)]
fn logical_pixels(device: u32, scale: f32) -> u32 {
    (device as f32 / scale).round().max(1.0) as u32
}

impl PipelineRecorder {
    pub(crate) fn during_demand<T>(&self, build: impl FnOnce() -> T) -> T {
        let started = now();
        let value = build();
        self.extend_first_screen(now().saturating_duration_since(started));
        value
    }

    /// Starts the first screen with the renderer's first frame, which draws
    /// to a target of `width` and `height` pixels, `scale` of them to a
    /// logical one.
    pub(crate) fn begin_frame(&self, (width, height): (u32, u32), scale: f32) {
        let mut first_screen = self.first_screen();
        if first_screen.started.is_none() {
            first_screen.viewport = (logical_pixels(width, scale), logical_pixels(height, scale));
            first_screen.started = Some(now());
        } else if first_screen.drew_placeholder {
            first_screen.hold();
            first_screen.drew_placeholder = false;
        }
    }

    /// Keeps the first screen open past a frame that drew a placeholder: the
    /// pipelines it waits for draw the first screen once they land.
    pub(crate) fn hold_first_screen(&self) {
        let mut first_screen = self.first_screen();
        first_screen.hold();
        first_screen.drew_placeholder = true;
    }

    /// Keeps the first screen open until no pipeline joined it for its span.
    pub(crate) fn settle_first_screen(&self) {
        self.first_screen().until_settled = true;
    }

    /// Whether a draw now is the first screen's.
    pub(crate) fn in_first_screen(&self) -> bool {
        !self.first_screen().over()
    }

    /// The pipelines the first screen drew with on `backend`, encoded for a
    /// later launch to build before its first frame; `None` while the first
    /// screen lasts.
    pub(crate) fn first_screen_records(&self, backend: wgpu::Backend) -> Option<Vec<u8>> {
        if self.in_first_screen() {
            return None;
        }
        let viewport = self.first_screen().viewport;
        crate::pipeline_records::encode_first_screen(&self.drawn(), backend, viewport)
    }

    // Encodes pipelines seen after the first screen on `backend`, merged onto `existing`.
    pub(crate) fn visited_records(
        &self,
        backend: wgpu::Backend,
        existing: &[u8],
    ) -> Option<Vec<u8>> {
        if self.in_first_screen() {
            return None;
        }
        crate::pipeline_records::merge_visited(existing, &self.drawn(), backend)
    }

    /// Moves the first screen's end later by `waited`, the time a draw spent
    /// building a pipeline.
    fn extend_first_screen(&self, waited: Duration) {
        let mut first_screen = self.first_screen();
        if !first_screen.over
            && let Some(started) = &mut first_screen.started
        {
            *started += waited;
        }
    }

    fn first_screen(&self) -> MutexGuard<'_, FirstScreen> {
        self.state
            .first_screen
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    // Counts a pipeline that a draw noted for the first time.
    fn drew_another(&self, first_screen: bool) {
        if first_screen {
            let mut screen = self.first_screen();
            if screen.until_settled {
                screen.hold();
            }
        }
        self.changed();
    }

    /// Notes a shape pipeline drawn with, by its key's bits.
    pub(crate) fn note_shape(&self, key: u64, first_screen: bool) {
        if note(&mut self.drawn().shapes, key, first_screen) {
            self.drew_another(first_screen);
        }
    }

    /// Notes a runtime shader pipeline drawn with.
    pub(crate) fn note_shader(&self, record: ShaderPipelineRecord, first_screen: bool) {
        if note(&mut self.drawn().shaders, record, first_screen) {
            self.drew_another(first_screen);
        }
    }

    // Notes a runtime shader pipeline whose background warm-up finished
    // compiling into the driver cache, so future launches trust it as a cache
    // hit even before a frame draws with it.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn note_warmed_shader(
        &self,
        source: u64,
        overrides: u64,
        constants: &[(&'static str, f64)],
    ) {
        let record = shader_record(source, overrides, constants);
        let mut warmed = self.warmed_shaders();
        if warmed.contains(&record) {
            return;
        }
        warmed.push(record);
        self.state.has_warmed_shaders.store(true, Ordering::Release);
        drop(warmed);
        self.changed();
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn warmed_shaders(&self) -> MutexGuard<'_, Vec<ShaderPipelineRecord>> {
        self.state
            .warmed_shaders
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn has_warmed_shaders(&self) -> bool {
        self.state.has_warmed_shaders.load(Ordering::Acquire)
    }

    /// Notes a fixed pipeline drawn with, by its label.
    pub(crate) fn note_fixed(&self, label: &'static str, first_screen: bool) {
        if note(&mut self.drawn().fixed, label, first_screen) {
            self.drew_another(first_screen);
        }
    }

    /// Notes a frame submitted: a launch closed before it keeps the last
    /// launch's records.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn note_previous_records(&self, has_previous: bool) {
        self.state
            .has_previous
            .store(has_previous, Ordering::Release);
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn note_frame_drawn(&self) {
        if self.state.frame_drawn.swap(true, Ordering::AcqRel) {
            return;
        }
        let has_records =
            self.state.has_previous.load(Ordering::Acquire) || self.has_warmed_shaders() || {
                let drawn = self.drawn();
                !drawn.shapes.is_empty() || !drawn.shaders.is_empty() || !drawn.fixed.is_empty()
            };
        if has_records {
            self.changed();
        }
    }

    // Keeps what the heavy draws of the app's shaders told.
    pub(crate) fn note_draw_costs(&self, known: Vec<u8>) {
        self.drawn().draw_costs = known;
        self.changed();
    }

    // How many times the records changed.
    pub(crate) fn revision(&self) -> u64 {
        self.state.revision.load(Ordering::Acquire)
    }

    // Counts a change of the records and wakes the native cache watcher.
    fn changed(&self) {
        self.state.revision.fetch_add(1, Ordering::AcqRel);
        #[cfg(not(target_arch = "wasm32"))]
        crate::pipeline_disk_cache::note_change();
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn frame_drawn(&self) -> bool {
        self.state.frame_drawn.load(Ordering::Acquire)
    }

    pub(crate) fn drawn(&self) -> MutexGuard<'_, Drawn> {
        self.state
            .drawn
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

/// Notes `entry`, drawn by the first screen or not; true when that changed
/// the records.
fn note<T: PartialEq>(records: &mut Vec<Recorded<T>>, entry: T, first_screen: bool) -> bool {
    match records.iter_mut().find(|record| record.entry == entry) {
        Some(record) if first_screen && !record.first_screen => record.first_screen = true,
        Some(_) => return false,
        None => records.push(Recorded {
            entry,
            age: 0,
            first_screen,
        }),
    }
    true
}

pub(crate) fn shader_record(
    source: u64,
    overrides: u64,
    constants: &[(&'static str, f64)],
) -> ShaderPipelineRecord {
    ShaderPipelineRecord {
        source,
        overrides,
        constants: if overrides == 0 {
            Vec::new()
        } else {
            constants
                .iter()
                .map(|&(name, value)| (name.to_owned(), value))
                .collect()
        },
    }
}

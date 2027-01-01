//! The draws of an app's shaders that take the GPU too long for one submit.
//!
//! `DrawCosts` holds which draws split and the clocks here tell it how long
//! they took. A page whose app makes no shader has no `DrawCosts`.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use cranpose_shader_passes::{DrawBands, DrawCosts, TimedDraw};
use web_time::{Duration, Instant};

use crate::{pipeline_recorder::PipelineRecorder, render::TargetRect};

struct NotedShader {
    source: u64,
    // The fewest pixels whose draw was found too long for one submit. A draw
    // of as many pixels stays on that way: what the GPU's pace turns out to
    // be moves no kept picture.
    fewest_pixels: u64,
    // When a frame last asked for a whole draw.
    asked: Option<Instant>,
}

pub(crate) struct HeavyDraws {
    // `None` until the app draws with a shader of its own.
    costs: Option<Arc<dyn DrawCosts>>,
    // The shaders whose cost is known.
    noted: Vec<NotedShader>,
    // Holds what this launch and the ones before it learned.
    recorder: PipelineRecorder,
}

impl HeavyDraws {
    pub(crate) fn new(recorder: PipelineRecorder) -> Self {
        Self {
            costs: None,
            noted: Vec::new(),
            recorder,
        }
    }

    // Whether a draw could split.
    #[inline]
    pub(crate) fn may_split(&self) -> bool {
        self.costs.is_some()
    }

    pub(crate) fn is_noted(&self, source: u64) -> bool {
        self.noted.iter().any(|noted| noted.source == source)
    }

    // Notes a shader that costs `operations` a pixel, or `None` for one of the
    // framework's, which are known to be fast on the devices it ships for.
    pub(crate) fn note_shader(&mut self, source: u64, operations: Option<u64>) {
        self.noted.push(NotedShader {
            source,
            fewest_pixels: u64::MAX,
            asked: None,
        });
        let Some(operations) = operations else {
            return;
        };
        if self.costs.is_none() {
            self.costs = draw_costs();
            let earlier = self.recorder.drawn().draw_costs.clone();
            self.resume(earlier);
        }
        if let Some(costs) = &self.costs {
            costs.note_shader(source, operations);
        }
    }

    // Takes up what earlier launches learned.
    pub(crate) fn resume(&self, earlier: Vec<u8>) {
        let known = match &self.costs {
            Some(costs) => costs.resume(&earlier),
            None => earlier,
        };
        self.recorder.drawn().draw_costs = known;
    }

    // Whether one submit is too short for a draw of `source` with `size`
    // pixels.
    pub(crate) fn is_heavy(&mut self, source: u64, size: (u32, u32)) -> bool {
        let mut shaders = self.noted.iter_mut();
        let (Some(costs), Some(noted)) =
            (&self.costs, shaders.find(|noted| noted.source == source))
        else {
            return false;
        };
        let pixels = u64::from(size.0) * u64::from(size.1);
        if pixels < noted.fewest_pixels && costs.submits(source, size) > 1 {
            noted.fewest_pixels = pixels;
        }
        pixels >= noted.fewest_pixels
    }

    // For how long a whole draw of `source` over `size` pixels keeps the GPU, if
    // the frame has room for it beside draws that take `before`.
    pub(crate) fn whole_draw(
        &mut self,
        source: u64,
        size: (u32, u32),
        before: Duration,
    ) -> Option<Duration> {
        let mut shaders = self.noted.iter_mut();
        let noted = shaders.find(|noted| noted.source == source)?;
        let now = Instant::now();
        let since = now - noted.asked.replace(now).unwrap_or(now);
        self.costs.as_ref()?.whole_draw(source, size, since, before)
    }

    // The bands in which `source` paints a picture of `size` pixels.
    pub(crate) fn bands(&self, source: u64, size: (u32, u32)) -> Option<Box<dyn DrawBands>> {
        let costs = self.costs.as_ref()?;
        Some(Arc::clone(costs).bands(source, size))
    }

    // Keeps what a whole painting told.
    pub(crate) fn painted(&self, bands: &mut dyn DrawBands) {
        if let Some(known) = bands.end() {
            self.recorder.note_draw_costs(known);
        }
    }

    // How the draw of `source` over `area` splits, or `None` where one submit
    // runs it whole.
    #[inline]
    pub(crate) fn split(&self, source: u64, area: TargetRect) -> Option<DrawSplit> {
        let costs = self.costs.as_ref()?;
        let size = (area.2, area.3);
        let parts = costs.submits(source, size);
        (parts > 1).then(|| DrawSplit {
            area,
            parts,
            clock: Arc::new(DrawClock {
                costs: Arc::clone(costs),
                recorder: self.recorder.clone(),
                source,
                size,
                parts: parts as usize,
                times: Mutex::default(),
            }),
        })
    }
}

#[cfg(all(target_arch = "wasm32", feature = "gl-templates"))]
fn draw_costs() -> Option<Arc<dyn DrawCosts>> {
    cranpose_shader_passes::app_draw_costs()
}

#[cfg(not(all(target_arch = "wasm32", feature = "gl-templates")))]
fn draw_costs() -> Option<Arc<dyn DrawCosts>> {
    Some(Arc::new(
        cranpose_shader_passes::EstimatedDrawCosts::default(),
    ))
}

// A draw in parts: rows of its area from the top down, each in a submit of
// its own.
pub(crate) struct DrawSplit {
    area: TargetRect,
    pub(crate) parts: u32,
    pub(crate) clock: Arc<DrawClock>,
}

impl DrawSplit {
    // The rows that `part` draws.
    pub(crate) fn rows(&self, part: u32) -> TargetRect {
        let ((x, y, width, height), parts) = (self.area, self.parts);
        let edge = |part: u32| height / parts * part + height % parts * part / parts;
        let top = edge(part);
        (x, y + top, width, edge(part + 1) - top)
    }
}

// Times the parts of one draw, from their submits to the polls that find
// them done.
pub(crate) struct DrawClock {
    costs: Arc<dyn DrawCosts>,
    recorder: PipelineRecorder,
    source: u64,
    size: (u32, u32),
    parts: usize,
    times: Mutex<DrawTimes>,
}

#[derive(Default)]
struct DrawTimes {
    submitted: Option<Instant>,
    done: Vec<Duration>,
}

impl DrawTimes {
    // Notes that a part is done. Returns the times of all `parts` after the
    // last one.
    fn part_done(&mut self, parts: usize) -> Option<Vec<Duration>> {
        self.done.push(self.submitted?.elapsed());
        (self.done.len() == parts).then(|| std::mem::take(&mut self.done))
    }
}

impl DrawClock {
    pub(crate) fn submitted(self: &Arc<Self>, queue: &wgpu::Queue) {
        self.times().submitted.get_or_insert_with(Instant::now);
        let clock = Arc::clone(self);
        queue.on_submitted_work_done(move || clock.part_done());
    }

    fn part_done(&self) {
        let Some(done) = self.times().part_done(self.parts) else {
            return;
        };
        let known = self.costs.learn(TimedDraw {
            source: self.source,
            size: self.size,
            done: &done,
        });
        if let Some(known) = known {
            self.recorder.note_draw_costs(known);
        }
    }

    fn times(&self) -> MutexGuard<'_, DrawTimes> {
        self.times.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
#[path = "tests/draw_cost_tests.rs"]
mod tests;

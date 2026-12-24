//! What the draws of an app's shaders cost the GPU, and how a draw that takes
//! too long splits.
//!
//! A GPU shows no frame while one submit keeps it busy, and drivers drop the
//! device over a submit that runs for seconds. A shader's cost comes from the
//! estimate of its module, and from the time of its draws once one was split.

use std::sync::{
    Arc, Mutex, MutexGuard, PoisonError,
    atomic::{AtomicU64, Ordering},
};

use cranpose_ui_graphics::FxHashMap;
use web_time::{Duration, Instant};

use crate::{pipeline_recorder::PipelineRecorder, render::TargetRect};

// The operations that one submit runs while no draw of the device was timed.
const SUBMIT_OPERATIONS: u64 = 1 << 32;
// For how long one submit keeps a GPU whose pace is known.
const SUBMIT_MS: u64 = 100;
const UNTIMED: Pace = Pace(SUBMIT_OPERATIONS / SUBMIT_MS);
// How many times slower or faster than `UNTIMED` a shader without a pace of
// its own runs at most by what others told. A shader taken for slower than it
// is costs one draw some passes. One taken for faster may cost the device.
const OTHERS_SLOW: u64 = 64;
const OTHERS_FAST: u64 = 4;
// Polls closer than this saw one state of the GPU.
const ONE_POLL: Duration = Duration::from_millis(1);
// The shortest time that tells a pace.
const TELLING: Duration = Duration::from_millis(8);

// How many estimated operations a GPU runs in a millisecond.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Pace(pub(crate) u64);

impl Pace {
    fn over(operations: u64, time: Duration) -> Self {
        let pace = u128::from(operations) * 1_000_000 / time.as_nanos().max(1);
        Self(u64::try_from(pace).unwrap_or(u64::MAX).max(1))
    }
}

#[derive(Clone)]
pub(crate) struct DrawCosts(Arc<Costs>);

struct Costs {
    // The weight of the heaviest shader. A draw of so few pixels that this
    // one would stay whole needs no look at the shaders.
    heaviest: AtomicU64,
    shaders: Mutex<FxHashMap<u64, ShaderCost>>,
    // Holds the pace of the slowest shader, or that of an earlier launch.
    recorder: PipelineRecorder,
}

struct ShaderCost {
    operations: u64,
    // The pace of the shader's last timed draw.
    timed: Option<Pace>,
    // The pace that its draws proved at least.
    at_least: Option<Pace>,
    logged: bool,
}

impl ShaderCost {
    fn pace(&self, device: Option<Pace>) -> Pace {
        let others = || {
            let (Pace(pace), Pace(untimed)) = (device?, UNTIMED);
            Some(Pace(
                pace.clamp(untimed / OTHERS_SLOW, untimed * OTHERS_FAST),
            ))
        };
        let own = self.timed.or(self.at_least);
        own.or_else(others).unwrap_or(UNTIMED)
    }

    // The operations for a pixel by which `SUBMIT_OPERATIONS` take
    // `SUBMIT_MS` at the shader's pace.
    fn weight(&self, device: Option<Pace>) -> u64 {
        let (Pace(pace), Pace(untimed)) = (self.pace(device), UNTIMED);
        let weight = u128::from(self.operations) * u128::from(untimed) / u128::from(pace);
        u64::try_from(weight).unwrap_or(u64::MAX)
    }
}

impl DrawCosts {
    pub(crate) fn new(recorder: PipelineRecorder) -> Self {
        Self(Arc::new(Costs {
            heaviest: AtomicU64::new(0),
            shaders: Mutex::default(),
            recorder,
        }))
    }

    pub(crate) fn note_shader(&self, source: u64, operations: u64) {
        let mut shaders = self.shaders();
        shaders.entry(source).or_insert(ShaderCost {
            operations,
            timed: None,
            at_least: None,
            logged: false,
        });
        self.weigh(&shaders);
        drop(shaders);
    }

    // How the draw of `source` over `area` splits, or `None` where one submit
    // runs it whole.
    #[inline]
    pub(crate) fn split(&self, source: u64, area: TargetRect) -> Option<DrawSplit> {
        let pixels = u64::from(area.2) * u64::from(area.3);
        let most = self.0.heaviest.load(Ordering::Relaxed);
        if most.saturating_mul(pixels) <= SUBMIT_OPERATIONS {
            return None;
        }
        self.split_heavy(source, area, pixels)
    }

    #[cold]
    #[inline(never)]
    fn split_heavy(&self, source: u64, area: TargetRect, pixels: u64) -> Option<DrawSplit> {
        let device = self.0.recorder.pace();
        let (weight, operations) = self
            .shaders()
            .get(&source)
            .map(|cost| (cost.weight(device), cost.operations))?;
        let whole = weight.saturating_mul(pixels);
        let parts = whole.div_ceil(SUBMIT_OPERATIONS).min(u64::from(area.3));
        let parts = u32::try_from(parts).ok().filter(|&parts| parts > 1)?;
        Some(DrawSplit {
            area,
            parts,
            clock: Arc::new(DrawClock {
                costs: self.clone(),
                source,
                operations: operations.saturating_mul(pixels) / u64::from(parts),
                parts: parts as usize,
                times: Mutex::default(),
            }),
        })
    }

    fn shaders(&self) -> MutexGuard<'_, FxHashMap<u64, ShaderCost>> {
        let shaders = &self.0.shaders;
        shaders.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn weigh(&self, shaders: &FxHashMap<u64, ShaderCost>) {
        let device = self.0.recorder.pace();
        let weights = shaders.values().map(|cost| cost.weight(device));
        let most = weights.max().unwrap_or(0);
        self.0.heaviest.store(most, Ordering::Relaxed);
    }

    fn learn(&self, clock: &DrawClock, times: &DrawTimes) {
        let mut shaders = self.shaders();
        let Some(cost) = shaders.get_mut(&clock.source) else {
            return;
        };
        if !std::mem::replace(&mut cost.logged, true) {
            log::info!(
                "[heavy draw] shader {:x}, about {} operations a pixel: {} submits took {:.0} ms",
                clock.source,
                cost.operations,
                clock.parts,
                times.whole().as_secs_f64() * 1000.0,
            );
        }
        if let Some(pace) = times.pace(clock.operations) {
            cost.timed = Some(pace);
            if let Some(slowest) = shaders.values().filter_map(|cost| cost.timed).min() {
                self.0.recorder.note_pace(slowest);
            }
        } else {
            // A poll may come long after the draw ended, so this time proves
            // a shader fast and never slow.
            let least = Pace::over(clock.operations * clock.parts as u64, times.whole());
            if least <= cost.pace(self.0.recorder.pace()) {
                return;
            }
            cost.timed = None;
            cost.at_least = Some(least);
        }
        self.weigh(&shaders);
    }
}

// A draw in parts: rows of its area from the top down, each in a submit of
// its own.
pub(crate) struct DrawSplit {
    area: TargetRect,
    pub(crate) parts: u32,
    pub(crate) clock: Arc<DrawClock>,
}

impl DrawSplit {
    pub(crate) fn rows(&self) -> impl Iterator<Item = TargetRect> + use<> {
        let ((x, y, width, height), parts) = (self.area, self.parts);
        let edge = move |part: u32| height / parts * part + height % parts * part / parts;
        (0..parts).map(move |part| {
            let top = edge(part);
            (x, y + top, width, edge(part + 1) - top)
        })
    }
}

// Times the parts of one draw, from their submits to the polls that find
// them done.
pub(crate) struct DrawClock {
    costs: DrawCosts,
    source: u64,
    // The estimated operations of one part.
    operations: u64,
    parts: usize,
    times: Mutex<DrawTimes>,
}

impl DrawClock {
    pub(crate) fn submitted(self: &Arc<Self>, queue: &wgpu::Queue) {
        self.times().submitted.get_or_insert_with(Instant::now);
        let clock = Arc::clone(self);
        queue.on_submitted_work_done(move || clock.part_done(Instant::now()));
    }

    fn part_done(&self, now: Instant) {
        let mut times = self.times();
        times.done.push(now);
        if times.done.len() == self.parts {
            self.costs.learn(self, &times);
        }
    }

    fn times(&self) -> MutexGuard<'_, DrawTimes> {
        self.times.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[derive(Default)]
struct DrawTimes {
    submitted: Option<Instant>,
    done: Vec<Instant>,
}

impl DrawTimes {
    fn whole(&self) -> Duration {
        let ends = self.submitted.zip(self.done.last());
        ends.map_or(Duration::ZERO, |(start, &end)| end.duration_since(start))
    }

    // The pace of parts with `operations` each. A poll that found the draw
    // still at work proves the GPU busy since the first poll, whenever it
    // came. The last poll proves no such thing.
    fn pace(&self, operations: u64) -> Option<Pace> {
        let (&first, &last) = (self.done.first()?, self.done.last()?);
        let at_first = self.done.partition_point(|&at| at < first + ONE_POLL);
        let at_work = self.done.partition_point(|&at| at + ONE_POLL < last);
        let time = self
            .done
            .get(at_work.checked_sub(1)?)?
            .duration_since(first);
        let parts = at_work.checked_sub(at_first).filter(|&parts| parts > 0)?;
        (time >= TELLING).then(|| Pace::over(operations * parts as u64, time))
    }
}

#[cfg(test)]
#[path = "tests/draw_cost_tests.rs"]
mod tests;

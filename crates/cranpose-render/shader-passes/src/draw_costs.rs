//! What the draws of an app's shaders cost the GPU, and into how many submits
//! a draw goes that takes too long.
//!
//! A GPU shows no frame while one submit keeps it busy, and drivers drop the
//! device over a submit that runs for seconds. A shader's cost comes from the
//! estimate of its module, and from the time of its draws once one was split.

use std::{
    ops::RangeInclusive,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use crate::{
    draw_bands::{DrawBands, EstimatedBands, Shares},
    whole_draws::WholeDraws,
};

// The operations that one submit runs while no draw of the device was timed.
const SUBMIT_OPERATIONS: u64 = 1 << 32;
// For how long one submit keeps a GPU whose pace is known.
const SUBMIT_MS: u64 = 100;
const UNTIMED: u64 = SUBMIT_OPERATIONS / SUBMIT_MS;
// How many times slower or faster than `UNTIMED` a shader without a pace of
// its own runs at most by what others told. A shader taken for slower than it
// is costs one draw some passes. One taken for faster may cost the device.
const OTHERS_SLOW: u64 = 64;
const OTHERS_FAST: u64 = 4;
// Polls closer than this saw one state of the GPU.
const ONE_POLL: Duration = Duration::from_millis(1);
// The shortest time that tells a pace.
const TELLING: Duration = Duration::from_millis(8);
// The most shaders with a pace. The one told longest ago leaves first.
const MOST_PACES: usize = 32;

/// A draw that went into several submits, once the GPU is done with it.
#[derive(Clone, Copy, Debug)]
pub struct TimedDraw<'a> {
    /// The hash of the shader's source.
    pub source: u64,
    /// The width and height of the draw in pixels.
    pub size: (u32, u32),
    /// When a poll found each submit done, in their order, from the time of
    /// the first submit on.
    pub done: &'a [Duration],
}

/// Decides into how many submits a draw of an app's shader goes.
pub trait DrawCosts: Send + Sync {
    /// Takes up what earlier launches learned: the bytes that
    /// [`learn`](Self::learn) returned. Returns all that is known, for the
    /// next launch.
    fn resume(&self, earlier: &[u8]) -> Vec<u8>;

    /// Notes a shader whose fragment stage runs about `operations` for a
    /// pixel. A shader that was never noted draws whole.
    fn note_shader(&self, source: u64, operations: u64);

    /// Into how many submits a draw of `source` goes that is `size` pixels
    /// wide and high: one, or at most one for each row of pixels.
    fn submits(&self, source: u64, size: (u32, u32)) -> u32;

    /// For how long a draw of `source` over `size` pixels keeps the GPU in a frame
    /// whose page moves. `None` where it is too long for such a frame, or where
    /// no painting told its time: then the page shows a painting. The frame comes
    /// `since` the last one that asked, and has draws that take `before` already.
    fn whole_draw(
        &self,
        source: u64,
        size: (u32, u32),
        since: Duration,
        before: Duration,
    ) -> Option<Duration>;

    /// Learns from the time that `draw` took. Returns all that is known, for
    /// the next launch, where that is new.
    fn learn(&self, draw: TimedDraw<'_>) -> Option<Vec<u8>>;

    /// The bands of a picture of `size` pixels that `source` paints.
    fn bands(self: Arc<Self>, source: u64, size: (u32, u32)) -> Box<dyn DrawBands>;
}

/// [`DrawCosts`] by the estimate of each module and the time of its draws.
#[derive(Default)]
pub struct EstimatedDrawCosts {
    // The weight of the heaviest shader. A draw of so few pixels that this
    // one would stay whole needs no look at the shaders.
    heaviest: AtomicU64,
    known: Mutex<Known>,
}

#[derive(Default)]
struct Known {
    // The few shaders that the app drew with.
    shaders: Vec<ShaderCost>,
    paces: Vec<ShaderPace>,
    painted: Vec<PaintedShader>,
}

// How many operations, as `fragment_operations` counts them, a GPU ran in a
// millisecond of a shader's draws.
#[derive(Clone, Copy)]
struct ShaderPace {
    source: u64,
    operations_per_ms: u64,
}

impl ShaderPace {
    fn to_bytes(self) -> [[u8; 8]; 2] {
        [self.source, self.operations_per_ms].map(u64::to_le_bytes)
    }

    fn from_bytes(bytes: [[u8; 8]; 2]) -> Self {
        let [source, operations_per_ms] = bytes.map(u64::from_le_bytes);
        Self {
            source,
            operations_per_ms,
        }
    }
}

// What the paintings of a shader told.
struct PaintedShader {
    source: u64,
    shares: Shares,
    whole: WholeDraws,
}

struct ShaderCost {
    source: u64,
    operations: u64,
    logged: bool,
}

impl Known {
    fn shader(&self, source: u64) -> Option<&ShaderCost> {
        self.shaders.iter().find(|cost| cost.source == source)
    }

    fn painted_mut(&mut self, source: u64) -> Option<&mut PaintedShader> {
        self.painted
            .iter_mut()
            .find(|painted| painted.source == source)
    }

    // What a timed draw of `source` told or proved at least, or else the
    // slowest pace that another shader told.
    fn pace(&self, source: u64) -> u64 {
        let own = self.paces.iter().find(|pace| pace.source == source);
        if let Some(own) = own {
            return own.operations_per_ms;
        }
        let others = self.paces.iter().map(|pace| pace.operations_per_ms);
        others.min().map_or(UNTIMED, |slowest| {
            slowest.clamp(UNTIMED / OTHERS_SLOW, UNTIMED * OTHERS_FAST)
        })
    }

    // The operations for a pixel by which `SUBMIT_OPERATIONS` take `SUBMIT_MS`
    // at the shader's pace.
    fn weight(&self, cost: &ShaderCost) -> u64 {
        cost.operations.saturating_mul(UNTIMED) / self.pace(cost.source).max(1)
    }

    // Notes `pace` and returns whether that changed something: one within a
    // quarter of the shader's known pace does not.
    fn note(&mut self, pace: ShaderPace) -> bool {
        let known = self.paces.iter().position(|old| old.source == pace.source);
        if let Some(at) = known {
            let old = self.paces[at].operations_per_ms;
            if pace.operations_per_ms.abs_diff(old) <= old / 4 {
                return false;
            }
            self.paces.remove(at);
        } else if self.paces.len() == MOST_PACES {
            self.paces.remove(0);
        }
        self.paces.push(pace);
        true
    }

    // The paces behind the key of the estimate in whose operations they count.
    fn to_bytes(&self) -> Vec<u8> {
        if self.paces.is_empty() {
            return Vec::new();
        }
        let paces = self.paces.iter().flat_map(|pace| pace.to_bytes());
        let key = std::iter::once(crate::SOURCE_KEY.to_le_bytes());
        key.chain(paces).flatten().collect()
    }
}

impl EstimatedDrawCosts {
    fn known(&self) -> MutexGuard<'_, Known> {
        self.known.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn weigh(&self, known: &Known) {
        let weights = known.shaders.iter().map(|cost| known.weight(cost));
        let most = weights.max().unwrap_or(0);
        self.heaviest.store(most, Ordering::Relaxed);
    }

    // Notes `pace`. Returns all that is known where that changed something.
    fn note(&self, pace: ShaderPace) -> Option<Vec<u8>> {
        let mut known = self.known();
        let changed = known.note(pace);
        self.weigh(&known);
        let bytes = changed.then(|| known.to_bytes());
        drop(known);
        bytes
    }

    // Keeps what a painting of `pixels` told that kept the GPU for `time` at
    // most: the shares for the next one, and the time of a whole draw. Returns
    // whether it was the first one of `source`.
    pub(crate) fn keep_painting(
        &self,
        source: u64,
        shares: Shares,
        (pixels, time): (u64, Duration),
    ) -> bool {
        let mut known = self.known();
        let before = known.painted_mut(source);
        let first = before.is_none();
        if let Some(painted) = before {
            painted.shares = shares;
            painted.whole.learn(pixels, time);
        } else {
            known.painted.push(PaintedShader {
                source,
                shares,
                whole: WholeDraws::new((pixels, time)),
            });
        }
        drop(known);
        first
    }

    // Learns from a painting of `size` pixels as `learn` does from a draw. The
    // GPU worked on it for a time in the range of `took`.
    pub(crate) fn learn_painting(
        &self,
        source: u64,
        size: (u32, u32),
        took: RangeInclusive<Duration>,
    ) -> Option<Vec<u8>> {
        let known = self.known();
        let taken = known.pace(source);
        let each = known.shader(source).map(|cost| cost.operations);
        drop(known);
        let pixels = u64::from(size.0) * u64::from(size.1);
        let operations = each?.saturating_mul(pixels);
        // The longest time proves the shader fast and the shortest one proves
        // it slow.
        let least = pace_over(operations, *took.end());
        let most = pace_over(operations, *took.start());
        let operations_per_ms = if least > taken {
            least
        } else if *took.start() >= TELLING && most < taken {
            most
        } else {
            return None;
        };
        let pace = ShaderPace {
            source,
            operations_per_ms,
        };
        self.note(pace)
    }
}

impl DrawCosts for EstimatedDrawCosts {
    fn resume(&self, earlier: &[u8]) -> Vec<u8> {
        let mut known = self.known();
        let told = std::mem::take(&mut known.paces);
        let earlier = earlier.strip_prefix(&crate::SOURCE_KEY.to_le_bytes());
        let (earlier, _) = earlier.unwrap_or_default().as_chunks().0.as_chunks();
        for pace in earlier.iter().copied().map(ShaderPace::from_bytes) {
            known.note(pace);
        }
        for pace in told {
            known.note(pace);
        }
        self.weigh(&known);
        let bytes = known.to_bytes();
        drop(known);
        bytes
    }

    fn note_shader(&self, source: u64, operations: u64) {
        let mut known = self.known();
        if known.shader(source).is_some() {
            return;
        }
        known.shaders.push(ShaderCost {
            source,
            operations,
            logged: false,
        });
        self.weigh(&known);
        drop(known);
    }

    fn submits(&self, source: u64, (width, height): (u32, u32)) -> u32 {
        let pixels = u64::from(width) * u64::from(height);
        let most = self.heaviest.load(Ordering::Relaxed);
        if most.saturating_mul(pixels) <= SUBMIT_OPERATIONS {
            return 1;
        }
        let known = self.known();
        let weight = known.shader(source).map_or(0, |cost| known.weight(cost));
        drop(known);
        let submits = weight.saturating_mul(pixels).div_ceil(SUBMIT_OPERATIONS);
        u32::try_from(submits)
            .unwrap_or(u32::MAX)
            .clamp(1, height.max(1))
    }

    fn whole_draw(
        &self,
        source: u64,
        size: (u32, u32),
        since: Duration,
        before: Duration,
    ) -> Option<Duration> {
        let pixels = u64::from(size.0) * u64::from(size.1);
        let mut known = self.known();
        known.painted_mut(source)?.whole.next(pixels, since, before)
    }

    fn learn(&self, draw: TimedDraw<'_>) -> Option<Vec<u8>> {
        let submits = draw.done.len() as u64;
        let whole = *draw.done.last()?;
        let mut known = self.known();
        let taken = known.pace(draw.source);
        let mut shaders = known.shaders.iter_mut();
        let cost = shaders.find(|cost| cost.source == draw.source);
        let cost = cost.map(|cost| (cost.operations, std::mem::replace(&mut cost.logged, true)));
        drop(known);
        let (each, logged) = cost?;
        if !logged {
            log::info!(
                "[heavy draw] shader {:x}, about {} operations a pixel: {submits} submits took {:.0} ms",
                draw.source,
                each,
                whole.as_secs_f64() * 1000.0,
            );
        }
        let pixels = u64::from(draw.size.0) * u64::from(draw.size.1);
        let operations = each.saturating_mul(pixels);
        let told = pace_of_submits(operations / submits, draw.done).or_else(|| {
            // A poll may come long after the draw ended, so this time proves
            // a shader fast and never slow.
            Some(pace_over(operations, whole)).filter(|&least| least > taken)
        })?;
        let pace = ShaderPace {
            source: draw.source,
            operations_per_ms: told,
        };
        self.note(pace)
    }

    fn bands(self: Arc<Self>, source: u64, size: (u32, u32)) -> Box<dyn DrawBands> {
        let submits = self.submits(source, size);
        let mut known = self.known();
        let shares = known.painted_mut(source).map(|painted| painted.shares);
        drop(known);
        Box::new(EstimatedBands::new(self, (source, size), submits, shares))
    }
}

fn pace_over(operations: u64, time: Duration) -> u64 {
    let micros = u64::try_from(time.as_micros()).unwrap_or(u64::MAX);
    (operations.saturating_mul(1000) / micros.max(1)).max(1)
}

// The pace of submits with `operations` each. A poll that found the draw still
// at work proves the GPU busy since the first poll, whenever it came. The last
// poll proves no such thing.
fn pace_of_submits(operations: u64, done: &[Duration]) -> Option<u64> {
    let (&first, &last) = (done.first()?, done.last()?);
    let at_first = done.partition_point(|&at| at < first + ONE_POLL);
    let at_work = done.partition_point(|&at| at + ONE_POLL < last);
    let time = done.get(at_work.checked_sub(1)?)?.checked_sub(first)?;
    let submits = at_work
        .checked_sub(at_first)
        .filter(|&submits| submits > 0)?;
    (time >= TELLING).then(|| pace_over(operations * submits as u64, time))
}

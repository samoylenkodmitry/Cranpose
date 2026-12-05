// How many pixels of kept shader outputs a frame draws into the layer
// cache. A frame always fills its first output, so each output gets its
// turn on a slow GPU. Frames fill more while the frames that filled keep
// their pace, and less once one runs long. A fresh fill limit, where the
// host sets one, also bounds the fills of any span of time.

use std::{collections::VecDeque, num::NonZeroU32};

use web_time::{Duration, Instant};

// A frame that ends later than this after the frame before ran long.
const PACE: Duration = Duration::from_millis(24);
// The most pixels a frame fills past its first output.
const MOST_PIXELS: u64 = 1 << 23;
// Initial per-frame pixel budget when compiled native shader pipelines are
// already cached (offline Metal binary archive, loaded driver pipeline cache,
// or completed requested warm-ups), so a full screen's offscreen shader layers
// can batch into Frame 0 without blinking in across multiple placeholder frames.
#[cfg(not(target_arch = "wasm32"))]
const PREBUILT_INITIAL_PIXELS: u64 = 4 * 1024 * 1024;
// Each 256k-pixel slice (~1 MB RGBA) of a fresh offscreen fill counts as one
// fill slot under a fresh fill limit, capped at `limit.fills`, so a full-board
// background or large wheel is paced according to its GPU/readback footprint.
const PIXELS_PER_FILL_SLOT: u64 = 256 * 1024;
// Maximum uncached shader compiles queued within one span, even when the host
// allows more warm/prebuilt offscreen fills per span.
const MAX_COLD_COMPILES_PER_SPAN: u32 = 4;

// How many fill slots an offscreen layer of `pixels` pixels occupies under `limit`.
fn fill_slots(limit: FreshFillLimit, pixels: u64) -> u32 {
    let slices = pixels.div_ceil(PIXELS_PER_FILL_SLOT).max(1);
    u32::try_from(slices)
        .unwrap_or(u32::MAX)
        .min(limit.fills.get())
}

/// The most outputs of shader layers that a renderer draws afresh into its
/// layer cache within any `span` of time; the rest show their placeholder
/// until the span lets them in. An output that an earlier launch kept
/// uploads in place of a fill and does not count.
///
/// A fresh output costs memory beyond its pixels: on an iPhone, the Metal
/// driver held about 2 MB for each fresh fill for about two seconds. A
/// keyboard extension, which iOS ends past about 177 MB, sets a limit, so a
/// start that fills every output afresh spreads those fills over a few
/// spans. A renderer starts with no limit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FreshFillLimit {
    /// The most fresh fills within `span`.
    pub fills: NonZeroU32,
    /// The span of time that counts the fills.
    pub span: Duration,
    /// The bytes of kept outputs the layer cache holds on to while no frame
    /// reads them. Below this, a page the app left and shows again comes
    /// back from the cache, not as fresh outputs with their driver memory:
    /// a keyboard that went from its letters to its digits every three
    /// seconds rose by about 30 MB at each switch on an iPhone without it.
    pub idle_bytes: u64,
}

// The later frame that fills a kept output a frame shows without it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Deferral {
    // the next frame, which the renderer asks for at once
    NextFrame,
    // the frame at the time the fresh fill limit lets the fill in
    Held,
}

#[derive(Default)]
pub(crate) struct FillBudget {
    // the pixels a frame fills past its first output
    pixels: u64,
    // the pixels this frame filled
    spent: u64,
    // when the current frame started
    frame_started: Option<Instant>,
    // whether this frame deferred a fill to the immediately following frame
    deferred_next_frame: bool,
    // whether the previous frame ended with an unheld NextFrame deferral, so
    // the interval to this frame reflects GPU backpressure rather than idle
    // user time or a FreshFillLimit hold
    prev_deferred_next_frame: bool,
    // when the last fill frame ended, and the pixels it filled
    last: Option<(Instant, u64)>,
    limit: Option<FreshFillLimit>,
    // when the fills the limit counts were drawn, oldest first
    fresh: VecDeque<Instant>,
    // when background shader compiles started under `limit`, oldest first;
    // held across frames for `limit.span` so drivers that retain compiler
    // scratch for ~1.5-2 s (Metal on iOS) never stack bursts of live shader
    // compiles across consecutive frames.
    compiles: VecDeque<Instant>,
    // when a fill this frame held back for the limit may be drawn
    held: Option<Instant>,
    // `held` of the last frame
    due: Option<Instant>,
    // an earlier layer in this frame waited for the current span to free
    // slots, so smaller layers later in the frame do not starve it
    waiting_for_span: bool,
}

impl FillBudget {
    pub(crate) fn begin_frame(&mut self) {
        self.frame_started = Some(Instant::now());
        self.deferred_next_frame = false;
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn enable_prebuilt_budget(&mut self) {
        if self.pixels < PREBUILT_INITIAL_PIXELS {
            self.pixels = PREBUILT_INITIAL_PIXELS;
        }
    }

    pub(crate) fn set_limit(&mut self, limit: Option<FreshFillLimit>) {
        if self.limit != limit {
            self.limit = limit;
            self.fresh.clear();
            self.compiles.clear();
            self.waiting_for_span = false;
        }
    }

    fn prune_queue(queue: &mut VecDeque<Instant>, span: Duration, now: Instant) {
        while queue
            .front()
            .is_some_and(|&at| now.duration_since(at) >= span)
        {
            queue.pop_front();
        }
    }

    fn prune_fresh(&mut self, limit: FreshFillLimit, now: Instant) {
        Self::prune_queue(&mut self.fresh, limit.span, now);
    }

    fn hold_until(&mut self, oldest: Option<Instant>, span: Duration) {
        if let Some(oldest) = oldest {
            let at = oldest + span;
            self.held = Some(self.held.map_or(at, |held| held.min(at)));
        }
    }

    fn hold_until_oldest(&mut self, limit: FreshFillLimit) {
        self.hold_until(self.fresh.front().copied(), limit.span);
    }

    // The later frame that fills an output of `pixels` pixels, `None`
    // when this frame does.
    pub(crate) fn deferral(&mut self, pixels: u64) -> Option<Deferral> {
        if let Some(limit) = self.limit {
            let now = Instant::now();
            self.prune_fresh(limit, now);
            let used = u32::try_from(self.fresh.len()).unwrap_or(u32::MAX);
            let slots = fill_slots(limit, pixels);
            let needs_span = self.waiting_for_span
                || used >= limit.fills.get()
                || (used > 0 && used.saturating_add(slots) > limit.fills.get());
            if needs_span && !self.fresh.is_empty() {
                self.waiting_for_span = true;
                self.hold_until_oldest(limit);
                return Some(Deferral::Held);
            }
        }
        if self.spent > 0 && self.spent + pixels > self.pixels {
            self.deferred_next_frame = true;
            return Some(Deferral::NextFrame);
        }
        None
    }

    // Whether an output of `pixels` fits after `extra_fills` / `extra_pixels`
    // already planned in this frame's batch, without mutating the budget.
    pub(crate) fn can_admit(&mut self, extra_fills: u32, extra_pixels: u64, pixels: u64) -> bool {
        if let Some(limit) = self.limit {
            let now = Instant::now();
            self.prune_fresh(limit, now);
            let used = u32::try_from(self.fresh.len())
                .unwrap_or(u32::MAX)
                .saturating_add(extra_fills);
            let slots = fill_slots(limit, pixels);
            if self.waiting_for_span
                || used >= limit.fills.get()
                || (used > 0 && used.saturating_add(slots) > limit.fills.get())
            {
                return false;
            }
        }
        let spent = self.spent.saturating_add(extra_pixels);
        spent == 0 || spent.saturating_add(pixels) <= self.pixels
    }

    // Whether queueing a new shader compile of `pixels` pixels must wait for
    // the current span's fresh fills and recent compiles to drain.
    pub(crate) fn compile_deferral(&mut self, pixels: u64) -> Option<Deferral> {
        let limit = self.limit?;
        let now = Instant::now();
        Self::prune_queue(&mut self.fresh, limit.span, now);
        Self::prune_queue(&mut self.compiles, limit.span, now);
        let compile_cap = limit.fills.get().min(MAX_COLD_COMPILES_PER_SPAN);
        let fresh_used = u32::try_from(self.fresh.len()).unwrap_or(u32::MAX);
        let compile_used = u32::try_from(self.compiles.len()).unwrap_or(u32::MAX);
        let used = fresh_used.saturating_add(compile_used);
        let slots = fill_slots(limit, pixels).min(compile_cap);
        let full = self.waiting_for_span
            || used >= compile_cap
            || (used > 0 && used.saturating_add(slots) > compile_cap);
        if !full {
            return None;
        }
        self.waiting_for_span = true;
        let oldest = match (self.fresh.front().copied(), self.compiles.front().copied()) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        self.hold_until(oldest, limit.span);
        Some(Deferral::Held)
    }

    // Records a newly queued shader compile across `limit.span` so consecutive
    // frames pace unready live and offscreen shaders within the driver's
    // compile-scratch release window.
    pub(crate) fn note_compiling(&mut self, pixels: u64) {
        if let Some(limit) = self.limit {
            let now = Instant::now();
            for _ in 0..fill_slots(limit, pixels) {
                self.compiles.push_back(now);
            }
        }
    }

    // Notes that this frame uploaded cached pixels from disk so cold shader
    // compiles wait out the driver's copy-frame memory window instead of
    // stacking on top of Frame 0 texture upload memory.
    pub(crate) fn note_disk_upload(&mut self) {
        if let Some(limit) = self.limit {
            let now = Instant::now();
            Self::prune_queue(&mut self.compiles, limit.span, now);
            let compile_cap = limit.fills.get().min(MAX_COLD_COMPILES_PER_SPAN);
            if self.compiles.is_empty() {
                for _ in 0..compile_cap {
                    self.compiles.push_back(now);
                }
            }
        }
    }
    pub(crate) fn spend(&mut self, pixels: u64) {
        self.spent += pixels;
        if let Some(limit) = self.limit {
            let now = Instant::now();
            for _ in 0..fill_slots(limit, pixels) {
                self.fresh.push_back(now);
            }
        }
    }

    // When a fill the last frame held back for the limit may be drawn.
    pub(crate) fn due(&self) -> Option<Instant> {
        self.due
    }

    // Ends a frame. A frame that filled and kept its pace lets the next fill
    // twice that much, while a slow fill halves the budget. Idle gaps between
    // frames and FreshFillLimit holds are never mistaken for slow GPU fills.
    pub(crate) fn end_frame(&mut self) {
        let now = Instant::now();
        if self.spent > 0 {
            let elapsed = if self.prev_deferred_next_frame
                && let Some((ended, _)) = self.last
            {
                now.duration_since(ended)
            } else {
                self.frame_started
                    .map_or(Duration::ZERO, |started| now.duration_since(started))
            };
            self.pixels = if elapsed <= PACE {
                (self.pixels.max(self.spent) * 2).min(MOST_PIXELS)
            } else {
                self.spent / 2
            };
            self.last = Some((now, self.spent));
        } else {
            self.last = None;
        }
        self.prev_deferred_next_frame = self.deferred_next_frame && self.held.is_none();
        self.deferred_next_frame = false;
        self.frame_started = None;
        self.spent = 0;
        self.waiting_for_span = false;
        self.due = self.held.take();
    }
}

#[cfg(test)]
#[path = "tests/fill_budget_tests.rs"]
mod tests;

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
// Each 256k-pixel slice (~1 MB RGBA) of a fresh offscreen fill counts as one
// fill slot under a fresh fill limit, capped at `limit.fills`, so a full-board
// background or large wheel is paced according to its GPU/readback footprint.
const PIXELS_PER_FILL_SLOT: u64 = 256 * 1024;

// How many fill slots an offscreen layer of `pixels` pixels occupies under `limit`.
fn fill_slots(limit: FreshFillLimit, pixels: u64) -> u32 {
    let slices = pixels.div_ceil(PIXELS_PER_FILL_SLOT).max(1);
    u32::try_from(slices)
        .unwrap_or(u32::MAX)
        .min(limit.fills.get())
}

// Why an unready shader compile is held back under a fresh fill limit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CompileDeferral {
    // Earlier fresh fills occupy this span; the frame waits for the span timer.
    Held,
    // Compiles already in flight occupy the remaining slots; their landing wakes us.
    InFlight,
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
    // when the last frame ended, and the pixels it filled
    last: Option<(Instant, u64)>,
    limit: Option<FreshFillLimit>,
    // when the fills the limit counts were drawn, oldest first
    fresh: VecDeque<Instant>,
    // when a fill this frame held back for the limit may be drawn
    held: Option<Instant>,
    // `held` of the last frame
    due: Option<Instant>,
    // unready shader compile slots already claimed this frame while `limit`
    // is set, capped so cold starts never compile past `fills`
    compiling: u32,
    // distinct shader source hashes already counted in `compiling` this frame
    compiling_shaders: Vec<u64>,
    // an earlier layer in this frame waited for the current span to free
    // slots, so smaller layers later in the frame do not starve it
    waiting_for_span: bool,
}

impl FillBudget {
    pub(crate) fn set_limit(&mut self, limit: Option<FreshFillLimit>) {
        if self.limit != limit {
            self.limit = limit;
            self.fresh.clear();
            self.compiling = 0;
            self.compiling_shaders.clear();
            self.waiting_for_span = false;
        }
    }

    fn prune_fresh(&mut self, limit: FreshFillLimit, now: Instant) {
        while self
            .fresh
            .front()
            .is_some_and(|&drawn| now.duration_since(drawn) >= limit.span)
        {
            self.fresh.pop_front();
        }
    }

    fn hold_until_oldest(&mut self, limit: FreshFillLimit) {
        if let Some(&oldest) = self.fresh.front() {
            let at = oldest + limit.span;
            self.held = Some(self.held.map_or(at, |held| held.min(at)));
        }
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
        (self.spent > 0 && self.spent + pixels > self.pixels).then_some(Deferral::NextFrame)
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

    // Whether queueing an unready shader of `source_hash` and `pixels` pixels
    // must wait for this span's fresh fills or for compiles already in flight.
    pub(crate) fn compile_deferral(
        &mut self,
        source_hash: u64,
        pixels: u64,
    ) -> Option<CompileDeferral> {
        let limit = self.limit?;
        if self.compiling_shaders.contains(&source_hash) {
            return Some(CompileDeferral::InFlight);
        }
        let now = Instant::now();
        self.prune_fresh(limit, now);
        let fresh_used = u32::try_from(self.fresh.len()).unwrap_or(u32::MAX);
        let used = fresh_used.saturating_add(self.compiling);
        let slots = fill_slots(limit, pixels);
        let full = self.waiting_for_span
            || used >= limit.fills.get()
            || (used > 0 && used.saturating_add(slots) > limit.fills.get());
        if !full {
            return None;
        }
        if !self.fresh.is_empty() && (self.compiling == 0 || fresh_used >= limit.fills.get()) {
            self.waiting_for_span = true;
            self.hold_until_oldest(limit);
            Some(CompileDeferral::Held)
        } else {
            Some(CompileDeferral::InFlight)
        }
    }

    // Counts an unready shader queued for compilation this frame so cold
    // starts pace compiles alongside fills without double-counting shared
    // shader sources.
    pub(crate) fn note_compiling(&mut self, source_hash: u64, pixels: u64) {
        if let Some(limit) = self.limit
            && !self.compiling_shaders.contains(&source_hash)
        {
            self.compiling_shaders.push(source_hash);
            let slots = fill_slots(limit, pixels);
            self.compiling = self.compiling.saturating_add(slots);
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

    // Ends a frame. After a frame that filled, a frame that kept its pace
    // lets the next fill twice that much, and a long one half of it.
    pub(crate) fn end_frame(&mut self) {
        let now = Instant::now();
        if let Some((ended, filled)) = self.last
            && filled > 0
        {
            self.pixels = if now.duration_since(ended) <= PACE {
                (self.pixels.max(filled) * 2).min(MOST_PIXELS)
            } else {
                filled / 2
            };
        }
        self.last = Some((now, self.spent));
        self.spent = 0;
        self.compiling = 0;
        self.compiling_shaders.clear();
        self.waiting_for_span = false;
        self.due = self.held.take();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn limit(fills: u32) -> FreshFillLimit {
        FreshFillLimit {
            fills: NonZeroU32::new(fills).unwrap(),
            span: Duration::from_secs(2),
            idle_bytes: 0,
        }
    }

    #[test]
    fn large_surface_fill_weights_slots_and_blocks_starvation() {
        let mut budget = FillBudget::default();
        budget.set_limit(Some(limit(3)));

        // A small key takes 1 slot, leaving 2 slots free.
        assert_eq!(budget.deferral(24_000), None);
        budget.spend(24_000);
        // A full-board surface (1.2M px -> 3 slots) waits for the next span,
        // and sets waiting_for_span so smaller layers behind it do not steal slots.
        assert_eq!(budget.deferral(1_200_000), Some(Deferral::Held));
        assert_eq!(budget.deferral(24_000), Some(Deferral::Held));
        budget.end_frame();
        assert!(budget.due().is_some());
    }

    #[test]
    fn shared_shader_source_counts_once_per_frame_and_paces_distinct_compiles() {
        let mut budget = FillBudget::default();
        budget.set_limit(Some(limit(2)));

        assert_eq!(budget.compile_deferral(101, 20_000), None);
        budget.note_compiling(101, 20_000);
        // Repeating the same shader source reports InFlight without taking slot 2.
        assert_eq!(
            budget.compile_deferral(101, 20_000),
            Some(CompileDeferral::InFlight)
        );
        // A second distinct shader fits slot 2; a third waits InFlight.
        assert_eq!(budget.compile_deferral(202, 20_000), None);
        budget.note_compiling(202, 20_000);
        assert_eq!(
            budget.compile_deferral(303, 20_000),
            Some(CompileDeferral::InFlight)
        );
        budget.end_frame();

        // After fills saturate the span, unready compiles wait Held with a due time.
        budget.spend(1_200_000);
        assert_eq!(
            budget.compile_deferral(404, 20_000),
            Some(CompileDeferral::Held)
        );
        budget.end_frame();
        assert!(budget.due().is_some());
    }
}

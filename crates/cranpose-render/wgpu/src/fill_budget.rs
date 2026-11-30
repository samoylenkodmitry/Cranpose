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
#[derive(Clone, Copy, PartialEq, Eq)]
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
    // unready offscreen shaders already queued for compilation this frame
    // while `limit` is set, capped so cold starts never compile past `fills`
    compiling: u32,
}

impl FillBudget {
    pub(crate) fn set_limit(&mut self, limit: Option<FreshFillLimit>) {
        if self.limit != limit {
            self.limit = limit;
            self.fresh.clear();
            self.compiling = 0;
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

    // The later frame that fills an output of `pixels` pixels, `None`
    // when this frame does.
    pub(crate) fn deferral(&mut self, pixels: u64) -> Option<Deferral> {
        if let Some(limit) = self.limit {
            let now = Instant::now();
            self.prune_fresh(limit, now);
            if let Some(&oldest) = self.fresh.front()
                && u32::try_from(self.fresh.len()).unwrap_or(u32::MAX) >= limit.fills.get()
            {
                let at = oldest + limit.span;
                self.held = Some(self.held.map_or(at, |held| held.min(at)));
                return Some(Deferral::Held);
            }
        }
        (self.spent > 0 && self.spent + pixels > self.pixels).then_some(Deferral::NextFrame)
    }

    // Whether the fresh fill limit's remaining slots for this span are already
    // claimed by fresh fills and unready offscreen shaders queued this frame.
    pub(crate) fn compile_budget_full(&mut self) -> bool {
        let Some(limit) = self.limit else {
            return false;
        };
        let now = Instant::now();
        self.prune_fresh(limit, now);
        let used = u32::try_from(self.fresh.len())
            .unwrap_or(u32::MAX)
            .saturating_add(self.compiling);
        used >= limit.fills.get()
    }

    // Counts an unready offscreen shader queued for compilation this frame so
    // cold starts pace compiles alongside fills.
    pub(crate) fn note_compiling(&mut self) {
        if self.limit.is_some() {
            self.compiling = self.compiling.saturating_add(1);
        }
    }

    pub(crate) fn spend(&mut self, pixels: u64) {
        self.spent += pixels;
        if self.limit.is_some() {
            self.fresh.push_back(Instant::now());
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
        self.due = self.held.take();
    }
}

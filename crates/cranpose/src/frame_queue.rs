//! How many frames wait behind the one on the screen, and how many vsyncs
//! ahead of their own the frames start to keep that number.

// Frames whose queue depths are compared before filling a queue meant to hold
// two.
pub(crate) const HISTORY: usize = 3;

// The same before draining one: frames whose time to spare lies about the
// bound would drain and fill it in turn.
pub(crate) const FULL_HISTORY: usize = 16;

// Frames queued behind the shown one so that a late frame leaves another.
pub(crate) const BUFFERED_DEPTH: u32 = 2;

// How long after a move of the frames' start the display still shows frames
// that started before it: up to three are made or queued then.
const SETTLE_VSYNCS: i64 = 6;

// How many frames the queue held for one that was shown: a drain needs the
// least that it can have been, and a fill the most.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Queued {
    pub(crate) least: u32,
    pub(crate) most: u32,
}

impl Queued {
    pub(crate) fn exactly(frames: u32) -> Self {
        Self {
            least: frames,
            most: frames,
        }
    }
}

// How many frames the queue held for a shown one with `spare_ns`: none when it
// came late, one when it came in time, and another one for each period that it
// waited.
pub(crate) fn queue_depth(spare_ns: i64, vsync_period_ns: i64) -> u32 {
    spare_ns
        .checked_div_euclid(vsync_period_ns)
        .map_or(1, |waited| u32::try_from(waited + 1).unwrap_or(0))
}

// What the last frames say about the queue, since its length last changed.
pub(crate) struct FrameQueue {
    depths: Vec<Queued>,
    // Frames in a row with more than [`BUFFERED_DEPTH`] presents queued behind
    // them, and whether the loop drained a queue since it was last unpaced.
    long_queues: usize,
    tried_shorter: bool,
    // How many vsyncs ahead of their own frames start to hold two queued, and
    // when that last changed.
    vsyncs_ahead: i64,
    moved_ns: Option<i64>,
}

impl Default for FrameQueue {
    fn default() -> Self {
        Self {
            depths: Vec::with_capacity(FULL_HISTORY),
            long_queues: 0,
            tried_shorter: false,
            vsyncs_ahead: 0,
            moved_ns: None,
        }
    }
}

impl FrameQueue {
    pub(crate) fn vsyncs_ahead(&self) -> i64 {
        self.vsyncs_ahead
    }

    // Notes how many presents followed a frame into the queue before the
    // display showed it.
    pub(crate) fn note_presents_behind(&mut self, presents: usize) {
        let long = presents > BUFFERED_DEPTH as usize;
        self.long_queues = if long { self.long_queues + 1 } else { 0 };
    }

    // Notes how many frames the queue held for the one shown at `shown_ns`.
    pub(crate) fn note_depth(&mut self, shown_ns: i64, queued: Queued, vsync_period_ns: i64) {
        if self.settling(shown_ns, vsync_period_ns) {
            return;
        }
        if self.depths.len() == FULL_HISTORY {
            self.depths.remove(0);
        }
        self.depths.push(queued);
    }

    // The loop rested, so the queue is empty.
    pub(crate) fn note_rest(&mut self) {
        self.vsyncs_ahead = 0;
        self.depths.clear();
    }

    // The loop starts its frames as soon as the renderer takes them.
    pub(crate) fn note_unpaced(&mut self) {
        self.vsyncs_ahead = 0;
        self.tried_shorter = false;
    }

    // Whether a frame shown at `shown_ns` may have started before the last move
    // of the frames' start.
    pub(crate) fn settling(&self, shown_ns: i64, vsync_period_ns: i64) -> bool {
        self.moved_ns
            .is_some_and(|moved| shown_ns - moved < SETTLE_VSYNCS * vsync_period_ns)
    }

    // Whether the queue came to hold two frames since it last changed.
    pub(crate) fn reached_two(&self) -> bool {
        self.vsyncs_ahead > 0 || self.depths.iter().any(|queued| queued.most > 1)
    }

    // Moves the start of the frames a vsync later once the queue held more than
    // the `depth` it is meant to hold, and a vsync sooner once a queue meant to
    // hold two held fewer: the next late frame needs the second one there. The
    // renderer takes two frames at a time, so none starts three vsyncs ahead:
    // it would wait for the renderer and start late now and then. Returns
    // whether a frame leaves the queue.
    pub(crate) fn hold(&mut self, depth: u32, shown_ns: i64) -> bool {
        let drains = self.vsyncs_ahead > 0 && self.overfull(depth);
        if drains {
            self.vsyncs_ahead -= 1;
            self.tried_shorter = true;
        } else if depth == BUFFERED_DEPTH
            && self.vsyncs_ahead < i64::from(BUFFERED_DEPTH)
            && self.shorter_than(BUFFERED_DEPTH, HISTORY)
        {
            self.vsyncs_ahead += 1;
        } else {
            return false;
        }
        self.moved_ns = Some(shown_ns);
        self.depths.clear();
        drains
    }

    // Notes that a slot stays empty, so the queue drains by a frame.
    pub(crate) fn note_empty_slot(&mut self) {
        self.tried_shorter = true;
        self.depths.clear();
    }

    // Whether the queue held more than the `depth` it is meant to hold for long
    // enough to drain it. A queue of two whose frames more presents followed
    // may hold one that only waits for the GPU: a shorter one is tried once,
    // and filled again when it leaves the frames less time.
    pub(crate) fn overfull(&self, depth: u32) -> bool {
        let waits_for_the_gpu =
            depth == BUFFERED_DEPTH && !self.tried_shorter && self.long_queues >= FULL_HISTORY;
        waits_for_the_gpu || self.deeper_than(depth)
    }

    // Whether a full history of frames waited in a queue of more than `depth`.
    fn deeper_than(&self, depth: u32) -> bool {
        self.depths.len() == FULL_HISTORY && self.depths.iter().all(|queued| queued.least > depth)
    }

    fn shorter_than(&self, depth: u32, frames: usize) -> bool {
        self.depths.len() >= frames
            && self.depths[self.depths.len() - frames..]
                .iter()
                .all(|queued| queued.most < depth)
    }
}

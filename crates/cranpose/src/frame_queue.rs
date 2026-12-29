//! How many frames wait behind the one on the screen, and how many vsyncs
//! ahead of their own the frames start to keep that number.
//!
//! A frame more in the queue shows every later one a refresh later. It earns
//! that where it gives the others about a period more to spare. Where the
//! swapchain has no free image for it, it waits for one, and the GPU starts no
//! frame sooner. On the Mi TV Stick the third frame takes the time to spare
//! from 10 ms to 16.
//!
//! So a frame that joins a queue of two is on trial. The median of what
//! [`FULL_HISTORY`] frames keep is compared with what the last ones kept
//! before it joined. A frame that gave less than half a period leaves again. It
//! stays out unless some frames in a row keep half a period less than before,
//! as those of a list that starts to scroll. Where the shorter queue did well
//! until then, a frame that returned leaves once the others keep as much as
//! before it left first: the few that took longer are over.
//!
//! A frame also leaves a queue of two that more presents follow. Another one
//! may follow it where the first one took less than a quarter of a period from
//! each of the others.
//!
//! A refresh lost after the launch ends the trial for the frame. From then on
//! the queue is filled whenever its frames keep less than a period, until a
//! frame leaves it again.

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

// How much later a shown frame could have been, at least and at most, and
// whether more than [`BUFFERED_DEPTH`] presents were queued behind it.
#[derive(Clone, Copy)]
pub(crate) struct Kept {
    pub(crate) least_ns: i64,
    pub(crate) most_ns: i64,
    pub(crate) presents_behind: usize,
}

impl Kept {
    fn queue_was_long(&self) -> bool {
        self.presents_behind > BUFFERED_DEPTH as usize
    }
}

// The last change of the queue, as far as it is still judged.
#[derive(Clone, Copy)]
enum Trial {
    // None, or the frame that joined it last earned its place.
    Open,
    // A frame joined it. Its frames kept `shorter_ns` before. `returned` tells
    // that a frame had left it before. Its frames kept `calm_ns` before that,
    // and enough for a while after it.
    Longer {
        shorter_ns: i64,
        returned: bool,
        calm_ns: Option<i64>,
    },
    // A frame left it. Its frames kept `longer_ns` before, and `lacks_ns` less
    // since the queue asks for the frame in vain, once enough of them tell.
    // `returned` as above.
    Shorter {
        longer_ns: i64,
        lacks_ns: Option<i64>,
        returned: bool,
    },
    // A refresh was lost, or the frame that returned earned its place.
    Over,
}

// What a frame on trial did for the others.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Verdict {
    Earned,
    GaveNothing,
}

// What the last frames say about the queue, since its length last changed.
pub(crate) struct FrameQueue {
    depths: Vec<Queued>,
    kept: Vec<Kept>,
    // Frames in a row with more than [`BUFFERED_DEPTH`] presents queued behind
    // them.
    long_queues: usize,
    trial: Trial,
    // How many vsyncs ahead of their own frames start to hold two queued, and
    // when that last changed.
    vsyncs_ahead: i64,
    moved_ns: Option<i64>,
}

impl Default for FrameQueue {
    fn default() -> Self {
        Self {
            depths: Vec::with_capacity(FULL_HISTORY),
            kept: Vec::with_capacity(FULL_HISTORY),
            long_queues: 0,
            trial: Trial::Open,
            vsyncs_ahead: 0,
            moved_ns: None,
        }
    }
}

impl FrameQueue {
    pub(crate) fn vsyncs_ahead(&self) -> i64 {
        self.vsyncs_ahead
    }

    // Notes what the frame shown at `shown_ns` kept.
    pub(crate) fn note_kept(&mut self, shown_ns: i64, kept: Kept, vsync_period_ns: i64) {
        self.long_queues = if kept.queue_was_long() {
            self.long_queues + 1
        } else {
            0
        };
        if self.settling(shown_ns, vsync_period_ns) {
            return;
        }
        if self.kept.len() == FULL_HISTORY {
            self.kept.remove(0);
        }
        self.kept.push(kept);
    }

    // A refresh passed without a new frame. The frame on trial may have saved
    // another one, or the one that left would have saved this one.
    pub(crate) fn note_lost_refresh(&mut self) {
        if !matches!(self.trial, Trial::Open) {
            self.trial = Trial::Over;
        }
    }

    // The same while the app launches. Its first frames lose refreshes in a
    // queue of any length, so they tell nothing of a frame that joined it or
    // left it.
    pub(crate) fn note_lost_refresh_at_launch(&mut self) {
        if !matches!(self.trial, Trial::Over) {
            self.trial = Trial::Open;
        }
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
        self.forget_frames();
    }

    // The loop starts its frames as soon as the renderer takes them.
    pub(crate) fn note_unpaced(&mut self) {
        self.vsyncs_ahead = 0;
        self.trial = Trial::Open;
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

    // How late a frame that kept `most_ns` could have been in the queue that
    // asked for one more. So the trial changes nothing else that the pacer
    // decides. That queue gives each frame `lacks_ns` more. A frame can also
    // come that much later than the others there before the GPU waits for it.
    // The frame that left gave less than half a period, or it returns.
    pub(crate) fn most_spare_ns(&self, most_ns: i64, vsync_period_ns: i64) -> i64 {
        match self.trial {
            Trial::Shorter {
                longer_ns,
                lacks_ns,
                ..
            } => {
                let lacks_ns = lacks_ns.unwrap_or(vsync_period_ns / 2);
                (most_ns + 2 * lacks_ns).min(most_ns.max(longer_ns))
            }
            Trial::Open | Trial::Longer { .. } | Trial::Over => most_ns,
        }
    }

    // Moves the start of the frames a vsync later once the queue held more than
    // the `depth` it is meant to hold, and a vsync sooner once a queue meant to
    // hold two held fewer: the next late frame needs the second one there. The
    // renderer takes two frames at a time, so none starts three vsyncs ahead:
    // it would wait for the renderer and start late now and then. Returns
    // whether a frame leaves the queue.
    pub(crate) fn hold(&mut self, depth: u32, shown_ns: i64, vsync_period_ns: i64) -> bool {
        let asks = depth == BUFFERED_DEPTH
            && self.vsyncs_ahead < i64::from(BUFFERED_DEPTH)
            && self.shorter_than(BUFFERED_DEPTH, HISTORY);
        self.judge(asks, vsync_period_ns);
        let drains = self.vsyncs_ahead > 0 && self.overfull(depth, vsync_period_ns);
        if drains {
            self.vsyncs_ahead -= 1;
            self.note_shorter();
        } else if asks && self.needs_the_last(vsync_period_ns) {
            self.vsyncs_ahead += 1;
            self.note_longer();
        } else {
            return false;
        }
        self.moved_ns = Some(shown_ns);
        self.forget_frames();
        drains
    }

    // Ends the trial of a frame that gave the others half a period. Notes how
    // much they lack one for which the queue `asks` in vain.
    fn judge(&mut self, asks: bool, vsync_period_ns: i64) {
        match self.trial {
            Trial::Longer {
                shorter_ns,
                returned,
                calm_ns,
            } if self.verdict(shorter_ns, calm_ns, vsync_period_ns) == Some(Verdict::Earned) => {
                self.trial = if returned { Trial::Over } else { Trial::Open };
            }
            Trial::Shorter {
                longer_ns,
                lacks_ns,
                returned,
            } => {
                if let Some(kept_ns) = self.kept_ns() {
                    let lacks_ns = if asks {
                        (longer_ns - kept_ns).max(0)
                    } else {
                        lacks_ns.unwrap_or(0)
                    };
                    self.trial = Trial::Shorter {
                        longer_ns,
                        lacks_ns: Some(lacks_ns),
                        returned,
                    };
                }
            }
            Trial::Open | Trial::Longer { .. } | Trial::Over => {}
        }
    }

    // What the frame that joined the queue gave the others, once a full history
    // of them tells: half a period more than the `shorter_ns` that they kept
    // before, or nothing. It gave nothing either where they keep as much as
    // the `calm_ns` of a queue that did well without it. It stays on trial
    // where they came late before it joined.
    fn verdict(
        &self,
        shorter_ns: i64,
        calm_ns: Option<i64>,
        vsync_period_ns: i64,
    ) -> Option<Verdict> {
        let kept_ns = self.kept_ns()?;
        if calm_ns.is_some_and(|calm_ns| kept_ns >= calm_ns - vsync_period_ns / 4) {
            Some(Verdict::GaveNothing)
        } else if kept_ns - shorter_ns >= vsync_period_ns / 2 {
            Some(Verdict::Earned)
        } else {
            (shorter_ns >= 0).then_some(Verdict::GaveNothing)
        }
    }

    // What a full history of frames kept.
    fn kept_ns(&self) -> Option<i64> {
        (self.kept.len() == FULL_HISTORY)
            .then(|| self.median_ns(FULL_HISTORY))
            .flatten()
    }

    // Notes that a slot stays empty, so the queue drains by a frame.
    pub(crate) fn note_empty_slot(&mut self) {
        self.note_shorter();
        self.forget_frames();
    }

    // Whether the queue held more than the `depth` it is meant to hold for long
    // enough to drain it. A queue of two whose frames more presents followed
    // may hold one that only waits for the GPU or for an image: a shorter one
    // is tried. Another frame leaves it where none of the others lost a quarter
    // of a period: both together then cost less than half a period.
    pub(crate) fn overfull(&self, depth: u32, vsync_period_ns: i64) -> bool {
        let half_ns = vsync_period_ns / 2;
        let long = self.long_queues >= FULL_HISTORY;
        let earns_nothing = depth == BUFFERED_DEPTH
            && match self.trial {
                Trial::Open => long,
                Trial::Longer {
                    shorter_ns,
                    calm_ns,
                    ..
                } => {
                    self.verdict(shorter_ns, calm_ns, vsync_period_ns) == Some(Verdict::GaveNothing)
                }
                Trial::Shorter {
                    longer_ns,
                    returned,
                    ..
                } => long && !returned && self.each_kept(longer_ns - half_ns / 2),
                Trial::Over => false,
            };
        earns_nothing || self.deeper_than(depth)
    }

    // Whether each of a full history of frames kept `ns`.
    fn each_kept(&self, ns: i64) -> bool {
        self.kept.len() == FULL_HISTORY && self.kept.iter().all(|kept| kept.least_ns >= ns)
    }

    // Whether the frames lack the one that left the queue last: some in a row
    // kept half a period less than the median with it.
    fn needs_the_last(&self, vsync_period_ns: i64) -> bool {
        let Trial::Shorter { longer_ns, .. } = self.trial else {
            return true;
        };
        let least_ns = longer_ns - vsync_period_ns / 2;
        self.kept.len() >= HISTORY
            && self.kept[self.kept.len() - HISTORY..]
                .iter()
                .all(|kept| kept.most_ns < least_ns)
    }

    // A frame joins the queue. The frames before those that ask for it may have
    // had less to do.
    fn note_longer(&mut self) {
        let (returned, calm_ns) = match self.trial {
            Trial::Open => (false, None),
            Trial::Longer {
                returned, calm_ns, ..
            } => (returned, calm_ns),
            Trial::Shorter { longer_ns, .. } => {
                // As many frames as ask for the one that left kept enough
                // without it.
                let did_well = self.kept.len() >= 2 * HISTORY;
                (true, did_well.then_some(longer_ns))
            }
            Trial::Over => return,
        };
        if let Some(shorter_ns) = self.median_ns(HISTORY) {
            self.trial = Trial::Longer {
                shorter_ns,
                returned,
                calm_ns,
            };
        }
    }

    // A frame leaves the queue.
    fn note_shorter(&mut self) {
        let returned = match self.trial {
            // A dip that passed tells nothing of the queue before it.
            Trial::Longer {
                returned, calm_ns, ..
            } => returned && calm_ns.is_none(),
            Trial::Shorter { returned, .. } => returned,
            Trial::Open | Trial::Over => false,
        };
        if let Some(longer_ns) = self.median_ns(HISTORY) {
            self.trial = Trial::Shorter {
                longer_ns,
                lacks_ns: None,
                returned,
            };
        }
    }

    fn forget_frames(&mut self) {
        self.depths.clear();
        self.kept.clear();
    }

    // The median of the least that the last `frames` kept, or all there are.
    fn median_ns(&self, frames: usize) -> Option<i64> {
        let last = &self.kept[self.kept.len().saturating_sub(frames)..];
        let mut least = [0; FULL_HISTORY];
        for (least_ns, kept) in least.iter_mut().zip(last) {
            *least_ns = kept.least_ns;
        }
        let least = &mut least[..last.len()];
        least.sort_unstable();
        least.get(least.len() / 2).copied()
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

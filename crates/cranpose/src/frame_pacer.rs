//! Paces a frame loop to the display.
//!
//! The display takes one image per vsync, so a loop that starts frames
//! faster than that only fills the swapchain queue, and every frame then
//! waits behind the queued ones to reach the screen. So at most one frame
//! starts per vsync slot, and a frame that ran long starts its successor as
//! soon as the next slot has opened, the way Android's own renderer paces.
//!
//! Pacing alone keeps whatever depth the queue already has: the loop adds a
//! frame per vsync as fast as the display takes one, and the frames started
//! before the display first reports are enough to fill it. The display says
//! how deep it is: how long before the compositor took a frame the GPU was
//! done with it. A frame that kept a whole period waited behind another one,
//! and the display would have shown it had it come a period later. A count of
//! the presents queued behind a shown frame says less: on a Galaxy Tab S7+ two
//! were queued behind frames that kept 14 ms, and the next frame that took
//! 24 ms longer missed.
//!
//! The compositor holds frames that it took, too: one or two of them for
//! seconds after a launch. Each gives the frames behind it a period more. On
//! the Mi TV Stick frames that end 1 ms after their latch keep 16 ms that way,
//! as much as others do that end 16 ms before it. The time from a frame's
//! present to the display tells how many the compositor holds, but the GPU's
//! work after the present is in it. Where that leaves one frame in doubt, a
//! drain takes the smaller number and a fill the larger one.
//!
//! When recent frames all waited behind more of them than the queue is meant
//! to hold, the loop gives up one slot and the queue drains by a frame. That
//! costs one frame's content once, not frame rate: the queue still holds a
//! frame for the slot the skip leaves empty. Frames that start vsyncs ahead
//! start a vsync later instead, which costs nothing.
//!
//! How deep the queue is meant to be depends on the frames. A loop that
//! cannot keep up with the display needs frames to overlap; such a loop runs
//! unpaced, starting frames as soon as the renderer takes them. A loop that
//! can keep up shows a full observation window without missing a refresh. A
//! launch is paced with two frames queued until the display shows a full
//! window without a missed refresh. A queue is filled by starting frames a
//! vsync ahead, or two: the first of them starts right after the frame before
//! it, with the time of the next vsync, so an animation goes on at its pace. A
//! launch that missed enough refreshes runs unpaced until it keeps up, and is
//! paced with two frames queued from then on.
//!
//! Two frames queued hold until no frame came late for a while: none that one
//! frame queued would have shown a refresh later. One gets frames to the
//! screen soonest, but leaves nothing to show when a frame runs late, which
//! the display reports as a vsync no new frame reached. A lost refresh is seen
//! and a period of latency next to never is, so the first missed vsync moves
//! the loop from one frame queued up to two. Many of them move it up from two,
//! which only a loop that cannot keep up misses. After a while without a late
//! frame the loop tries the level below again, and waits four times as long
//! before the next try when that try fails soon.
//!
//! A paced frame starts on its slot's vsync. A sooner start can bring a frame
//! to the screen a refresh sooner, but then it takes the time that the frame
//! keeps before the compositor's deadline. On a Mate 20 X, whose clocks fall
//! after the launch, the benchmark's feed keeps 10 to 11 ms on the vsync. It
//! lost 0.46 refreshes a second with a start half a period sooner and 0.05
//! without.
//!
//! Frames that keep next to no time with one frame queued are the other case: a
//! sooner start gives them more of it for the same refresh. They start before
//! their vsync ([`Level::Early`]). The gauntlet on the Mi TV Stick ends its GPU
//! work after the compositor's latch there. It lost 5 refreshes in 14 seconds
//! on the vsync and 0.5 with the sooner start. The frame clock ticks with that
//! start, so such a frame holds the content of its vsync ([`EarlyTick`]).
//!
//! With one frame queued the presents behind a shown frame decide when the
//! queue drains. More than one says that the frame took over two periods from
//! its present to the screen. The frames then start early in a queue shorter by
//! one. The same gauntlet keeps 8 to 14 ms on the vsync after its launch and
//! takes 41 ms to the screen. The shorter queue shows it after 29 ms. Its
//! margins then lie about zero, or below it: that device still shows such
//! frames in time. So no margin tells beforehand whether the shorter queue
//! works. The loop tries it, and the first miss ends the try.
//!
//! An early frame that misses its vsync leaves every later one a period longer
//! in the queue. So the loop starts frames on the vsync again and holds that,
//! as it holds two frames queued.
//!
//! An unpaced frame that is due starts as soon as the renderer takes it:
//! holding it back to build it closer to when the GPU starts it brings it to
//! the screen sooner, but a frame that then takes longer to build than the
//! hold left room for keeps the GPU waiting, and an app whose frames vary
//! loses frame rate to it.
//!
//! Until the display has reported a frame, and on a swapchain that never
//! does, frames start as soon as the renderer takes them.

use crate::vsync_period::next_vsync_ns;

/// Frames whose queue depths are compared before filling a queue meant to hold
/// two.
const HISTORY: usize = 3;

/// The same before draining one: frames whose time to spare lies about the
/// bound would drain and fill it in turn.
const FULL_HISTORY: usize = 16;

/// Presents remembered while their display times are awaited; the display
/// reports a frame a few presents after it.
const PRESENT_LOG: usize = 16;

// Frames queued behind the shown one so that a late frame leaves another.
const BUFFERED_DEPTH: u32 = 2;

// How long after a move of the frames' start the display still shows frames
// that started before it: up to three are made or queued then.
const SETTLE_VSYNCS: i64 = 6;

/// The shortest gap between two skips. The display reports a frame a few
/// vsyncs after it was shown, so a skip's effect shows only after that.
const SKIP_SPACING_NS: i64 = 500_000_000;

/// How early a wake may arrive and still start the slot it was for.
const SLOT_TOLERANCE_NS: i64 = 1_000_000;

/// Vsyncs after which what the display said about a frame no longer
/// describes the queue: the display reports a frame a vsync or two after
/// showing it, and a loop idle this long has let the queue drain.
const SHOWN_FRESH_VSYNCS: i64 = 6;

/// Shown frames over which missed vsyncs are counted.
const MISS_WINDOW: usize = 64;

/// Missed vsyncs in [`MISS_WINDOW`] at two frames queued that show a loop
/// cannot keep up with the display, and runs unpaced to overlap its frames.
/// A loop that can keep up misses a few: the benchmark's feed, composing a
/// row of cards now and then, misses about 2% of vsyncs there. One that
/// cannot misses far more: its particles missed 40%, and ran at 68 fps
/// paced against 117 unpaced. Rising at three misses, or at one while
/// retrying, sent the feed unpaced for up to a minute at a time.
const BUFFERED_MISSES_TO_RISE: usize = 8;

/// How long the loop first stays a level up before trying the level below,
/// and the longest that grows to when the level below keeps failing soon.
const FIRST_HOLD_NS: i64 = 4_000_000_000;
const LONGEST_HOLD_NS: i64 = 64_000_000_000;

/// A stretch this long at a level counts as that level working, so the next
/// failure starts again from the first hold.
const STABLE_LEVEL_NS: i64 = 5_000_000_000;

/// Frames shown at one queued whose present margins say whether they start on
/// their vsync or before it.
const ROOM_WINDOW: usize = 30;

// What the GPU after the present and the compositor after its latch take
// together tells whether the compositor held the frame for a period: never up to
// the first, always from the second. In between both happen. On a Galaxy Tab S7+
// they took 17 to 30 ms without a frame held and 35 to 42 with one, on the Mi TV
// Stick up to 43 ms and from 48 ms on.
const NEVER_HELD_NS: i64 = 36_000_000;
const ALWAYS_HELD_NS: i64 = 44_000_000;

/// The margin a frame at one queued keeps to start on its vsync. On a Mate
/// 20 X, grid kept 20.3-20.9 ms at two frames queued and 3.6-4.4 ms at one
/// without a missed vsync; the gauntlet at tier 12 kept 4.5-9.2 ms at two.
const SHALLOW_ROOM_NS: i64 = 3_000_000;

/// Vsyncs that frames of [`Level::Early`] start before without a callback in
/// between: the last one tells the time of the next. A callback for each would
/// only wake the loop a second time in every refresh.
const FORESEEN_VSYNCS: i64 = 4;

/// How long before its vsync a frame of [`Level::Early`] starts, in tenths of
/// a period.
const EARLY_START_TENTHS: i64 = 3;

/// Recent presents by id, to count how many followed a frame into the
/// queue before the display showed it.
#[derive(Default)]
pub(crate) struct PresentLog {
    presents: std::collections::VecDeque<(u32, i64)>,
}

impl PresentLog {
    pub(crate) fn record(&mut self, id: u32, present_returned_ns: i64) {
        if self.presents.len() == PRESENT_LOG {
            self.presents.pop_front();
        }
        self.presents.push_back((id, present_returned_ns));
    }

    /// What present `id`, shown at `shown_ns`, says about the queue, or
    /// `None` once `id` is forgotten. The display reports frames in order,
    /// so `id` and every present before it are dropped.
    pub(crate) fn shown(&mut self, id: u32, shown_ns: i64) -> Option<ShownPresent> {
        let position = self
            .presents
            .iter()
            .position(|(present, _)| *present == id)?;
        let present_returned_ns = self.presents[position].1;
        let behind = self.presents.iter().skip(position + 1);
        let queued_behind = behind
            .take_while(|(_, presented_ns)| *presented_ns < shown_ns)
            .count();
        self.presents.drain(..=position);
        Some(ShownPresent {
            queued_behind,
            present_returned_ns,
        })
    }
}

/// A shown present: how many later presents were queued behind it then, and
/// when it returned itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ShownPresent {
    pub(crate) queued_behind: usize,
    pub(crate) present_returned_ns: i64,
}

/// A frame that reached the screen at `shown_ns`, on the monotonic clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DisplayedFrame {
    pub(crate) shown_ns: i64,
    pub(crate) present: ShownPresent,
    /// How long before the compositor took the frame its GPU work ended;
    /// below zero when it ended after. The display says it for every frame
    /// whose time on the screen it says.
    pub(crate) margin_ns: i64,
}

impl DisplayedFrame {
    // How much later the frame could have been without a refresh lost: its
    // margin, and a period for each frame that the compositor holds between
    // its latch and the display. The time from the present to the display less
    // the margin tells those from `held_from_ns` on.
    fn spare_ns(&self, held_from_ns: i64, vsync_period_ns: i64) -> i64 {
        let passed_ns = self.shown_ns - self.present.present_returned_ns - self.margin_ns;
        let over_ns = (passed_ns - held_from_ns).max(0);
        let held = (over_ns + vsync_period_ns - 1)
            .checked_div(vsync_period_ns)
            .unwrap_or(0);
        self.margin_ns + held * vsync_period_ns
    }

    // The least and the most that it can be.
    fn least_spare_ns(&self, vsync_period_ns: i64) -> i64 {
        self.spare_ns(ALWAYS_HELD_NS, vsync_period_ns)
    }

    fn most_spare_ns(&self, vsync_period_ns: i64) -> i64 {
        self.spare_ns(NEVER_HELD_NS, vsync_period_ns)
    }
}

// How many frames the queue held for one that was shown: a drain needs the
// least that it can have been, and a fill the most.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Queued {
    least: u32,
    most: u32,
}

impl Queued {
    fn exactly(frames: u32) -> Self {
        Self {
            least: frames,
            most: frames,
        }
    }
}

// How many frames the queue held for a shown one with `spare_ns`: none when it
// came late, one when it came in time, and another one for each period that it
// waited.
fn queue_depth(spare_ns: i64, vsync_period_ns: i64) -> u32 {
    spare_ns
        .checked_div_euclid(vsync_period_ns)
        .map_or(1, |waited| u32::try_from(waited + 1).unwrap_or(0))
}

/// How far ahead of the display frames run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Level {
    /// One frame queued behind the shown one.
    Shallow,
    /// One too, for frames that keep next to no time that way: each starts
    /// [`EARLY_START_TENTHS`] before its vsync.
    Early,
    /// Two, so one late frame leaves another to show.
    Buffered,
    /// As many as the swapchain holds.
    Unpaced,
}

impl Level {
    /// Frames queued behind the shown one that this level aims for, or
    /// `None` for no aim at all.
    fn depth(self) -> Option<u32> {
        match self {
            Self::Shallow | Self::Early => Some(1),
            Self::Buffered => Some(BUFFERED_DEPTH),
            Self::Unpaced => None,
        }
    }

    /// How long before their vsync frames start.
    fn head_start_ns(self, vsync_period_ns: i64) -> i64 {
        match self {
            Self::Early => vsync_period_ns * EARLY_START_TENTHS / 10,
            Self::Shallow | Self::Buffered | Self::Unpaced => 0,
        }
    }

    /// Missed vsyncs within the window that move the loop up from here: the
    /// first one from one frame queued, which leaves none to spare. Two frames
    /// queued leaves pacing only for a loop that cannot keep up, at
    /// [`BUFFERED_MISSES_TO_RISE`].
    fn misses_to_rise(self) -> Option<usize> {
        match self {
            Self::Shallow | Self::Early => Some(1),
            Self::Buffered => Some(BUFFERED_MISSES_TO_RISE),
            Self::Unpaced => None,
        }
    }

    /// Where this level's failures are remembered, if it can fail.
    fn failure_slot(self) -> Option<usize> {
        match self {
            Self::Shallow | Self::Early => Some(0),
            Self::Buffered => Some(1),
            Self::Unpaced => None,
        }
    }

    fn above(self) -> Self {
        match self {
            Self::Early => Self::Shallow,
            Self::Shallow => Self::Buffered,
            Self::Buffered | Self::Unpaced => Self::Unpaced,
        }
    }
}

// The level frames run at, since when, and until when before the level
// below is tried again. A launch, at two frames queued, and the unpaced
// stage of one that could not keep up have no such time: a full window
// without a missed vsync ends them. One queued frame has none either unless a
// level below it missed a vsync.
#[derive(Clone, Copy)]
struct Stage {
    level: Level,
    since_ns: i64,
    until_ns: Option<i64>,
}

impl Stage {
    // Whether this is a launch whose first window is still observed.
    fn launching(&self) -> bool {
        self.level == Level::Buffered && self.until_ns.is_none()
    }

    // Whether every refresh without a new frame counts as missed, however
    // long the gap, so a loop that takes many periods a frame shows as one
    // that cannot keep up. A paced loop with a gap that long was idle.
    fn counts_long_gaps(&self) -> bool {
        self.level == Level::Unpaced || self.launching()
    }
}

/// The frame clock of frames that start before their vsync: it ticks when
/// their slot opens, with the time of the vsync to come.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EarlyTick {
    /// The tick with this time is due.
    Due(i64),
    /// The next tick is due at this time.
    At(i64),
}

/// How the frames of a shell start: its first one at once, the others on the
/// display's slots.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FrameStartMode {
    Initial,
    Regular,
}

/// What wakes a loop that waits for the next vsync.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum VsyncWake {
    /// The callback of the vsync, which the loop asks for.
    Callback,
    /// A timer at this time.
    At(i64),
}

/// The pacing state: the slot the last frame started in, what the display
/// said about recent frames, the level frames run at, and which levels have
/// missed vsyncs before.
pub(crate) struct FramePacer {
    started_slot_ns: Option<i64>,
    depths: Vec<Queued>,
    // Frames in a row with more than [`BUFFERED_DEPTH`] presents queued behind
    // them, and whether the loop drained a queue since it was last unpaced.
    long_queues: usize,
    tried_shorter: bool,
    last_shown_ns: Option<i64>,
    last_skip_ns: Option<i64>,
    // How many vsyncs ahead of their own frames start to hold two queued, and
    // when that last changed.
    vsyncs_ahead: i64,
    moved_ns: Option<i64>,
    misses: Vec<bool>,
    /// Present margins of the last frames shown at one queued, since its level
    /// began.
    margins: Vec<i64>,
    // The level to try once two queued held for long enough: the frames since
    // the last late one had room for it.
    below: Level,
    stage: Option<Stage>,
    holds_ns: [i64; 2],
    failed: [bool; 2],
    /// When an unpaced loop whose last frame changed nothing may start the
    /// next.
    idle_until_ns: Option<i64>,
}

impl Default for FramePacer {
    fn default() -> Self {
        Self {
            started_slot_ns: None,
            depths: Vec::with_capacity(FULL_HISTORY),
            long_queues: 0,
            tried_shorter: false,
            last_shown_ns: None,
            last_skip_ns: None,
            vsyncs_ahead: 0,
            moved_ns: None,
            misses: Vec::with_capacity(MISS_WINDOW),
            margins: Vec::with_capacity(ROOM_WINDOW),
            below: Level::Shallow,
            stage: None,
            holds_ns: [FIRST_HOLD_NS; 2],
            failed: [false; 2],
            idle_until_ns: None,
        }
    }
}

impl FramePacer {
    /// Records what the display said about a frame.
    pub(crate) fn record_displayed(&mut self, frame: &DisplayedFrame, vsync_period_ns: i64) {
        let queued = self.queued(frame, vsync_period_ns);
        let long = frame.present.queued_behind > BUFFERED_DEPTH as usize;
        self.long_queues = if long { self.long_queues + 1 } else { 0 };
        self.record_shown(frame.shown_ns, queued, vsync_period_ns);
        self.record_spare(frame, queued, vsync_period_ns);
    }

    // How many frames the queue held for `frame`. Where two are the aim, one
    // that kept a period waited behind another. Where one is, a shorter queue
    // is tried as long as more than one present followed the frame: the frames
    // may start early there, and the first miss ends the try. While the vsync
    // is held after such a miss, a frame waited behind another only when it
    // would keep its room on the vsync without it.
    fn queued(&self, frame: &DisplayedFrame, vsync_period_ns: i64) -> Queued {
        let least_ns = frame.least_spare_ns(vsync_period_ns);
        match self.stage {
            Some(stage) if stage.level.depth() == Some(1) => {
                Queued::exactly(match stage.until_ns {
                    Some(until) if frame.shown_ns < until => {
                        queue_depth(least_ns - SHALLOW_ROOM_NS, vsync_period_ns)
                    }
                    _ => u32::try_from(frame.present.queued_behind).unwrap_or(u32::MAX),
                })
            }
            _ => Queued {
                least: queue_depth(least_ns, vsync_period_ns),
                most: queue_depth(frame.most_spare_ns(vsync_period_ns), vsync_period_ns),
            },
        }
    }

    // How many vsyncs ahead frames start at `now_ns`. Those of a loop that
    // rested find the queue empty and start on their vsync.
    fn vsyncs_ahead(&self, now_ns: i64, vsync_period_ns: i64) -> i64 {
        if self.shown_recently(now_ns, vsync_period_ns) {
            self.vsyncs_ahead
        } else {
            0
        }
    }

    // How long before their vsync frames start at `now_ns`.
    fn head_start_ns(&self, now_ns: i64, vsync_period_ns: i64) -> i64 {
        let ahead = self.vsyncs_ahead(now_ns, vsync_period_ns);
        if ahead > 0 {
            return ahead * vsync_period_ns;
        }
        self.stage
            .map_or(0, |stage| stage.level.head_start_ns(vsync_period_ns))
    }

    // Whether a frame shown at `shown_ns` may have started before the last move
    // of the frames' start.
    fn settling(&self, shown_ns: i64, vsync_period_ns: i64) -> bool {
        self.moved_ns
            .is_some_and(|moved| shown_ns - moved < SETTLE_VSYNCS * vsync_period_ns)
    }

    /// Records what the display said about a frame: when it was shown, in
    /// nanoseconds on the clock frames start on, how many frames the queue held
    /// for it, and the display's refresh period.
    fn record_shown(&mut self, shown_ns: i64, queued: Queued, vsync_period_ns: i64) {
        let gap = self.last_shown_ns.map(|previous| shown_ns - previous);
        self.last_shown_ns = Some(shown_ns);
        if gap.is_some_and(|gap| gap > vsync_period_ns * SHOWN_FRESH_VSYNCS) {
            self.vsyncs_ahead = 0;
            self.depths.clear();
        }
        if !self.settling(shown_ns, vsync_period_ns) {
            if self.depths.len() == FULL_HISTORY {
                self.depths.remove(0);
            }
            self.depths.push(queued);
        }
        let Some(stage) = self.stage else {
            self.enter(Level::Buffered, shown_ns, None);
            return;
        };
        if self.misses.len() == MISS_WINDOW {
            self.misses.remove(0);
        }
        self.misses.push(gap.is_some_and(|gap| {
            (stage.counts_long_gaps() && gap <= 0)
                || (gap * 2 > vsync_period_ns * 3
                    && (stage.counts_long_gaps() || gap <= vsync_period_ns * 3))
        }));
        if stage.level.misses_to_rise().is_some_and(|threshold| {
            self.misses
                .iter()
                .filter(|missed| **missed)
                .take(threshold)
                .count()
                == threshold
        }) {
            self.rise(stage, shown_ns);
        }
        self.hold_depth(shown_ns);
    }

    // Moves the start of the frames a vsync later once the queue held more
    // than the level aims for, and a vsync sooner once a queue meant to hold
    // two held fewer: the next late frame needs the second one there. The
    // renderer takes two frames at a time, so none starts three vsyncs ahead:
    // it would wait for the renderer and start late now and then.
    fn hold_depth(&mut self, shown_ns: i64) {
        let Some(depth) = self.stage.and_then(|stage| stage.level.depth()) else {
            return;
        };
        if self.vsyncs_ahead > 0 && self.overfull(depth) {
            self.vsyncs_ahead -= 1;
            // This takes a frame out of the queue, as giving up a slot does.
            self.last_skip_ns = Some(shown_ns);
            self.tried_shorter = true;
        } else if depth == BUFFERED_DEPTH
            && self.vsyncs_ahead < i64::from(BUFFERED_DEPTH)
            && self.queue_shorter_than(BUFFERED_DEPTH, HISTORY)
        {
            self.vsyncs_ahead += 1;
        } else {
            return;
        }
        self.moved_ns = Some(shown_ns);
        self.depths.clear();
    }

    // Records whether one frame queued, or a start before the vsync there,
    // would have shown `frame` in time. A queue that has held one since a rest
    // is not at two yet, so its frames say what one leaves them.
    fn record_spare(&mut self, frame: &DisplayedFrame, queued: Queued, vsync_period_ns: i64) {
        if self.settling(frame.shown_ns, vsync_period_ns) {
            return;
        }
        let held_two = self.vsyncs_ahead > 0 || self.depths.iter().any(|queued| queued.most > 1);
        let least_ns = frame.least_spare_ns(vsync_period_ns);
        let Some(stage) = self.stage.as_mut() else {
            return;
        };
        match stage.level {
            Level::Shallow | Level::Early if queued.least <= 1 => {
                if self.margins.len() == ROOM_WINDOW {
                    self.margins.remove(0);
                }
                self.margins.push(least_ns);
            }
            Level::Shallow if least_ns - vsync_period_ns < SHALLOW_ROOM_NS => {
                self.below = Level::Early;
            }
            Level::Buffered => {
                let waited = i64::from(queued.most.saturating_sub(1)).max(i64::from(held_two));
                let at_one_ns = frame.most_spare_ns(vsync_period_ns) - waited * vsync_period_ns;
                let early_ns = at_one_ns + Level::Early.head_start_ns(vsync_period_ns);
                if early_ns < 0 {
                    let hold_ns = self.holds_ns[0];
                    stage.until_ns = stage.until_ns.map(|_| frame.shown_ns + hold_ns);
                    self.below = Level::Shallow;
                } else if at_one_ns < SHALLOW_ROOM_NS {
                    self.below = Level::Early;
                }
            }
            Level::Shallow | Level::Early | Level::Unpaced => {}
        }
    }

    /// Whether all but the tightest tenth of [`ROOM_WINDOW`] frames kept
    /// `room_ns`, once that many were shown at this level.
    fn frames_keep(&self, room_ns: i64) -> Option<bool> {
        (self.margins.len() == ROOM_WINDOW).then(|| {
            let tight = self.margins.iter().filter(|margin| **margin < room_ns);
            tight.count() <= ROOM_WINDOW / 10
        })
    }

    /// Whether `stage` is a try again at a level that missed vsyncs before,
    /// not yet long enough ago to count as working.
    fn retrying(&self, stage: Stage, now_ns: i64) -> bool {
        let failed_before = stage
            .level
            .failure_slot()
            .is_some_and(|slot| self.failed[slot]);
        failed_before && now_ns - stage.since_ns < STABLE_LEVEL_NS
    }

    // Moves up from `stage`'s level: a launch that could not keep up runs
    // unpaced until it does. Elsewhere the level above holds as long as it
    // did last time: four times that when the level left was being tried
    // again and failed soon, the first hold when it had worked for a while.
    fn rise(&mut self, stage: Stage, now_ns: i64) {
        if stage.launching() {
            self.enter(Level::Unpaced, now_ns, None);
            return;
        }
        let retried_soon = self.retrying(stage, now_ns);
        if let Some(slot) = stage.level.failure_slot() {
            self.failed[slot] = true;
        }
        let above = stage.level.above();
        let hold = match above {
            Level::Shallow | Level::Early | Level::Buffered => &mut self.holds_ns[0],
            Level::Unpaced => &mut self.holds_ns[1],
        };
        if now_ns - stage.since_ns >= STABLE_LEVEL_NS {
            *hold = FIRST_HOLD_NS;
        } else if retried_soon {
            *hold = (*hold * 4).min(LONGEST_HOLD_NS);
        }
        let until_ns = now_ns + *hold;
        self.enter(above, now_ns, Some(until_ns));
    }

    fn enter(&mut self, level: Level, now_ns: i64, until_ns: Option<i64>) {
        self.stage = Some(Stage {
            level,
            since_ns: now_ns,
            until_ns,
        });
        if level == Level::Unpaced {
            self.vsyncs_ahead = 0;
            self.tried_shorter = false;
        }
        self.misses.clear();
        self.margins.clear();
        self.below = Level::Shallow;
        self.idle_until_ns = None;
    }

    pub(crate) fn note_empty_frame(&mut self, now_ns: i64, vsync_ns: i64, vsync_period_ns: i64) {
        if self.stage.is_none_or(|stage| stage.level == Level::Unpaced) && vsync_period_ns > 0 {
            let next = next_vsync_ns(now_ns, vsync_ns, vsync_period_ns)
                .unwrap_or_else(|| now_ns.saturating_add(vsync_period_ns));
            self.idle_until_ns = Some(next);
        }
    }

    pub(crate) fn note_visual_work(&mut self) {
        self.idle_until_ns = None;
    }

    // Whether an unpaced loop waits at `now_ns` for the vsync after a frame
    // that changed nothing.
    fn idle(&self, now_ns: i64) -> bool {
        self.idle_wake_ns(now_ns).is_some()
    }

    fn idle_wake_ns(&self, now_ns: i64) -> Option<i64> {
        self.idle_until_ns.filter(|until| now_ns < *until)
    }

    // When the wait of an idle unpaced loop ends, or the next slot of frames
    // that start before their vsync opens. Any other loop wakes at the vsync
    // callback.
    pub(crate) fn wake_ns(&self, now_ns: i64, vsync_ns: i64, vsync_period_ns: i64) -> Option<i64> {
        self.idle_wake_ns(now_ns).or_else(|| {
            let head_start_ns = self.head_start_ns(now_ns, vsync_period_ns);
            next_vsync_ns(now_ns + head_start_ns, vsync_ns, vsync_period_ns)
                .filter(|_| head_start_ns > 0)
                .map(|slot_ns| slot_ns - head_start_ns)
        })
    }

    // The level frames run at now, trying the level below once the hold is
    // over. A launch or an unpaced loop that kept up for a window begins the
    // hold of two.
    //
    // One frame queued starts its frames on the vsync while they keep
    // [`SHALLOW_ROOM_NS`] that way, and early while they do not. It starts them
    // early as well when they then keep it in a queue shorter by one. Early
    // frames go back to the vsync once they would keep twice that there, and
    // for a hold once they missed one.
    fn level(&mut self, now_ns: i64, vsync_period_ns: i64) -> Option<Level> {
        let stage = self.stage?;
        let below = match (stage.level, stage.until_ns) {
            (Level::Shallow, until) => (until.is_none_or(|until| now_ns >= until)
                && (self.frames_keep(SHALLOW_ROOM_NS) == Some(false)
                    || (self.below == Level::Early && self.overfull(1))))
            .then_some(Level::Early),
            (Level::Early, _) => {
                let room_ns = Level::Early.head_start_ns(vsync_period_ns) + 2 * SHALLOW_ROOM_NS;
                (self.frames_keep(room_ns) == Some(true)).then_some(Level::Shallow)
            }
            (Level::Buffered, Some(until)) => (now_ns >= until).then_some(self.below),
            (Level::Buffered, None) => self
                .kept_up(now_ns, vsync_period_ns)
                .then_some(Level::Buffered),
            (Level::Unpaced, until) => (until.is_none_or(|until| now_ns >= until)
                && self.kept_up(now_ns, vsync_period_ns))
            .then_some(Level::Buffered),
        };
        let Some(below) = below else {
            return Some(stage.level);
        };
        let until_ns = (below == Level::Buffered).then(|| now_ns + self.holds_ns[0]);
        self.enter(below, now_ns, until_ns);
        Some(below)
    }

    // Whether the display showed a full window of frames without a missed
    // vsync, the last of them just now.
    fn kept_up(&self, now_ns: i64, vsync_period_ns: i64) -> bool {
        vsync_period_ns > 0
            && self.shown_recently(now_ns, vsync_period_ns)
            && self.misses.len() == MISS_WINDOW
            && !self.misses.iter().any(|missed| *missed)
    }

    // Whether a full history of frames waited in a queue of more than `depth`.
    fn queue_deeper_than(&self, depth: u32) -> bool {
        self.depths.len() == FULL_HISTORY && self.depths.iter().all(|queued| queued.least > depth)
    }

    // Whether the queue held more than the `depth` it is meant to hold for long
    // enough to drain it. A queue of two whose frames more presents followed
    // may hold one that only waits for the GPU: a shorter one is tried once,
    // and filled again when it leaves the frames less time.
    fn overfull(&self, depth: u32) -> bool {
        let waits_for_the_gpu =
            depth == BUFFERED_DEPTH && !self.tried_shorter && self.long_queues >= FULL_HISTORY;
        waits_for_the_gpu || self.queue_deeper_than(depth)
    }

    fn queue_shorter_than(&self, depth: u32, frames: usize) -> bool {
        self.depths.len() >= frames
            && self.depths[self.depths.len() - frames..]
                .iter()
                .all(|queued| queued.most < depth)
    }

    /// The level frames run at, or `None` before the display has reported
    /// a frame.
    pub(crate) fn current_level(&self) -> Option<Level> {
        self.stage.map(|stage| stage.level)
    }

    // Whether a frame may start now. `now_ns` is on the clock the display
    // reports on, `vsync_ns` a recent vsync's timestamp (`0` when none is
    // known) and `vsync_period_ns` the display's refresh period.
    //
    // Starting a frame takes the current slot; so does giving it up to drain
    // the queue. Either way the next frame waits for the next slot. An unpaced
    // loop starts every frame that is due and only notes the slot.
    pub(crate) fn begin_frame(&mut self, now_ns: i64, vsync_ns: i64, vsync_period_ns: i64) -> bool {
        let depth = self.level(now_ns, vsync_period_ns).and_then(Level::depth);
        let slot_ns = self.open_slot(now_ns, vsync_ns, vsync_period_ns);
        let Some(depth) = depth else {
            if self.idle(now_ns) {
                return false;
            }
            self.idle_until_ns = None;
            self.started_slot_ns = slot_ns.or(self.started_slot_ns);
            return true;
        };
        if vsync_ns <= 0 || vsync_period_ns <= 0 {
            return true;
        }
        let Some(slot_ns) = slot_ns else {
            return false;
        };
        self.started_slot_ns = Some(slot_ns);
        !self.give_up_slot(depth, now_ns, vsync_period_ns)
    }

    /// Whether a frame that is due should start now rather than wait for
    /// the next vsync: while unpaced unless the loop is idle, so a loop
    /// slower than the display overlaps each frame with the one the
    /// renderer is still drawing, and otherwise while the current slot has
    /// no frame yet.
    pub(crate) fn slot_open(&self, now_ns: i64, vsync_ns: i64, vsync_period_ns: i64) -> bool {
        if self.stage.is_none_or(|stage| stage.level == Level::Unpaced) {
            return !self.idle(now_ns);
        }
        self.open_slot(now_ns, vsync_ns, vsync_period_ns).is_some()
    }

    /// The tick that frames starting before their vsync take next, after the
    /// one at `last_tick_ns`. `None` when frames start on the vsync, and once
    /// the last vsync is too old to tell the next: its callback ticks then.
    pub(crate) fn early_tick(
        &self,
        now_ns: i64,
        last_tick_ns: Option<i64>,
        vsync_ns: i64,
        vsync_period_ns: i64,
    ) -> Option<EarlyTick> {
        let head_start_ns = self.head_start_ns(now_ns, vsync_period_ns);
        let slot_ns = self
            .slot_ns(now_ns, vsync_ns, vsync_period_ns)
            .filter(|slot_ns| {
                let start_ns = slot_ns - head_start_ns - vsync_ns;
                head_start_ns > 0 && start_ns < (FORESEEN_VSYNCS + 2) * vsync_period_ns
            })?;
        Some(
            self.slot_after(last_tick_ns, now_ns, vsync_ns, vsync_period_ns)
                .map_or(
                    EarlyTick::At(slot_ns + vsync_period_ns - head_start_ns),
                    EarlyTick::Due,
                ),
        )
    }

    // The time of the tick that the frame clock takes at `now_ns`: the vsync
    // of the slot that opened early, else the last vsync. `None` once it took
    // that one, at `last_tick_ns`.
    pub(crate) fn tick_ns(
        &self,
        now_ns: i64,
        last_tick_ns: Option<i64>,
        vsync_ns: i64,
        vsync_period_ns: i64,
    ) -> Option<i64> {
        let tick_ns = match self.early_tick(now_ns, last_tick_ns, vsync_ns, vsync_period_ns) {
            Some(EarlyTick::Due(slot_ns)) => slot_ns,
            Some(EarlyTick::At(_)) | None => vsync_ns,
        };
        untaken_tick(tick_ns, last_tick_ns)
    }

    /// What wakes the loop for the next vsync: a timer while frames start
    /// before it and the last callback is recent enough to tell it. The first
    /// frame of a shell starts on no slot, so its loop keeps the callback.
    pub(crate) fn vsync_wake(
        &self,
        now_ns: i64,
        vsync_ns: i64,
        vsync_period_ns: i64,
        mode: FrameStartMode,
    ) -> VsyncWake {
        let foreseen = mode == FrameStartMode::Regular
            && self.head_start_ns(now_ns, vsync_period_ns) > 0
            && now_ns - vsync_ns < FORESEEN_VSYNCS * vsync_period_ns;
        foreseen
            .then(|| self.wake_ns(now_ns, vsync_ns, vsync_period_ns))
            .flatten()
            .map_or(VsyncWake::Callback, VsyncWake::At)
    }

    /// The current slot's vsync, unless no vsync is known.
    fn slot_ns(&self, now_ns: i64, vsync_ns: i64, vsync_period_ns: i64) -> Option<i64> {
        if vsync_ns <= 0 || vsync_period_ns <= 0 {
            return None;
        }
        let head_start_ns = self.head_start_ns(now_ns, vsync_period_ns);
        let elapsed = (now_ns + SLOT_TOLERANCE_NS + head_start_ns - vsync_ns).max(0);
        Some(vsync_ns + elapsed / vsync_period_ns * vsync_period_ns)
    }

    /// The current slot's vsync, unless a frame already started in it.
    fn open_slot(&self, now_ns: i64, vsync_ns: i64, vsync_period_ns: i64) -> Option<i64> {
        self.slot_after(self.started_slot_ns, now_ns, vsync_ns, vsync_period_ns)
    }

    // The oldest slot open at `now_ns` after the one at `taken_ns`. While
    // frames start vsyncs ahead, the slots from the last vsync on are open: a
    // frame that a late loop still owes then starts right before the next one,
    // so the queue keeps its depth and the frame clock skips no vsync.
    fn slot_after(
        &self,
        taken_ns: Option<i64>,
        now_ns: i64,
        vsync_ns: i64,
        vsync_period_ns: i64,
    ) -> Option<i64> {
        let newest_ns = self.slot_ns(now_ns, vsync_ns, vsync_period_ns)?;
        (0..=self.vsyncs_ahead(now_ns, vsync_period_ns))
            .rev()
            .map(|older| newest_ns - older * vsync_period_ns)
            .find(|slot_ns| taken_ns.is_none_or(|taken| slot_ns - taken >= vsync_period_ns / 2))
    }

    /// Gives up the current slot when the queue held more than `depth` for a
    /// while.
    fn give_up_slot(&mut self, depth: u32, now_ns: i64, vsync_period_ns: i64) -> bool {
        let skipped_recently = self
            .last_skip_ns
            .is_some_and(|skipped_at| now_ns - skipped_at < SKIP_SPACING_NS);
        if skipped_recently
            || self.vsyncs_ahead > 0
            || !self.overfull(depth)
            || !self.shown_recently(now_ns, vsync_period_ns)
        {
            return false;
        }
        self.last_skip_ns = Some(now_ns);
        self.tried_shorter = true;
        self.depths.clear();
        true
    }

    fn shown_recently(&self, now_ns: i64, vsync_period_ns: i64) -> bool {
        self.last_shown_ns
            .is_some_and(|shown| now_ns - shown <= vsync_period_ns * SHOWN_FRESH_VSYNCS)
    }
}

// `tick_ns`, unless the frame clock has ticked for it.
pub(crate) fn untaken_tick(tick_ns: i64, last_tick_ns: Option<i64>) -> Option<i64> {
    let taken = last_tick_ns.is_some_and(|last| tick_ns <= last + SLOT_TOLERANCE_NS);
    (tick_ns > 0 && !taken).then_some(tick_ns)
}

#[cfg(test)]
#[path = "tests/frame_pacer_tests.rs"]
mod tests;

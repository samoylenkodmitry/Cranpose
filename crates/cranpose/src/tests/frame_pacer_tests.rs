use super::*;
use crate::{
    displayed_frame::{PRESENT_LOG, PresentLog, ShownPresent},
    frame_queue::{FULL_HISTORY, HISTORY},
};

const VSYNC: i64 = 16_666_667;

/// [`BUFFERED_MISSES_TO_RISE`] as a count of misses to run.
const BUFFERED_MISSES: i64 = BUFFERED_MISSES_TO_RISE as i64;

/// When a pacer from [`buffered`] came down to two frames queued, after
/// the display showed its unpaced queue full.
const READY_FRAMES: i64 = (MISS_WINDOW + 1) as i64;
const STUFFED: i64 = READY_FRAMES * VSYNC;

/// When a pacer from [`shallow`] has settled at one frame queued: the hold
/// at two brings it down, and a stable stretch settles it there.
const SETTLED: i64 = STUFFED + FIRST_HOLD_NS + STABLE_LEVEL_NS;

/// A pacer paced at two frames queued since [`STUFFED`].
fn buffered() -> FramePacer {
    let mut pacer = FramePacer::default();
    shown_run(&mut pacer, 0, READY_FRAMES, 3);
    assert_eq!(pacer.level(STUFFED, VSYNC), Some(Level::Buffered));
    pacer
}

// The frames in a row that drain a queue.
const DRAIN_FRAMES: i64 = FULL_HISTORY as i64;

/// A pacer settled at one frame queued, the last frame shown at [`SETTLED`].
fn shallow() -> FramePacer {
    let mut pacer = buffered();
    assert_eq!(
        pacer.level(STUFFED + FIRST_HOLD_NS, VSYNC),
        Some(Level::Shallow)
    );
    pacer.record_shown(SETTLED, Queued::exactly(1), VSYNC);
    pacer
}

// A launch that missed too many vsyncs to be paced, and when it rose.
fn unpaced() -> (FramePacer, i64) {
    let mut pacer = FramePacer::default();
    let now = missed_run(&mut pacer, 0, BUFFERED_MISSES);
    assert_eq!(pacer.current_level(), Some(Level::Unpaced));
    (pacer, now)
}

/// Records `count` frames shown one vsync apart from `start`, each with
/// `queued_behind` more frames queued behind it, and returns the vsync after
/// the last.
fn shown_run(pacer: &mut FramePacer, start: i64, count: i64, queued_behind: u32) -> i64 {
    for frame in 0..count {
        pacer.record_shown(start + frame * VSYNC, Queued::exactly(queued_behind), VSYNC);
    }
    start + count * VSYNC
}

/// Records one frame shown at `start`, then `misses` more two vsyncs apart,
/// and returns when the last was shown.
fn missed_run(pacer: &mut FramePacer, start: i64, misses: i64) -> i64 {
    pacer.record_shown(start, Queued::exactly(1), VSYNC);
    for miss in 1..=misses {
        pacer.record_shown(start + 2 * VSYNC * miss, Queued::exactly(1), VSYNC);
    }
    start + 2 * VSYNC * misses
}

/// Starts a frame just after the vsync at `vsync`.
fn begin_at(pacer: &mut FramePacer, vsync: i64) -> bool {
    pacer.begin_frame(vsync + 100_000, vsync, VSYNC)
}

fn level(pacer: &mut FramePacer, now: i64) -> Option<Level> {
    pacer.level(now, VSYNC)
}

#[test]
fn frames_start_unpaced_until_the_display_reports_one() {
    let mut pacer = FramePacer::default();
    assert!(pacer.slot_open(VSYNC + 100_000, VSYNC, VSYNC));
    assert!(begin_at(&mut pacer, VSYNC));
    assert!(
        pacer.slot_open(VSYNC + VSYNC / 2, VSYNC, VSYNC),
        "an unpaced loop starts each frame as soon as the renderer can take it"
    );
    assert!(pacer.begin_frame(VSYNC + VSYNC / 2, VSYNC, VSYNC));
    pacer.record_shown(VSYNC, Queued::exactly(2), VSYNC);
    assert_eq!(level(&mut pacer, VSYNC), Some(Level::Buffered));
    assert!(begin_at(&mut pacer, 2 * VSYNC));
    assert!(!pacer.begin_frame(2 * VSYNC + VSYNC / 2, 2 * VSYNC, VSYNC));
}

// Runs a loop that keeps up for `vsyncs` vsyncs after the first `from`. The
// display shows one frame at each. The loop wakes at the vsync and in the
// middle of the period. Returns the frames queued after each vsync.
fn kept_up_run(
    pacer: &mut FramePacer,
    period_ns: i64,
    from: i64,
    vsyncs: i64,
    mut queued: u32,
) -> Vec<u32> {
    (from..from + vsyncs)
        .map(|vsync| {
            let now = vsync * period_ns;
            pacer.record_shown(now, Queued::exactly(queued), period_ns);
            queued -= 1;
            for wake in [100_000, period_ns / 2] {
                queued += u32::from(queued < 3 && pacer.begin_frame(now + wake, now, period_ns));
            }
            queued
        })
        .collect()
}

// A display that shows a frame a vsync and a loop that starts one as soon as
// it may: the frames made before the first one is shown fill the swapchain,
// and the launch drains them to two.
#[test]
fn a_launch_drains_the_queue_its_first_frames_filled_to_two() {
    let queued = kept_up_run(&mut FramePacer::default(), VSYNC, 1, 64, 3);
    assert_eq!(
        queued[..2],
        [3, 3],
        "the display has not shown three frames yet"
    );
    assert!(
        queued[FULL_HISTORY..].iter().all(|queued| *queued == 2),
        "{queued:?}"
    );
}

#[test]
fn a_display_at_90_or_120_hz_gets_one_frame_a_vsync_at_every_level() {
    for period_ns in [11_111_111, 8_333_333] {
        let mut pacer = FramePacer::default();
        let launch = READY_FRAMES + 1;
        let queued = kept_up_run(&mut pacer, period_ns, 1, launch, 3);
        assert_eq!(pacer.current_level(), Some(Level::Buffered));
        assert!(
            queued[FULL_HISTORY..].iter().all(|queued| *queued == 2),
            "{period_ns}: {queued:?}"
        );

        let hold = FIRST_HOLD_NS / period_ns + HISTORY as i64;
        kept_up_run(&mut pacer, period_ns, 1 + launch, hold, 2);
        assert_eq!(pacer.current_level(), Some(Level::Shallow));

        let settled = 1 + launch + hold;
        let queued = kept_up_run(&mut pacer, period_ns, settled, 64, 1);
        assert!(
            queued.iter().all(|queued| *queued == 1),
            "{period_ns}: {queued:?}"
        );

        let mut now = (settled + 63) * period_ns;
        now += 2 * period_ns;
        pacer.record_shown(now, Queued::exactly(1), period_ns);
        assert_eq!(
            pacer.current_level(),
            Some(Level::Buffered),
            "{period_ns}: missed vsyncs count at the display's own period"
        );
    }
}

#[test]
fn an_unpaced_loop_that_keeps_up_is_paced_at_two_frames_queued_however_shallow_its_queue() {
    for depth in [0, 1] {
        let (mut pacer, now) = unpaced();
        let now = shown_run(&mut pacer, now + VSYNC, MISS_WINDOW as i64 - 1, depth);
        assert!(begin_at(&mut pacer, now));
        assert!(
            pacer.begin_frame(now + VSYNC / 2, now, VSYNC),
            "until a full window shows the loop keeps up, it runs unpaced"
        );
        let now = shown_run(&mut pacer, now, 1, depth);
        assert!(begin_at(&mut pacer, now));
        assert_eq!(pacer.current_level(), Some(Level::Buffered));
        assert!(!pacer.begin_frame(now + VSYNC / 2, now, VSYNC));
        let over = now + VSYNC + FIRST_HOLD_NS;
        assert_eq!(level(&mut pacer, over), Some(Level::Shallow));
    }
}

// A paced loop that needs both queued frames reports one behind: the second
// is still in the making when the display shows a frame.
#[test]
fn a_launch_that_keeps_up_holds_two_frames_queued_however_shallow_its_queue() {
    for depth in [1, 2] {
        let mut pacer = FramePacer::default();
        let now = shown_run(&mut pacer, 0, READY_FRAMES, depth);
        assert_eq!(level(&mut pacer, now), Some(Level::Buffered));
        assert_eq!(
            level(&mut pacer, now + FIRST_HOLD_NS - 1),
            Some(Level::Buffered)
        );
        assert_eq!(level(&mut pacer, now + FIRST_HOLD_NS), Some(Level::Shallow));
    }
}

#[test]
fn a_launch_begins_its_hold_only_after_a_window_without_a_missed_vsync() {
    let mut pacer = FramePacer::default();
    let now = shown_run(&mut pacer, 0, READY_FRAMES - 1, 1);
    let now = missed_run(&mut pacer, now + VSYNC, 1);
    assert_eq!(
        level(&mut pacer, now + FIRST_HOLD_NS),
        Some(Level::Buffered)
    );
    let now = shown_run(&mut pacer, now + VSYNC, MISS_WINDOW as i64, 1);
    assert_eq!(level(&mut pacer, now), Some(Level::Buffered));
    assert_eq!(level(&mut pacer, now + FIRST_HOLD_NS), Some(Level::Shallow));
}

// A loop whose queue holds one frame keeps up. The display then misses a
// refresh: it shows the frame before again, and every later frame a vsync
// later, with one more queued behind it. The loop holds that one, and gives up
// a slot for it once no frame came late for a while.
#[test]
fn a_frame_the_display_adds_to_a_shallow_queue_is_drained_after_the_hold() {
    let mut pacer = shallow();
    let now = shown_run(&mut pacer, SETTLED + VSYNC, 30, 1);
    assert!(begin_at(&mut pacer, now));
    assert_eq!(pacer.current_level(), Some(Level::Shallow));
    let mut now = now + VSYNC;
    for _ in 0..=FIRST_HOLD_NS / VSYNC {
        pacer.record_shown(now, Queued::exactly(2), VSYNC);
        assert!(begin_at(&mut pacer, now));
        assert_eq!(pacer.current_level(), Some(Level::Buffered));
        now += VSYNC;
    }
    pacer.record_shown(now, Queued::exactly(2), VSYNC);
    assert!(!begin_at(&mut pacer, now), "the slot is given up");
    assert_eq!(pacer.current_level(), Some(Level::Shallow));
}

#[test]
fn an_unpaced_loop_that_filled_the_queue_drains_it_to_two_at_once() {
    let (mut pacer, now) = unpaced();
    let now = shown_run(&mut pacer, now + VSYNC, READY_FRAMES, 3);
    assert_eq!(level(&mut pacer, now), Some(Level::Buffered));
    assert!(
        !begin_at(&mut pacer, now),
        "the first paced slot drains the full queue"
    );
    assert!(begin_at(&mut pacer, now + VSYNC));
    assert!(!pacer.begin_frame(now + VSYNC * 3 / 2, now + VSYNC, VSYNC));
}

#[test]
fn a_swapchain_capped_at_two_queued_frames_can_drain_to_one() {
    let mut pacer = FramePacer::default();
    let now = shown_run(&mut pacer, 0, READY_FRAMES, 2);
    assert!(begin_at(&mut pacer, now));
    assert_eq!(pacer.current_level(), Some(Level::Buffered));
    assert!(!pacer.begin_frame(now + VSYNC / 2, now, VSYNC));

    let shallow_at = now + FIRST_HOLD_NS;
    shown_run(
        &mut pacer,
        shallow_at - DRAIN_FRAMES * VSYNC,
        DRAIN_FRAMES,
        2,
    );
    assert!(!begin_at(&mut pacer, shallow_at));
    assert_eq!(pacer.current_level(), Some(Level::Shallow));
    pacer.record_shown(shallow_at + VSYNC, Queued::exactly(1), VSYNC);
    assert!(begin_at(&mut pacer, shallow_at + VSYNC));
    assert!(!pacer.begin_frame(shallow_at + VSYNC * 3 / 2, shallow_at + VSYNC, VSYNC));
}

// A loop that takes two or five vsyncs for every frame, whose swapchain holds
// the frames it makes: it runs unpaced once the display showed that, however
// deep the queue.
#[test]
fn a_slow_loop_runs_unpaced_even_when_its_swapchain_stays_full() {
    for depth in [2, 3] {
        for periods in [2, 5] {
            let mut pacer = FramePacer::default();
            for frame in 1..256 {
                let now = frame * periods * VSYNC;
                pacer.record_shown(now, Queued::exactly(depth), VSYNC);
                if frame > BUFFERED_MISSES {
                    assert!(begin_at(&mut pacer, now));
                    assert!(pacer.begin_frame(now + VSYNC / 2, now, VSYNC));
                    assert_eq!(pacer.current_level(), Some(Level::Unpaced));
                }
            }
        }
    }
}

// A loop that is late every twentieth frame keeps up with two frames queued,
// and no window of it is clean enough to try one.
#[test]
fn a_launch_late_now_and_then_keeps_two_frames_queued() {
    for periods in [2, 5] {
        let mut pacer = FramePacer::default();
        let mut now = VSYNC;
        for frame in 0..256 {
            now += if frame % 20 == 0 { periods } else { 1 } * VSYNC;
            pacer.record_shown(now, Queued::exactly(2), VSYNC);
            assert!(begin_at(&mut pacer, now));
            assert!(!pacer.begin_frame(now + VSYNC / 2, now, VSYNC));
            assert_eq!(pacer.current_level(), Some(Level::Buffered));
        }
    }
}

#[test]
fn a_launch_that_catches_up_after_its_misses_is_paced_again() {
    let (mut pacer, now) = unpaced();
    let now = shown_run(&mut pacer, now + VSYNC, READY_FRAMES, 3);
    assert_eq!(level(&mut pacer, now), Some(Level::Buffered));
    assert_eq!(level(&mut pacer, now + FIRST_HOLD_NS), Some(Level::Shallow));
}

#[test]
fn a_loop_does_not_use_a_full_queue_reported_before_it_was_idle() {
    for depth in [2, 3] {
        let (mut pacer, now) = unpaced();
        let now = shown_run(&mut pacer, now + VSYNC, READY_FRAMES, depth);
        let resumed = now + SHOWN_FRESH_VSYNCS * VSYNC;
        assert!(begin_at(&mut pacer, resumed));
        assert!(pacer.begin_frame(resumed + VSYNC / 2, resumed, VSYNC));
        assert_eq!(pacer.current_level(), Some(Level::Unpaced));
    }
}

#[test]
fn one_frame_starts_per_vsync() {
    let mut pacer = shallow();
    let vsync = SETTLED + VSYNC;
    assert!(begin_at(&mut pacer, vsync));
    assert!(
        !pacer.begin_frame(vsync + VSYNC / 2, vsync, VSYNC),
        "a wake within the same vsync must not start a second frame"
    );
    assert!(begin_at(&mut pacer, vsync + VSYNC));
}

#[test]
fn a_late_frame_starts_its_successor_once_the_next_slot_opened() {
    let mut pacer = shallow();
    let vsync = SETTLED + VSYNC;
    assert!(begin_at(&mut pacer, vsync));
    assert!(
        pacer.begin_frame(vsync + VSYNC + VSYNC / 5, vsync, VSYNC),
        "a frame that ran past the next vsync must not wait for another"
    );
    assert!(!pacer.begin_frame(vsync + VSYNC + VSYNC / 2, vsync + VSYNC, VSYNC));
}

#[test]
fn a_wake_just_before_the_vsync_counts_as_its_slot() {
    let mut pacer = shallow();
    let vsync = SETTLED + VSYNC;
    assert!(begin_at(&mut pacer, vsync));
    assert!(pacer.begin_frame(vsync + VSYNC - SLOT_TOLERANCE_NS / 2, vsync, VSYNC));
}

#[test]
fn a_vsync_that_drifts_from_the_extrapolated_grid_still_opens_its_slot() {
    let mut pacer = shallow();
    let vsync = SETTLED + VSYNC;
    assert!(pacer.begin_frame(vsync + VSYNC + VSYNC / 5, vsync, VSYNC));
    let early_callback = vsync + VSYNC - 200_000;
    assert!(
        !pacer.begin_frame(early_callback + 100_000, early_callback, VSYNC),
        "the callback for a slot already started must not open it again"
    );
    assert!(begin_at(&mut pacer, early_callback + VSYNC));
}

#[test]
fn without_a_known_vsync_frames_are_not_held() {
    let mut pacer = shallow();
    assert!(pacer.begin_frame(SETTLED + 1_000, 0, VSYNC));
    assert!(pacer.begin_frame(SETTLED + 2_000, 0, VSYNC));
}

#[test]
fn a_slot_is_open_until_a_frame_starts_in_it() {
    let mut pacer = shallow();
    let vsync = SETTLED + VSYNC;
    let now = vsync + 100_000;
    assert!(pacer.slot_open(now, vsync, VSYNC));
    assert!(pacer.begin_frame(now, vsync, VSYNC));
    assert!(!pacer.slot_open(now, vsync, VSYNC));
    assert!(
        pacer.slot_open(vsync + VSYNC + 100_000, vsync, VSYNC),
        "a frame that ran past the vsync leaves the next slot open"
    );
}

#[test]
fn a_queue_deeper_than_meant_behind_every_shown_frame_gives_up_one_slot() {
    let mut pacer = shallow();
    let now = shown_run(&mut pacer, SETTLED + VSYNC, DRAIN_FRAMES, 2);
    assert!(
        !begin_at(&mut pacer, now),
        "a full queue gives up this slot"
    );
    assert!(
        !pacer.begin_frame(now + VSYNC / 2, now, VSYNC),
        "and no other frame takes it"
    );
    assert!(
        begin_at(&mut pacer, now + VSYNC),
        "a skip needs fresh evidence the queue is still full"
    );
}

#[test]
fn a_queue_as_deep_as_meant_is_left_alone() {
    let mut pacer = shallow();
    let now = shown_run(&mut pacer, SETTLED + VSYNC, DRAIN_FRAMES - 1, 2);
    let now = shown_run(&mut pacer, now, 1, 1);
    assert!(begin_at(&mut pacer, now));
}

#[test]
fn frames_shown_long_ago_say_nothing_about_the_queue_now() {
    let mut pacer = shallow();
    let now = shown_run(&mut pacer, SETTLED + VSYNC, DRAIN_FRAMES, 2);
    assert!(begin_at(&mut pacer, now + SHOWN_FRESH_VSYNCS * VSYNC));
}

#[test]
fn slots_are_given_up_at_least_half_a_second_apart() {
    let mut pacer = shallow();
    let now = shown_run(&mut pacer, SETTLED + VSYNC, DRAIN_FRAMES, 2);
    assert!(!begin_at(&mut pacer, now));
    let soon = shown_run(&mut pacer, now, DRAIN_FRAMES, 2);
    assert!(begin_at(&mut pacer, soon));
    let later = shown_run(&mut pacer, now + SKIP_SPACING_NS, DRAIN_FRAMES, 2);
    assert!(!begin_at(&mut pacer, later));
}

#[test]
fn the_first_missed_vsync_at_one_frame_queued_buffers_another() {
    let mut pacer = shallow();
    let now = shown_run(&mut pacer, SETTLED + VSYNC, 30, 1);
    assert_eq!(level(&mut pacer, now), Some(Level::Shallow));
    let now = missed_run(&mut pacer, now, 1);
    assert_eq!(level(&mut pacer, now), Some(Level::Buffered));
}

// A frame that the display has not shown: the vsync whose content it holds,
// when it is queued, and when the GPU is done with it.
#[derive(Clone, Copy)]
struct Made {
    time: i64,
    queued: i64,
    ready: i64,
}

// What a refresh showed: the time of the frame and how many whole periods it
// waited in the queue, `None` without a new one.
#[derive(Clone, Copy, Debug)]
struct Refresh {
    shown: Option<i64>,
    waited: Option<i64>,
}

// The frames that the renderer takes before one of them is queued.
const FRAMES_IN_FLIGHT: usize = 2;

// The display of the Mate 20 X, as a trace of a launch of the gauntlet recorded
// it. Its compositor takes a queued frame 14.6 ms before the refresh that shows
// it (14.2 to 14.7 in nine of ten frames) and still shows it when the GPU ends
// 4 ms before the refresh. The vsync callback comes after the refresh.
const TAKEN_BEFORE_NS: i64 = 14_600_000;
const READY_BEFORE_NS: i64 = 4_000_000;
const CALLBACK_AFTER_NS: i64 = 1_700_000;

// What a pass of the loop takes.
const PASS_NS: i64 = 100_000;

// How much sooner than asked a timer wakes the loop: it counts whole
// milliseconds.
const TIMER_EARLY_NS: i64 = 300_000;

// That display and the loop of an app that animates by the frame clock, from
// its launch. The loop hears of a refresh `report` after it.
struct AnimatedApp {
    pacer: FramePacer,
    now: i64,
    // How long a frame takes from its start until it is queued, and the GPU
    // from then on.
    work: i64,
    gpu: i64,
    report: i64,
    // The last vsync that a callback told of, whether the loop asked for the
    // next one, and when the loop wakes by itself.
    vsync: i64,
    asked: bool,
    wake: i64,
    last_tick: Option<i64>,
    due: bool,
    // Whether the app has an update to make that needs no tick, after every
    // frame.
    updates: bool,
    made: std::collections::VecDeque<Made>,
    unheard: std::collections::VecDeque<DisplayedFrame>,
}

impl AnimatedApp {
    // The gauntlet at tier 12 on the Mate 20 X: the first frame takes 45 ms,
    // the next ones 8 ms while the phone runs at its launch clocks.
    fn launch(report: i64) -> Self {
        Self {
            pacer: FramePacer::default(),
            now: SETTLED,
            work: 45_000_000,
            gpu: 7_000_000,
            report,
            vsync: 0,
            asked: true,
            wake: i64::MAX,
            last_tick: None,
            due: false,
            updates: false,
            made: std::collections::VecDeque::new(),
            unheard: std::collections::VecDeque::new(),
        }
    }

    // The refresh before the callback at `now`.
    fn shows(&mut self) -> Refresh {
        let refresh = self.now - CALLBACK_AFTER_NS;
        let shown = self.made.pop_front_if(|frame| {
            frame.queued <= refresh - TAKEN_BEFORE_NS && frame.ready <= refresh - READY_BEFORE_NS
        });
        let margin = shown.map(|frame| refresh - TAKEN_BEFORE_NS - frame.ready);
        let behind = self.made.iter().filter(|frame| frame.queued < refresh);
        let queued_behind = behind.count();
        self.unheard.extend(shown.map(|frame| DisplayedFrame {
            shown_ns: refresh,
            present: ShownPresent {
                queued_behind,
                present_returned_ns: frame.queued,
            },
            margin_ns: refresh - TAKEN_BEFORE_NS - frame.ready,
        }));
        Refresh {
            shown: shown.map(|frame| frame.time),
            waited: margin.map(|margin| margin.div_euclid(VSYNC)),
        }
    }

    // One pass of the loop at `now`, as the event loop of Android makes it.
    fn passes(&mut self, now: i64) {
        let hears = |frame: &mut DisplayedFrame| now >= frame.shown_ns + self.report;
        while let Some(frame) = self.unheard.pop_front_if(hears) {
            self.pacer.record_displayed(&frame, VSYNC);
        }
        if let Some(tick) = self.pacer.tick_ns(now, self.last_tick, self.vsync, VSYNC) {
            self.last_tick = Some(tick);
            self.due = true;
        }
        if (self.due || self.updates)
            && self.credit_back(now).is_none()
            && self.pacer.begin_frame(now, self.vsync, VSYNC)
            && std::mem::take(&mut self.due)
        {
            let before = self.made.back().map_or(0, |frame| frame.queued);
            let queued = (now + self.work).max(before + 1_000_000);
            self.made.push_back(Made {
                time: self.last_tick.expect("a due frame has ticked"),
                queued,
                ready: queued + self.gpu,
            });
        }
        self.wake = self.next_wake(now).max(now + PASS_NS);
    }

    // When the renderer takes another frame, if it takes none at `now`.
    fn credit_back(&self, now: i64) -> Option<i64> {
        let mut in_flight = self.made.iter().rev().filter(|frame| frame.queued > now);
        in_flight
            .nth(FRAMES_IN_FLIGHT - 1)
            .map(|frame| frame.queued)
    }

    // When the loop wakes by itself after a pass at `now`: for the credit of a
    // due frame, for its slot, or for the next tick. It asks for the callback
    // of the next vsync where the pacer names no time.
    fn next_wake(&mut self, now: i64) -> i64 {
        let vsync = self.vsync;
        let own = if !self.due && !self.updates {
            let tick = self.pacer.early_tick(now, self.last_tick, vsync, VSYNC);
            tick.map(|tick| match tick {
                EarlyTick::Due(_) => now,
                EarlyTick::At(at) => at,
            })
        } else if let Some(back) = self.credit_back(now) {
            Some(back)
        } else {
            self.pacer.wake_ns(now, vsync, VSYNC)
        };
        let next = self
            .pacer
            .vsync_wake(now, vsync, VSYNC, FrameStartMode::Regular);
        let timer = match next {
            VsyncWake::Callback => {
                self.asked = true;
                None
            }
            VsyncWake::At(at) => Some(at),
        };
        own.into_iter()
            .chain(timer)
            .min()
            .map_or(i64::MAX, |at| at - TIMER_EARLY_NS)
    }

    // The callback of the vsync at `now`, which the loop hears if it asked.
    fn calls_back(&mut self) {
        if std::mem::take(&mut self.asked) {
            self.vsync = self.now;
            self.wake = self.now;
        }
    }

    // A refresh while the loop runs.
    fn refresh(&mut self) -> Refresh {
        let refresh = self.shows();
        self.calls_back();
        self.wake = self.wake.max(self.now + PASS_NS);
        let end = self.now + VSYNC;
        while self.wake < end {
            self.passes(self.wake);
        }
        self.now = end;
        refresh
    }

    // A refresh while the loop is blocked.
    fn refresh_blocked(&mut self) -> Refresh {
        let refresh = self.shows();
        self.calls_back();
        self.now += VSYNC;
        refresh
    }

    // `count` refreshes while nothing moves: the loop asks for no frame.
    fn rests(&mut self, count: usize) {
        for _ in 0..count {
            self.shows();
            self.now += VSYNC;
        }
        self.last_tick = Some(self.vsync);
        self.due = false;
        self.asked = false;
        self.wake = self.now;
    }

    fn refreshes(&mut self, count: usize) -> Vec<Refresh> {
        (0..count).map(|_| self.refresh()).collect()
    }
}

// The vsyncs between the times of the frames that `refreshes` showed one after
// the other; every refresh showed one.
fn steps(refreshes: &[Refresh]) -> Vec<i64> {
    let times: Vec<i64> = refreshes
        .iter()
        .map(|refresh| refresh.shown.expect("every refresh shows a new frame"))
        .collect();
    times
        .windows(2)
        .map(|pair| (pair[1] - pair[0] + VSYNC / 2) / VSYNC)
        .collect()
}

fn waited(refreshes: &[Refresh]) -> Vec<i64> {
    refreshes
        .iter()
        .map(|refresh| refresh.waited.expect("every refresh shows a new frame"))
        .collect()
}

// A launch that missed a vsync, and whose frames take 22 ms once the phone
// lowers its clocks.
fn launch_that_slows_down(report: i64) -> AnimatedApp {
    let mut app = AnimatedApp::launch(report);
    app.refresh();
    app.work = 8_000_000;
    app.refreshes(6);
    for _ in 0..3 {
        app.refresh_blocked();
    }
    let shown = app.refreshes(30);
    assert_eq!(waited(&shown[20..]), [1; 10], "{shown:?}");
    app.work = 22_000_000;
    app
}

// In the trace the loop heard of a refresh 35 ms after it.
const REPORTS: [i64; 2] = [2_000_000, 35_000_000];

// The refreshes of the first hold at two frames queued, [`FIRST_HOLD_NS`].
const HOLD_REFRESHES: usize = 240;

#[test]
fn a_launch_whose_frames_grew_longer_holds_two_queued_and_keeps_the_pace_of_its_animation() {
    for report in REPORTS {
        let mut app = launch_that_slows_down(report);
        let mut shown = app.refreshes(28);
        let periods = waited(&shown);
        assert!(
            periods[..6].contains(&0),
            "longer frames leave one queued: {periods:?}"
        );
        assert_eq!(periods[14..], [1; 14], "{periods:?}");
        shown.extend(app.refreshes(HOLD_REFRESHES));
        assert_eq!(app.pacer.current_level(), Some(Level::Buffered));
        shown.extend(app.refreshes(MISS_WINDOW));
        assert_eq!(
            app.pacer.current_level(),
            Some(Level::Shallow),
            "a hold without a late frame ends at one queued"
        );
        let periods = waited(&shown);
        assert_eq!(periods[periods.len() - 20..], [0; 20], "{periods:?}");
        let steps = steps(&shown);
        assert!(steps.iter().all(|step| *step == 1), "{steps:?}");
    }
}

// The gauntlet at tier 12 on a Galaxy Tab S7+: once its clocks fall, its frames
// keep little to spare with one of them queued. No refresh is lost until one
// frame takes much longer, and then again now and then.
#[test]
fn a_launch_whose_frames_keep_little_to_spare_loses_no_refresh_to_a_late_one() {
    for report in REPORTS {
        let mut app = AnimatedApp::launch(report);
        app.refresh();
        app.work = 8_000_000;
        app.refreshes(40);
        app.work = 22_000_000;
        let mut shown = app.refreshes(16);
        for _ in 0..HOLD_REFRESHES / 20 {
            app.work = 36_000_000;
            shown.push(app.refresh());
            app.work = 22_000_000;
            shown.extend(app.refreshes(39));
        }
        let steps = steps(&shown);
        assert!(steps.iter().all(|step| *step == 1), "{steps:?}");
        assert_eq!(
            app.pacer.current_level(),
            Some(Level::Buffered),
            "late frames keep two queued"
        );
    }
}

#[test]
fn frames_that_started_a_vsync_ahead_go_on_early_at_one_queued_without_a_lost_refresh() {
    for report in REPORTS {
        let mut app = launch_that_slows_down(report);
        app.work = 25_000_000;
        let shown = app.refreshes(400);
        assert_eq!(app.pacer.current_level(), Some(Level::Early));
        let periods = waited(&shown);
        assert_eq!(periods[380..], [0; 20], "{periods:?}");
        assert_eq!(steps(&shown), [1; 399], "each refresh shows the next vsync");
    }
}

#[test]
fn a_launch_whose_frames_grew_shorter_again_holds_two_queued() {
    for report in REPORTS {
        let mut app = launch_that_slows_down(report);
        app.refreshes(14);
        app.work = 4_000_000;
        let shown = app.refreshes(40);
        let periods = waited(&shown);
        assert!(
            periods[..8].contains(&2),
            "shorter frames leave three queued: {periods:?}"
        );
        assert_eq!(periods[30..], [1; 10], "{periods:?}");
        assert_eq!(steps(&shown), [1; 39], "each refresh shows the next vsync");
    }
}

#[test]
fn a_launch_that_holds_two_queued_loses_no_refresh_to_a_blocked_loop() {
    for report in REPORTS {
        let mut app = launch_that_slows_down(report);
        app.refreshes(16);
        for _ in 0..3 {
            let mut shown = vec![app.refresh_blocked()];
            shown.extend(app.refreshes(8));
            assert_eq!(steps(&shown), [1; 8], "{shown:?}");
            assert_eq!(waited(&shown[3..]), [1; 6], "{shown:?}");
        }
    }
}

// The timer for a slot can wake the loop right before the callback of the same
// vsync does. A frame that starts then without a tick changes nothing, and the
// refresh that waits for it shows no new frame.
#[test]
fn a_frame_that_starts_before_the_callback_of_its_vsync_has_its_tick() {
    for report in REPORTS {
        let mut app = launch_that_slows_down(report);
        app.updates = true;
        let shown = app.refreshes(28);
        assert_eq!(steps(&shown), [1; 27], "{shown:?}");
    }
}

// A loop that rested finds an empty queue: its first frame starts on its
// vsync, with its time.
#[test]
fn the_first_frame_after_a_rest_starts_on_its_vsync() {
    let mut app = launch_that_slows_down(REPORTS[1]);
    app.refreshes(16);
    app.rests(20);
    app.refresh();
    let vsync = app.now;
    app.refresh();
    let times: Vec<i64> = app.made.iter().map(|frame| frame.time).collect();
    assert_eq!(times, [vsync]);
}

#[test]
fn a_buffered_queue_that_keeps_missing_vsyncs_goes_unpaced() {
    let mut pacer = shallow();
    let now = missed_run(&mut pacer, SETTLED + VSYNC, 1);
    assert_eq!(level(&mut pacer, now), Some(Level::Buffered));
    let now = missed_run(&mut pacer, now + VSYNC, BUFFERED_MISSES - 1);
    assert_eq!(
        level(&mut pacer, now),
        Some(Level::Buffered),
        "a loop that keeps up misses a few"
    );
    let now = missed_run(&mut pacer, now + VSYNC, 1);
    assert_eq!(level(&mut pacer, now), Some(Level::Unpaced));
    assert!(pacer.begin_frame(now + VSYNC, now, VSYNC));
    assert!(pacer.begin_frame(now + VSYNC + 1, now, VSYNC));
    assert!(pacer.slot_open(now + VSYNC + 2, now, VSYNC));
}

#[test]
fn a_retried_buffered_queue_holds_through_the_misses_a_loop_that_keeps_up_makes() {
    let mut pacer = shallow();
    let now = missed_run(&mut pacer, SETTLED + VSYNC, 1);
    let now = missed_run(&mut pacer, now + VSYNC, BUFFERED_MISSES);
    assert_eq!(level(&mut pacer, now), Some(Level::Unpaced));
    let now = shown_run(&mut pacer, now + VSYNC, READY_FRAMES, 2);
    let back = shown_run(&mut pacer, now, FIRST_HOLD_NS / VSYNC + 1, 2);
    assert_eq!(level(&mut pacer, back), Some(Level::Buffered));
    let now = missed_run(&mut pacer, back, 2);
    assert_eq!(
        level(&mut pacer, now),
        Some(Level::Buffered),
        "a try again at two frames queued is not given up at its first miss"
    );
}

#[test]
fn the_level_below_is_tried_after_the_hold() {
    let mut pacer = buffered();
    let back = STUFFED + FIRST_HOLD_NS;
    assert_eq!(level(&mut pacer, back - 1), Some(Level::Buffered));
    assert_eq!(level(&mut pacer, back), Some(Level::Shallow));
    let failed = missed_run(&mut pacer, back, 1);
    assert_eq!(level(&mut pacer, failed), Some(Level::Buffered));
    assert_eq!(
        level(&mut pacer, failed + FIRST_HOLD_NS),
        Some(Level::Shallow),
        "a level failing for the first time does not lengthen the hold"
    );
}

// A frame that the display showed at `shown_ns` and that kept `margin_ns`.
fn displayed(shown_ns: i64, margin_ns: i64) -> DisplayedFrame {
    DisplayedFrame {
        shown_ns,
        present: ShownPresent {
            queued_behind: 1,
            present_returned_ns: shown_ns - margin_ns,
        },
        margin_ns,
    }
}

/// Shows `count` frames one vsync apart from `start` with a margin of
/// `margin_ns`, and returns the vsync after the last.
fn margin_run(pacer: &mut FramePacer, start: i64, count: i64, margin_ns: i64) -> i64 {
    for frame in 0..count {
        pacer.record_displayed(&displayed(start + frame * VSYNC, margin_ns), VSYNC);
    }
    start + count * VSYNC
}

const ROOM_FRAMES: i64 = ROOM_WINDOW as i64;

#[test]
fn frames_at_two_queued_go_to_one_once_none_came_late_for_a_hold() {
    let kept = |spare| VSYNC + spare;
    let early = -VSYNC * EARLY_START_TENTHS / 10;
    for (margin, below) in [
        (kept(SHALLOW_ROOM_NS), Level::Shallow),
        (kept(SHALLOW_ROOM_NS - 1), Level::Early),
        (kept(early), Level::Early),
    ] {
        let mut pacer = buffered();
        let hold = FIRST_HOLD_NS / VSYNC;
        let late = margin_run(&mut pacer, STUFFED, hold / 2, margin);
        let now = margin_run(&mut pacer, late, 1, kept(early - 1));
        let now = margin_run(&mut pacer, now, hold - 1, margin);
        assert!(now > STUFFED + FIRST_HOLD_NS);
        assert_eq!(
            level(&mut pacer, late + FIRST_HOLD_NS - 1),
            Some(Level::Buffered),
            "a frame that one queued would have shown late starts the hold again"
        );
        assert_eq!(level(&mut pacer, late + FIRST_HOLD_NS), Some(below));
    }
}

// A compositor that took frames and holds them, as the Mi TV Stick's does after
// a launch: the margin before its latch says nothing about those.
fn held_by_the_compositor(shown_ns: i64, margin_ns: i64, held: i64) -> DisplayedFrame {
    let mut frame = displayed(shown_ns, margin_ns);
    frame.present.present_returned_ns -= 25_000_000 + held * VSYNC;
    frame
}

#[test]
fn frames_that_the_compositor_holds_count_as_queued() {
    for (margin, held, below) in [
        (-9_000_000, 2, Level::Shallow),
        (9_000_000, 1, Level::Shallow),
        (-9_000_000, 1, Level::Buffered),
    ] {
        let mut pacer = buffered();
        for frame in 0..=FIRST_HOLD_NS / VSYNC + 1 {
            let vsync = STUFFED + frame * VSYNC;
            pacer.record_displayed(&held_by_the_compositor(vsync, margin, held), VSYNC);
            level(&mut pacer, vsync);
        }
        assert_eq!(pacer.current_level(), Some(below), "{margin} {held}");
    }
}

// Runs a second at two frames queued, every frame with `queued_behind` presents
// behind it and `spare_ns` until the first start is given up and `shorter_ns`
// from then on. Returns how many were given up.
fn starts_given_up(queued_behind: usize, spare_ns: i64, shorter_ns: i64) -> (i64, FramePacer) {
    let mut pacer = buffered();
    let mut given_up = 0;
    let mut vsync = margin_run(&mut pacer, STUFFED, 1, spare_ns);
    for _ in 0..60 {
        let spare = if given_up == 0 { spare_ns } else { shorter_ns };
        let mut frame = displayed(vsync, spare);
        frame.present.queued_behind = queued_behind;
        pacer.record_displayed(&frame, VSYNC);
        given_up += i64::from(!begin_at(&mut pacer, vsync));
        vsync += VSYNC;
    }
    (given_up, pacer)
}

// The Mi TV Stick after a second start: three presents queue behind each frame,
// which keeps 25 ms with a frame less in the queue too. That one only waited
// for the GPU.
#[test]
fn a_frame_that_only_waits_for_the_gpu_leaves_the_queue() {
    let spare = VSYNC * 3 / 2;
    let (given_up, pacer) = starts_given_up(3, spare, spare);
    assert_eq!(given_up, 1, "one queue shorter by a frame is tried");
    assert_eq!(slot_opens_before(&pacer, STUFFED + 61 * VSYNC), 1);

    assert_eq!(
        starts_given_up(2, spare, spare).0,
        0,
        "two behind are meant"
    );
}

#[test]
fn a_queue_that_leaves_less_than_a_period_when_shorter_is_filled_again() {
    let (given_up, pacer) = starts_given_up(3, VSYNC * 3 / 2, VSYNC / 2);
    assert_eq!(given_up, 1);
    assert!(
        slot_opens_before(&pacer, STUFFED + 61 * VSYNC) > 1,
        "frames start vsyncs ahead"
    );
}

// Frames that wait about two periods behind the shown one are three queued now
// and then. A drain would leave most of them less than a period.
#[test]
fn frames_that_keep_about_two_periods_stay_in_a_queue_of_two() {
    let mut pacer = buffered();
    let mut vsync = margin_run(&mut pacer, STUFFED, 1, VSYNC * 3 / 2);
    for frame in 0..100 {
        let spare = if frame % 12 == 0 { -500_000 } else { 500_000 };
        vsync = margin_run(&mut pacer, vsync, 1, 2 * VSYNC + spare);
        assert!(begin_at(&mut pacer, vsync), "frame {frame} starts");
    }
}

// An app that animates for twelve frames twice a second. The first frames
// after each rest find the queue empty.
#[test]
fn an_app_that_animates_now_and_then_goes_to_one_frame_queued() {
    let mut pacer = buffered();
    let mut vsync = STUFFED;
    while vsync < STUFFED + FIRST_HOLD_NS {
        vsync += 30 * VSYNC;
        let filled = margin_run(&mut pacer, vsync, 8, VSYNC / 2);
        let rest = margin_run(&mut pacer, filled, 4, VSYNC * 3 / 2);
        level(&mut pacer, rest);
    }
    assert_eq!(pacer.current_level(), Some(Level::Shallow));
}

/// How long before the vsync at `vsync` the slot of a frame that waits opens,
/// in whole milliseconds.
fn slot_opens_before(pacer: &FramePacer, vsync: i64) -> i64 {
    (0..VSYNC / 1_000_000)
        .rev()
        .find(|ms| {
            let now = vsync - ms * 1_000_000;
            pacer.slot_open(now, vsync - VSYNC, VSYNC)
        })
        .expect("the slot opens before its vsync")
}

/// Shows `count` frames at one queued from `start` with a margin of
/// `margin_ns`, and starts one on the vsync after the last, which it returns.
fn one_queued_run(pacer: &mut FramePacer, start: i64, count: i64, margin_ns: i64) -> i64 {
    let vsync = margin_run(pacer, start, count, margin_ns);
    assert!(begin_at(pacer, vsync));
    vsync
}

// The gauntlet at tier 3 on the Mi TV Stick: with one frame queued the GPU ends
// 11 ms after the compositor took the frame, in 60 of 60 frames.
#[test]
fn frames_whose_gpu_work_outlasts_the_latch_start_a_third_of_a_period_sooner() {
    let mut pacer = shallow();
    let vsync = one_queued_run(&mut pacer, SETTLED + VSYNC, 60, -10_900_000);
    assert_eq!(slot_opens_before(&pacer, vsync + VSYNC), 6);
    let sooner = VSYNC * EARLY_START_TENTHS / 10;
    let wake = pacer.wake_ns(vsync + VSYNC / 2, vsync, VSYNC);
    assert_eq!(wake, Some(vsync + VSYNC - sooner));
    assert!(pacer.begin_frame(vsync + VSYNC - sooner, vsync, VSYNC));
    assert!(
        !begin_at(&mut pacer, vsync + VSYNC),
        "the frame that started early took the slot of this vsync"
    );
}

#[test]
fn the_frame_clock_of_early_frames_ticks_as_their_slot_opens() {
    let sooner = VSYNC * EARLY_START_TENTHS / 10;
    let mut pacer = shallow();
    let last = Some(SETTLED);
    let on_vsync = pacer.early_tick(SETTLED + VSYNC - sooner, last, SETTLED, VSYNC);
    assert_eq!(on_vsync, None, "the vsync callback ticks");

    let vsync = one_queued_run(&mut pacer, SETTLED + VSYNC, 60, -10_900_000);
    let next = vsync + VSYNC;
    let opens = EarlyTick::At(next - sooner);
    let waiting = pacer.early_tick(vsync + VSYNC / 2, Some(vsync), vsync, VSYNC);
    assert_eq!(waiting, Some(opens));
    let due = pacer.early_tick(next - sooner, Some(vsync), vsync, VSYNC);
    assert_eq!(due, Some(EarlyTick::Due(next)));
    let ticked = pacer.early_tick(next - sooner, Some(next), vsync, VSYNC);
    assert_eq!(ticked, Some(EarlyTick::At(next + VSYNC - sooner)));

    let called = next + 100_000;
    assert_eq!(
        pacer.early_tick(called, Some(next), called, VSYNC),
        Some(EarlyTick::At(called + VSYNC - sooner)),
        "the callback of a vsync that has ticked does not tick again"
    );
    assert_eq!(
        pacer.early_tick(vsync + 7 * VSYNC, Some(vsync), vsync, VSYNC),
        None,
        "after a rest the callback ticks first"
    );
}

#[test]
fn early_frames_ask_for_the_callback_of_every_fifth_vsync() {
    let mut pacer = shallow();
    let regular = FrameStartMode::Regular;
    assert_eq!(
        pacer.vsync_wake(SETTLED + VSYNC / 2, SETTLED, VSYNC, regular),
        VsyncWake::Callback,
        "frames start on the vsync"
    );

    let vsync = one_queued_run(&mut pacer, SETTLED + VSYNC, 60, -10_900_000);
    let sooner = VSYNC * EARLY_START_TENTHS / 10;
    let mut ticked = vsync;
    for refresh in 1..=5 {
        let slot = vsync + refresh * VSYNC;
        let due = pacer.early_tick(slot - sooner, Some(ticked), vsync, VSYNC);
        assert_eq!(due, Some(EarlyTick::Due(slot)));
        ticked = slot;
        let wake = pacer.vsync_wake(slot - sooner + 100_000, vsync, VSYNC, regular);
        let next = match refresh {
            5 => VsyncWake::Callback,
            _ => VsyncWake::At(slot + VSYNC - sooner),
        };
        assert_eq!(wake, next, "after the frame {refresh} vsyncs on");
    }
    assert_eq!(
        pacer.vsync_wake(vsync, 0, VSYNC, regular),
        VsyncWake::Callback,
        "no vsync is known"
    );
}

// The pacer and the last vsync outlive a shell, and the first frame of the
// next one waits for no slot: a timer at a slot would start nothing.
#[test]
fn the_first_frame_of_a_new_shell_keeps_the_callback_of_the_vsync() {
    let mut pacer = shallow();
    let vsync = one_queued_run(&mut pacer, SETTLED + VSYNC, 60, -10_900_000);
    let soon = vsync + VSYNC / 2;
    let wakes = [FrameStartMode::Regular, FrameStartMode::Initial]
        .map(|mode| pacer.vsync_wake(soon, vsync, VSYNC, mode));
    let slot = vsync + VSYNC - VSYNC * EARLY_START_TENTHS / 10;
    assert_eq!(wakes, [VsyncWake::At(slot), VsyncWake::Callback]);
}

// The feed at tier 12 on the Mate 20 X.
#[test]
fn frames_that_keep_ten_milliseconds_start_on_the_vsync() {
    let mut pacer = shallow();
    let vsync = one_queued_run(&mut pacer, SETTLED + VSYNC, 60, 10_000_000);
    assert_eq!(slot_opens_before(&pacer, vsync + VSYNC), 1);
    assert_eq!(pacer.wake_ns(vsync + VSYNC / 2, vsync, VSYNC), None);
}

#[test]
fn a_margin_near_the_bound_keeps_the_start_it_has() {
    let sooner = VSYNC * EARLY_START_TENTHS / 10;
    let mut pacer = shallow();
    let vsync = one_queued_run(
        &mut pacer,
        SETTLED + VSYNC,
        2 * ROOM_FRAMES,
        SHALLOW_ROOM_NS,
    );
    assert_eq!(level(&mut pacer, vsync), Some(Level::Shallow));
    let vsync = one_queued_run(&mut pacer, vsync, 2 * ROOM_FRAMES, SHALLOW_ROOM_NS - 1);
    assert_eq!(level(&mut pacer, vsync), Some(Level::Early));
    let kept = sooner + 2 * SHALLOW_ROOM_NS;
    let vsync = one_queued_run(&mut pacer, vsync, 2 * ROOM_FRAMES, kept - 1);
    assert_eq!(level(&mut pacer, vsync), Some(Level::Early));
    let vsync = one_queued_run(&mut pacer, vsync, 2 * ROOM_FRAMES, kept);
    assert_eq!(level(&mut pacer, vsync), Some(Level::Shallow));
}

// The same frames with two more presents behind each of them.
fn waiting_run(pacer: &mut FramePacer, start: i64, count: i64, margin_ns: i64) -> i64 {
    for frame in 0..count {
        let mut shown = displayed(start + frame * VSYNC, margin_ns);
        shown.present.queued_behind = 2;
        pacer.record_displayed(&shown, VSYNC);
    }
    start + count * VSYNC
}

// The Mi TV Stick after its launch: frames on the vsync keep 8 to 14 ms, less
// than a period, and take two and a half from their present to the screen.
#[test]
fn frames_that_take_two_periods_to_the_screen_start_early_in_a_shorter_queue() {
    let mut pacer = shallow();
    let vsync = waiting_run(&mut pacer, SETTLED + VSYNC, DRAIN_FRAMES - 1, 8_000_000);
    assert!(begin_at(&mut pacer, vsync));
    assert_eq!(pacer.current_level(), Some(Level::Shallow));

    let vsync = waiting_run(&mut pacer, vsync, 1, 8_000_000);
    assert!(!begin_at(&mut pacer, vsync), "the queue drains by a frame");
    assert_eq!(pacer.current_level(), Some(Level::Early));

    let vsync = one_queued_run(&mut pacer, vsync, 2 * ROOM_FRAMES, -4_000_000);
    assert_eq!(pacer.current_level(), Some(Level::Early));
    assert_eq!(slot_opens_before(&pacer, vsync + VSYNC), 6);
}

#[test]
fn a_miss_of_early_frames_holds_the_vsync_before_they_start_early_again() {
    // On the vsync a shorter queue would leave the last ones just too little.
    for kept in [8_000_000, VSYNC + SHALLOW_ROOM_NS - 1] {
        let mut pacer = shallow();
        let vsync = waiting_run(&mut pacer, SETTLED + VSYNC, DRAIN_FRAMES, kept);
        assert_eq!(level(&mut pacer, vsync), Some(Level::Early));

        // The late frame leaves the later ones a period longer in the queue.
        let mut missed = missed_run(&mut pacer, vsync, 1);
        for hold in [FIRST_HOLD_NS, 4 * FIRST_HOLD_NS] {
            assert_eq!(level(&mut pacer, missed), Some(Level::Shallow));
            let vsync = waiting_run(&mut pacer, missed + VSYNC, hold / VSYNC - 1, kept);
            assert!(begin_at(&mut pacer, vsync), "the queue stays as it is");
            assert_eq!(pacer.current_level(), Some(Level::Shallow));

            let vsync = waiting_run(&mut pacer, vsync, DRAIN_FRAMES + 1, kept);
            assert_eq!(level(&mut pacer, vsync), Some(Level::Early));
            missed = missed_run(&mut pacer, vsync, 1);
        }
    }
}

// The Mi TV Stick in a launch whose compositor takes 21 ms: the GPU's work ends
// 16 ms after the present, so the time after it says nothing about a frame held.
#[test]
fn frames_that_the_compositor_may_have_held_neither_fill_nor_drain_a_queue_of_two() {
    for margin in [VSYNC - 1_000_000, VSYNC + 1_000_000] {
        let mut pacer = buffered();
        let mut vsync = margin_run(&mut pacer, STUFFED, 1, VSYNC);
        assert!(begin_at(&mut pacer, vsync));
        let opens = slot_opens_before(&pacer, vsync + VSYNC);
        for _ in 0..120 {
            let mut shown = displayed(vsync, margin);
            shown.present.present_returned_ns -= 37_000_000;
            pacer.record_displayed(&shown, VSYNC);
            vsync += VSYNC;
            assert!(begin_at(&mut pacer, vsync), "no slot is given up");
            assert_eq!(slot_opens_before(&pacer, vsync + VSYNC), opens);
        }
    }
}

#[test]
fn missed_vsyncs_move_early_frames_up_level_by_level() {
    let mut pacer = shallow();
    let vsync = one_queued_run(&mut pacer, SETTLED + VSYNC, ROOM_FRAMES, -4_000_000);
    assert_eq!(level(&mut pacer, vsync), Some(Level::Early));
    let now = missed_run(&mut pacer, vsync, 1);
    assert_eq!(level(&mut pacer, now), Some(Level::Shallow));
    let now = missed_run(&mut pacer, now + VSYNC, 1);
    assert_eq!(level(&mut pacer, now), Some(Level::Buffered));
}

#[test]
fn once_one_frame_queued_missed_vsyncs_room_at_two_waits_for_the_hold() {
    let mut pacer = shallow();
    let failed = missed_run(&mut pacer, SETTLED + VSYNC, 1);
    assert_eq!(level(&mut pacer, failed), Some(Level::Buffered));
    let now = margin_run(
        &mut pacer,
        failed + VSYNC,
        ROOM_FRAMES,
        VSYNC + 2 * SHALLOW_ROOM_NS,
    );
    assert_eq!(level(&mut pacer, now), Some(Level::Buffered));
}

#[test]
fn a_retry_that_fails_soon_waits_four_times_as_long_for_the_next() {
    let mut pacer = buffered();
    let back = STUFFED + FIRST_HOLD_NS;
    assert_eq!(level(&mut pacer, back), Some(Level::Shallow));
    let failed = missed_run(&mut pacer, back, 1);
    let retry = failed + FIRST_HOLD_NS;
    assert_eq!(level(&mut pacer, retry), Some(Level::Shallow));
    let failed_again = missed_run(&mut pacer, retry, 1);
    assert_eq!(level(&mut pacer, failed_again), Some(Level::Buffered));
    assert_eq!(
        level(&mut pacer, failed_again + 4 * FIRST_HOLD_NS - 1),
        Some(Level::Buffered)
    );
    assert_eq!(
        level(&mut pacer, failed_again + 4 * FIRST_HOLD_NS),
        Some(Level::Shallow)
    );
}

#[test]
fn a_level_that_held_for_a_while_waits_the_first_hold_again() {
    let mut pacer = shallow();
    let failed = missed_run(&mut pacer, SETTLED + VSYNC, 1);
    assert_eq!(
        level(&mut pacer, failed + FIRST_HOLD_NS),
        Some(Level::Shallow)
    );
}

#[test]
fn an_unpaced_loop_comes_down_only_once_its_hold_is_over_and_the_queue_is_full() {
    let mut pacer = shallow();
    let now = missed_run(&mut pacer, SETTLED + VSYNC, 1);
    let now = missed_run(&mut pacer, now + VSYNC, BUFFERED_MISSES);
    assert_eq!(level(&mut pacer, now), Some(Level::Unpaced));
    let now = shown_run(&mut pacer, now + VSYNC, READY_FRAMES, 2);
    assert_eq!(
        level(&mut pacer, now),
        Some(Level::Unpaced),
        "a full queue waits for the hold"
    );
    let over = shown_run(&mut pacer, now, FIRST_HOLD_NS / VSYNC + 1, 2);
    assert_eq!(level(&mut pacer, over), Some(Level::Buffered));
    assert_eq!(
        level(&mut pacer, over + FIRST_HOLD_NS),
        Some(Level::Shallow)
    );
}

#[test]
fn a_shown_frame_counts_the_presents_queued_behind_it() {
    let mut log = PresentLog::default();
    for id in 0..4 {
        log.record(id, i64::from(id) * VSYNC);
    }
    assert_eq!(
        log.shown(0, VSYNC * 5 / 2),
        Some(ShownPresent {
            queued_behind: 2,
            present_returned_ns: 0
        }),
        "presents 1 and 2 had returned by then; 3 had not"
    );
    assert_eq!(log.shown(0, 0), None, "a reported frame is forgotten");
    assert_eq!(
        log.shown(3, 4 * VSYNC),
        Some(ShownPresent {
            queued_behind: 0,
            present_returned_ns: 3 * VSYNC
        })
    );
}

#[test]
fn a_present_log_forgets_the_oldest_beyond_its_capacity() {
    let mut log = PresentLog::default();
    let capacity = u32::try_from(PRESENT_LOG).expect("the log is small");
    for id in 0..=capacity {
        log.record(id, i64::from(id));
    }
    assert_eq!(log.shown(0, i64::MAX), None);
    assert_eq!(log.shown(1, 1).map(|shown| shown.queued_behind), Some(0));
}

#[test]
fn the_current_level_reports_the_level_without_stepping_it() {
    let mut pacer = FramePacer::default();
    assert_eq!(
        pacer.current_level(),
        None,
        "no level before a frame is shown"
    );

    pacer.record_shown(0, Queued::exactly(3), VSYNC);
    assert_eq!(pacer.current_level(), Some(Level::Buffered));

    let mut pacer = buffered();
    assert_eq!(pacer.current_level(), Some(Level::Buffered));
    assert_eq!(
        pacer.current_level(),
        Some(Level::Buffered),
        "reading the level does not start the try one level down"
    );
    assert_eq!(
        level(&mut pacer, STUFFED + FIRST_HOLD_NS),
        Some(Level::Shallow)
    );
    assert_eq!(pacer.current_level(), Some(Level::Shallow));
}

#[test]
fn an_unpaced_loop_starts_every_due_frame_at_once() {
    let (mut pacer, now) = unpaced();
    let vsync = now + VSYNC;
    for frame in 0..60 {
        let now = vsync + frame * 4_000_000;
        assert!(pacer.slot_open(now, vsync, VSYNC));
        assert_eq!(pacer.idle_wake_ns(now), None);
        assert!(pacer.begin_frame(now, vsync, VSYNC));
    }
}

#[test]
fn an_unpaced_loop_waits_for_the_vsync_after_a_frame_that_changed_nothing() {
    let (mut pacer, now) = unpaced();
    let vsync = now + VSYNC;
    let drawn = vsync + 4_000_000;
    pacer.note_empty_frame(drawn, vsync, VSYNC);
    assert_eq!(pacer.idle_wake_ns(drawn), Some(vsync + VSYNC));
    assert!(!pacer.slot_open(drawn, vsync, VSYNC));
    assert!(!pacer.begin_frame(drawn, vsync, VSYNC));

    let next = vsync + VSYNC;
    assert_eq!(pacer.idle_wake_ns(next), None);
    assert!(pacer.begin_frame(next, next, VSYNC));

    pacer.note_empty_frame(next, next, VSYNC);
    pacer.note_visual_work();
    assert!(
        pacer.begin_frame(next, next, VSYNC),
        "new visual work ends the wait"
    );
}

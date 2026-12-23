use super::*;

const VSYNC: i64 = 16_666_667;

/// [`SHALLOW_MISSES_TO_RISE`] as a count of misses to run.
const SHALLOW_MISSES: i64 = SHALLOW_MISSES_TO_RISE as i64;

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

/// A pacer settled at one frame queued, the last frame shown at [`SETTLED`].
fn shallow() -> FramePacer {
    let mut pacer = buffered();
    assert_eq!(
        pacer.level(STUFFED + FIRST_HOLD_NS, VSYNC),
        Some(Level::Shallow)
    );
    pacer.record_shown(SETTLED, 1, VSYNC);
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
        pacer.record_shown(start + frame * VSYNC, queued_behind, VSYNC);
    }
    start + count * VSYNC
}

/// Records one frame shown at `start`, then `misses` more two vsyncs apart,
/// and returns when the last was shown.
fn missed_run(pacer: &mut FramePacer, start: i64, misses: i64) -> i64 {
    pacer.record_shown(start, 1, VSYNC);
    for miss in 1..=misses {
        pacer.record_shown(start + 2 * VSYNC * miss, 1, VSYNC);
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
    pacer.record_shown(VSYNC, 2, VSYNC);
    assert_eq!(level(&mut pacer, VSYNC), Some(Level::Buffered));
    assert!(begin_at(&mut pacer, 2 * VSYNC));
    assert!(!pacer.begin_frame(2 * VSYNC + VSYNC / 2, 2 * VSYNC, VSYNC));
}

// A display that shows a frame a vsync and a loop that starts one as soon as
// it may: the frames made before the first one is shown fill the swapchain,
// and the launch drains them to two.
#[test]
fn a_launch_drains_the_queue_its_first_frames_filled_to_two() {
    let mut pacer = FramePacer::default();
    let mut queued = 3;
    let mut deepest = Vec::new();
    for vsync in 1..=64 {
        let now = vsync * VSYNC;
        pacer.record_shown(now, queued, VSYNC);
        queued -= 1;
        for wake in [100_000, VSYNC / 2] {
            queued += u32::from(queued < 3 && pacer.begin_frame(now + wake, now, VSYNC));
        }
        deepest.push(queued);
    }
    assert_eq!(
        deepest[..2],
        [3, 3],
        "the display has not shown three frames yet"
    );
    assert!(
        deepest[3..].iter().all(|queued| *queued == 2),
        "{deepest:?}"
    );
}

#[test]
fn an_unpaced_loop_that_keeps_up_with_a_shallow_queue_is_paced_at_one_frame_queued() {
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
        assert_eq!(pacer.current_level(), Some(Level::Shallow));
        assert!(!pacer.begin_frame(now + VSYNC / 2, now, VSYNC));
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
fn a_launch_does_not_fill_a_queue_shorter_than_two() {
    let mut pacer = FramePacer::default();
    let now = shown_run(&mut pacer, 0, READY_FRAMES - 1, 1);
    assert!(begin_at(&mut pacer, now));
    assert!(!pacer.begin_frame(now + VSYNC / 2, now, VSYNC));
}

#[test]
fn a_launch_refills_the_frame_a_late_one_took_out_of_its_queue() {
    let mut pacer = FramePacer::default();
    let now = shown_run(&mut pacer, 0, 8, 1);
    let now = missed_run(&mut pacer, now + VSYNC, 1);
    pacer.record_shown(now + VSYNC, 1, VSYNC);
    let now = now + VSYNC;
    assert_eq!(pacer.current_level(), Some(Level::Buffered));
    assert!(begin_at(&mut pacer, now));
    assert!(pacer.begin_frame(now + VSYNC / 2, now, VSYNC));
    let now = shown_run(&mut pacer, now + VSYNC, 8, 2);
    assert!(begin_at(&mut pacer, now));
    assert!(!pacer.begin_frame(now + VSYNC / 2, now, VSYNC));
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

#[test]
fn a_launch_whose_frames_keep_a_period_to_spare_goes_to_one_frame_queued() {
    let mut pacer = FramePacer::default();
    let roomy = Some(VSYNC + SHALLOW_ROOM_NS);
    let now = margin_run(&mut pacer, 0, READY_FRAMES - 1, roomy);
    assert_eq!(level(&mut pacer, now), Some(Level::Buffered));
    let now = margin_run(&mut pacer, now, 1, roomy);
    assert_eq!(level(&mut pacer, now), Some(Level::Shallow));
}

// A loop whose queue holds one frame keeps up. The display then misses a
// refresh: it shows the frame before again, and every later frame a vsync
// later, with one more queued behind it. A paced loop gives up a slot, and
// the frames after reach the screen as soon as before.
#[test]
fn a_frame_the_display_adds_to_a_shallow_queue_is_drained() {
    let (mut pacer, now) = unpaced();
    let now = shown_run(&mut pacer, now + VSYNC, READY_FRAMES, 1);
    assert!(begin_at(&mut pacer, now));
    let now = shown_run(&mut pacer, now + VSYNC, HISTORY as i64, 2);
    assert!(
        !begin_at(&mut pacer, now),
        "the slot is given up for the frame the display added"
    );
    assert_eq!(pacer.current_level(), Some(Level::Shallow));
}

#[test]
fn an_unpaced_loop_that_fills_the_queue_is_paced_at_two_frames_queued() {
    // A window that kept up, the last frame with `last` queued behind it.
    let kept_up = |last| {
        let full = FULL_HISTORY as i64;
        let (mut pacer, now) = unpaced();
        let now = shown_run(&mut pacer, now + VSYNC, READY_FRAMES - full, 1);
        let now = shown_run(&mut pacer, now, full - 1, 3);
        let now = shown_run(&mut pacer, now, 1, last);
        (pacer, now)
    };
    let (mut pacer, now) = kept_up(1);
    assert_eq!(
        level(&mut pacer, now),
        Some(Level::Shallow),
        "a queue that fell to one has not stayed ahead of the display"
    );
    let (mut pacer, now) = kept_up(3);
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
        shallow_at - HISTORY as i64 * VSYNC,
        HISTORY as i64,
        2,
    );
    assert!(!begin_at(&mut pacer, shallow_at));
    assert_eq!(pacer.current_level(), Some(Level::Shallow));
    pacer.record_shown(shallow_at + VSYNC, 1, VSYNC);
    assert!(begin_at(&mut pacer, shallow_at + VSYNC));
    assert!(!pacer.begin_frame(shallow_at + VSYNC * 3 / 2, shallow_at + VSYNC, VSYNC));
}

#[test]
fn an_unpaced_loop_with_an_intermittently_two_deep_queue_drains_to_one() {
    let (mut pacer, risen) = unpaced();
    let mut drained = false;
    for frame in 0..READY_FRAMES + HISTORY as i64 {
        let now = risen + (frame + 1) * VSYNC;
        let depth = if frame % (FULL_HISTORY as i64 - 1) == 0 {
            1
        } else {
            2
        };
        pacer.record_shown(now, depth, VSYNC);
        let started = begin_at(&mut pacer, now);
        if frame < MISS_WINDOW as i64 - 1 {
            assert!(started);
            assert!(pacer.begin_frame(now + VSYNC / 2, now, VSYNC));
            assert_eq!(pacer.current_level(), Some(Level::Unpaced));
        } else {
            assert_eq!(pacer.current_level(), Some(Level::Shallow));
            drained |= !started;
        }
    }
    assert!(
        drained,
        "a slot is given up once three frames had two behind"
    );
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
                pacer.record_shown(now, depth, VSYNC);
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
            pacer.record_shown(now, 2, VSYNC);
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
    let now = shown_run(&mut pacer, SETTLED + VSYNC, 3, 2);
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
    let now = shown_run(&mut pacer, SETTLED + VSYNC, 2, 2);
    let now = shown_run(&mut pacer, now, 1, 1);
    assert!(begin_at(&mut pacer, now));
}

#[test]
fn frames_shown_long_ago_say_nothing_about_the_queue_now() {
    let mut pacer = shallow();
    let now = shown_run(&mut pacer, SETTLED + VSYNC, 3, 2);
    assert!(begin_at(&mut pacer, now + SHOWN_FRESH_VSYNCS * VSYNC));
}

#[test]
fn slots_are_given_up_at_least_half_a_second_apart() {
    let mut pacer = shallow();
    let now = shown_run(&mut pacer, SETTLED + VSYNC, 3, 2);
    assert!(!begin_at(&mut pacer, now));
    let soon = shown_run(&mut pacer, now, 3, 2);
    assert!(begin_at(&mut pacer, soon));
    let later = shown_run(&mut pacer, now + SKIP_SPACING_NS, 3, 2);
    assert!(!begin_at(&mut pacer, later));
}

#[test]
fn a_shallow_queue_holds_through_a_few_missed_vsyncs_then_buffers_a_frame() {
    let mut pacer = shallow();
    let now = shown_run(&mut pacer, SETTLED + VSYNC, 30, 1);
    assert_eq!(level(&mut pacer, now), Some(Level::Shallow));
    let now = missed_run(&mut pacer, now, SHALLOW_MISSES - 1);
    assert_eq!(
        level(&mut pacer, now),
        Some(Level::Shallow),
        "a few late frames are held through"
    );
    let now = missed_run(&mut pacer, now + VSYNC, 1);
    assert_eq!(level(&mut pacer, now), Some(Level::Buffered));
}

#[test]
fn a_buffered_queue_starts_an_extra_frame_while_it_holds_fewer_than_two() {
    let mut pacer = buffered();
    let now = shown_run(&mut pacer, STUFFED, 1, 1);
    assert!(begin_at(&mut pacer, now));
    assert!(
        pacer.begin_frame(now + VSYNC / 2, now, VSYNC),
        "a queue one frame deep takes a second frame in the same slot"
    );
    assert!(
        !pacer.begin_frame(now + VSYNC * 3 / 4, now, VSYNC),
        "and only one until the display reports it"
    );
    let now = shown_run(&mut pacer, now, 1, 2);
    assert!(begin_at(&mut pacer, now));
    assert!(
        !pacer.begin_frame(now + VSYNC / 2, now, VSYNC),
        "two deep is enough"
    );
}

#[test]
fn a_buffered_queue_that_keeps_missing_vsyncs_goes_unpaced() {
    let mut pacer = shallow();
    let now = missed_run(&mut pacer, SETTLED + VSYNC, SHALLOW_MISSES);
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
    let now = missed_run(&mut pacer, SETTLED + VSYNC, SHALLOW_MISSES);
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
    let failed = missed_run(&mut pacer, back, SHALLOW_MISSES);
    assert_eq!(level(&mut pacer, failed), Some(Level::Buffered));
    assert_eq!(
        level(&mut pacer, failed + FIRST_HOLD_NS),
        Some(Level::Shallow),
        "a level failing for the first time does not lengthen the hold"
    );
}

/// Records `count` frames shown two queued behind from `start`, each with
/// `margin` reported, and returns the vsync after the last.
fn margin_run(pacer: &mut FramePacer, start: i64, count: i64, margin: Option<i64>) -> i64 {
    for frame in 0..count {
        pacer.record_shown(start + frame * VSYNC, 2, VSYNC);
        pacer.record_present_margin(2, margin);
    }
    start + count * VSYNC
}

const ROOM_FRAMES: i64 = ROOM_WINDOW as i64;

#[test]
fn frames_at_two_queued_with_a_period_to_spare_go_to_one_before_the_hold_ends() {
    let mut pacer = buffered();
    let roomy = Some(VSYNC + SHALLOW_ROOM_NS);
    let now = margin_run(&mut pacer, STUFFED, ROOM_FRAMES - 1, roomy);
    assert_eq!(
        level(&mut pacer, now),
        Some(Level::Buffered),
        "too few frames to tell"
    );
    let now = margin_run(&mut pacer, now, 1, roomy);
    assert!(now < STUFFED + FIRST_HOLD_NS);
    assert_eq!(level(&mut pacer, now), Some(Level::Shallow));
}

#[test]
fn frames_at_two_queued_without_room_for_one_keep_the_hold() {
    for margin in [Some(VSYNC + SHALLOW_ROOM_NS - 1), None] {
        let mut pacer = buffered();
        let now = margin_run(&mut pacer, STUFFED, 2 * ROOM_FRAMES, margin);
        assert_eq!(
            level(&mut pacer, now),
            Some(Level::Buffered),
            "{margin:?} leaves a frame at one queued too little room"
        );
        assert_eq!(
            level(&mut pacer, STUFFED + FIRST_HOLD_NS),
            Some(Level::Shallow)
        );
    }
}

#[test]
fn a_tenth_of_tight_frames_does_not_hold_two_back() {
    let mut pacer = buffered();
    let tight = Some(VSYNC);
    let roomy = Some(VSYNC + SHALLOW_ROOM_NS);
    let now = margin_run(&mut pacer, STUFFED, ROOM_FRAMES / 10, tight);
    let now = margin_run(&mut pacer, now, ROOM_FRAMES - ROOM_FRAMES / 10, roomy);
    assert_eq!(level(&mut pacer, now), Some(Level::Shallow));

    let mut pacer = buffered();
    let now = margin_run(&mut pacer, STUFFED, ROOM_FRAMES / 10 + 1, tight);
    let now = margin_run(&mut pacer, now, ROOM_FRAMES - ROOM_FRAMES / 10 - 1, roomy);
    assert_eq!(level(&mut pacer, now), Some(Level::Buffered));
}

#[test]
fn once_one_frame_queued_missed_vsyncs_room_at_two_waits_for_the_hold() {
    let mut pacer = shallow();
    let failed = missed_run(&mut pacer, SETTLED + VSYNC, SHALLOW_MISSES);
    assert_eq!(level(&mut pacer, failed), Some(Level::Buffered));
    let now = margin_run(
        &mut pacer,
        failed + VSYNC,
        ROOM_FRAMES,
        Some(VSYNC + 2 * SHALLOW_ROOM_NS),
    );
    assert_eq!(level(&mut pacer, now), Some(Level::Buffered));
}

#[test]
fn a_retry_that_fails_soon_waits_four_times_as_long_for_the_next() {
    let mut pacer = buffered();
    let back = STUFFED + FIRST_HOLD_NS;
    assert_eq!(level(&mut pacer, back), Some(Level::Shallow));
    let failed = missed_run(&mut pacer, back, SHALLOW_MISSES);
    let retry = failed + FIRST_HOLD_NS;
    assert_eq!(level(&mut pacer, retry), Some(Level::Shallow));
    let failed_again = missed_run(&mut pacer, retry, SHALLOW_MISSES);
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
    let failed = missed_run(&mut pacer, SETTLED + VSYNC, SHALLOW_MISSES);
    assert_eq!(
        level(&mut pacer, failed + FIRST_HOLD_NS),
        Some(Level::Shallow)
    );
}

#[test]
fn an_unpaced_loop_comes_down_only_once_its_hold_is_over_and_the_queue_is_full() {
    let mut pacer = shallow();
    let now = missed_run(&mut pacer, SETTLED + VSYNC, SHALLOW_MISSES);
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

/// Records `frames` shown frames each `latency` after being queued, one
/// vsync apart from `start`, and returns the vsync after the last.
fn latency_run(pacer: &mut FramePacer, start: i64, frames: i64, latency: i64) -> i64 {
    for frame in 0..frames {
        let shown = start + frame * VSYNC;
        pacer.record_present_return_to_display(shown - latency, shown);
    }
    start + frames * VSYNC
}

#[test]
fn a_paced_loop_leads_its_slots_once_leading_shows_frames_sooner() {
    let mut pacer = shallow();
    let lead = VSYNC * 3 / 10;
    let mut shown = SETTLED;
    assert_eq!(pacer.lead_wake_ns(shown + VSYNC / 2, shown, VSYNC), None);
    while pacer
        .lead_wake_ns(shown + VSYNC / 2, shown, VSYNC)
        .is_none()
    {
        assert!(shown < SETTLED + 1000 * VSYNC, "no trial of a lead began");
        shown = latency_run(&mut pacer, shown, 1, 2 * VSYNC);
    }
    assert_eq!(
        pacer.lead_wake_ns(shown + VSYNC / 2, shown, VSYNC),
        Some(shown + VSYNC - lead),
        "the loop wakes the lead ahead of the next slot"
    );
    let led = latency_run(&mut pacer, shown, 400, VSYNC);
    assert_eq!(
        pacer.lead_wake_ns(led + VSYNC / 2, led, VSYNC),
        Some(led + VSYNC - lead),
        "a lead whose frames reached the screen a vsync sooner is kept"
    );
    assert!(
        pacer.begin_frame(led + VSYNC - lead, led, VSYNC),
        "a frame starts its slot the lead ahead of the vsync"
    );
}

#[test]
fn an_unpaced_loop_learns_no_lead() {
    let (mut pacer, now) = unpaced();
    let end = latency_run(&mut pacer, now + VSYNC, 400, 2 * VSYNC);
    assert_eq!(pacer.lead_wake_ns(end + VSYNC / 2, end, VSYNC), None);
}

#[test]
fn the_current_level_reports_the_level_without_stepping_it() {
    let mut pacer = FramePacer::default();
    assert_eq!(
        pacer.current_level(),
        None,
        "no level before a frame is shown"
    );

    pacer.record_shown(0, 3, VSYNC);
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
    assert_eq!(
        pacer.current_lead_ns(VSYNC),
        0,
        "frames start on their slot until a lead proves itself"
    );
}

#[test]
fn rising_a_level_drops_the_lead() {
    use crate::frame_lead::{SETTLE, WINDOW};

    let mut pacer = shallow();
    for frame in 0..WINDOW {
        pacer.record_present_return_to_display(SETTLED + frame, SETTLED + frame + 20_000_000);
    }
    for frame in 0..WINDOW + i64::from(SETTLE) {
        pacer.record_present_return_to_display(SETTLED + frame, SETTLED + frame + 12_000_000);
    }
    assert!(
        pacer.current_lead_ns(VSYNC) > 0,
        "frames that reached the screen sooner kept the lead"
    );

    missed_run(&mut pacer, SETTLED + VSYNC, SHALLOW_MISSES);
    assert_eq!(pacer.current_level(), Some(Level::Buffered));
    assert_eq!(
        pacer.current_lead_ns(VSYNC),
        0,
        "the missed vsyncs that made the pacer rise drop the lead"
    );
}

#[test]
fn an_unpaced_loop_starts_every_due_frame_at_once() {
    let (mut pacer, now) = unpaced();
    let vsync = now + VSYNC;
    for frame in 0..60 {
        let now = vsync + frame * 4_000_000;
        assert!(pacer.slot_open(now, vsync, VSYNC));
        assert_eq!(pacer.lead_wake_ns(now, vsync, VSYNC), None);
        assert!(pacer.begin_frame(now, vsync, VSYNC));
    }
}

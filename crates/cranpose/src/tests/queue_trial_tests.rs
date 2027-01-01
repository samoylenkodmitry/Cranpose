//! Starts of an app whose swapchain has no image for a third queued frame, and
//! what the pacer makes of that frame.

use super::{
    paced_app::{AnimatedApp, Display, MATE, Refresh, STICK},
    *,
};

// After a second start of the app, the display holds each image for a refresh
// more.
const STICK_AGAIN: Display = Display {
    freed_after: STICK.freed_after + VSYNC,
    ..STICK
};

const RATES_HZ: [usize; 3] = [60, 90, 120];

// The same display with a shorter period.
fn at(rate_hz: usize, display: Display) -> Display {
    let scaled = |ns: i64| ns * 60 / rate_hz as i64;
    Display {
        period: scaled(display.period),
        taken_before: scaled(display.taken_before),
        ready_before: scaled(display.ready_before),
        callback_after: scaled(display.callback_after),
        given_before: scaled(display.given_before),
        freed_after: scaled(display.freed_after),
        ..display
    }
}

// The work of a frame, up to `spread_ns` more from one to the next.
struct Spread {
    seed: u64,
    spread_ns: i64,
}

impl Spread {
    fn next(&mut self) -> i64 {
        self.seed = self
            .seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        i64::try_from(self.seed >> 33).expect("31 bits fit") % self.spread_ns
    }
}

// A launch whose first eight refreshes find the loop slow. Then a frame takes a
// third of a period in the loop and `gpu_tenths` in the GPU, both up to a
// millisecond more.
struct Launch {
    app: AnimatedApp,
    spread: Spread,
    work_ns: i64,
    gpu_ns: i64,
    period: i64,
}

impl Launch {
    fn on(display: Display, gpu_tenths: i64, seed: u64) -> Self {
        let period = display.period;
        let mut app = AnimatedApp::launch_on(display, 35_000_000);
        app.gpu = period / 2;
        app.refresh();
        app.work = period * 9 / 5;
        app.refreshes(7);
        Self {
            app,
            spread: Spread {
                seed,
                spread_ns: 1_000_000,
            },
            work_ns: period / 3,
            gpu_ns: period * gpu_tenths / 10,
            period,
        }
    }

    fn refreshes(&mut self, count: usize) -> Vec<Refresh> {
        (0..count)
            .map(|_| {
                self.app.work = self.work_ns + self.spread.next();
                self.app.gpu = self.gpu_ns + self.spread.next();
                self.app.refresh()
            })
            .collect()
    }

    // How many refreshes after its start each frame was shown.
    fn ages(&self, refreshes: &[Refresh]) -> Vec<i64> {
        let ages = refreshes.iter().filter_map(|refresh| refresh.age);
        ages.map(|age| (age + self.period / 3) / self.period)
            .collect()
    }

    fn last_age(&self, refreshes: &[Refresh]) -> Option<i64> {
        self.ages(refreshes).last().copied()
    }

    // One frame in `every` takes `longer_tenths` of a period longer in the GPU.
    fn with_long_ones(&mut self, every: usize, longer_tenths: i64, count: usize) -> Vec<Refresh> {
        let gpu_ns = self.gpu_ns;
        let mut shown = Vec::with_capacity(count);
        for frame in 1..=count {
            if frame % every == 0 {
                self.gpu_ns = gpu_ns + self.period * longer_tenths / 10;
            }
            shown.extend(self.refreshes(1));
            self.gpu_ns = gpu_ns;
        }
        shown
    }

    // A page that takes nine tenths of a period in the loop and in the GPU for
    // `count` refreshes.
    fn loaded(&mut self, count: usize) -> Vec<Refresh> {
        let light = (self.work_ns, self.gpu_ns);
        (self.work_ns, self.gpu_ns) = (self.period * 9 / 10, self.period * 9 / 10);
        let shown = self.refreshes(count);
        (self.work_ns, self.gpu_ns) = light;
        shown
    }

    // A loop that runs nothing for `count` refreshes.
    fn blocked(&mut self, count: usize) -> Vec<Refresh> {
        (0..count).map(|_| self.app.refresh_blocked()).collect()
    }
}

fn empty(refreshes: &[Refresh]) -> usize {
    refreshes
        .iter()
        .filter(|refresh| refresh.shown.is_none())
        .count()
}

// The third frame is worth less than half a period to the others: it leaves the
// queue, and they are shown a refresh sooner. No refresh stays empty for it.
#[test]
fn a_frame_that_only_waits_for_an_image_leaves_the_queue() {
    for (rate_hz, display, gpu_tenths) in [
        (60, STICK, 8),
        (60, STICK, 6),
        (60, STICK_AGAIN, 8),
        (90, STICK, 6),
        (120, STICK, 6),
    ] {
        for seed in 0..20 {
            let mut launch = Launch::on(at(rate_hz, display), gpu_tenths, seed);
            let shown = launch.refreshes(130 * rate_hz / 60);
            assert_eq!(empty(&shown), 0, "{rate_hz} Hz, seed {seed}: {shown:?}");
            let last = launch.last_age(&shown);
            assert_eq!(last, Some(3), "{rate_hz} Hz, seed {seed}: {shown:?}");
        }
    }
}

// A start whose first frames lost refreshes. Those start one vsync ahead once
// the third frame has left. The others start on their vsync.
fn behind_at_first(display: Display, seed: u64) -> Launch {
    let mut launch = Launch::on(display, 8, seed);
    launch.refreshes(4);
    launch.blocked(3);
    let shown = launch.refreshes(9);
    assert!(empty(&shown) > 0, "seed {seed}: {shown:?}");
    launch
}

// The first frames of a launch lose refreshes in a queue of any length.
#[test]
fn it_leaves_after_a_launch_that_lost_refreshes() {
    for display in [STICK, STICK_AGAIN] {
        for seed in 0..20 {
            let mut launch = behind_at_first(display, seed);
            let shown = launch.refreshes(130);
            assert_eq!(launch.last_age(&shown), Some(3), "seed {seed}: {shown:?}");
        }
    }
}

// The shorter queue goes to one queued when the longer one would have. Its
// frames differ more, as none waits for an image. Where a frame waits for one
// again, it leaves too. Where none does, the frames keep 12 ms and their GPU ends
// 29 ms after the present. A Mate 20 X whose frames did so lost a refresh in 16 of
// 16 tries of a queue shorter still, so none is tried.
#[test]
fn a_queue_that_a_frame_left_goes_to_one_queued_after_the_hold() {
    for (display, age) in [(STICK, 3), (STICK_AGAIN, 2)] {
        for seed in 0..20 {
            let mut launch = behind_at_first(display, seed);
            launch.work_ns = VSYNC * 9 / 20;
            launch.spread.spread_ns = 2_000_000;
            launch.refreshes(60);
            let shown = launch.with_long_ones(40, 3, 300);
            assert_eq!(empty(&shown), 0, "seed {seed}: {shown:?}");
            assert_eq!(launch.last_age(&shown), Some(age), "seed {seed}: {shown:?}");
            let queued = launch.app.pacer.current_level().and_then(Level::depth);
            assert_eq!(queued, Some(1), "seed {seed}");
        }
    }
}

// A frame that one queued would have shown late starts the hold again. On the
// Stick it starts a vsync ahead, so it is late in the loop.
#[test]
fn a_late_frame_keeps_the_queue_that_a_frame_left() {
    for seed in 0..20 {
        let mut launch = behind_at_first(STICK, seed);
        launch.refreshes(130);
        let work_ns = std::mem::replace(&mut launch.work_ns, VSYNC * 6 / 5);
        launch.refreshes(1);
        launch.work_ns = work_ns;
        let shown = launch.refreshes(80);
        assert_eq!(empty(&shown), 0, "seed {seed}: {shown:?}");
        assert_eq!(launch.last_age(&shown), Some(3), "seed {seed}: {shown:?}");
    }
}

// The display shows a frame whose GPU work ends a little after the compositor
// took it. One that takes a period longer now and then is such a frame on the
// Mate 20 X with one queued, so the hold ends and no refresh is lost to it.
#[test]
fn a_frame_that_one_queued_shows_in_time_does_not_prolong_the_hold() {
    for seed in 0..20 {
        let mut launch = Launch::on(MATE, 5, seed);
        let shown = launch.with_long_ones(40, 10, 720);
        assert_eq!(empty(&shown), 0, "seed {seed}: {shown:?}");
        assert_eq!(launch.last_age(&shown), Some(2), "seed {seed}: {shown:?}");
    }
}

// A display whose swapchain has images left: the third frame gives the others a
// period, and stays. One late frame then costs no refresh.
#[test]
fn a_frame_that_gives_the_others_a_period_stays() {
    for rate_hz in RATES_HZ {
        for seed in 0..20 {
            let mut launch = Launch::on(at(rate_hz, MATE), 8, seed);
            launch.refreshes(rate_hz);
            let mut shown = launch.refreshes(100);
            let ages = launch.ages(&shown);
            assert!(
                ages.iter().all(|age| *age == ages[0]),
                "{rate_hz} Hz, seed {seed}: {ages:?}"
            );
            let gpu_ns = std::mem::replace(&mut launch.gpu_ns, launch.period * 7 / 4);
            shown.extend(launch.refreshes(1));
            launch.gpu_ns = gpu_ns;
            shown.extend(launch.refreshes(20));
            assert_eq!(empty(&shown), 0, "{rate_hz} Hz, seed {seed}: {shown:?}");
        }
    }
}

// Half a period is 4 ms at 120 Hz. The frames differ by up to twice 3 ms.
#[test]
fn frames_that_differ_by_more_than_half_a_period_leave_no_refresh_empty() {
    for rate_hz in RATES_HZ {
        for display in [STICK, MATE] {
            for (seed, gpu_tenths) in (0..60).zip([4, 5, 6].into_iter().cycle()) {
                let mut launch = Launch::on(at(rate_hz, display), gpu_tenths, seed);
                launch.spread.spread_ns = 3_000_000;
                let shown = launch.refreshes(230);
                assert_eq!(empty(&shown), 0, "{rate_hz} Hz, seed {seed}: {shown:?}");
            }
        }
    }
}

// The same with a GPU that has a fifth of a period left. With the frame that
// left still in the queue, three of these starts lose a refresh.
#[test]
fn a_full_gpu_at_120_hz_loses_a_refresh_in_one_start_of_a_hundred() {
    let lost: usize = (0..600)
        .map(|seed| {
            let mut launch = Launch::on(at(120, MATE), 8, seed);
            launch.spread.spread_ns = 3_000_000;
            empty(&launch.refreshes(230))
        })
        .sum();
    assert!(lost <= 6, "{lost} refreshes lost in 600 starts");
}

// One frame in eight takes up to nine tenths of a period longer in the GPU.
#[test]
fn a_frame_that_is_late_now_and_then_leaves_no_refresh_empty() {
    for rate_hz in RATES_HZ {
        for longer_tenths in 3..=9 {
            for seed in 0..10 {
                let mut launch = Launch::on(at(rate_hz, STICK), 6, seed);
                let shown = launch.with_long_ones(8, longer_tenths, 200);
                assert_eq!(empty(&shown), 0, "{rate_hz} Hz, seed {seed}: {shown:?}");
            }
        }
    }
}

// A list that starts to scroll while a frame is on trial, or before or after.
#[test]
fn a_load_that_rises_during_the_trial_leaves_no_refresh_empty() {
    for rate_hz in RATES_HZ {
        for display in [STICK, STICK_AGAIN, MATE] {
            for after in 0..60 {
                let mut launch = Launch::on(at(rate_hz, display), 6, 1);
                launch.refreshes(after);
                let shown = launch.loaded(120);
                assert_eq!(empty(&shown), 0, "{rate_hz} Hz, {after} after: {shown:?}");
            }
        }
    }
}

// A start on the Stick whose third frame has left the queue.
fn settled(display: Display, seed: u64) -> Launch {
    let mut launch = Launch::on(display, 8, seed);
    let shown = launch.refreshes(100);
    assert_eq!(launch.last_age(&shown), Some(3), "seed {seed}: {shown:?}");
    launch
}

// The frame returns before a refresh stays empty.
#[test]
fn a_load_that_rises_after_the_frame_left_brings_it_back_in_time() {
    for display in [STICK, STICK_AGAIN] {
        for seed in 0..20 {
            let mut launch = settled(display, seed);
            let shown = launch.loaded(80);
            assert_eq!(empty(&shown), 0, "seed {seed}: {shown:?}");
            assert!(launch.last_age(&shown) > Some(3), "seed {seed}: {shown:?}");
        }
    }
}

// A load that stays brings two frames. The second one earns nothing and leaves
// again, unless a refresh was lost while it was on trial.
#[test]
fn a_refresh_lost_during_the_trial_keeps_the_frame() {
    for display in [STICK, STICK_AGAIN] {
        for seed in 0..20 {
            let mut launch = settled(display, seed);
            let shown = launch.loaded(88);
            assert_eq!(empty(&shown), 0, "seed {seed}: {shown:?}");
            assert_eq!(launch.last_age(&shown), Some(4), "seed {seed}: {shown:?}");

            let mut launch = settled(display, seed);
            launch.loaded(8);
            let mut shown = launch.blocked(4);
            shown.extend(launch.loaded(80));
            assert!(empty(&shown) > 0, "seed {seed}: {shown:?}");
            assert_eq!(launch.last_age(&shown), Some(5), "seed {seed}: {shown:?}");
        }
    }
}

// The frame returns once some frames in a row lack it, which one start in
// twenty does not see before the hold ends.
#[test]
fn a_refresh_lost_after_the_frame_left_brings_it_back_to_stay() {
    for display in [STICK, STICK_AGAIN] {
        let mut returned = 0;
        for seed in 0..20 {
            let mut launch = settled(display, seed);
            let lost = launch.blocked(3);
            let shown = launch.refreshes(80);
            assert!(empty(&lost) + empty(&shown) > 0, "seed {seed}: {shown:?}");
            let ages = launch.ages(&shown);
            let since = ages.iter().position(|age| *age == 4);
            returned += usize::from(since.is_some());
            let after = &ages[since.unwrap_or(ages.len())..];
            assert!(after.iter().all(|age| *age == 4), "seed {seed}: {ages:?}");
        }
        assert!(returned >= 19, "{returned} of 20 starts");
    }
}

// One frame takes longer in the GPU, and those after it as long as a refresh or
// as before. The frame returns for them. The others soon keep as much as before
// it left, so it leaves again.
#[test]
fn a_dip_that_passes_keeps_no_frame() {
    for display in [STICK, STICK_AGAIN] {
        for seed in 0..5 {
            for full in 0..=12 {
                let mut launch = settled(display, seed);
                let mut shown = launch.with_long_ones(1, 5, 1);
                let gpu_ns = std::mem::replace(&mut launch.gpu_ns, VSYNC - 1_000_000);
                shown.extend(launch.refreshes(full));
                launch.gpu_ns = gpu_ns;
                shown.extend(launch.refreshes(75));
                let case = format!("seed {seed}, {full} full refreshes");
                assert_eq!(empty(&shown), 0, "{case}: {shown:?}");
                assert_eq!(launch.last_age(&shown), Some(3), "{case}: {shown:?}");
            }
        }
    }
}

// A refresh lost while the launch tries the shorter queue tells nothing of the
// frame that left either.
#[test]
fn a_refresh_lost_at_launch_keeps_no_frame() {
    for display in [STICK, STICK_AGAIN] {
        for seed in 0..5 {
            for after in (10..40).step_by(3) {
                let mut launch = Launch::on(display, 8, seed);
                launch.refreshes(after);
                launch.blocked(3);
                let shown = launch.refreshes(160);
                let case = format!("seed {seed}, {after} refreshes before");
                assert_eq!(launch.last_age(&shown), Some(3), "{case}: {shown:?}");
            }
        }
    }
}

// The compositor takes no frame for a refresh, though one is ready. A longer
// queue would not help, so the frame that this leaves there goes again.
#[test]
fn a_refresh_that_the_display_loses_keeps_no_frame() {
    for (gpu_tenths, before) in [(3, 120), (5, 140)] {
        for seed in 0..10 {
            let mut launch = Launch::on(STICK, gpu_tenths, seed);
            let calm = launch.refreshes(before);
            assert_eq!(launch.last_age(&calm), Some(3), "seed {seed}: {calm:?}");
            launch.app.refresh_without_a_frame();
            let shown = launch.refreshes(40);
            assert_eq!(empty(&shown), 0, "seed {seed}: {shown:?}");
            assert_eq!(launch.last_age(&shown), Some(3), "seed {seed}: {shown:?}");
        }
    }
}

//! The loop of an app that animates by the frame clock, and the display that
//! shows its frames.

use super::*;

// A frame that the display has not shown: the vsync whose content it holds, when
// it started and when the loop is done with it. It is queued then, or once it
// has an image. `drawn` holds when it was queued and when the GPU is done.
#[derive(Clone, Copy)]
pub(super) struct Made {
    pub(super) time: i64,
    started: i64,
    done: i64,
    drawn: Option<(i64, i64)>,
}

// What a refresh showed: the time of the frame, how many whole periods it waited
// in the queue, and how long ago it started. `None` without a new one.
#[derive(Clone, Copy, Debug)]
pub(super) struct Refresh {
    pub(super) shown: Option<i64>,
    pub(super) waited: Option<i64>,
    pub(super) age: Option<i64>,
}

// The frames that the renderer takes before one of them is queued.
const FRAMES_IN_FLIGHT: usize = 2;

// A display and the swapchain that feeds it.
#[derive(Clone, Copy)]
pub(super) struct Display {
    pub(super) period: i64,
    // How long before a refresh the compositor takes the frame for it, and how
    // long before it the GPU may end at last.
    pub(super) taken_before: i64,
    pub(super) ready_before: i64,
    // The vsync callback comes that long after the refresh.
    pub(super) callback_after: i64,
    pub(super) images: usize,
    // The compositor gives back an image that long before the refresh that
    // replaces it. The GPU may draw on it that long after the refresh.
    pub(super) given_before: i64,
    pub(super) freed_after: i64,
}

// The display of the Mate 20 X, as a trace of a launch of the gauntlet recorded
// it. Its compositor takes a queued frame 14.6 ms before the refresh that shows
// it (14.2 to 14.7 in nine of ten frames) and still shows it when the GPU ends
// 4 ms before the refresh. The vsync callback comes after the refresh. Its
// frames find a free image.
pub(super) const MATE: Display = Display {
    period: VSYNC,
    taken_before: 14_600_000,
    ready_before: 4_000_000,
    callback_after: 1_700_000,
    images: 64,
    given_before: 0,
    freed_after: 0,
};

// The display of the Mi TV Stick, as traces of the gauntlet recorded it. A third
// frame behind the one on the screen waits for its image.
pub(super) const STICK: Display = Display {
    period: VSYNC,
    taken_before: 16_000_000,
    ready_before: 6_000_000,
    callback_after: 1_700_000,
    images: 4,
    given_before: 1_800_000,
    freed_after: 3_500_000,
};

// What a pass of the loop takes.
const PASS_NS: i64 = 100_000;

// How much sooner than asked a timer wakes the loop: it counts whole
// milliseconds.
const TIMER_EARLY_NS: i64 = 300_000;

// That display and the loop of an app that animates by the frame clock, from
// its launch. The loop hears of a refresh `report` after it.
pub(super) struct AnimatedApp {
    pub(super) pacer: FramePacer,
    display: Display,
    pub(super) now: i64,
    // How long a frame takes from its start until it is queued, and the GPU
    // from then on.
    pub(super) work: i64,
    pub(super) gpu: i64,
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
    pub(super) updates: bool,
    // The images that no frame has: when each came back and when it may be drawn
    // on.
    free: std::collections::VecDeque<(i64, i64)>,
    gpu_done: i64,
    on_screen: bool,
    pub(super) made: std::collections::VecDeque<Made>,
    unheard: std::collections::VecDeque<DisplayedFrame>,
}

impl AnimatedApp {
    // The gauntlet at tier 12 on the Mate 20 X: the first frame takes 45 ms,
    // the next ones 8 ms while the phone runs at its launch clocks.
    pub(super) fn launch(report: i64) -> Self {
        Self::launch_on(MATE, report)
    }

    pub(super) fn launch_on(display: Display, report: i64) -> Self {
        Self {
            pacer: FramePacer::default(),
            display,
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
            free: vec![(0, 0); display.images].into(),
            gpu_done: 0,
            on_screen: false,
            made: std::collections::VecDeque::new(),
            unheard: std::collections::VecDeque::new(),
        }
    }

    // The refresh before the callback at `now`.
    fn shows(&mut self) -> Refresh {
        let display = self.display;
        let refresh = self.now - display.callback_after;
        let taken = refresh - display.taken_before;
        let in_time = |(queued, ready): (i64, i64)| {
            queued <= taken && ready <= refresh - display.ready_before
        };
        let shown = self
            .made
            .pop_front_if(|frame| frame.drawn.is_some_and(in_time));
        if shown.is_some() && std::mem::replace(&mut self.on_screen, true) {
            self.free.push_back((
                refresh - display.given_before,
                refresh + display.freed_after,
            ));
            self.draws();
        }
        let queued = |frame: &&Made| frame.drawn.is_some_and(|(queued, _)| queued < refresh);
        let queued_behind = self.made.iter().filter(queued).count();
        let drawn = shown.and_then(|frame| frame.drawn);
        let spare = drawn.map(|(_, ready)| taken - ready);
        self.unheard
            .extend(drawn.map(|(queued, ready)| DisplayedFrame {
                shown_ns: refresh,
                present: ShownPresent {
                    queued_behind,
                    present_returned_ns: queued,
                },
                margin_ns: taken - ready,
            }));
        Refresh {
            shown: shown.map(|frame| frame.time),
            waited: spare.map(|spare| spare.div_euclid(display.period)),
            age: shown.map(|frame| refresh - frame.started),
        }
    }

    // Queues the frames that have an image. The GPU draws one after the other.
    fn draws(&mut self) {
        for frame in &mut self.made {
            if frame.drawn.is_none()
                && let Some((given, freed)) = self.free.pop_front()
            {
                let queued = frame.done.max(given);
                self.gpu_done = self.gpu_done.max(queued).max(freed) + self.gpu;
                frame.drawn = Some((queued, self.gpu_done));
            }
        }
    }

    // One pass of the loop at `now`, as the event loop of Android makes it.
    fn passes(&mut self, now: i64) {
        let period = self.display.period;
        let hears = |frame: &mut DisplayedFrame| now >= frame.shown_ns + self.report;
        while let Some(frame) = self.unheard.pop_front_if(hears) {
            self.pacer.record_displayed(&frame, self.display.period);
        }
        if let Some(tick) = self.pacer.tick_ns(now, self.last_tick, self.vsync, period) {
            self.last_tick = Some(tick);
            self.due = true;
        }
        if (self.due || self.updates)
            && self.credit_back(now).is_none()
            && self.pacer.begin_frame(now, self.vsync, period)
        {
            if let Some(tick) = self
                .pacer
                .started_tick_ns(self.last_tick, self.vsync, period)
            {
                self.last_tick = Some(tick);
                self.due = true;
            }
            self.makes(now);
        }
        self.wake = self.next_wake(now).max(now + PASS_NS);
    }

    // The frame that starts at `now`. Without a tick it changes nothing.
    fn makes(&mut self, now: i64) {
        if std::mem::take(&mut self.due) {
            self.made.push_back(Made {
                time: self.last_tick.expect("a due frame has ticked"),
                started: now,
                done: now + self.work,
                drawn: None,
            });
            self.draws();
        }
    }

    // When the renderer takes another frame, if it takes none at `now`.
    fn credit_back(&self, now: i64) -> Option<i64> {
        let done = |frame: &Made| frame.drawn.map_or(frame.done, |(queued, _)| queued);
        let mut in_flight = self.made.iter().rev().map(done).filter(|at| *at > now);
        in_flight.nth(FRAMES_IN_FLIGHT - 1)
    }

    // When the loop wakes after a pass at `now`: by itself, or as the present
    // thread returns the next frame, which it does once the frame is queued.
    fn next_wake(&mut self, now: i64) -> i64 {
        let queued = |frame: &Made| frame.drawn.map(|(queued, _)| queued);
        let returned = self.made.iter().filter_map(queued).filter(|at| *at > now);
        let returned = returned.min().unwrap_or(i64::MAX);
        self.own_wake(now).min(returned)
    }

    // When the loop wakes by itself after a pass at `now`: for the credit of a
    // due frame, for its slot, or for the next tick. It asks for the callback
    // of the next vsync where the pacer names no time.
    fn own_wake(&mut self, now: i64) -> i64 {
        let (vsync, period) = (self.vsync, self.display.period);
        let own = if !self.due && !self.updates {
            let tick = self.pacer.early_tick(now, self.last_tick, vsync, period);
            tick.map(|tick| match tick {
                EarlyTick::Due(_) => now,
                EarlyTick::At(at) => at,
            })
        } else if let Some(back) = self.credit_back(now) {
            Some(back)
        } else {
            self.pacer.wake_ns(now, vsync, period)
        };
        let next = self
            .pacer
            .vsync_wake(now, vsync, period, FrameStartMode::Regular);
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
    pub(super) fn refresh(&mut self) -> Refresh {
        let refresh = self.shows();
        self.calls_back();
        self.runs();
        refresh
    }

    // The passes of the loop until the next refresh.
    fn runs(&mut self) {
        self.wake = self.wake.max(self.now + PASS_NS);
        let end = self.now + self.display.period;
        while self.wake < end {
            self.passes(self.wake);
        }
        self.now = end;
    }

    // A refresh for which the compositor takes no frame, while the loop runs.
    pub(super) fn refresh_without_a_frame(&mut self) {
        self.calls_back();
        self.runs();
    }

    // A refresh while the loop is blocked.
    pub(super) fn refresh_blocked(&mut self) -> Refresh {
        let refresh = self.shows();
        self.calls_back();
        self.now += self.display.period;
        refresh
    }

    // `count` refreshes while nothing moves: the loop asks for no frame.
    pub(super) fn rests(&mut self, count: usize) {
        for _ in 0..count {
            self.shows();
            self.now += self.display.period;
        }
        self.last_tick = Some(self.vsync);
        self.due = false;
        self.asked = false;
        self.wake = self.now;
    }

    pub(super) fn refreshes(&mut self, count: usize) -> Vec<Refresh> {
        (0..count).map(|_| self.refresh()).collect()
    }
}

// The vsyncs between the times of the frames that `refreshes` showed one after
// the other; every refresh showed one.
pub(super) fn steps(refreshes: &[Refresh]) -> Vec<i64> {
    steps_of(refreshes, VSYNC)
}

pub(super) fn steps_of(refreshes: &[Refresh], period: i64) -> Vec<i64> {
    let times: Vec<i64> = refreshes
        .iter()
        .map(|refresh| refresh.shown.expect("every refresh shows a new frame"))
        .collect();
    times
        .windows(2)
        .map(|pair| (pair[1] - pair[0] + period / 2) / period)
        .collect()
}

pub(super) fn waited(refreshes: &[Refresh]) -> Vec<i64> {
    refreshes
        .iter()
        .map(|refresh| refresh.waited.expect("every refresh shows a new frame"))
        .collect()
}

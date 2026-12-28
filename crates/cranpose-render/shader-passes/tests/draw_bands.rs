//! In which bands the GPU paints a picture between the frames of a page.

use std::{collections::VecDeque, sync::Arc, time::Duration};

use cranpose_shader_passes::{BandTurn, DrawBands, DrawCosts, EstimatedDrawCosts, PageMotion};

const SHADER: u64 = 1;
const SIZE: (u32, u32) = (2000, 1000);
const PIXELS: f64 = 2_000_000.0;
const REFRESH: Duration = Duration::from_micros(16_667);
// The steps of the modelled GPU, and how many of them its clock looks back.
const STEP: Duration = Duration::from_micros(100);
const CLOCK_STEPS: u32 = 1000;

// How long a wait of a thread takes.
type Late = fn(Duration) -> Duration;
const PUNCTUAL: Late = |wait| wait + STEP;

fn costs() -> Arc<EstimatedDrawCosts> {
    costs_of(60_000)
}

fn costs_of(operations: u64) -> Arc<EstimatedDrawCosts> {
    let costs = EstimatedDrawCosts::default();
    costs.note_shader(SHADER, operations);
    Arc::new(costs)
}

fn bands(costs: &Arc<EstimatedDrawCosts>, size: (u32, u32)) -> Box<dyn DrawBands> {
    Arc::clone(costs).bands(SHADER, size)
}

// A GPU whose clock follows its load, as that of a phone does. At its full
// clock it paints the picture in `whole`.
struct Gpu {
    whole: Duration,
    clock: f64,
    slowest: f64,
    busy: u32,
    steps: u32,
    submits: VecDeque<Submit>,
    time: Duration,
    // What a pass costs beside its pixels, in milliseconds: a phone's one also
    // loads the picture's tiles and stores them. Then the time from a submit
    // to its start.
    pass: f64,
    lag: Duration,
    // How many rows at the top cost a part of the others, and that part.
    cheap: (u32, f64),
    // After how long a browser tells that a band began or ended, or `None` where
    // a look at the GPU finds that.
    told: Option<Duration>,
    given: usize,
    news: VecDeque<(Duration, News)>,
    // How many bands began and ended as far as that is known.
    known: [usize; 2],
}

#[derive(Clone, Copy, PartialEq)]
enum News {
    Begun,
    Done,
}

#[derive(Clone, Copy, PartialEq)]
enum Of {
    Page,
    Picture,
}

struct Submit {
    of: Of,
    // What is left of it, in milliseconds at the full clock.
    left: f64,
    // When its image is free.
    from: Duration,
}

impl Gpu {
    fn new(whole: Duration) -> Self {
        Self {
            whole,
            clock: 0.2,
            slowest: 0.2,
            busy: 0,
            steps: 0,
            submits: VecDeque::new(),
            time: Duration::ZERO,
            pass: 1.0,
            lag: Duration::ZERO,
            cheap: (0, 1.0),
            told: None,
            given: 0,
            news: VecDeque::new(),
            known: [0; 2],
        }
    }

    // One that has its full clock at once.
    fn at_full_clock(whole: Duration) -> Self {
        Self {
            clock: 1.0,
            slowest: 1.0,
            ..Self::new(whole)
        }
    }

    fn paint(&mut self, pixels: f64) {
        let whole = self.whole.as_secs_f64() * 1000.0;
        self.submits.push_back(Submit {
            of: Of::Picture,
            left: self.pass + whole * pixels / PIXELS,
            from: self.time + self.lag,
        });
        self.given += 1;
    }

    // How many bands began and ended.
    fn bands_so_far(&self) -> [usize; 2] {
        [self.waiting(), self.at_work(Of::Picture)].map(|left| self.given - left)
    }

    // How many submits of the page or of its picture it is not done with.
    fn at_work(&self, of: Of) -> usize {
        self.submits.iter().filter(|submit| submit.of == of).count()
    }

    // How many submits of the picture it has not begun.
    fn waiting(&self) -> usize {
        let pictures = self.submits.iter().enumerate();
        let pictures = pictures.filter(|(_, submit)| submit.of == Of::Picture);
        let begun = |at: usize, submit: &Submit| at == 0 && submit.from < self.time;
        pictures.filter(|(at, submit)| !begun(*at, submit)).count()
    }

    fn run(&mut self, time: Duration) {
        for _ in 0..time.as_micros() / STEP.as_micros() {
            let before = self.bands_so_far();
            let mut left = self.clock * STEP.as_secs_f64() * 1000.0;
            self.time += STEP;
            let now = self.time;
            let works = |submit: &Submit| submit.from < now;
            self.busy += u32::from(self.submits.front().is_some_and(works));
            while let Some(submit) = self.submits.front_mut().filter(|submit| works(submit)) {
                submit.left -= left;
                if submit.left > 0.0 {
                    break;
                }
                left = -submit.left;
                self.submits.pop_front();
            }
            if let Some(told) = self.told {
                let after = self.bands_so_far();
                for (at, news) in [News::Begun, News::Done].into_iter().enumerate() {
                    let new = (before[at]..after[at]).map(|_| (now + told, news));
                    self.news.extend(new);
                }
            }
            self.steps += 1;
            if self.steps == CLOCK_STEPS {
                let load = f64::from(self.busy) / f64::from(CLOCK_STEPS);
                if load > 0.9 {
                    self.clock = (self.clock * 1.25).min(1.0);
                } else if load < 0.8 {
                    self.clock = (self.clock / 1.25).max(self.slowest);
                }
                (self.steps, self.busy) = (0, 0);
            }
        }
    }

    // Takes a turn of `bands` that finds the GPU as it is.
    fn turn(&mut self, bands: &mut dyn DrawBands, frame: Option<PageMotion>, since: Duration) {
        if self.told.is_none() {
            self.known = self.bands_so_far();
        }
        let [waiting, at_work] = self.known.map(|known| self.given - known);
        bands.turn(BandTurn {
            frame,
            at_work,
            waiting,
            since,
        });
        while let Some((_, y, width, height)) = bands.next() {
            let cost = if y < self.cheap.0 { self.cheap.1 } else { 1.0 };
            self.paint(f64::from(width) * f64::from(height) * cost);
        }
    }

    // The time between two refreshes, with the turns that `bands` ask for. The last
    // one was `turned` ago. The next frame starts with one. Returns the time
    // since the last turn.
    fn run_between(
        &mut self,
        bands: &mut dyn DrawBands,
        mut turned: Duration,
        (time, late): (Duration, Late),
    ) -> Duration {
        if self.told.is_some() {
            return self.run_until_told(bands, turned, time);
        }
        let mut left = time;
        while let Some(wait) = bands.look_after() {
            let steps = late(wait).as_micros().div_ceil(STEP.as_micros());
            let steps = u32::try_from(steps).expect("a short wait");
            let wait = (STEP * steps).min(left);
            self.run(wait);
            left -= wait;
            self.turn(bands, None, std::mem::take(&mut turned) + wait);
            if left.is_zero() {
                break;
            }
        }
        self.run(left);
        turned + left
    }

    // The same in a browser, whose bands take a turn once they tell.
    fn run_until_told(
        &mut self,
        bands: &mut dyn DrawBands,
        mut since: Duration,
        time: Duration,
    ) -> Duration {
        for _ in 0..time.as_micros() / STEP.as_micros() {
            self.run(STEP);
            since += STEP;
            let now = self.time;
            while let Some((_, news)) = self.news.pop_front_if(|(at, _)| *at <= now) {
                self.known[1] += usize::from(news == News::Done);
                if bands.look_after().is_some() {
                    self.turn(bands, None, std::mem::take(&mut since));
                }
                self.known[0] += usize::from(news == News::Begun);
            }
        }
        since
    }

    // For how long the GPU works on what it has.
    fn ahead(&self) -> Duration {
        Duration::from_secs_f64(
            self.submits.iter().map(|submit| submit.left).sum::<f64>() / self.clock / 1000.0,
        )
    }
}

// A page whose frames end one refresh apart while the GPU paints a picture.
struct Screen {
    gpu: Gpu,
    time: Duration,
    // How far the GPU was ahead at the end of each frame.
    ahead: Vec<Duration>,
}

impl Screen {
    fn new(whole: Duration) -> Self {
        Self {
            gpu: Gpu::new(whole),
            time: Duration::ZERO,
            ahead: Vec::new(),
        }
    }

    // Ends one frame. Returns whether the picture is whole.
    fn frame(&mut self, bands: &mut dyn DrawBands, page: PageMotion, since: Duration) -> bool {
        self.gpu.run(since);
        self.time += since;
        self.gpu.turn(bands, Some(page), since);
        self.ahead.push(self.gpu.ahead());
        bands.is_whole()
    }

    // Paints a picture for a page at rest whose loop turns `every` so often.
    fn paint(&mut self, bands: &mut dyn DrawBands, every: Duration) {
        while !self.frame(bands, PageMotion::Rests, every) {
            assert!(self.ahead.len() < 100_000, "the picture ends");
        }
        bands.end();
    }
}

#[test]
fn the_bands_cover_each_pixel_once() {
    let times = [0, 3, 12, 16, 40].map(Duration::from_millis);
    for size in [(1, 1), (333, 97), (17, 400), (640, 33), (2, 15)] {
        for pages in [
            [PageMotion::Rests; 2],
            [PageMotion::Moves; 2],
            [PageMotion::Rests, PageMotion::Moves],
        ] {
            let mut bands = bands(&costs(), size);
            let mut covered = vec![0u8; size.0 as usize * size.1 as usize];
            let mut at_work = 0;
            for turn in 0.. {
                bands.turn(BandTurn {
                    frame: (turn % 5 != 4).then_some(pages[turn / 3 % 2]),
                    at_work,
                    waiting: 0,
                    since: times[turn % times.len()],
                });
                while let Some((x, y, width, height)) = bands.next() {
                    assert!(width > 0 && height > 0, "{size:?}: a band has pixels");
                    at_work += 1;
                    for row in y..y + height {
                        let start = (row * size.0 + x) as usize;
                        for pixel in &mut covered[start..start + width as usize] {
                            *pixel += 1;
                        }
                    }
                }
                if bands.is_whole() {
                    break;
                }
                at_work = at_work.saturating_sub(turn % 3);
            }
            assert!(covered.iter().all(|&times| times == 1), "{size:?}");
        }
    }
}

#[test]
fn a_page_at_rest_gets_its_picture_nearly_as_fast_as_from_one_draw() {
    // A display's refresh, a faster one's, and a loop that no display holds.
    let turns = [REFRESH, REFRESH / 2, Duration::from_millis(1)];
    for (ms, every) in [20, 300, 3_000]
        .into_iter()
        .flat_map(|ms| turns.map(|every| (ms, every)))
    {
        let whole = Duration::from_millis(ms);
        let mut one = Gpu::new(whole);
        one.paint(PIXELS);
        let mut draw = Duration::ZERO;
        while !one.submits.is_empty() {
            one.run(STEP);
            draw += STEP;
        }
        let costs = costs();
        let mut screen = Screen::new(whole);
        screen.paint(&mut *bands(&costs, SIZE), every);
        // Nothing is known of the shader, so the bands grow from 2 ms at the
        // device's usual pace. Each frame at most doubles them.
        let first = REFRESH * 14;
        let most = draw * 5 / 4 + first;
        assert!(
            screen.time < most,
            "{every:?}: {:?} for {draw:?}",
            screen.time
        );
        // A page that starts to move waits no longer than for this.
        let ahead = screen.ahead.iter().max().expect("a frame");
        assert!(*ahead < REFRESH * 5 / 2, "{ms} ms, {every:?}: {ahead:?}");
        // The next painting of the shader knows its bands.
        let mut again = Screen::new(whole);
        again.paint(&mut *bands(&costs, SIZE), every);
        assert!(again.time <= screen.time, "{every:?}: {:?}", again.time);
    }
}

#[test]
fn a_late_frame_of_a_page_at_rest_tells_nothing_wrong() {
    let mut screen = Screen::new(Duration::from_secs(3));
    let mut bands = bands(&costs(), SIZE);
    for turn in 0..60 {
        let since = if turn % 7 == 0 { REFRESH * 6 } else { REFRESH };
        screen.frame(&mut *bands, PageMotion::Rests, since);
    }
    let ahead = screen.ahead.iter().max().expect("a frame");
    assert!(*ahead < REFRESH * 5 / 2, "{ahead:?}");
}

#[test]
fn a_page_that_starts_to_move_waits_for_two_bands_at_most() {
    let mut screen = Screen::new(Duration::from_secs(3));
    let mut bands = bands(&costs(), SIZE);
    for _ in 0..60 {
        screen.frame(&mut *bands, PageMotion::Rests, REFRESH);
    }
    let after = screen.ahead.len();
    for _ in 0..4 {
        screen.frame(&mut *bands, PageMotion::Moves, REFRESH);
    }
    let late = screen.ahead[after..].iter();
    let late = late.filter(|ahead| **ahead > REFRESH).count();
    assert!(late <= 1, "{:?}", &screen.ahead[after - 1..]);
}

#[test]
fn a_picture_ends_on_a_page_that_leaves_the_gpu_no_time() {
    let mut bands = bands(&costs(), SIZE);
    let mut turns = 0;
    loop {
        // Each band is done one frame late.
        bands.turn(BandTurn {
            frame: Some(PageMotion::Moves),
            at_work: turns % 2,
            waiting: 0,
            since: REFRESH,
        });
        while bands.next().is_some() {}
        if bands.is_whole() {
            break;
        }
        turns += 1;
    }
    assert!(turns < 4_000, "{turns} frames");
}

#[test]
fn a_painting_tells_the_pace_of_a_whole_draw() {
    let after = |whole| {
        let costs = costs();
        let mut screen = Screen::new(whole);
        let mut bands = bands(&costs, SIZE);
        while !screen.frame(&mut *bands, PageMotion::Rests, REFRESH) {}
        (bands.end().is_some(), costs.submits(SHADER, SIZE))
    };
    let (told, submits) = after(Duration::from_millis(20));
    assert!(told && submits < 6, "fast: {submits}");
    let (told, submits) = after(Duration::from_secs(9));
    assert!((60..200).contains(&submits) && told, "slow: {submits}");
}

// What a page asks of the GPU.
#[derive(Clone, Copy)]
struct Load {
    // The milliseconds of a frame at the full clock.
    page: f64,
    // The GPU gets a frame at the first refresh at which it holds fewer frames
    // than that. The image of the frame is free some milliseconds later.
    queue: usize,
    waits: u64,
    // The refreshes, of every 30, at which the page itself has no frame.
    misses: &'static [u32],
}

// A page that a finger moves.
struct MovingPage {
    gpu: Gpu,
    load: Load,
    // Whether a finger moves the page, which stops now and then.
    finger: bool,
    refreshes: u32,
    frames: usize,
    // The same with those before the picture, for the places of the finger.
    moves: u32,
    // How late the last frame was, and the time since the last turn.
    late: Duration,
    turned: Duration,
    since_frame: Duration,
    time: Duration,
}

impl MovingPage {
    fn new(gpu: Gpu, load: Load) -> Self {
        Self {
            gpu,
            load,
            finger: true,
            refreshes: 0,
            frames: 0,
            moves: 0,
            late: Duration::ZERO,
            turned: Duration::ZERO,
            since_frame: Duration::ZERO,
            time: Duration::ZERO,
        }
    }

    fn refresh(&mut self, mut bands: Option<&mut Box<dyn DrawBands>>) {
        self.wait(bands.as_deref_mut(), REFRESH);
        let before = self.late;
        if let Some(page) = self.frame()
            && let Some(bands) = bands
        {
            let since = (std::mem::take(&mut self.turned) + self.late).saturating_sub(before);
            self.gpu.turn(&mut **bands, Some(page), since);
        }
    }

    // How late the frame after `moves` comes.
    fn late(moves: u32) -> Duration {
        Duration::from_millis([0, 3, 1, 4, 2][moves as usize % 5])
    }

    // The time until the next frame.
    fn wait(&mut self, bands: Option<&mut Box<dyn DrawBands>>, time: Duration) {
        self.turned = match bands {
            Some(bands) => {
                let next = (time, PUNCTUAL);
                self.gpu.run_between(&mut **bands, self.turned, next)
            }
            None => {
                self.gpu.run(time);
                self.turned + time
            }
        };
        self.time += time;
        self.refreshes += 1;
    }

    // Draws a frame. Returns what it did, or `None` for a refresh without a frame.
    fn frame(&mut self) -> Option<PageMotion> {
        if self.gpu.at_work(Of::Page) >= self.load.queue
            || self.load.misses.contains(&(self.refreshes % 30))
        {
            return None;
        }
        self.frames += 1;
        self.moves += 1;
        self.late = Self::late(self.moves);
        // The finger did not move since every seventh frame. An animation runs on.
        let page = if self.finger && self.moves.is_multiple_of(7) {
            PageMotion::Rests
        } else {
            self.gpu.submits.push_back(Submit {
                of: Of::Page,
                left: self.load.page,
                from: self.gpu.time + Duration::from_millis(self.load.waits),
            });
            PageMotion::Moves
        };
        Some(page)
    }

    // A refresh of a page whose effect changes in each frame, so each frame asks
    // for a new picture. Returns what the page shows of the effect.
    fn animate(
        &mut self,
        costs: &Arc<EstimatedDrawCosts>,
        bands: &mut Option<Box<dyn DrawBands>>,
        earlier: bool,
    ) -> Shown {
        let late = Self::late(self.moves + 1);
        let time = REFRESH + late - std::mem::replace(&mut self.late, late);
        self.wait(bands.as_mut(), time);
        let since_frame = self.since_frame + time;
        let Some(page) = self.frame() else {
            self.since_frame = since_frame;
            return Shown::Before;
        };
        self.since_frame = Duration::ZERO;
        let end = |bands: &mut Option<Box<dyn DrawBands>>| {
            let whole = bands.take_if(|bands| bands.is_whole());
            whole.map(|mut bands| bands.end()).is_some()
        };
        let shown = end(bands);
        if earlier
            && costs
                .whole_draw(SHADER, SIZE, since_frame, Duration::ZERO)
                .is_some()
        {
            let whole = self.gpu.whole.as_secs_f64() * 1000.0 + self.gpu.pass;
            self.gpu.submits.back_mut().expect("the frame").left += whole;
            return Shown::Now;
        }
        let running = bands.is_some();
        let next = bands.get_or_insert_with(|| self::bands(costs, SIZE));
        let turned = std::mem::take(&mut self.turned);
        let since = if running { turned } else { Duration::ZERO };
        self.gpu.turn(&mut **next, Some(page), since);
        if shown || end(bands) {
            Shown::New
        } else {
            Shown::Before
        }
    }
}

// What a frame shows of an effect that changes in each one.
#[derive(Clone, Copy, PartialEq)]
enum Shown {
    // The picture that it asked for.
    Now,
    // A new one, that an earlier frame asked for.
    New,
    // What the frame before showed.
    Before,
}

// Its name, its GPU, and its load at first and 1.5 s later.
type Page<'a> = (&'a str, &'a dyn Fn() -> Gpu, Load, Load);

#[test]
fn a_page_in_motion_keeps_its_frames_and_gets_its_picture() {
    let whole = Duration::from_millis(2_500);
    // A phone's GPU, which stays slow under the page alone, and one that has its
    // full clock at once.
    let phone = || Gpu::new(whole);
    let full = || Gpu::at_full_clock(whole);
    let load = |page, queue, waits| Load {
        page,
        queue,
        waits,
        misses: &[],
    };
    let direct = load(7.0, 1, 0);
    // This page misses every second refresh.
    let heavy = load(20.0, 1, 0);
    // The frames of these pages wait in the queue of the display.
    let light_in_queue = load(3.0, 2, 12);
    let in_queue = load(7.0, 2, 12);
    // These pages miss some refreshes by themselves.
    let misses = |misses| Load { misses, ..in_queue };
    let [once, twice, often] = [&[10][..], &[4, 9], &[3, 8, 14, 20, 26]].map(misses);
    let pages: [Page<'_>; 10] = [
        ("slow at first", &phone, direct, direct),
        ("at its full clock", &full, direct, direct),
        ("heavy", &full, heavy, heavy),
        ("slow with a queue", &phone, light_in_queue, light_in_queue),
        ("with a queue", &full, in_queue, in_queue),
        ("with a queue that ends", &full, in_queue, direct),
        ("heavy later", &full, direct, heavy),
        ("misses a refresh now and then", &full, once, once),
        ("misses two at once", &full, twice, twice),
        ("misses every sixth", &full, often, often),
    ];
    for (name, gpu, first, later) in pages {
        let (mut frames, mut alone_frames, mut times) = (0, 0, Vec::new());
        // The size of the bands swings around what the page leaves, so one run
        // tells little.
        for start in 0..30 {
            let mut alone = MovingPage::new(gpu(), first);
            let mut moving = MovingPage::new(gpu(), first);
            for page in [&mut alone, &mut moving] {
                (page.refreshes, page.moves) = (start, start);
            }
            let mut bands = bands(&costs(), SIZE);
            while !bands.is_whole() {
                moving.refresh(Some(&mut bands));
                alone.refresh(None);
                if moving.time > Duration::from_millis(1_500) {
                    (moving.load, alone.load) = (later, later);
                }
                assert!(moving.time < Duration::from_secs(60), "{name}: the picture");
            }
            frames += moving.frames;
            alone_frames += alone.frames;
            times.push(moving.time);
        }
        times.sort_unstable();
        assert!(
            times[times.len() / 2] < Duration::from_secs(10),
            "{name}: {times:?}"
        );
        // A phone raises the clock only of a GPU that is late for a while, and
        // the page tells of too large a band by a lost frame.
        assert!(
            frames * 30 >= alone_frames * 29,
            "{name}: {frames} frames of {alone_frames}"
        );
    }
}

// What a page shows of an effect that changes in each of its frames.
struct Animated {
    // The refresh that showed the first picture.
    first: u32,
    // How many frames of each second showed the picture that they asked for, how
    // many a new one that an earlier frame asked for, and how many the page had.
    pictures: Vec<[usize; 3]>,
    // The frames of the page, and those without the effect.
    frames: usize,
    alone: usize,
}

fn animated(gpu: &dyn Fn() -> Gpu, load: Load) -> Animated {
    let [mut alone, mut moving] = [(); 2].map(|()| MovingPage {
        finger: false,
        ..MovingPage::new(gpu(), load)
    });
    let costs = costs_of(3_000);
    let (mut bands, mut first, mut pictures) = (None, 0, vec![[0; 3]; 8]);
    for [now, new, frames] in &mut pictures {
        let before = moving.frames;
        for _ in 0..60 {
            alone.refresh(None);
            let shown = moving.animate(&costs, &mut bands, first > 0);
            *now += usize::from(shown == Shown::Now);
            *new += usize::from(shown == Shown::New);
            if shown != Shown::Before && first == 0 {
                first = moving.refreshes;
            }
        }
        *frames = moving.frames - before;
    }
    Animated {
        first,
        pictures,
        frames: moving.frames,
        alone: alone.frames,
    }
}

#[test]
fn an_animated_effect_follows_each_frame_that_has_room_for_it() {
    let load = |page, queue, waits| Load {
        page,
        queue,
        waits,
        misses: &[],
    };
    // Pages whose frames show at once, and ones whose frames wait in the queue of
    // the display. A browser tells late that a band ended.
    let pages = [
        load(2.0, 1, 0),
        load(7.0, 1, 0),
        load(3.0, 2, 5),
        load(3.0, 2, 12),
        load(7.0, 2, 12),
        // These lose a refresh now and then for reasons of their own.
        Load {
            misses: &[10],
            ..load(3.0, 1, 0)
        },
        Load {
            misses: &[10],
            ..load(7.0, 2, 12)
        },
    ];
    let tells = [None, Some(1), Some(5)].map(|told| told.map(Duration::from_millis));
    for (page, load) in pages.into_iter().enumerate() {
        for (told, ms) in tells
            .into_iter()
            .flat_map(|told| [2, 5, 10, 20, 40, 100, 300, 1000].map(|ms| (told, ms)))
        {
            let busy = !load.misses.is_empty();
            let gpu = || Gpu {
                pass: 0.1,
                lag: Duration::from_micros(300),
                told,
                ..Gpu::at_full_clock(Duration::from_millis(ms))
            };
            let shown = animated(&gpu, load);
            let name = format!("page {page}, told after {told:?}, {ms} ms");
            // The bands tell what the page loses without the effect.
            let later = &shown.pictures[if busy { 4 } else { 1 }..];
            if ms <= 5 {
                let latest = if busy { 20 } else { 10 };
                assert!(shown.first <= latest, "{name}: first at {}", shown.first);
                assert!(
                    later.iter().all(|&[now, _, frames]| now == frames),
                    "{name}: {:?}",
                    shown.pictures
                );
            } else {
                let latest = if ms <= 100 { 90 } else { 360 };
                assert!(shown.first <= latest, "{name}: first at {}", shown.first);
                assert!(
                    later.iter().any(|&[now, new, _]| now + new > 0),
                    "{name}: no picture"
                );
            }
            if ms >= 20 {
                let whole = shown.pictures.iter().map(|&[now, ..]| now).sum::<usize>();
                assert_eq!(whole, 0, "{name}: no frame has room for it");
            }
            // A draw that turns out too long costs some refreshes once, and so do
            // the first bands of a slow effect.
            let kept = shown.alone * if ms <= 300 { 19 } else { 17 } / 20;
            assert!(
                shown.frames >= kept,
                "{name}: {} frames of {}",
                shown.frames,
                shown.alone
            );
        }
    }
}

#[test]
fn an_animated_effect_follows_the_frames_of_a_slow_page() {
    // Six frames a second: each comes as late as one after a pause does.
    const MISSES: &[u32] = &[
        1, 2, 3, 4, 5, 6, 7, 8, 9, 11, 12, 13, 14, 15, 16, 17, 18, 19, 21, 22, 23, 24, 25, 26, 27,
        28, 29,
    ];
    let load = Load {
        page: 2.0,
        queue: 1,
        waits: 0,
        misses: MISSES,
    };
    for ms in [2, 5, 20, 100] {
        let gpu = || Gpu::at_full_clock(Duration::from_millis(ms));
        let shown = animated(&gpu, load);
        assert_eq!(
            shown.frames, shown.alone,
            "{ms} ms: the page keeps its frames"
        );
        let follows = shown.pictures[4..]
            .iter()
            .all(|&[now, _, frames]| now == frames);
        assert_eq!(follows, ms <= 5, "{ms} ms: {:?}", shown.pictures);
    }
}

// For how many refreshes of `every` a page that asked for a picture and rests
// shows it not. At the first one it does as `next` tells.
fn refreshes_until_shown(
    gpu: &mut Gpu,
    bands: &mut dyn DrawBands,
    (every, late): (Duration, Late),
    mut next: PageMotion,
) -> u32 {
    gpu.turn(bands, Some(PageMotion::Moves), Duration::ZERO);
    let mut refreshes = 1;
    loop {
        let since = gpu.run_between(bands, Duration::ZERO, (every, late));
        if bands.is_whole() {
            return refreshes;
        }
        gpu.turn(bands, Some(next), since);
        next = PageMotion::Rests;
        refreshes += 1;
        assert!(refreshes < 1_000, "the picture ends");
    }
}

#[test]
fn a_short_picture_shows_within_two_refreshes_and_draws_at_once_from_then_on() {
    // The cost of a pass, and what the timers of the system make of a wait: a
    // desktop's GPU, one of a phone, and Apple's.
    let apple: Late =
        |wait| wait + (wait / 2).clamp(Duration::from_millis(1), Duration::from_millis(2));
    let devices = [(0.05, PUNCTUAL), (0.5, PUNCTUAL), (0.1, apple)];
    for (every, (pass, late)) in [REFRESH, REFRESH / 2]
        .into_iter()
        .flat_map(|every| devices.map(|device| (every, device)))
    {
        for (ms, operations) in [1, 3, 5, 8]
            .into_iter()
            .flat_map(|ms| [3_000, 10_000, 60_000].map(|operations| (ms, operations)))
        {
            // A pipeline that lands makes the page draw itself once more.
            for next in [PageMotion::Rests, PageMotion::Repeats] {
                let costs = costs_of(operations);
                assert!(costs.submits(SHADER, SIZE) > 1, "{operations}: heavy");
                let mut gpu = Gpu {
                    pass,
                    lag: Duration::from_micros(300),
                    // One draw of the whole picture takes `ms`.
                    ..Gpu::at_full_clock(Duration::from_secs_f64((f64::from(ms) - pass) / 1000.0))
                };
                let mut bands = bands(&costs, SIZE);
                let refreshes = refreshes_until_shown(&mut gpu, &mut *bands, (every, late), next);
                bands.end();
                let told = format!("{ms} ms, {operations} operations, {every:?}, {pass}, {next:?}");
                assert!(refreshes <= 2, "{told}: {refreshes} refreshes");
                assert_eq!(costs.submits(SHADER, SIZE), 1, "{told}: the next start");
            }
        }
    }
}

// How long the GPU is ahead at most at the ends of the first `frames` of `page`.
fn longest_wait(mut gpu: Gpu, page: PageMotion, frames: usize) -> Duration {
    let mut bands = bands(&costs(), SIZE);
    gpu.turn(&mut *bands, Some(PageMotion::Moves), Duration::ZERO);
    let mut longest = Duration::ZERO;
    for _ in 0..frames {
        if bands.is_whole() {
            break;
        }
        let since = gpu.run_between(&mut *bands, Duration::ZERO, (REFRESH, PUNCTUAL));
        gpu.turn(&mut *bands, Some(page), since);
        longest = longest.max(gpu.ahead());
    }
    longest
}

#[test]
fn a_page_that_may_move_at_the_next_frame_has_most_of_it() {
    let gpu = Gpu::at_full_clock(Duration::from_secs(1));
    let wait = longest_wait(gpu, PageMotion::Repeats, 5);
    assert!(wait < REFRESH * 2 / 3, "{wait:?}");
}

#[test]
fn a_picture_with_cheap_rows_at_the_top_holds_the_gpu_for_some_refreshes_at_most() {
    // What a pixel of the top rows costs, and how long the GPU is ahead at most
    // for one height of these rows, and on the mean of all heights.
    for (cost, most, mean) in [
        (0.2, REFRESH * 8, REFRESH * 7),
        (0.03, REFRESH * 25, REFRESH * 13),
    ] {
        let waits = [1, 2, 3, 4, 5, 6, 7, 8, 9].map(|tenth| {
            let gpu = Gpu {
                cheap: (tenth * SIZE.1 / 10, cost),
                ..Gpu::at_full_clock(Duration::from_secs(1))
            };
            longest_wait(gpu, PageMotion::Rests, 1_000)
        });
        let longest = waits.iter().max().expect("a picture");
        assert!(*longest < most, "{cost}: {waits:?}");
        assert!(
            waits.iter().sum::<Duration>() < mean * 9,
            "{cost}: {waits:?}"
        );
    }
}

#[test]
fn a_page_of_a_browser_that_repeats_itself_gets_its_picture() {
    // The pipelines of a page on WebGL land one by one, and each makes it draw
    // again. The page sees the end of a band some milliseconds late.
    let costs = costs();
    let mut gpu = Gpu {
        lag: Duration::from_millis(5),
        ..Gpu::at_full_clock(Duration::from_millis(50))
    };
    let late: Late = |wait| wait.max(Duration::from_millis(4));
    let mut bands = bands(&costs, SIZE);
    gpu.turn(&mut *bands, Some(PageMotion::Moves), Duration::ZERO);
    let mut refreshes = 0;
    while !bands.is_whole() {
        let since = gpu.run_between(&mut *bands, Duration::ZERO, (REFRESH, late));
        gpu.turn(&mut *bands, Some(PageMotion::Repeats), since);
        refreshes += 1;
        assert!(refreshes < 20, "the picture takes three refreshes alone");
    }
}

#[test]
fn a_page_without_frames_gets_no_bands() {
    let mut gpu = Gpu::new(Duration::from_secs(3));
    let mut bands = bands(&costs(), SIZE);
    gpu.turn(&mut *bands, Some(PageMotion::Moves), Duration::ZERO);
    for _ in 0..10 {
        let since = gpu.run_between(&mut *bands, Duration::ZERO, (REFRESH, PUNCTUAL));
        gpu.turn(&mut *bands, Some(PageMotion::Rests), since);
    }
    gpu.run_between(
        &mut *bands,
        Duration::ZERO,
        (Duration::from_millis(200), PUNCTUAL),
    );
    assert_eq!(gpu.at_work(Of::Picture), 0, "the page is out of sight");
    assert!(!bands.is_whole(), "the picture waits for the page");
    gpu.turn(
        &mut *bands,
        Some(PageMotion::Rests),
        Duration::from_millis(100),
    );
    assert!(gpu.at_work(Of::Picture) > 0, "the page is back");
}

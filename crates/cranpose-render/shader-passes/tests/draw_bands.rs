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

fn costs() -> Arc<EstimatedDrawCosts> {
    let costs = EstimatedDrawCosts::default();
    costs.note_shader(SHADER, 60_000);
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
        }
    }

    // A pass also loads the picture's tiles and stores them.
    fn paint(&mut self, pixels: f64) {
        let whole = self.whole.as_secs_f64() * 1000.0;
        self.submits.push_back(Submit {
            of: Of::Picture,
            left: 1.0 + whole * pixels / PIXELS,
            from: self.time,
        });
    }

    // How many submits of the page or of its picture it is not done with.
    fn at_work(&self, of: Of) -> usize {
        self.submits.iter().filter(|submit| submit.of == of).count()
    }

    fn run(&mut self, time: Duration) {
        for _ in 0..time.as_micros() / STEP.as_micros() {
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
        bands.turn(BandTurn {
            page,
            at_work: self.gpu.at_work(Of::Picture),
            since,
        });
        while let Some((_, _, width, height)) = bands.next() {
            self.gpu.paint(f64::from(width) * f64::from(height));
        }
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
                    page: pages[turn / 3 % 2],
                    at_work,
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
            page: PageMotion::Moves,
            at_work: turns % 2,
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
    refreshes: u32,
    frames: usize,
    last: Duration,
    time: Duration,
}

impl MovingPage {
    fn new(gpu: Gpu, load: Load) -> Self {
        Self {
            gpu,
            load,
            refreshes: 0,
            frames: 0,
            last: Duration::ZERO,
            time: Duration::ZERO,
        }
    }

    fn refresh(&mut self, bands: Option<&mut dyn DrawBands>) {
        self.gpu.run(REFRESH);
        self.time += REFRESH;
        self.refreshes += 1;
        if self.gpu.at_work(Of::Page) >= self.load.queue
            || self.load.misses.contains(&(self.refreshes % 30))
        {
            return;
        }
        self.frames += 1;
        // The finger did not move since every seventh frame.
        let page = if self.frames.is_multiple_of(7) {
            PageMotion::Rests
        } else {
            self.gpu.submits.push_back(Submit {
                of: Of::Page,
                left: self.load.page,
                from: self.gpu.time + Duration::from_millis(self.load.waits),
            });
            PageMotion::Moves
        };
        // The frames come some milliseconds early or late.
        let now = self.time + Duration::from_millis([0, 3, 1, 4, 2][self.frames % 5]);
        let since = now - std::mem::replace(&mut self.last, now);
        if let Some(bands) = bands {
            bands.turn(BandTurn {
                page,
                at_work: self.gpu.at_work(Of::Picture),
                since,
            });
            while let Some((_, _, width, height)) = bands.next() {
                self.gpu.paint(f64::from(width) * f64::from(height));
            }
        }
    }
}

// Its name, its GPU, and its load at first and 1.5 s later.
type Page<'a> = (&'a str, &'a dyn Fn() -> Gpu, Load, Load);

#[test]
fn a_page_in_motion_keeps_its_frames_and_gets_its_picture() {
    let whole = Duration::from_millis(2_500);
    // A phone's GPU, which stays slow under the page alone, and one that has its
    // full clock at once.
    let phone = || Gpu::new(whole);
    let full = || Gpu {
        clock: 1.0,
        slowest: 1.0,
        ..Gpu::new(whole)
    };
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
        let mut alone = MovingPage::new(gpu(), first);
        let mut moving = MovingPage::new(gpu(), first);
        let mut bands = bands(&costs(), SIZE);
        while !bands.is_whole() {
            moving.refresh(Some(&mut *bands));
            alone.refresh(None);
            if moving.time > Duration::from_millis(1_500) {
                (moving.load, alone.load) = (later, later);
            }
            assert!(moving.time < Duration::from_secs(10), "{name}: the picture");
        }
        // A phone raises the clock only of a GPU that is late for a while, and
        // the page tells of too large a band by a lost frame.
        assert!(
            moving.frames * 40 >= alone.frames * 39,
            "{name}: {} frames of {} in {:?}",
            moving.frames,
            alone.frames,
            moving.time
        );
    }
}

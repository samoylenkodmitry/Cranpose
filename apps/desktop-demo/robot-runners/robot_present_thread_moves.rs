// The primary window presents on its loop or on a present thread, as
// `CRANPOSE_PRESENT_THREAD` pins it or as its measured work chooses. The
// runner starts itself once a setting: pinned to the thread, pinned to the
// loop, and measured. A load that spins in composition for longer than the
// display's interval, then stops, then spins again, moves the measured
// window to the thread, back to the loop and to the thread again, each move
// no sooner than two seconds after the one before. Each hand-over may take
// no longer than the frames of the mode it leaves. The window pinned to the
// thread keeps presenting through a resize, a pacing change and a lost
// device. On macOS the window server shows the window opaque once frames
// reach it, in every setting.

use std::{
    sync::{
        atomic::{AtomicU64, Ordering},
        Mutex,
    },
    time::{Duration, Instant},
};

use cranpose::{AppLauncher, FramePacingMode, Robot};
use cranpose_animation::{
    infiniteRepeatable, rememberInfiniteTransition, AnimationSpec, RepeatMode, StartOffset,
};
use cranpose_ui::{
    composable,
    text::{SpanStyle, TextStyle, TextUnit},
    Box, BoxSpec, Color, Column, ColumnSpec, Modifier, Text,
};
use log::{LevelFilter, Log, Metadata, Record};

const NAME: &str = "robot_present_thread_moves";
// Lines of text in sizes of their own: a renderer that takes the window cold
// rasterizes every glyph of them in its first frame.
const LINE: &str = "Sphinx of black quartz, judge my vow 0123456789";
const TEXT_SIZES: u8 = 24;
const SETTING: &str = "CRANPOSE_PRESENT_THREAD";
const PHASE: Duration = Duration::from_millis(3500);
// How much longer than the display's interval a heavy frame spins.
const HEAVY_SHARE: f64 = 1.5;
// A hand-over may run this share of the display's interval past the
// median interval of the mode it leaves: the jitter of one frame.
const HAND_OVER_SLACK: f64 = 0.75;
// The frames before a move whose median interval is the left mode's.
const STEADY_FRAMES: usize = 8;
// How long the window keeps a mode before it weighs a change.
const MIN_DWELL: Duration = Duration::from_secs(2);
// How long a move may take to come once the work asks for it.
const MOVE_DEADLINE: Duration = Duration::from_secs(6);
// The frames a hand-over check reads after the last move.
const AFTER_MOVE: Duration = Duration::from_millis(300);

static SPIN_MICROS: AtomicU64 = AtomicU64::new(0);
static EVENTS: Mutex<Vec<Event>> = Mutex::new(Vec::new());
static LOGGER: EventLogger = EventLogger;

#[derive(Clone, Copy, Debug)]
enum Event {
    // A frame reached the display at this time, from the loop or the thread.
    Present { at: Instant, thread: bool },
    // The window's frames moved to the thread or to the loop.
    Moved { at: Instant, thread: bool },
}

struct EventLogger;

impl Log for EventLogger {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        metadata.level() <= log::Level::Info
    }

    fn log(&self, record: &Record<'_>) {
        let message = record.args().to_string();
        let now = Instant::now();
        let event = if let Some(rest) = message.strip_prefix("[desktop-frame-telemetry:primary") {
            let age = metric(rest, "age_ms").unwrap_or(0.0);
            Event::Present {
                at: now - Duration::from_secs_f64(age / 1000.0),
                thread: rest.starts_with("-thread]"),
            }
        } else if message.starts_with("[present-thread] primary window presents") {
            Event::Moved {
                at: now,
                thread: message.contains("presents Thread"),
            }
        } else {
            if record.level() <= log::Level::Warn || message.starts_with("[present-thread]") {
                eprintln!("{message}");
            }
            return;
        };
        EVENTS.lock().expect("events").push(event);
    }

    fn flush(&self) {}
}

fn metric(message: &str, name: &str) -> Option<f64> {
    let start = message.find(&format!("{name}="))? + name.len() + 1;
    let value = message[start..].split_whitespace().next()?;
    value.parse().ok()
}

fn fail(message: String) -> ! {
    println!("FAIL: {message}");
    std::process::exit(1);
}

pub(crate) fn main() {
    match std::env::var(SETTING) {
        Ok(setting) => run_window(&setting),
        Err(_) => {
            for setting in ["1", "0", "auto"] {
                let status = std::process::Command::new(
                    std::env::current_exe().expect("the runner's own path"),
                )
                .arg(NAME)
                .env(SETTING, setting)
                .status()
                .expect("start the runner for one setting");
                if !status.success() {
                    fail(format!("{SETTING}={setting}: {status}"));
                }
            }
            println!("PASS: {NAME}");
        }
    }
}

#[composable]
fn SpinningLoad() {
    let transition = rememberInfiniteTransition("present_thread_moves");
    let offset = transition.animateFloat(
        0.0,
        400.0,
        infiniteRepeatable(
            AnimationSpec::linear(2_000),
            RepeatMode::Restart,
            StartOffset::default(),
        ),
        "offset",
    );
    let offset = offset.get();
    let spin = Duration::from_micros(SPIN_MICROS.load(Ordering::Relaxed));
    let started = Instant::now();
    while started.elapsed() < spin {
        std::hint::spin_loop();
    }
    Column(Modifier::empty(), ColumnSpec::default(), move || {
        Box(
            Modifier::empty()
                .offset(offset, 0.0)
                .width(48.0)
                .height(48.0)
                .background(Color::from_rgb_u8(0x16, 0xA3, 0x4A)),
            BoxSpec::new(),
            || {},
        );
        TextSizes();
    });
}

#[composable]
fn TextSizes() {
    for size in 0..TEXT_SIZES {
        Text(
            LINE.to_string(),
            Modifier::empty(),
            TextStyle {
                span_style: SpanStyle {
                    font_size: TextUnit::Sp(8.0 + f32::from(size)),
                    ..Default::default()
                },
                ..Default::default()
            },
        );
    }
}

fn run_window(setting: &str) {
    std::env::set_var("CRANPOSE_DESKTOP_FRAME_TELEMETRY_MS", "0");
    let _ = log::set_logger(&LOGGER);
    log::set_max_level(LevelFilter::Info);
    let setting = setting.to_owned();
    AppLauncher::new()
        .with_title("Present thread moves")
        .with_fonts(desktop_app::fonts::DEMO_FONTS)
        .with_size(640, 480)
        .with_headless(false)
        .with_fps_counter(true)
        .with_frame_pacing_controls(true)
        .with_frame_pacing_mode(FramePacingMode::Vsync)
        .with_test_driver(move |robot| {
            // Wait for two presented frames so the first frame reveals the
            // staged window and completes its run-loop pass before checks start.
            for step in ["first", "second"] {
                robot
                    .wait_for_present_frame()
                    .unwrap_or_else(|error| fail(format!("wait for the {step} frame: {error}")));
            }
            match setting.as_str() {
                "1" => pinned_thread(&robot),
                "0" => pinned_inline(&robot),
                _ => measured(&robot),
            }
            robot.exit().ok();
        })
        .try_run(|| SpinningLoad())
        .expect("launch the window");
}

fn events_since(start: Instant) -> Vec<Event> {
    let events = EVENTS.lock().expect("events");
    events
        .iter()
        .copied()
        .filter(|event| match event {
            Event::Present { at, .. } | Event::Moved { at, .. } => *at >= start,
        })
        .collect()
}

fn presents(events: &[Event]) -> Vec<(Instant, bool)> {
    let mut presents: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            Event::Present { at, thread } => Some((*at, *thread)),
            Event::Moved { .. } => None,
        })
        .collect();
    presents.sort_by_key(|(at, _)| *at);
    presents
}

fn median_interval(presents: &[(Instant, bool)], from: Instant, to: Instant) -> Duration {
    let mut gaps: Vec<Duration> = presents
        .windows(2)
        .filter(|pair| pair[0].0 >= from && pair[1].0 <= to)
        .map(|pair| pair[1].0 - pair[0].0)
        .collect();
    gaps.sort();
    gaps.get(gaps.len() / 2).copied().unwrap_or(Duration::ZERO)
}

// The median interval of the frames presented right before `at`.
fn median_interval_before(presents: &[(Instant, bool)], at: Instant) -> Duration {
    let before: Vec<(Instant, bool)> = presents
        .iter()
        .copied()
        .filter(|(present, _)| *present <= at)
        .collect();
    let last = &before[before.len().saturating_sub(STEADY_FRAMES + 1)..];
    median_interval(last, last.first().map_or(at, |(present, _)| *present), at)
}

// The display's interval, matching the interval `PresentChoice` compares frame
// work against rather than inferring it from light-frame gaps that can run
// faster than the display on unthrottled software backends.
fn display_interval(robot: &Robot) -> Duration {
    SPIN_MICROS.store(0, Ordering::Relaxed);
    let info = robot
        .presentation_info()
        .unwrap_or_else(|error| fail(format!("query presentation info: {error}")));
    if !info.refresh_rate_hz.is_finite() || info.refresh_rate_hz <= 0.0 {
        fail(format!(
            "display refresh rate must be positive, got {}",
            info.refresh_rate_hz
        ));
    }
    Duration::from_secs_f64(1.0 / info.refresh_rate_hz)
}

// Waits for a frame presented after `at` so changing the spin load for the
// next phase does not add its spin into the hand-over frame across the move.
fn wait_for_present_after(at: Instant) {
    let deadline = Instant::now() + MOVE_DEADLINE;
    loop {
        if presents(&events_since(at))
            .iter()
            .any(|(present, _)| *present > at)
        {
            return;
        }
        if Instant::now() > deadline {
            fail(format!("no frame presented after the move at {at:?}"));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn spin_heavy(interval: Duration) {
    SPIN_MICROS.store(
        (interval.as_secs_f64() * HEAVY_SHARE * 1e6) as u64,
        Ordering::Relaxed,
    );
}

// When the window's frames moved to the thread, or to the loop, after
// `since`.
fn wait_for_move(since: Instant, thread: bool) -> Instant {
    let deadline = Instant::now() + MOVE_DEADLINE;
    loop {
        let moved = events_since(since).iter().find_map(|event| match event {
            Event::Moved { at, thread: to } if *to == thread => Some(*at),
            _ => None,
        });
        if let Some(at) = moved {
            return at;
        }
        if Instant::now() > deadline {
            fail(format!(
                "no move to thread={thread} within {MOVE_DEADLINE:?} of {since:?}"
            ));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

// Fails unless the move at `to` came the dwell or later after the one at
// `from`.
fn check_dwell(from: Instant, to: Instant, what: &str) {
    if to < from + MIN_DWELL {
        fail(format!(
            "{what} came {:?} after the move before it, sooner than the {MIN_DWELL:?} dwell",
            to - from
        ));
    }
}

fn measured(robot: &Robot) {
    let interval = display_interval(robot);
    check_window_shown("the launch");
    let start = Instant::now();
    spin_heavy(interval);
    let to_thread = wait_for_move(start, true);
    // The load stops right after the move: the window keeps the thread for
    // the dwell all the same.
    SPIN_MICROS.store(0, Ordering::Relaxed);
    let to_inline = wait_for_move(to_thread, false);
    check_dwell(to_thread, to_inline, "the move back to the loop");
    wait_for_present_after(to_inline);
    spin_heavy(interval);
    let again = wait_for_move(to_inline, true);
    check_dwell(to_inline, again, "the second move to the thread");
    std::thread::sleep(AFTER_MOVE);
    let events = events_since(start);
    let presents = presents(&events);
    let moves: Vec<(Instant, bool)> = events
        .iter()
        .filter_map(|event| match event {
            Event::Moved { at, thread } => Some((*at, *thread)),
            Event::Present { .. } => None,
        })
        .collect();
    let order: Vec<bool> = moves.iter().map(|(_, thread)| *thread).collect();
    if order != [true, false, true] {
        fail(format!(
            "the measured window moves to the thread, back and to the thread again; it moved \
             {order:?} (true = thread) with a display interval of {interval:?}"
        ));
    }
    let slack = interval.mul_f64(HAND_OVER_SLACK);
    for (at, thread) in moves {
        let before = presents.iter().rev().find(|(present, _)| *present <= at);
        let after = presents.iter().find(|(present, _)| *present > at);
        let (Some(before), Some(after)) = (before, after) else {
            fail(format!("no frame on both sides of the move at {at:?}"));
        };
        let hand_over = after.0 - before.0;
        let left = median_interval_before(&presents, at);
        println!(
            "present_thread_moves: to thread={thread} hand-over {hand_over:?} left mode's median \
             {left:?} display {interval:?}"
        );
        if hand_over > left + slack {
            fail(format!(
                "the hand-over to thread={thread} took {hand_over:?}, longer than the {left:?} \
                 frames of the mode it left and {slack:?} of jitter"
            ));
        }
    }
}

// Frames keep reaching the display over `window` after `what`, all from
// the present thread when `thread`.
fn keeps_presenting(what: &str, window: Duration, thread: bool) {
    let start = Instant::now();
    std::thread::sleep(window);
    let presents = presents(&events_since(start));
    if presents.len() < 10 {
        fail(format!("after {what} only {} frames presented", presents.len()));
    }
    if presents.iter().any(|(_, on_thread)| *on_thread != thread) {
        fail(format!("after {what} a frame presented off the pinned mode (thread={thread})"));
    }
}

// Fails on macOS unless the window server shows the runner's window opaque:
// a window stays transparent until a frame reaches it.
#[cfg(target_os = "macos")]
fn check_window_shown(what: &str) {
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/../../scripts/dev/drag_window.sh");
    let exe = std::env::current_exe().expect("the runner's own path");
    let name = exe
        .file_name()
        .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
    let output = std::process::Command::new("bash")
        .args([script, "screenwindows", &name])
        .output()
        .unwrap_or_else(|error| fail(format!("list the window server's windows: {error}")));
    let listing = String::from_utf8_lossy(&output.stdout);
    if !listing
        .lines()
        .any(|line| line.contains("alpha=1.0") && line.contains("onscreen=true"))
    {
        fail(format!(
            "after {what} the window server shows no opaque window of {name} ({}):\n{listing}{}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        ));
    }
}

#[cfg(not(target_os = "macos"))]
fn check_window_shown(_what: &str) {}

fn pinned_thread(robot: &Robot) {
    let interval = display_interval(robot);
    check_window_shown("the launch");
    spin_heavy(interval);
    keeps_presenting("the launch", Duration::from_secs(1), true);
    robot
        .request_window_size(800, 600)
        .unwrap_or_else(|error| fail(format!("resize: {error}")));
    keeps_presenting("a resize", Duration::from_secs(1), true);
    press(robot, FramePacingMode::Hard60);
    keeps_presenting("a pacing change", Duration::from_secs(1), true);
    press(robot, FramePacingMode::Vsync);
    robot
        .lose_gpu_device(1)
        .unwrap_or_else(|error| fail(format!("device loss: {error}")));
    std::thread::sleep(Duration::from_secs(3));
    keeps_presenting("a lost device", Duration::from_secs(1), true);
}

fn pinned_inline(robot: &Robot) {
    let interval = display_interval(robot);
    check_window_shown("the launch");
    spin_heavy(interval);
    keeps_presenting("heavy frames", PHASE, false);
}

fn press(robot: &Robot, mode: FramePacingMode) {
    let (x, y) = robot
        .pacing_control_center(mode)
        .unwrap_or_else(|error| fail(format!("query the {} control: {error}", mode.label())))
        .unwrap_or_else(|| fail(format!("the {} control is in the dev overlay", mode.label())));
    robot
        .click(x, y)
        .unwrap_or_else(|error| fail(format!("press {}: {error}", mode.label())));
    std::thread::sleep(Duration::from_millis(400));
}

//! The Performance tab: the nightly comparison of the latest release against
//! main, and Cranpose against other frameworks, read from the `perf-data`
//! branch that `scripts/perf/publish.py` writes.

use std::{collections::BTreeMap, rc::Rc};

use cranpose_core::{self, MutableState};
use cranpose_services::{isSystemInDarkTheme, local_http_client, HttpClientRef};
use cranpose_ui::{
    composable,
    text::FontWeight,
    widgets::{FlowRow, FlowSpec},
    Box, BoxSpec, Brush, Button, ButtonSpec, Color, Column, ColumnSpec, DrawStyle,
    LinearArrangement, Modifier, Path, Point, Row, RowSpec, ScrollState, Stroke, Text,
    VerticalAlignment,
};

use super::demo_text::{at_most_lines, text_style};

mod card_how;
mod chart_view;
mod curve_plot;
mod focus;
mod launch_chart;
mod methodology;
mod metric;
mod motion;
mod plot;
mod runs;
mod screen_pictures;
mod subject_bars;
mod table;
use card_how::{
    accessibility_note, card_how_note, gauntlet_profile_note, nightly_how_note, provisional_note,
    render_note_box,
};
use focus::Focus;
use launch_chart::{launch_lines, LaunchChart};
use methodology::{LayoutLinks, MethodologyCard};
use metric::{Curve, Metric};
use plot::{render_plot, Axis};
pub use runs::{
    AccessibilityLegs, LegSamples, PerfFramesLeg, PerfFramesScenario, PerfIndex, PerfProtocol,
    PerfRun, PerfRunFrames, PerfScenario, PerfStart, PerfSubject, STARTS,
};
use screen_pictures::ScreenPictures;
use subject_bars::SubjectBars;
use table::NightlyTable;

/// The run index the nightly publishes, served as raw JSON from the branch.
const INDEX_URL: &str =
    "https://raw.githubusercontent.com/samoylenkodmitry/Cranpose/perf-data/index.json";
/// The data branch's files, a run's own among them.
const DATA_URL: &str = "https://raw.githubusercontent.com/samoylenkodmitry/Cranpose/perf-data";
/// Where a framework's gauntlet source opens.
const SOURCE_URL: &str = "https://github.com/samoylenkodmitry/Cranpose/blob";
// The perf-data branch's folders, as GitHub lists them.
const DATA_TREE_URL: &str = "https://github.com/samoylenkodmitry/Cranpose/tree/perf-data";

/// Where the charts read a run's frames: the data branch, or run files at
/// hand, by their path on the branch.
#[derive(Clone)]
pub enum FrameSource {
    Http(HttpClientRef),
    Files(Rc<BTreeMap<String, String>>),
}

impl PartialEq for FrameSource {
    /// The same client, or the same files.
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Http(a), Self::Http(b)) => std::sync::Arc::ptr_eq(a, b),
            (Self::Files(a), Self::Files(b)) => Rc::ptr_eq(a, b),
            _ => false,
        }
    }
}

/// How often the launch chart reads the frame rate, in milliseconds.
const CHART_STEP_MS: f64 = 50.0;
/// The span the frame rate at a moment is taken over, in milliseconds.
const RATE_WINDOW_MS: f64 = 500.0;

/// The frame rate at every `step_ms` from the launch to `run_ms`, from the
/// times frames were presented, in milliseconds since the launch: the frames
/// presented in the last 500 ms, per second. It is zero before the first
/// frame and after a stall as long as the window, and never reads more than
/// the frames shown.
pub fn launch_fps(frame_ms: &[f64], run_ms: f64, step_ms: f64) -> Vec<f64> {
    let steps = (run_ms / step_ms).floor() as usize + 1;
    let mut rates = Vec::with_capacity(steps);
    let (mut shown, mut oldest) = (0, 0);
    for step in 0..steps {
        let now = step as f64 * step_ms;
        while shown < frame_ms.len() && frame_ms[shown] <= now {
            shown += 1;
        }
        while oldest < shown && frame_ms[oldest] <= now - RATE_WINDOW_MS {
            oldest += 1;
        }
        rates.push((shown - oldest) as f64 * 1000.0 / RATE_WINDOW_MS);
    }
    rates
}

#[derive(Clone, Debug, PartialEq)]
enum LoadState {
    Loading,
    Loaded(Rc<PerfIndex>),
    Failed(String),
}

#[derive(Clone, Copy, PartialEq)]
struct Palette {
    background: Color,
    surface: Color,
    text: Color,
    muted: Color,
    accent: Color,
    baseline: Color,
    better: Color,
    worse: Color,
    open: Color,
}

impl Palette {
    fn new(dark: bool) -> Self {
        if dark {
            Self {
                background: Color::from_rgb_u8(0x11, 0x14, 0x1B),
                surface: Color::from_rgb_u8(0x1C, 0x21, 0x2B),
                text: Color::from_rgb_u8(0xE5, 0xE7, 0xEB),
                muted: Color::from_rgb_u8(0x9C, 0xA3, 0xAF),
                accent: Color::from_rgb_u8(0x60, 0xA5, 0xFA),
                baseline: Color::from_rgb_u8(0x6B, 0x72, 0x80),
                better: Color::from_rgb_u8(0x4A, 0xDE, 0x80),
                worse: Color::from_rgb_u8(0xF8, 0x71, 0x71),
                open: Color::from_rgb_u8(0xFB, 0xBF, 0x24),
            }
        } else {
            Self {
                background: Color::from_rgb_u8(0xF3, 0xF4, 0xF6),
                surface: Color::WHITE,
                text: Color::from_rgb_u8(0x11, 0x18, 0x27),
                muted: Color::from_rgb_u8(0x6B, 0x72, 0x80),
                accent: Color::from_rgb_u8(0x25, 0x63, 0xEB),
                baseline: Color::from_rgb_u8(0x9C, 0xA3, 0xAF),
                better: Color::from_rgb_u8(0x16, 0xA3, 0x4A),
                worse: Color::from_rgb_u8(0xDC, 0x26, 0x26),
                open: Color::from_rgb_u8(0xD9, 0x77, 0x06),
            }
        }
    }

    fn verdict(&self, verdict: Option<&String>) -> Color {
        match verdict.map(String::as_str) {
            Some("better") => self.better,
            Some("worse") => self.worse,
            Some("inconclusive") => self.open,
            _ => self.text,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Selection {
    scenario: String,
    start: &'static str,
    metric: Metric,
}

/// A median to one decimal, or a dash where the run has none.
fn figure(value: Option<f64>) -> String {
    value.map_or_else(|| "–".to_string(), |value| format!("{value:.1}"))
}

async fn load_index(client: &HttpClientRef) -> Result<PerfIndex, String> {
    let json = client
        .get_text(INDEX_URL)
        .await
        .map_err(|error| format!("The run index did not load: {error}"))?;
    PerfIndex::parse(&json)
}

/// The tab: loads the run index when it opens and on Refresh.
#[composable]
pub fn PerformanceTab() {
    let state = cranpose_core::rememberMutableStateOf(|| LoadState::Loading);
    let refresh = cranpose_core::rememberMutableStateOf(|| 0u64);
    let client = local_http_client().current();
    cranpose_core::LaunchedEffect(refresh.get(), async move |scope| {
        state.set(LoadState::Loading);
        let client = std::sync::Arc::clone(&client);
        scope.launch_background(
            move |_token| async move { load_index(&client).await },
            move |result| {
                state.set(match result {
                    Ok(index) => LoadState::Loaded(Rc::new(index)),
                    Err(error) => LoadState::Failed(error),
                });
            },
        );
    });
    let palette = Palette::new(isSystemInDarkTheme());
    let frames = FrameSource::Http(local_http_client().current());
    match state.get() {
        LoadState::Loaded(index) => PerformanceDashboard(index, Some(refresh), frames),
        LoadState::Loading => render_message(palette, "Loading the nightly runs…".to_string()),
        LoadState::Failed(error) => render_message(palette, error),
    }
}

fn render_message(palette: Palette, text: String) {
    Column(
        Modifier::empty()
            .fill_max_size()
            .background(palette.background)
            .padding(24.0),
        ColumnSpec::default(),
        move || {
            LayoutLinks(palette);
            Text(
                text.clone(),
                Modifier::empty(),
                text_style(15.0, palette.muted, None),
            );
        },
    );
}

/// Everything the tab shows for one run index, with each run's frames from
/// `source`. `refresh` adds a Refresh button that bumps it.
#[composable]
pub fn PerformanceDashboard(
    index: Rc<PerfIndex>,
    refresh: Option<MutableState<u64>>,
    source: FrameSource,
) {
    let palette = Palette::new(isSystemInDarkTheme());
    let scroll = cranpose_core::remember(|| ScrollState::new(0.0)).with(|state| *state);
    // The nightly's scenario, which its chart and its trend share.
    let scenario = cranpose_core::rememberMutableStateOf(|| "gauntlet".to_string());
    Column(
        Modifier::empty()
            .fill_max_size()
            .background(palette.background)
            .vertical_scroll(scroll, false)
            .padding(12.0),
        ColumnSpec::new().vertical_arrangement(LinearArrangement::SpacedBy(12.0)),
        move || {
            render_header(palette, refresh);
            LayoutLinks(palette);
            MethodologyCard(palette);
            let nightly: Vec<PerfRun> = index.nightly().into_iter().cloned().collect();
            match nightly.last() {
                Some(latest) => {
                    LatestNightly(palette, Rc::new(latest.clone()), source.clone(), scenario);
                    Trend(palette, Rc::new(nightly.clone()), scenario);
                }
                None => {
                    Text(
                        "No nightly run has been published yet.",
                        Modifier::empty(),
                        text_style(14.0, palette.muted, None),
                    );
                }
            }
            for run in index.latest_framework_runs() {
                Frameworks(palette, Rc::new(run.clone()), source.clone());
            }
        },
    );
}

// The tab's title, how every chart and bar reads, and Refresh.
fn render_header(palette: Palette, refresh: Option<MutableState<u64>>) {
    Row(
        Modifier::empty()
            .fill_max_width()
            .padding_symmetric(4.0, 4.0),
        RowSpec::new()
            .horizontal_arrangement(LinearArrangement::SpacedBy(12.0))
            .vertical_alignment(VerticalAlignment::Top),
        move || {
            Column(
                Modifier::empty().weight(1.0),
                ColumnSpec::new().vertical_arrangement(LinearArrangement::SpacedBy(6.0)),
                move || {
                    Text(
                        "Performance",
                        Modifier::empty(),
                        text_style(22.0, palette.text, Some(FontWeight::BOLD)),
                    );
                    Text(
                        "Each run includes startup. The first start follows installation. \
                         The second starts the same build again.",
                        Modifier::empty(),
                        text_style(13.0, palette.muted, None),
                    );
                    Text(
                        format!(
                            "Desktop and Android charts show FPS over the last {RATE_WINDOW_MS:.0} ms. \
                             ESP32 charts show completed frames per second. Each line shows the \
                             median launch. Its band spans the lowest and highest values. \
                             Bars show medians over the run. Hover over a framework to see its \
                             values or select its bar to filter the chart."
                        ),
                        Modifier::empty(),
                        text_style(12.0, palette.muted, None),
                    );
                },
            );
            if let Some(refresh) = refresh {
                Button(
                    Modifier::empty()
                        .background(palette.accent)
                        .rounded_corners(8.0)
                        .padding_symmetric(12.0, 6.0),
                    ButtonSpec::default(),
                    move || refresh.update(|value| *value = value.wrapping_add(1)),
                    move || {
                        Text(
                            "Refresh",
                            Modifier::empty(),
                            text_style(13.0, Color::WHITE, Some(FontWeight::BOLD)),
                        );
                    },
                );
            }
        },
    );
}

fn render_card(palette: Palette, title: String, content: Rc<dyn Fn()>) {
    Column(
        Modifier::empty()
            .fill_max_width()
            .background(palette.surface)
            .rounded_corners(14.0)
            .padding(14.0),
        ColumnSpec::new().vertical_arrangement(LinearArrangement::SpacedBy(10.0)),
        move || {
            Text(
                title.clone(),
                Modifier::empty(),
                text_style(16.0, palette.text, Some(FontWeight::BOLD)),
            );
            content();
        },
    );
}

/// `chosen` when the run has it, else its first scenario.
fn shown_scenario(run: &PerfRun, chosen: &str) -> String {
    if run.scenarios.contains_key(chosen) {
        chosen.to_string()
    } else {
        run.scenarios.keys().next().cloned().unwrap_or_default()
    }
}

/// The latest night: each scenario's medians on both builds for the start
/// chosen, and the chosen scenario's launches.
#[composable]
fn LatestNightly(
    palette: Palette,
    run: Rc<PerfRun>,
    source: FrameSource,
    scenario: MutableState<String>,
) {
    let start = cranpose_core::rememberMutableStateOf(|| STARTS[0].0);
    let release = run.release.clone().unwrap_or_default();
    let main = run.main.clone().unwrap_or_default();
    let title = format!(
        "Nightly · {release} against main {} · {} · {}",
        &main[..main.len().min(9)],
        run.device,
        run.date()
    );
    let subjects: Rc<Vec<(usize, PerfSubject)>> =
        Rc::new(run.subjects.iter().cloned().enumerate().collect());
    render_card(
        palette,
        title,
        Rc::new(move || {
            render_start_chips(palette, start);
            NightlyTable(palette, Rc::clone(&run), start.get());
            let scenarios = run.scenarios.keys();
            render_note_box(
                palette,
                2,
                accessibility_note(palette, &run, scenarios, start.get()),
            );
            Text(
                "Main's median over the release's. Green: main is better; red: worse; amber: not \
             settled within four pairs of legs; ⚠: a second run confirmed it.",
                Modifier::empty(),
                text_style(12.0, palette.muted, None),
            );
            RunView(
                palette,
                Rc::clone(&run),
                Rc::clone(&subjects),
                source.clone(),
                scenario,
                start.get(),
                Metric::Fps,
            );
            render_note_box(palette, 1, Some(nightly_how_note(palette, &run)));
        }),
    );
}

/// Every night's medians of the chosen scenario, start and metric, the
/// release's and main's.
#[composable]
fn Trend(palette: Palette, nightly: Rc<Vec<PerfRun>>, scenario: MutableState<String>) {
    let metric = cranpose_core::rememberMutableStateOf(|| Metric::Fps);
    let start = cranpose_core::rememberMutableStateOf(|| STARTS[0].0);
    let title = format!(
        "{}: {}, night by night",
        scenario.get(),
        metric.get().name()
    );
    render_card(
        palette,
        title,
        Rc::new(move || {
            let names: Vec<String> = nightly
                .last()
                .map(|run| run.scenarios.keys().cloned().collect())
                .unwrap_or_default();
            render_scenario_chips(palette, names, scenario);
            render_start_chips(palette, start);
            let offered = nightly.last().map_or_else(Vec::new, Metric::of);
            render_metric_chips(palette, metric, offered);
            let (shown, measured, start) = (scenario.get(), metric.get(), start.get());
            let series = |subject: usize| -> Vec<f32> {
                nightly
                    .iter()
                    .map(|run| {
                        run.undisturbed_median(&shown, start, subject, measured.key())
                            .unwrap_or(f64::NAN) as f32
                    })
                    .collect()
            };
            let regressed: Vec<bool> = nightly
                .iter()
                .map(|run| {
                    run.start(&shown, start)
                        .is_some_and(|entry| !entry.confirmed.is_empty())
                })
                .collect();
            let dates = nightly.iter().map(|run| run.date().to_string()).collect();
            let changed = match measured {
                Metric::FirstFrame => method_changes(&nightly),
                _ => Vec::new(),
            };
            for night in &changed {
                Text(
                    method_change(&nightly[*night]),
                    Modifier::empty(),
                    text_style(12.0, palette.open, None),
                );
            }
            render_line_chart(palette, dates, series(0), series(1), regressed, changed);
            Row(
                Modifier::empty().fill_max_width(),
                RowSpec::new().horizontal_arrangement(LinearArrangement::SpacedBy(14.0)),
                move || {
                    for (label, color) in [
                        ("release", palette.baseline),
                        ("main", palette.accent),
                        ("confirmed regression", palette.worse),
                    ] {
                        render_swatch(palette, label, color);
                    }
                },
            );
            Text(
                measured.about(),
                Modifier::empty(),
                text_style(12.0, palette.muted, None),
            );
        }),
    );
}

// The nights of `nightly` that count first frames by another rule than the
// night before.
fn method_changes(nightly: &[PerfRun]) -> Vec<usize> {
    nightly
        .windows(2)
        .enumerate()
        .filter(|(_, pair)| pair[0].counts_from_content() != pair[1].counts_from_content())
        .map(|(before, _)| before + 1)
        .collect()
}

fn method_change(night: &PerfRun) -> String {
    let rule = if night.counts_from_content() {
        "is its first with content. The nights before counted an empty window too"
    } else {
        "is its first of any kind, an empty window too"
    };
    format!(
        "An upright line marks a change of the method: from {} on, an app's first frame {rule}. The \
         step there is no change of speed.",
        night.date()
    )
}

// A coloured dot and its name.
fn render_swatch(palette: Palette, label: &'static str, color: Color) {
    Row(
        Modifier::empty(),
        RowSpec::new()
            .horizontal_arrangement(LinearArrangement::SpacedBy(6.0))
            .vertical_alignment(VerticalAlignment::CenterVertically),
        move || {
            render_dot(color);
            Text(
                label,
                Modifier::empty(),
                text_style(12.0, palette.muted, None),
            );
        },
    );
}

// The colour a subject's line has on the charts.
fn render_dot(color: Color) {
    Box(
        Modifier::empty()
            .size_points(10.0, 10.0)
            .rounded_corners(5.0)
            .background(color),
        BoxSpec::default(),
        || {},
    );
}

// The starts, the one shown highlighted.
fn render_start_chips(palette: Palette, start: MutableState<&'static str>) {
    let shown = start.get();
    render_chips(
        palette,
        STARTS.map(|(_, title)| title.to_string()).to_vec(),
        STARTS.iter().position(|(name, _)| *name == shown),
        Rc::new(move |index| start.set(STARTS[index].0)),
    );
}

// A run's scenarios, the one shown highlighted; none for a run of one.
fn render_scenario_chips(palette: Palette, names: Vec<String>, scenario: MutableState<String>) {
    if names.len() < 2 {
        return;
    }
    let chosen = names.iter().position(|name| *name == scenario.get());
    let choices = names.clone();
    render_chips(
        palette,
        names,
        chosen,
        Rc::new(move |index| {
            scenario.set(choices[index].clone());
        }),
    );
}

// The metrics, the one shown highlighted.
fn render_metric_chips(palette: Palette, metric: MutableState<Metric>, choices: Vec<Metric>) {
    let shown = metric.get();
    render_chips(
        palette,
        choices
            .iter()
            .map(|metric| metric.name().to_string())
            .collect(),
        choices.iter().position(|candidate| *candidate == shown),
        Rc::new(move |index| metric.set(choices[index])),
    );
}

// A row of choices that wraps where the card is narrow, the `chosen` one
// highlighted.
fn render_chips(
    palette: Palette,
    names: Vec<String>,
    chosen: Option<usize>,
    choose: Rc<dyn Fn(usize)>,
) {
    FlowRow(
        Modifier::empty().fill_max_width(),
        FlowSpec::default()
            .main_axis_spacing(6.0)
            .cross_axis_spacing(6.0),
        move || {
            for (index, name) in names.iter().enumerate() {
                let highlighted = chosen == Some(index);
                let choose = Rc::clone(&choose);
                Button(
                    Modifier::empty()
                        .background(if highlighted {
                            palette.accent
                        } else {
                            palette.background
                        })
                        .rounded_corners(14.0)
                        .padding_symmetric(12.0, 5.0),
                    ButtonSpec::default(),
                    move || choose(index),
                    {
                        let name = name.clone();
                        move || {
                            Text(
                                name.clone(),
                                Modifier::empty(),
                                text_style(
                                    12.0,
                                    if highlighted {
                                        Color::WHITE
                                    } else {
                                        palette.text
                                    },
                                    highlighted.then_some(FontWeight::BOLD),
                                ),
                            );
                        }
                    },
                );
            }
        },
    );
}

// The release's and main's value night by night, `dates` under the first
// and the last, a confirmed regression marked on main's. An upright line
// stands before each night that `changed` the method; no curve crosses it.
fn render_line_chart(
    palette: Palette,
    dates: Vec<String>,
    release: Vec<f32>,
    main: Vec<f32>,
    regressed: Vec<bool>,
    changed: Vec<usize>,
) {
    let peak = release
        .iter()
        .chain(&main)
        .copied()
        .filter(|value| value.is_finite())
        .fold(0.0f32, f32::max);
    let axis = Axis::from_zero(f64::from(peak));
    render_plot(
        palette,
        axis,
        Rc::new(move |scope| {
            let size = scope.size();
            let count = main.len();
            let at = |index: usize, value: f32| Point {
                x: if count > 1 {
                    TREND_INSET
                        + index as f32 * (size.width - 2.0 * TREND_INSET) / (count - 1) as f32
                } else {
                    size.width / 2.0
                },
                y: axis.y(size.height, f64::from(value)),
            };
            for night in &changed {
                let x = (at(night - 1, 0.0).x + at(*night, 0.0).x) / 2.0;
                scope.draw_line(
                    Brush::solid(palette.open),
                    Point { x, y: 0.0 },
                    Point { x, y: size.height },
                    Stroke::new(1.0),
                );
            }
            for series in [(&release, palette.baseline), (&main, palette.accent)] {
                let mut line = Path::new();
                let mut started = false;
                for (index, value) in series.0.iter().enumerate() {
                    started &= !changed.contains(&index);
                    if !value.is_finite() {
                        started = false;
                        continue;
                    }
                    if started {
                        line.line_to(at(index, *value));
                    } else {
                        line.move_to(at(index, *value));
                        started = true;
                    }
                    scope.draw_circle(Brush::solid(series.1), at(index, *value), 3.5);
                }
                scope.draw_path(
                    &line,
                    Brush::solid(series.1),
                    DrawStyle::Stroke(Stroke::new(2.0)),
                );
            }
            for (index, value) in main.iter().enumerate() {
                if regressed.get(index) == Some(&true) && value.is_finite() {
                    scope.draw_circle(Brush::solid(palette.worse), at(index, *value), 5.0);
                }
            }
        }),
    );
    Row(
        Modifier::empty().fill_max_width(),
        RowSpec::new().horizontal_arrangement(if dates.len() > 1 {
            LinearArrangement::SpaceBetween
        } else {
            LinearArrangement::Center
        }),
        move || {
            let ends = dates
                .first()
                .into_iter()
                .chain(dates.last().filter(|_| dates.len() > 1));
            for date in ends {
                Text(
                    date.clone(),
                    Modifier::empty(),
                    text_style(11.0, palette.muted, None),
                );
            }
        },
    );
}

/// How far the first and the last night sit from a trend chart's sides.
const TREND_INSET: f32 = 6.0;

/// A run's frames as a card has them: loading, loaded, failed, or never
/// kept, by a run measured after a warm-up.
#[derive(Clone, Debug, PartialEq)]
enum FramesState {
    Loading,
    Loaded(Rc<PerfRunFrames>),
    Failed(String),
}

/// Loads a run's own `file` from `source` once, for every chart of its card.
#[composable]
fn run_frames(source: FrameSource, file: String) -> MutableState<FramesState> {
    let state = cranpose_core::rememberMutableStateOf(|| FramesState::Loading);
    cranpose_core::LaunchedEffect(file.clone(), async move |scope| {
        if file.is_empty() {
            state.set(FramesState::Failed(
                "The run names no file of its frames.".to_string(),
            ));
            return;
        }
        match source.clone() {
            FrameSource::Files(files) => state.set(match files.get(&file) {
                Some(json) => loaded(PerfRunFrames::parse(json)),
                None => FramesState::Failed(format!("No frames for {file}.")),
            }),
            FrameSource::Http(client) => {
                let url = format!("{DATA_URL}/{file}");
                scope.launch_background(
                    move |_token| async move {
                        let json = client
                            .get_text(&url)
                            .await
                            .map_err(|error| format!("The run's frames did not load: {error}"))?;
                        PerfRunFrames::parse(&json)
                    },
                    move |result| state.set(loaded(result)),
                );
            }
        }
    });
    state
}

fn loaded(result: Result<PerfRunFrames, String>) -> FramesState {
    match result {
        Ok(frames) => FramesState::Loaded(Rc::new(frames)),
        Err(error) => FramesState::Failed(error),
    }
}

/// A run's scenarios to choose from, then the chosen one's `start`: every
/// subject's `metric` since the launch, from the run's own file at `source`,
/// then the metric's median as a bar in its line's colour.
#[composable]
fn RunView(
    palette: Palette,
    run: Rc<PerfRun>,
    subjects: Rc<Vec<(usize, PerfSubject)>>,
    source: FrameSource,
    scenario: MutableState<String>,
    start: &'static str,
    metric: Metric,
) {
    let focus = Focus::remember();
    render_scenario_chips(palette, run.scenarios.keys().cloned().collect(), scenario);
    let frames = run_frames(source, run.file.clone()).get();
    let selection = Selection {
        scenario: shown_scenario(&run, &scenario.get()),
        start,
        metric,
    };
    let workload = match &frames {
        _ if run.kind == "esp32" => Some("Fixed 320 × 480 layout".to_string()),
        FramesState::Loaded(detail) => detail
            .tier(&selection.scenario)
            .map(|tier| format!("Tier {tier}")),
        _ => None,
    };
    if let Some(workload) = workload {
        Text(
            workload,
            Modifier::empty(),
            text_style(14.0, palette.text, None),
        );
    }
    let measured = &run.scenarios[&selection.scenario];
    let subjects = if subjects.iter().all(|(_, s)| measured.includes(&s.name)) {
        subjects
    } else {
        for (_, subject) in subjects.iter().filter(|(_, s)| !measured.includes(&s.name)) {
            let message = run.omission(&selection.scenario, subject);
            Text(
                message,
                Modifier::empty(),
                text_style(14.0, palette.text, None),
            );
        }
        Rc::new(
            subjects
                .iter()
                .filter(|(_, s)| measured.includes(&s.name))
                .cloned()
                .collect(),
        )
    };
    let lines = launch_lines(palette, &run, &frames, &selection, &subjects);
    LaunchChart(
        palette,
        focus,
        frames,
        run.duration_ms(),
        selection.clone(),
        lines.clone(),
    );
    SubjectBars(palette, focus, run, subjects, selection, lines);
}

/// A device's latest framework comparison: the chosen start and metric of
/// the chosen scenario, one chart and every framework's bar.
#[composable]
fn Frameworks(palette: Palette, run: Rc<PerfRun>, source: FrameSource) {
    // Alphabetical: each keeps its line's colour whatever the bars' order.
    let mut subjects: Vec<(usize, PerfSubject)> =
        run.subjects.iter().cloned().enumerate().collect();
    subjects.sort_by(|(_, a), (_, b)| a.name.cmp(&b.name));
    let subjects = Rc::new(subjects);
    let metric = cranpose_core::rememberMutableStateOf(|| Metric::Fps);
    let start = cranpose_core::rememberMutableStateOf(|| STARTS[0].0);
    let scenario = cranpose_core::rememberMutableStateOf(String::new);
    let place = if run.kind == "browser" {
        "Frameworks in the browser"
    } else {
        "Frameworks"
    };
    let title = format!("{place} · {} · {}", run.device, run.date());
    render_card(
        palette,
        title,
        Rc::new(move || {
            render_note_box(palette, 1, provisional_note(palette, &run));
            render_start_chips(palette, start);
            render_metric_chips(palette, metric, Metric::of(&run));
            RunView(
                palette,
                Rc::clone(&run),
                Rc::clone(&subjects),
                source.clone(),
                scenario,
                start.get(),
                metric.get(),
            );
            Text(
                metric.get().about_in(&run),
                Modifier::empty(),
                text_style(12.0, palette.muted, None),
            );
            let active_scenario = shown_scenario(&run, &scenario.get());
            ScreenPictures(palette, Rc::clone(&run), active_scenario.clone());
            render_note_box(palette, 2, gauntlet_profile_note(&run, &active_scenario));
            let accessibility = accessibility_note(palette, &run, [&active_scenario], start.get());
            render_note_box(palette, 4, accessibility);
            render_mangohud_note(palette, &run);
            render_panel_note(palette, &run);
            render_note_box(palette, 3, Some(card_how_note(palette, &run)));
        }),
    );
}

// The refresh rate of a board's panel, which caps the frames a second that
// it shows.
fn render_panel_note(palette: Palette, run: &PerfRun) {
    let Some(hz) = run.protocol.panel_hz else {
        return;
    };
    Text(
        format!(
            "The {} panel shows {hz:.2} pictures a second: shown fps counts each second's drawn \
             frames up to the pictures the panel shows in it from the first frame on, and the \
             bars rank by it.",
            run.device
        ),
        Modifier::empty(),
        text_style(12.0, palette.muted, None),
    );
}

// What counted a Linux run's presents, the present setting every subject
// had on each screen, and the display's mode.
fn render_mangohud_note(palette: Palette, run: &PerfRun) {
    let Some(version) = run.protocol.mangohud.as_deref() else {
        return;
    };
    if run.mangohud_logs().is_none() {
        return;
    }
    let present = run.protocol.present.as_deref().unwrap_or("");
    let display = run
        .protocol
        .display
        .as_deref()
        .map_or_else(String::new, |display| format!(" on {display}"));
    let span = run.duration_ms() / 1000.0;
    Text(
        format!(
            "Presents counted by MangoHud {version}{display}; {present}. Each launch is measured \
             for {span} s from its start."
        ),
        Modifier::empty(),
        text_style(12.0, palette.muted, None),
    );
}

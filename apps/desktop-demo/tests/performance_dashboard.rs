//! The Performance tab reads the run index the nightly publishes and shows
//! the latest night, the trend, and the framework comparison on each device.

use std::{
    collections::BTreeMap,
    rc::Rc,
    sync::{Arc, Mutex},
};

use cranpose_core::CompositionLocalProvider;
use cranpose_services::{local_uri_handler, UriHandler, UriHandlerError, UriHandlerRef};
use cranpose_testing::{
    robot::{create_headless_robot_test, RobotTestRule, TestRenderer},
    ComposeTestRule,
};
use cranpose_ui::Size;
use desktop_app::app::performance_dashboard::{
    launch_fps, FrameSource, LegSamples, PerfIndex, PerformanceDashboard,
};

/// Two nights and framework comparisons on two devices, the phone's twice, in
/// `publish.py`'s index format, each start apart: oldest first. The Pixel's
/// run predates keeping the starts apart.
const INDEX: &str = r#"{"runs": [
 {"file": "runs/g.json", "kind": "frameworks", "started_at": "2026-10-03T12:00:00+00:00",
  "device": "Pixel 8", "protocol": {"run_s": 10, "from_launch": true},
  "subjects": [{"name": "compose", "label": "compose"}, {"name": "cranpose", "label": "cranpose"}],
  "scenarios": {"gauntlet": {"legs": 4, "failures": {"compose": "an older run's failure"},
    "summary": {"compose": {"fps": 3.3}, "cranpose": {"fps": 7.7}}, "verdicts": {}}},
  "confirmed_regressions": {"gauntlet": ["fps"]}},
 {"file": "runs/d.json", "kind": "frameworks", "started_at": "2026-10-04T12:00:00+00:00",
  "device": "EVR-AL00", "protocol": {"run_s": 10, "starts": ["first", "second"]},
  "subjects": [{"name": "compose", "label": "compose"}, {"name": "cranpose", "label": "cranpose"}],
  "scenarios": {"gauntlet": {"legs": 4, "starts": {
    "first": {"summary": {"compose": {"fps": 4.1}, "cranpose": {"fps": 8.2}}},
    "second": {"summary": {"compose": {"fps": 4.7}, "cranpose": {"fps": 8.6}}}}}}},
 {"file": "runs/a.json", "kind": "nightly", "started_at": "2026-10-05T01:30:00+00:00",
  "device": "EVR-AL00", "main": "aaaaaaaaa111", "release": "v0.9.7", "protocol": {"run_s": 10, "starts": ["first", "second"]},
  "subjects": [{"name": "cranpose-release", "label": "v0.9.7"}, {"name": "cranpose", "label": "aaaaaaaaa"}],
  "scenarios": {"gauntlet": {"legs": 8, "starts": {
    "first": {"summary": {"cranpose-release": {"fps": 30.0, "cpu_ms_per_frame": 60.0}, "cranpose": {"fps": 31.0, "cpu_ms_per_frame": 59.0}},
              "verdicts": {"fps": "same", "cpu_ms_per_frame": "same", "desired_to_present_p50_ms": "same"}},
    "second": {"summary": {"cranpose-release": {"fps": 50.0, "cpu_ms_per_frame": 33.0, "desired_to_present_p50_ms": 26.0},
                           "cranpose": {"fps": 52.0, "cpu_ms_per_frame": 32.0, "desired_to_present_p50_ms": 26.0}},
               "verdicts": {"fps": "same", "cpu_ms_per_frame": "same", "desired_to_present_p50_ms": "same"}}}}}},
 {"file": "runs/b.json", "kind": "nightly", "started_at": "2026-10-06T01:30:00+00:00",
  "device": "EVR-AL00", "main": "bbbbbbbbb222", "release": "v0.9.8", "protocol": {"run_s": 10, "starts": ["first", "second"]},
  "subjects": [{"name": "cranpose-release", "label": "v0.9.8"}, {"name": "cranpose", "label": "bbbbbbbbb"}],
  "scenarios": {"gauntlet": {"legs": 16, "starts": {
    "first": {"summary": {"cranpose-release": {"fps": 31.0, "cpu_ms_per_frame": 61.0, "desired_to_present_p50_ms": 30.0},
                          "cranpose": {"fps": 33.5, "cpu_ms_per_frame": 58.0, "desired_to_present_p50_ms": 29.0}},
              "verdicts": {"fps": "better", "cpu_ms_per_frame": "same", "desired_to_present_p50_ms": "same"}},
    "second": {"summary": {"cranpose-release": {"fps": 52.0, "cpu_ms_per_frame": 32.0, "desired_to_present_p50_ms": 26.0},
                           "cranpose": {"fps": 49.4, "cpu_ms_per_frame": 34.0, "desired_to_present_p50_ms": 26.1}},
               "verdicts": {"fps": "worse", "cpu_ms_per_frame": "worse", "desired_to_present_p50_ms": "same"},
               "confirmed": ["cpu_ms_per_frame", "fps"]}}},
   "feed": {"legs": 8, "starts": {
    "first": {"summary": {"cranpose-release": {"fps": 58.0, "cpu_ms_per_frame": 16.1}, "cranpose": {"fps": 58.5, "cpu_ms_per_frame": 16.0}},
              "verdicts": {"fps": "same", "cpu_ms_per_frame": "same", "desired_to_present_p50_ms": "same"}},
    "second": {"summary": {"cranpose-release": {"fps": 60.0, "cpu_ms_per_frame": 14.8}, "cranpose": {"fps": 60.0, "cpu_ms_per_frame": 14.6}},
               "verdicts": {"fps": "same", "cpu_ms_per_frame": "same", "desired_to_present_p50_ms": "same"}}}}}},
 {"file": "runs/c.json", "kind": "ab", "started_at": "2026-10-05T12:00:00+00:00",
  "device": "EVR-AL00", "protocol": {"run_s": 10, "starts": ["first", "second"]},
  "subjects": [{"name": "compose", "label": "BOM 2026.09.00"}, {"name": "cranpose", "label": "main"}],
  "scenarios": {"gauntlet": {"legs": 16, "starts": {
    "first": {"summary": {"compose": {"fps": 12.0}, "cranpose": {"fps": 40.1}}},
    "second": {"summary": {"compose": {"fps": 26.5}, "cranpose": {"fps": 52.8}}}}}}},
 {"file": "runs/f.json", "kind": "browser", "started_at": "2026-10-06T06:10:00+00:00",
  "device": "Apple M3 Pro · Chrome 154", "main": "ccccccccc333", "protocol": {"run_s": 10, "starts": ["first", "second"]},
  "subjects": [
   {"name": "egui", "label": "egui 0.36.2", "source": "benchmarks/compose-vs-cranpose/egui-app/src/lib.rs"},
   {"name": "web", "label": "Web Chrome 154.0.8037.98",
    "source": "benchmarks/compose-vs-cranpose/web-app/src/gauntlet.ts"}],
  "scenarios": {"gauntlet": {"legs": 4, "starts": {
    "first": {"summary": {"egui": {"fps": 45.0, "ram_mb": 940.1}, "web": {"fps": 30.2, "ram_mb": 1010.5}}},
    "second": {"summary": {"egui": {"fps": 49.8, "ram_mb": 935.3}, "web": {"fps": 37.8, "ram_mb": 1002.7}}}}}}},
 {"file": "runs/e.json", "kind": "frameworks", "started_at": "2026-10-06T06:40:00+00:00",
  "device": "Apple M3 Pro", "main": "ccccccccc333", "protocol": {"run_s": 20, "starts": ["first", "second"], "rounds": 3},
  "subjects": [
   {"name": "egui", "label": "egui 0.36.2", "source": "benchmarks/compose-vs-cranpose/egui-app/src/lib.rs"},
   {"name": "compose", "label": "Compose Multiplatform 1.12.1",
    "source": "benchmarks/compose-vs-cranpose/shared-compose/dev/perfcompare/compose/Gauntlet.kt"},
   {"name": "avalonia", "label": "Avalonia 12.1.3", "source": "benchmarks/compose-vs-cranpose/avalonia-app/Gauntlet.cs"},
   {"name": "iced", "label": "iced 0.14.0"}],
  "scenarios": {"gauntlet": {"legs": 12, "starts": {
    "first": {"summary": {"compose": {"fps": 17.1, "first_frame_s": 2.5, "ram_mb": 412.0, "gpu_ram_mb": 96.4},
                          "egui": {"fps": 55.7, "first_frame_s": 0.9, "ram_mb": 120.4, "gpu_ram_mb": 33.0},
                          "avalonia": {"fps": 17.3, "ram_mb": 180.2}},
              "failures": {"iced": "process 4242 shows no window"}},
    "second": {"summary": {"compose": {"fps": 19.0, "first_frame_s": 2.0, "ram_mb": 400.0, "gpu_ram_mb": 95.0},
                           "egui": {"fps": 58.1, "first_frame_s": 0.6, "ram_mb": 118.0, "gpu_ram_mb": 32.0},
                           "avalonia": {"fps": 18.0, "ram_mb": 175.0}}}}}}}
]}"#;

/// The desktop run's own file: egui's first starts draw from 900 ms at 60
/// fps, its second from 600 ms; Compose's first from 2500 ms at 20 fps, its
/// second from 2000 ms. egui's first start sampled its memory, no leg its
/// cores.
fn frames() -> FrameSource {
    let steady = |first: f64, interval: f64| -> Vec<f64> {
        (0..)
            .map(|frame| first + f64::from(frame) * interval)
            .take_while(|time| *time < 3000.0)
            .collect()
    };
    let run = serde_json::json!({"scenarios": [{"scenario": "gauntlet", "extras": "--ei tier 3", "legs": [
        {"subject": "egui", "start": "first", "frame_ms": steady(900.0, 1000.0 / 60.0),
         "samples": {"t_ms": [500, 1000, 2000, 3000], "ram_mb": [110, 120, 130, 150]}},
        {"subject": "egui", "start": "second", "frame_ms": steady(600.0, 1000.0 / 60.0)},
        {"subject": "compose", "start": "first", "frame_ms": steady(2500.0, 50.0)},
        {"subject": "compose", "start": "second", "frame_ms": steady(2000.0, 50.0)},
        {"subject": "compose", "start": "second", "frame_ms": steady(2000.0, 50.0), "disturbed": true}
    ]}]});
    FrameSource::Files(Rc::new(BTreeMap::from([(
        "runs/e.json".to_string(),
        run.to_string(),
    )])))
}

// The browser runs of two nights, oldest first: the Mac's on Chrome 155, then
// on Chrome 156; the phone's on Chrome 155, then one whose every launch
// failed.
const BROWSER_INDEX: &str = r#"{"runs": [
 {"file": "runs/mac-155.json", "kind": "browser", "started_at": "2026-10-26T07:00:00+00:00",
  "device": "Apple M3 Pro · Chrome 155", "protocol": {"run_s": 10, "starts": ["first", "second"]},
  "subjects": [{"name": "web", "label": "Web Chrome 155"}],
  "scenarios": {"gauntlet": {"legs": 2, "starts": {
    "first": {"summary": {"web": {"fps": 21.5}}}, "second": {"summary": {"web": {"fps": 22.5}}}}}}},
 {"file": "runs/phone-155.json", "kind": "browser", "started_at": "2026-10-26T07:40:00+00:00",
  "device": "EVR-AL00 · Chrome 155", "protocol": {"run_s": 10, "starts": ["first", "second"]},
  "subjects": [{"name": "web", "label": "Web Chrome 155"}],
  "scenarios": {"gauntlet": {"legs": 2, "starts": {
    "first": {"summary": {"web": {"fps": 13.5}}}, "second": {"summary": {"web": {"fps": 14.0}}}}}}},
 {"file": "runs/mac-156.json", "kind": "browser", "started_at": "2026-10-27T07:00:00+00:00",
  "device": "Apple M3 Pro · Chrome 156", "protocol": {"run_s": 10, "starts": ["first", "second"]},
  "subjects": [{"name": "web", "label": "Web Chrome 156"}],
  "scenarios": {"gauntlet": {"legs": 2, "starts": {
    "first": {"summary": {"web": {"fps": 25.3}}}, "second": {"summary": {"web": {"fps": 26.2}}}}}}},
 {"file": "runs/phone-155-failed.json", "kind": "browser", "started_at": "2026-10-27T07:40:00+00:00",
  "device": "EVR-AL00 · Chrome 155", "protocol": {"run_s": 10, "starts": ["first", "second"]},
  "subjects": [{"name": "web", "label": "Web Chrome 155"}],
  "scenarios": {"gauntlet": {"legs": 0, "starts": {
    "first": {"summary": {"web": {}}, "failures": {"web": "the page found no server"}},
    "second": {"summary": {"web": {}}}}}}}
]}"#;

fn labels() -> Vec<String> {
    labels_of(INDEX, frames())
}

fn labels_of(index: &str, source: FrameSource) -> Vec<String> {
    let index = Rc::new(PerfIndex::parse(index).expect("the fixture parses"));
    let mut rule = ComposeTestRule::new();
    rule.set_content(move || PerformanceDashboard(Rc::clone(&index), None, source.clone()))
        .expect("the dashboard composes");
    let root = rule
        .placed_semantics(Size::new(1100.0, 1800.0))
        .expect("the dashboard lays out")
        .expect("the dashboard places something");
    root.flatten()
        .into_iter()
        .filter_map(|node| node.label.clone())
        .collect()
}

fn shows(labels: &[String], text: &str) -> bool {
    labels.iter().any(|label| label == text)
}

const DESKTOP_CARD: &str = "Frameworks · Apple M3 Pro · 2026-10-06";

/// Where `text` first appears after `marker`.
fn after(labels: &[String], marker: &str, text: &str) -> usize {
    let start = labels
        .iter()
        .position(|label| label == marker)
        .unwrap_or_else(|| panic!("no {marker}: {labels:?}"));
    start
        + labels[start..]
            .iter()
            .position(|label| label == text)
            .unwrap_or_else(|| panic!("no {text} after {marker}: {labels:?}"))
}

#[test]
fn the_latest_night_lists_each_scenario_of_the_start_chosen_with_both_builds() {
    let labels = labels();
    assert!(shows(&labels, "Tier 3"));
    assert!(
        shows(
            &labels,
            "Nightly · v0.9.8 against main bbbbbbbbb · EVR-AL00 · 2026-10-06"
        ),
        "{labels:?}"
    );
    assert!(
        shows(&labels, "+8.1%"),
        "the first start's change, shown first: {labels:?}"
    );
    assert!(shows(&labels, "feed"), "{labels:?}");
    assert!(
        !shows(&labels, "gauntlet ⚠"),
        "the first start had no confirmed regression: {labels:?}"
    );
    let mut robot = dashboard();
    choose(&mut robot, "Second start", 0);
    let texts = robot.get_all_text();
    // The row: its name, main's fps over the release's, the change, then
    // main's CPU ms over the release's.
    let row = after(&texts, "Second start", "gauntlet ⚠");
    assert_eq!(
        texts[row + 3..row + 6],
        ["-5.0%", "34.0", "32.0"],
        "the second start's table: {texts:?}"
    );
}

/// A night on a phone that tells its CPU's clocks: `cycles` of the release and
/// of main in million a frame, where the milliseconds rose from 32 to 37.
fn night_with_cycles(cycles: [f64; 2]) -> Vec<String> {
    let medians = |cpu_ms: f64, cycles: f64| serde_json::json!({"fps": 60.0, "cpu_ms_per_frame": cpu_ms, "cpu_mcycles_per_frame": cycles});
    let start = serde_json::json!({
        "summary": {"cranpose-release": medians(32.0, cycles[0]), "cranpose": medians(37.0, cycles[1])},
        "verdicts": {"fps": "same", "cpu_mcycles_per_frame": "better"}
    });
    let index = serde_json::json!({"runs": [{
        "file": "runs/n.json", "kind": "nightly", "started_at": "2026-12-25T01:30:00+00:00",
        "device": "EVR-AL00", "main": "ddddddddd444", "release": "v0.33.0",
        "protocol": {"run_s": 10, "starts": ["first", "second"]},
        "subjects": [{"name": "cranpose-release", "label": "v0.33.0"}, {"name": "cranpose", "label": "ddddddddd"}],
        "scenarios": {"feed": {"legs": 8, "starts": {"first": start, "second": start}}}
    }]});
    labels_of(&index.to_string(), FrameSource::Files(Rc::default()))
}

#[test]
fn the_nightly_table_says_where_less_work_took_longer_on_a_slower_clock() {
    let less_work = night_with_cycles([64.5, 55.7]);
    let row = after(&less_work, "app MiB", "feed");
    assert_eq!(
        less_work[row + 4..row + 8],
        ["37.0", "32.0", "55.7", "64.5"],
        "main's milliseconds and cycles over the release's: {less_work:?}"
    );
    let line = "less work on a slower clock";
    assert!(shows(&less_work, line), "{less_work:?}");
    assert!(shows(&less_work, "CPU M cycles per frame"), "{less_work:?}");

    let more_work = night_with_cycles([64.5, 74.2]);
    assert!(!shows(&more_work, line), "{more_work:?}");
    let untold = labels();
    assert!(
        !shows(&untold, "CPU M cycles") && !shows(&untold, "CPU M cycles per frame"),
        "a night whose phone told no clocks: {untold:?}"
    );
}

#[test]
fn a_card_shows_one_start_at_a_time_as_its_chips_choose() {
    let mut robot = dashboard();
    let texts = robot.get_all_text();
    assert!(
        texts.iter().any(|text| text == "55.7") && !texts.iter().any(|text| text == "58.1"),
        "the first start, shown first: {texts:?}"
    );
    choose(&mut robot, "Second start", 2);
    let texts = robot.get_all_text();
    assert!(
        texts.iter().any(|text| text == "58.1") && !texts.iter().any(|text| text == "55.7"),
        "the desktop card's second start: {texts:?}"
    );
}

#[test]
fn a_run_that_did_not_keep_the_starts_apart_is_left_out() {
    let labels = labels();
    assert!(
        !labels.iter().any(|label| label.contains("Pixel 8")),
        "{labels:?}"
    );
}

#[test]
fn the_frameworks_card_shows_each_frameworks_frame_rate() {
    let labels = labels();
    assert!(shows(&labels, "12.0"), "{labels:?}");
    assert!(shows(&labels, "40.1"), "{labels:?}");
}

#[test]
fn each_device_shows_its_latest_framework_comparison() {
    let labels = labels();
    assert!(shows(&labels, "55.7"), "the desktop run: {labels:?}");
    assert!(
        !shows(&labels, "4.1"),
        "the phone's older comparison gives way to its latest: {labels:?}"
    );
}

#[test]
fn the_browser_runs_have_a_card_of_their_own_beside_the_native_ones() {
    let labels = labels();
    assert!(
        shows(&labels, "45.0") && shows(&labels, "30.2"),
        "the browser run, which has no Compose to give it a card: {labels:?}"
    );
    assert!(
        shows(&labels, "55.7"),
        "the Mac's native comparison stays: {labels:?}"
    );
    assert!(
        shows(
            &labels,
            "Frameworks in the browser · Apple M3 Pro · Chrome 154 · 2026-10-06"
        ),
        "the card says it is the browser's: {labels:?}"
    );
}

#[test]
fn a_new_chrome_takes_the_card_of_the_old_on_the_same_machine() {
    let labels = labels_of(BROWSER_INDEX, FrameSource::Files(Rc::default()));
    assert!(
        shows(
            &labels,
            "Frameworks in the browser · Apple M3 Pro · Chrome 156 · 2026-10-27"
        ),
        "{labels:?}"
    );
    assert!(
        !labels
            .iter()
            .any(|label| label.contains("Apple M3 Pro · Chrome 155")),
        "the older Chrome's run has no card left: {labels:?}"
    );
}

#[test]
fn a_run_that_measured_nothing_leaves_the_one_before_it() {
    let labels = labels_of(BROWSER_INDEX, FrameSource::Files(Rc::default()));
    assert!(
        shows(
            &labels,
            "Frameworks in the browser · EVR-AL00 · Chrome 155 · 2026-10-26"
        ) && shows(&labels, "13.5"),
        "{labels:?}"
    );
    assert!(
        !labels
            .iter()
            .any(|label| label.contains("2026-10-27") && label.contains("EVR-AL00")),
        "{labels:?}"
    );
}

#[test]
fn frameworks_show_the_highest_frame_rate_first_and_the_reason_a_framework_has_none() {
    let labels = labels();
    let egui = after(&labels, DESKTOP_CARD, "egui 0.36.2");
    let avalonia = after(&labels, DESKTOP_CARD, "Avalonia 12.1.3");
    let compose = after(&labels, DESKTOP_CARD, "Compose Multiplatform 1.12.1");
    let iced = after(&labels, DESKTOP_CARD, "iced 0.14.0");
    assert!(
        egui < avalonia && avalonia < compose && compose < iced,
        "{labels:?}"
    );
    assert_eq!(
        labels[egui + 1],
        "egui 0.36.2 on the chart",
        "the bar is a checkbox named for its framework: {labels:?}"
    );
    assert_eq!(
        labels[egui + 2],
        "55.7",
        "the frame rate sits on the framework's bar: {labels:?}"
    );
    assert_eq!(
        labels[iced + 1],
        "process 4242 shows no window",
        "a framework whose launches failed shows why in place of its bar: {labels:?}"
    );
    let legend = labels
        .iter()
        .filter(|label| *label == "Compose Multiplatform 1.12.1")
        .count();
    assert_eq!(
        legend, 1,
        "its bar carries its line's colour: no legend beside it: {labels:?}"
    );
    assert!(shows(&labels, "20000 ms"), "the chart's end: {labels:?}");
}

#[test]
fn the_first_frame_is_a_metric_of_each_start() {
    let mut robot = dashboard();
    choose(&mut robot, "first frame ms", 1);
    let texts = robot.get_all_text();
    for value in ["900", "2500"] {
        assert!(texts.iter().any(|text| text == value), "{value}: {texts:?}");
    }
    choose(&mut robot, "Second start", 2);
    let texts = robot.get_all_text();
    for value in ["600", "2000"] {
        assert!(texts.iter().any(|text| text == value), "{value}: {texts:?}");
    }
}

#[test]
fn the_frame_rate_since_the_launch_is_zero_before_the_first_frame_and_after_a_stall() {
    // 60 fps from 1000 ms to 2000 ms, then nothing.
    let frames: Vec<f64> = (0..=60)
        .map(|frame| 1000.0 + f64::from(frame) * 1000.0 / 60.0)
        .collect();
    let rates = launch_fps(&frames, 4000.0, 500.0);
    assert_eq!(rates.len(), 9, "0, 500, ... 4000 ms");
    assert_eq!(&rates[..2], &[0.0, 0.0], "nothing before the first frame");
    assert!((rates[3] - 60.0).abs() < 2.5, "a steady 60 fps: {rates:?}");
    assert_eq!(
        &rates[6..],
        &[0.0, 0.0, 0.0],
        "a window without a frame reads 0: {rates:?}"
    );
}

#[test]
fn frames_shown_together_at_the_start_never_read_more_than_they_are() {
    // Two frames 0.05 ms apart, then 60 fps.
    let mut frames = vec![100.0, 100.05];
    frames.extend((1..120).map(|frame| 100.05 + f64::from(frame) * 1000.0 / 60.0));
    let rates = launch_fps(&frames, 2000.0, 50.0);
    let highest = rates.iter().copied().fold(0.0, f64::max);
    assert!(highest <= 62.0, "no spike: {rates:?}");
    assert!(
        (rates[2] - 2.0).abs() < 0.01 && (rates[3] - 8.0).abs() < 0.01,
        "one frame in the last 500 ms reads 2 fps, four read 8: {rates:?}"
    );
}

#[test]
fn frames_that_alternate_short_and_long_read_their_average_rate() {
    // 16.7 ms then 33.3 ms, over and over: 40 frames a second.
    let mut frames = vec![0.0];
    while frames.len() < 200 {
        let last = frames[frames.len() - 1];
        let next = if frames.len() % 2 == 1 {
            1000.0 / 60.0
        } else {
            1000.0 / 30.0
        };
        frames.push(last + next);
    }
    let rates = launch_fps(&frames, 4000.0, 250.0);
    for rate in &rates[4..] {
        assert!(
            (rate - 40.0).abs() < 2.5,
            "the average, not 60 or 30: {rates:?}"
        );
    }
}

// A browser run whose Cranpose name takes two lines on a phone.
const PHONE_INDEX: &str = r#"{"runs": [
 {"file": "runs/f.json", "kind": "browser", "started_at": "2026-11-14T06:10:00+00:00",
  "device": "Apple M3 Pro · Chrome 157", "main": "b600bd70e", "protocol": {"run_s": 10, "starts": ["first", "second"]},
  "subjects": [
   {"name": "cranpose", "label": "Cranpose 0.24.0 main b600bd70e"},
   {"name": "egui", "label": "egui 0.37.0"}],
  "scenarios": {"wall": {"legs": 4, "starts": {
    "first": {"summary": {"cranpose": {"fps": 43.2}, "egui": {"fps": 20.0}}},
    "second": {"summary": {"cranpose": {"fps": 44.0}, "egui": {"fps": 20.1}}}}}}}
]}"#;

#[test]
fn a_framework_name_that_wraps_on_a_phone_shows_both_of_its_lines() {
    let index = Rc::new(PerfIndex::parse(PHONE_INDEX).expect("the fixture parses"));
    let mut robot = create_headless_robot_test(393, 1200, move || {
        PerformanceDashboard(Rc::clone(&index), None, FrameSource::Files(Rc::default()));
    });
    let rects = robot.get_all_rects();
    let name = |text: &str| {
        rects
            .iter()
            .find_map(|(bounds, label)| (label.as_deref() == Some(text)).then_some(*bounds))
            .unwrap_or_else(|| panic!("no {text}: {rects:?}"))
    };
    let long = name("Cranpose 0.24.0 main b600bd70e");
    let short = name("egui 0.37.0");
    assert!(
        long.height >= 2.0 * short.height - 0.5,
        "two lines tall: {long:?} against one line {short:?}"
    );
    assert!(
        long.y + long.height <= short.y,
        "the second line ends above the next row: {long:?} {short:?}"
    );
}

// A nightly's 3 s first starts: the release's two launches draw from 300 ms;
// two of main's four draw from 300 ms, two from 2200 ms, all at 60 fps.
const LATE_INDEX: &str = r#"{"runs": [
 {"file": "runs/late.json", "kind": "nightly", "started_at": "2026-11-15T03:30:00+00:00",
  "device": "EVR-AL00", "main": "faa5dd089", "release": "v0.24.0", "protocol": {"run_s": 3, "starts": ["first", "second"]},
  "subjects": [{"name": "cranpose-release", "label": "v0.24.0"}, {"name": "cranpose", "label": "faa5dd089"}],
  "scenarios": {"gauntlet": {"legs": 6, "starts": {
    "first": {"summary": {"cranpose-release": {"fps": 54.0}, "cranpose": {"fps": 47.5}},
              "verdicts": {"fps": "inconclusive"}}}}}}
]}"#;

#[test]
fn a_chart_line_is_one_launch_and_never_an_average_of_two() {
    let steady = |first: f64| -> Vec<f64> {
        (0..)
            .map(|frame| first + f64::from(frame) * 1000.0 / 60.0)
            .take_while(|time| *time < 3000.0)
            .collect()
    };
    let run = serde_json::json!({"scenarios": [{"scenario": "gauntlet", "legs": [
        {"subject": "cranpose-release", "start": "first", "frame_ms": steady(300.0)},
        {"subject": "cranpose-release", "start": "first", "frame_ms": steady(300.0)},
        {"subject": "cranpose", "start": "first", "frame_ms": steady(300.0)},
        {"subject": "cranpose", "start": "first", "frame_ms": steady(2200.0)},
        {"subject": "cranpose", "start": "first", "frame_ms": steady(300.0)},
        {"subject": "cranpose", "start": "first", "frame_ms": steady(2200.0)}
    ]}]});
    let source = FrameSource::Files(Rc::new(BTreeMap::from([(
        "runs/late.json".to_string(),
        run.to_string(),
    )])));
    let mut robot = dashboard_of(LATE_INDEX, source);
    let rects = robot.get_all_rects();
    let labelled = |text: &str| {
        rects
            .iter()
            .find_map(|(bounds, label)| (label.as_deref() == Some(text)).then_some(*bounds))
            .unwrap_or_else(|| panic!("no {text}: {rects:?}"))
    };
    // The nightly's chart comes first, the trend's after it.
    let top = labelled("60");
    let end = labelled("3000 ms");
    let at = top.x + (end.x + end.width - top.x) * 0.5;
    robot.move_to(at, top.y + BETWEEN_Y);
    robot.wait_for_motion();
    let texts = robot.get_all_text();
    assert!(
        !texts.iter().any(|text| text == "30.0 fps"),
        "no launch drew 30 fps at 1.5 s: {texts:?}"
    );
    robot.move_to(at, top.y + COMPOSE_Y);
    let texts = robot.get_all_text();
    assert!(
        texts.iter().any(|text| text == "0.0 fps"),
        "the line is the lower of the two middle launches, a late one: {texts:?}"
    );
}

fn dashboard() -> RobotTestRule<TestRenderer> {
    dashboard_of(INDEX, frames())
}

fn dashboard_of(index: &str, source: FrameSource) -> RobotTestRule<TestRenderer> {
    let index = Rc::new(PerfIndex::parse(index).expect("the fixture parses"));
    create_headless_robot_test(1100, 4000, move || {
        PerformanceDashboard(Rc::clone(&index), None, source.clone());
    })
}

/// Clicks the `nth` chip named `name`, counted from the top.
fn choose(robot: &mut RobotTestRule<TestRenderer>, name: &str, nth: usize) {
    let chips: Vec<cranpose_ui::Rect> = robot
        .get_all_rects()
        .into_iter()
        .filter(|(_, text)| text.as_deref() == Some(name))
        .map(|(bounds, _)| bounds)
        .collect();
    let chip = chips
        .get(nth)
        .unwrap_or_else(|| panic!("no chip {nth} named {name}: {chips:?}"));
    assert!(robot.click_at(chip.x + chip.width / 2.0, chip.y + chip.height / 2.0));
    robot.wait_for_motion();
}

#[test]
fn a_board_card_shows_the_firmware_size_for_its_selected_layout() {
    let index = r#"{"runs":[{"kind":"esp32","device":"E32R35T","started_at":"2026-11-25",
        "protocol":{"starts":["first","second"]},"subjects":[{"name":"lvgl","label":"LVGL"},
        {"name":"slint","label":"Slint"}],"scenarios":{
        "demo":{"legs":2,"app_bytes":{"lvgl":524288}},
        "dashboard":{"legs":4,"app_bytes":{"lvgl":786432,"slint":1048576}}}}]}"#;
    let mut robot = dashboard_of(index, FrameSource::Files(Rc::default()));
    choose(&mut robot, "App size MiB", 0);
    choose(&mut robot, "demo", 0);
    let texts = robot.get_all_text();
    assert!(shows(&texts, "0.50"), "{texts:?}");
    assert!(
        shows(&texts, "This run recorded no measurement for Slint"),
        "{texts:?}"
    );
    choose(&mut robot, "dashboard", 0);
    let texts = robot.get_all_text();
    assert!(shows(&texts, "0.75") && shows(&texts, "1.00"), "{texts:?}");
}

// LVGL draws more frames a second than the ES3C35P's panel shows; Cranpose
// shows a few more of its frames.
const BOARD_INDEX: &str = r#"{"runs":[{"kind":"esp32","device":"ES3C35P","started_at":"2026-11-28",
    "protocol":{"run_s":5,"starts":["first","second"],"panel_hz":59.9},
    "subjects":[{"name":"cranpose","label":"Cranpose"},{"name":"lvgl","label":"LVGL 9.3.0"}],
    "scenarios":{"demo":{"legs":4,"starts":{
    "first":{"summary":{"cranpose":{"fps":56.6,"shown_fps":56.5,"frame_period_ms":16.667},
                        "lvgl":{"fps":58.8,"shown_fps":56.47,"frame_period_ms":16.0}}},
    "second":{"summary":{"cranpose":{"fps":55.6,"shown_fps":55.6},"lvgl":{"fps":58.0,"shown_fps":55.9}}}}}}}]}"#;

#[test]
fn a_board_card_ranks_by_the_frames_its_panel_shows_beside_the_frames_drawn() {
    let labels = labels_of(BOARD_INDEX, FrameSource::Files(Rc::default()));
    let card = "Frameworks · ES3C35P · 2026-11-28";
    let cranpose = after(&labels, card, "Cranpose");
    let lvgl = after(&labels, card, "LVGL 9.3.0");
    assert!(cranpose < lvgl, "the most frames shown first: {labels:?}");
    assert!(shows(&labels, "56.6 drawn · 56.5 shown"), "{labels:?}");
    assert!(shows(&labels, "58.8 drawn · 56.5 shown"), "{labels:?}");
    assert!(
        shows(
            &labels,
            "The ES3C35P panel shows 59.90 pictures a second: shown fps counts each second's \
             drawn frames up to the pictures the panel shows in it from the first frame on, and \
             the bars rank by it."
        ),
        "{labels:?}"
    );
}

#[test]
fn a_framework_card_explains_an_unimplemented_layout() {
    let index = r#"{"runs":[{"kind":"frameworks","device":"Apple M3 Pro","started_at":"2026-11-25",
        "protocol":{"starts":["first","second"]},"subjects":[{"name":"compose","label":"Compose"},
        {"name":"freya","label":"Freya"}],"scenarios":{"patchwork":{"legs":2,
        "unimplemented":["freya"],"app_bytes":{"compose":1024}}}}]}"#;
    let earlier = index
        .replace("\"unimplemented\":[\"freya\"],", "")
        .replace("\"protocol\":{", "\"protocol\":{\"max_other_cores\":0.5,");
    for report in [index, earlier.as_str()] {
        let mut robot = dashboard_of(report, FrameSource::Files(Rc::default()));
        let texts = robot.get_all_text();
        assert!(
            shows(
                &texts,
                "The Freya benchmark app did not implement Patchwork in this run"
            ),
            "{texts:?}"
        );
    }
}

#[test]
fn a_framework_card_shows_the_metric_chosen_and_a_dash_where_a_run_has_none() {
    let mut robot = dashboard();
    // The trend's chips come first, then the newest framework card's: the
    // desktop's.
    choose(&mut robot, "RAM MB", 1);
    let texts = robot.get_all_text();
    for value in ["412", "120", "180"] {
        assert!(texts.iter().any(|text| text == value), "{value}: {texts:?}");
    }
    assert!(
        !texts.iter().any(|text| text == "55.7"),
        "the desktop card's bars no longer show frame rates: {texts:?}"
    );
    choose(&mut robot, "GPU RAM MB", 1);
    let texts = robot.get_all_text();
    for value in ["96", "33", "–"] {
        assert!(texts.iter().any(|text| text == value), "{value}: {texts:?}");
    }
}

#[test]
fn a_framework_card_charts_the_sampled_metric_chosen_on_a_scale_that_fits_its_values() {
    let mut robot = dashboard();
    assert!(
        !robot.get_all_text().iter().any(|text| text == "150"),
        "the frame rate's grid stops at 60"
    );
    choose(&mut robot, "RAM MB", 1);
    let texts = robot.get_all_text();
    for grid in ["100", "120", "140", "160"] {
        assert!(
            texts.iter().any(|text| text == grid),
            "egui's memory, 110 MB to 150 MB, far above zero, on a grid every 20 from 100: \
             {grid}: {texts:?}"
        );
    }
}

#[test]
fn a_metric_no_launch_sampled_or_no_one_can_sample_says_why_it_has_no_curve() {
    let mut robot = dashboard();
    choose(&mut robot, "CPU cores", 1);
    assert!(
        robot
            .get_all_text()
            .iter()
            .any(|text| text.starts_with("No launch of this start kept samples of it")),
        "a run from before the sampler"
    );
    choose(&mut robot, "GPU RAM MB", 1);
    assert!(
        robot
            .get_all_text()
            .iter()
            .any(|text| text.starts_with("No curve: the GPU's memory is read once")),
        "read once, at the run's end"
    );
}

#[test]
fn a_sample_stands_for_the_interval_since_the_one_before_and_nothing_past_the_last() {
    let samples: LegSamples =
        serde_json::from_str(r#"{"t_ms": [500, 1000, 1500], "cores": [1.0, null, 2.0]}"#)
            .expect("the samples parse");
    let cores = samples.every("cores", 2000.0, 250.0);
    let read: Vec<Option<f64>> = cores
        .iter()
        .map(|value| value.is_finite().then_some(*value))
        .collect();
    assert_eq!(
        read,
        [
            Some(1.0),
            Some(1.0),
            Some(1.0),
            None,
            None,
            Some(2.0),
            Some(2.0),
            None,
            None
        ],
        "from the launch to 500 ms the first sample; a sample without a value, and past the last, nothing"
    );
    assert!(samples.every("ram_mb", 2000.0, 250.0).is_empty());
}

#[test]
fn memory_puts_the_least_first_and_a_framework_without_a_value_last() {
    let mut robot = dashboard();
    let frameworks = [
        "egui 0.36.2",
        "Avalonia 12.1.3",
        "Compose Multiplatform 1.12.1",
    ];
    choose(&mut robot, "RAM MB", 1);
    let shown = robot.get_all_text();
    let at: Vec<usize> = frameworks
        .iter()
        .map(|name| after(&shown, DESKTOP_CARD, name))
        .collect();
    assert!(
        at[0] < at[1] && at[1] < at[2],
        "egui 120, Avalonia 180, Compose 412: {at:?}"
    );
    choose(&mut robot, "GPU RAM MB", 1);
    let shown = robot.get_all_text();
    let at: Vec<usize> = frameworks
        .iter()
        .map(|name| after(&shown, DESKTOP_CARD, name))
        .collect();
    assert!(
        at[0] < at[2] && at[2] < at[1],
        "egui 33, Compose 96, Avalonia none: {at:?}"
    );
}

#[test]
fn the_trend_follows_the_metric_chosen() {
    let mut robot = dashboard();
    choose(&mut robot, "CPU MHz", 0);
    let texts = robot.get_all_text();
    assert!(
        texts
            .iter()
            .any(|text| text == "gauntlet: CPU MHz, night by night"),
        "{texts:?}"
    );
}

// The desktop card's chart, from the corner its top grid label starts at to
// the right edge of its last time label, 190 points down.
fn desktop_chart(robot: &mut RobotTestRule<TestRenderer>) -> cranpose_ui::Rect {
    let rects = robot.get_all_rects();
    let labelled = |text: &str| -> Vec<cranpose_ui::Rect> {
        rects
            .iter()
            .filter(|(_, label)| label.as_deref() == Some(text))
            .map(|(bounds, _)| *bounds)
            .collect()
    };
    // The trend's grid has no 60; the desktop card's chart comes last.
    let top = *labelled("60").last().expect("the chart's top grid label");
    let end = labelled("20000 ms")[0];
    cranpose_ui::Rect {
        x: top.x - 2.0,
        y: top.y,
        width: end.x + end.width - (top.x - 2.0),
        height: 190.0,
    }
}

fn count(texts: &[String], text: &str) -> usize {
    texts.iter().filter(|shown| *shown == text).count()
}

// Two seconds in, a tenth of the 20 s run: egui draws 60 fps near the top of
// the desktop chart, Compose has not drawn yet and reads 0 at its bottom.
const AT_TWO_SECONDS: f32 = 0.1;
const EGUI_Y: f32 = 14.0;
const COMPOSE_Y: f32 = 185.0;
const BETWEEN_Y: f32 = 100.0;

#[test]
fn hovering_a_chart_names_the_framework_nearest_to_the_pointer_and_its_value_at_that_time() {
    let mut robot = dashboard();
    let chart = desktop_chart(&mut robot);
    // The browser card has a row of egui too.
    let rows = count(&robot.get_all_text(), "egui 0.36.2");
    let at = chart.x + chart.width * AT_TWO_SECONDS;
    robot.move_to(at, chart.y + EGUI_Y);
    robot.wait_for_motion();
    let texts = robot.get_all_text();
    for reading in ["2.00 s", "60.0 fps"] {
        assert!(
            texts.iter().any(|text| text == reading),
            "{reading}: {texts:?}"
        );
    }
    assert_eq!(
        count(&texts, "egui 0.36.2"),
        rows + 1,
        "the tooltip names egui: {texts:?}"
    );
    robot.move_to(at, chart.y + COMPOSE_Y);
    let texts = robot.get_all_text();
    assert!(texts.iter().any(|text| text == "0.0 fps"), "{texts:?}");
    assert_eq!(
        count(&texts, "Compose Multiplatform 1.12.1"),
        2,
        "a bar and the tooltip: {texts:?}"
    );
    assert_eq!(count(&texts, "egui 0.36.2"), rows, "{texts:?}");
}

#[test]
fn the_pointer_picks_up_a_curve_only_near_it_and_holds_it_until_another_comes_near() {
    let mut robot = dashboard();
    let chart = desktop_chart(&mut robot);
    let at = chart.x + chart.width * AT_TWO_SECONDS;
    let tooltip = |robot: &mut RobotTestRule<TestRenderer>| {
        robot.get_all_text().iter().any(|text| text == "2.00 s")
    };
    robot.move_to(at, chart.y + BETWEEN_Y);
    assert!(!tooltip(&mut robot), "no curve is near the pointer");
    robot.move_to(at, chart.y + EGUI_Y);
    assert!(tooltip(&mut robot), "egui is near");
    robot.move_to(at + 30.0, chart.y + BETWEEN_Y);
    let texts = robot.get_all_text();
    assert!(
        texts.iter().any(|text| text == "60.0 fps"),
        "the pointer holds egui while no other curve is near: {texts:?}"
    );
    robot.move_to(at, chart.y + COMPOSE_Y);
    let texts = robot.get_all_text();
    assert!(
        texts.iter().any(|text| text == "0.0 fps") && !texts.iter().any(|text| text == "60.0 fps"),
        "Compose is near now: {texts:?}"
    );
    robot.move_to(chart.x + chart.width / 2.0, chart.y - 30.0);
    assert!(
        !tooltip(&mut robot),
        "the pointer let go on leaving the chart"
    );
}

#[test]
fn touch_drag_over_chart_shows_no_tooltip_and_touch_tap_reads_curve() {
    let mut robot = dashboard();
    let chart = desktop_chart(&mut robot);
    let at = chart.x + chart.width * AT_TWO_SECONDS;
    let y = chart.y + EGUI_Y;
    let tooltip = |robot: &mut RobotTestRule<TestRenderer>| {
        robot.get_all_text().iter().any(|text| text == "2.00 s")
    };

    robot
        .shell_mut()
        .set_pointer_source(cranpose_app_shell::PointerSource::Touch);
    robot.shell_mut().pointer_pressed_at_position(at, y);
    robot.advance_time(16_666_667);
    assert!(
        !tooltip(&mut robot),
        "touch down on a chart must not open the tooltip before deciding tap vs scroll"
    );
    for step in 1..=6 {
        robot.shell_mut().set_cursor(at, y - step as f32 * 14.0);
        robot.advance_time(16_666_667);
    }
    robot.shell_mut().pointer_released();
    robot.wait_for_motion();
    assert!(
        !tooltip(&mut robot),
        "touch drag over a chart must leave no tooltip open"
    );

    // A quick touch tap inspects the curve under the finger.
    let chart = desktop_chart(&mut robot);
    let at = chart.x + chart.width * AT_TWO_SECONDS;
    let y = chart.y + EGUI_Y;
    robot.shell_mut().pointer_pressed_at_position(at, y);
    robot.advance_time(16_666_667);
    robot.shell_mut().pointer_released();
    robot.wait_for_motion();
    assert!(
        tooltip(&mut robot),
        "a touch tap on a curve should open its tooltip"
    );

    // Dragging again cancels and clears the tapped tooltip.
    robot.shell_mut().pointer_pressed_at_position(at, y);
    for step in 1..=6 {
        robot.shell_mut().set_cursor(at, y + step as f32 * 14.0);
        robot.advance_time(16_666_667);
    }
    robot.shell_mut().pointer_released();
    robot.wait_for_motion();
    assert!(
        !tooltip(&mut robot),
        "starting a touch drag should clear a previously tapped chart tooltip"
    );
}

fn scrolled_phone_dashboard() -> (RobotTestRule<TestRenderer>, cranpose_ui::ScrollState, f32) {
    let index = Rc::new(PerfIndex::parse(INDEX).expect("the fixture parses"));
    let source = frames();
    let scroll_slot: Rc<std::cell::RefCell<Option<cranpose_ui::ScrollState>>> =
        Rc::new(std::cell::RefCell::new(None));
    let scroll_out = Rc::clone(&scroll_slot);
    let mut robot = create_headless_robot_test(480, 700, move || {
        let scroll =
            cranpose_core::remember(|| cranpose_ui::ScrollState::new(0.0)).with(|state| *state);
        *scroll_out.borrow_mut() = Some(scroll);
        cranpose_ui::Column(
            cranpose_ui::Modifier::empty()
                .fill_max_size()
                .vertical_scroll(scroll, false),
            cranpose_ui::ColumnSpec::default(),
            {
                let index = Rc::clone(&index);
                let source = source.clone();
                move || PerformanceDashboard(Rc::clone(&index), None, source.clone())
            },
        );
    });
    robot.wait_for_motion();
    let scroll = scroll_slot.borrow().expect("scroll state initialized");
    let chart_y = desktop_chart(&mut robot).y;
    scroll.dispatch_raw_delta(chart_y - 60.0);
    robot.wait_for_motion();
    robot
        .shell_mut()
        .set_pointer_source(cranpose_app_shell::PointerSource::Touch);
    (robot, scroll, chart_y)
}

#[test]
fn touch_scroll_over_scrolled_dashboard_starts_no_fade_and_clears_tooltip() {
    let (mut robot, scroll, chart_y_full) = scrolled_phone_dashboard();
    let bar_bounds = rect_of(&mut robot, "55.7");
    let (bx, by) = (
        bar_bounds.x + bar_bounds.width / 2.0,
        bar_bounds.y + bar_bounds.height / 2.0,
    );
    let before_scroll = scroll.value_non_reactive();
    let event_at = |robot: &mut RobotTestRule<TestRenderer>, ms: i64| {
        let mut time = robot.shell_mut().exact_pointer_event_time(Some(ms));
        time.animation_time_nanos = robot.frame_time_nanos();
        time
    };

    robot.shell_mut().take_frame_owed();
    let down_time = event_at(&mut robot, 100);
    robot
        .shell_mut()
        .pointer_pressed_at_position_event_time(bx, by, down_time);
    robot.advance_time(16_666_667);
    assert!(
        !robot.shell_mut().take_frame_owed(),
        "touch down on a bar inside a scrolled dashboard must trigger no hover fade or press redraw"
    );
    for step in 1..=6 {
        robot
            .shell_mut()
            .set_cursor_at_time(bx, by - step as f32 * 8.0, Some(100 + step * 32));
        robot.advance_time(16_666_667);
    }
    assert!(
        !robot.shell_mut().has_active_animations(),
        "dragging past touch slop over a bar must leave no hover fade or tap-delay timer running"
    );
    robot.shell_mut().pointer_released_at_time(Some(360));
    robot.wait_for_motion();
    assert!(
        scroll.value_non_reactive() > before_scroll + 20.0,
        "touch drag over a bar must scroll the dashboard"
    );

    scroll.dispatch_raw_delta(-(scroll.value_non_reactive() - (chart_y_full - 60.0)));
    robot.wait_for_motion();
    let chart = desktop_chart(&mut robot);
    let (at, cy) = (chart.x + chart.width * AT_TWO_SECONDS, chart.y + EGUI_Y);
    let tooltip = |robot: &mut RobotTestRule<TestRenderer>| {
        robot.get_all_text().iter().any(|text| text == "2.00 s")
    };
    let tap_down = event_at(&mut robot, 500);
    robot
        .shell_mut()
        .pointer_pressed_at_position_event_time(at, cy, tap_down);
    robot.advance_time(16_666_667);
    robot.shell_mut().pointer_released_at_time(Some(520));
    robot.wait_for_motion();
    assert!(
        tooltip(&mut robot),
        "touch tap on chart should open tooltip"
    );

    let scroll_before_cancel = scroll.value_non_reactive();
    let drag_down = event_at(&mut robot, 700);
    robot
        .shell_mut()
        .pointer_pressed_at_position_event_time(at, cy, drag_down);
    for step in 1..=6 {
        robot
            .shell_mut()
            .set_cursor_at_time(at, cy - step as f32 * 8.0, Some(700 + step * 32));
        robot.advance_time(16_666_667);
    }
    robot.shell_mut().pointer_released_at_time(Some(960));
    robot.wait_for_motion();
    assert!(
        scroll.value_non_reactive() > scroll_before_cancel + 20.0,
        "touch drag over chart must scroll the dashboard"
    );
    assert!(
        !tooltip(&mut robot),
        "scroll claim Cancel must clear a previously tapped chart tooltip"
    );
}

// The rect of the first text `text` in the desktop card, after its heading.
fn rect_of(robot: &mut RobotTestRule<TestRenderer>, text: &str) -> cranpose_ui::Rect {
    robot
        .get_all_rects()
        .into_iter()
        .find(|(_, shown)| shown.as_deref() == Some(text))
        .unwrap_or_else(|| panic!("no {text}"))
        .0
}

fn click_on(robot: &mut RobotTestRule<TestRenderer>, text: &str) {
    let bounds = rect_of(robot, text);
    assert!(
        robot.click_at(
            bounds.x + bounds.width / 2.0,
            bounds.y + bounds.height / 2.0
        ),
        "{text} takes the click"
    );
    robot.wait_for_motion();
}

#[test]
fn a_bar_picked_keeps_only_it_and_the_others_picked_on_the_chart_and_reads_them_together() {
    let mut robot = dashboard();
    let chart = desktop_chart(&mut robot);
    let rows = count(&robot.get_all_text(), "egui 0.36.2");
    click_on(&mut robot, "55.7");
    click_on(&mut robot, "17.1");
    let texts = robot.get_all_text();
    assert!(
        texts
            .iter()
            .any(|text| text == "2 picked: the chart shows only them."),
        "{texts:?}"
    );
    // The pointer between the curves reads both at the time under it.
    robot.move_to(chart.x + chart.width * AT_TWO_SECONDS, chart.y + BETWEEN_Y);
    let texts = robot.get_all_text();
    for reading in ["2.00 s", "60.0 fps", "0.0 fps"] {
        assert!(
            texts.iter().any(|text| text == reading),
            "{reading}: {texts:?}"
        );
    }
    assert_eq!(count(&texts, "egui 0.36.2"), rows + 1, "{texts:?}");
    click_on(&mut robot, "Show all");
    let texts = robot.get_all_text();
    assert!(
        !texts
            .iter()
            .any(|text| text.ends_with(" picked: the chart shows only them.")),
        "{texts:?}"
    );
}

#[test]
fn picking_a_bar_moves_the_chart_to_its_new_scale_over_time() {
    let mut robot = crowded(20.0, [400.0, 500.0]);
    let bounds = rect_of(&mut robot, "20.0");
    robot.click_at(
        bounds.x + bounds.width / 2.0,
        bounds.y + bounds.height / 2.0,
    );
    assert!(
        robot.shell_mut().has_active_animations(),
        "the scale and the fades settle over time"
    );
    robot.wait_for_motion();
    assert!(!robot.shell_mut().has_active_animations());
}

// A card of twelve frameworks, each one's CPU time per frame the same through
// the run: Cranpose's `cranpose`, Compose and eight others 27 ms to 43 ms, two
// more `far`. The card shows the CPU time chosen.
fn crowded(cranpose: f64, far: [f64; 2]) -> RobotTestRule<TestRenderer> {
    let cpu: Vec<f64> = std::iter::once(cranpose)
        .chain((1..10).map(|rank| 25.0 + f64::from(rank) * 2.0))
        .chain(far)
        .collect();
    // A run compares frameworks when Compose is among them.
    let name = |rank: usize| match rank {
        0 => "cranpose".to_string(),
        1 => "compose".to_string(),
        _ => format!("framework-{rank}"),
    };
    let label = |rank: usize| match rank {
        0 => "Cranpose".to_string(),
        1 => "Compose".to_string(),
        _ => format!("Framework {rank}"),
    };
    let summary: serde_json::Value = cpu
        .iter()
        .enumerate()
        .map(|(rank, cpu)| {
            (
                name(rank),
                serde_json::json!({"fps": 30.0, "cpu_ms_per_frame": cpu}),
            )
        })
        .collect::<serde_json::Map<_, _>>()
        .into();
    let start = serde_json::json!({"summary": summary});
    let index = serde_json::json!({"runs": [{
        "file": "runs/crowded.json", "kind": "frameworks",
        "started_at": "2026-10-06T06:40:00+00:00", "device": "Crowded",
        "protocol": {"run_s": 10, "starts": ["first", "second"]},
        "subjects": (0..cpu.len())
            .map(|rank| serde_json::json!({"name": name(rank), "label": label(rank)}))
            .collect::<Vec<_>>(),
        "scenarios": {"gauntlet": {"legs": 24, "starts": {"first": start, "second": start}}}
    }]});
    let legs: Vec<serde_json::Value> = cpu
        .iter()
        .enumerate()
        .flat_map(|(rank, cpu)| {
            ["first", "second"].map(|start| {
                serde_json::json!({
                    "subject": name(rank), "start": start,
                    "samples": {"t_ms": [500, 1000, 3000], "cpu_ms_per_frame": [cpu, cpu, cpu]}
                })
            })
        })
        .collect();
    let frames = serde_json::json!({"scenarios": [{"scenario": "gauntlet", "legs": legs}]});
    let source = FrameSource::Files(Rc::new(BTreeMap::from([(
        "runs/crowded.json".to_string(),
        frames.to_string(),
    )])));
    let mut robot = dashboard_of(&index.to_string(), source);
    choose(&mut robot, "CPU ms per frame", 0);
    robot
}

#[test]
fn a_chart_leaves_out_the_frameworks_far_above_its_five_leaders() {
    let mut robot = crowded(20.0, [400.0, 500.0]);
    let texts = robot.get_all_text();
    let note = "Not charted: Framework 10, Framework 11. Reaching up to 500.0 ms/frame, they \
                would flatten the leaders.";
    assert!(texts.iter().any(|text| text == note), "{texts:?}");
    for grid in ["20", "40", "60"] {
        assert!(texts.iter().any(|text| text == grid), "{grid}: {texts:?}");
    }
    assert!(
        !texts.iter().any(|text| text == "600"),
        "the scale fits the leaders and the curves near them, not the two far above: {texts:?}"
    );
    assert_eq!(
        count(&texts, "Framework 11"),
        1,
        "the bars still show the two left out: {texts:?}"
    );
}

#[test]
fn a_chart_keeps_every_framework_within_one_and_a_half_times_the_reach_of_its_leaders() {
    let mut robot = crowded(20.0, [45.0, 49.0]);
    let texts = robot.get_all_text();
    assert!(
        !texts.iter().any(|text| text.starts_with("Not charted")),
        "{texts:?}"
    );
}

#[test]
fn a_chart_keeps_cranpose_even_when_it_is_the_one_far_out() {
    let mut robot = crowded(500.0, [400.0, 450.0]);
    let texts = robot.get_all_text();
    let note = "Not charted: Framework 10, Framework 11. Reaching up to 450.0 ms/frame, they \
                would flatten the leaders.";
    assert!(
        texts.iter().any(|text| text == note),
        "Cranpose is not among the left out, though it reaches farthest: {texts:?}"
    );
    assert!(
        !texts.iter().any(|text| text == "600"),
        "its curve rides the top edge of the leaders' scale: {texts:?}"
    );
}

#[test]
fn picked_bars_set_the_scale_of_the_chart_by_themselves() {
    let mut robot = crowded(20.0, [400.0, 500.0]);
    click_on(&mut robot, "20.0");
    click_on(&mut robot, "500.0");
    let texts = robot.get_all_text();
    assert!(
        texts.iter().any(|text| text == "600"),
        "a far framework picked brings its scale: {texts:?}"
    );
    click_on(&mut robot, "500.0");
    let texts = robot.get_all_text();
    for grid in ["10", "20"] {
        assert!(texts.iter().any(|text| text == grid), "{grid}: {texts:?}");
    }
    assert!(!texts.iter().any(|text| text == "600"), "{texts:?}");
}

struct RecordingUriHandler(Arc<Mutex<Vec<String>>>);

impl UriHandler for RecordingUriHandler {
    fn open_uri(&self, uri: &str) -> Result<(), UriHandlerError> {
        self.0.lock().expect("lock").push(uri.to_string());
        Ok(())
    }
}

#[test]
fn the_performance_links_open_the_benchmark_tabs() {
    use desktop_app::app::{combined_app_with_initial_tab, DemoTab, TEST_ACTIVE_TAB_STATE};
    for (tab, label) in [
        (DemoTab::Gauntlet, "Open Gauntlet"),
        (DemoTab::StillWall, "Open Still Wall"),
        (DemoTab::Patchwork, "Open Patchwork"),
    ] {
        // The compact header keeps the tab picker closed. Only the links in
        // the Performance tab can open the requested benchmark here.
        let mut robot = create_headless_robot_test(540, 900, || {
            combined_app_with_initial_tab(Some(DemoTab::Performance));
        });
        let link = rect_of(&mut robot, label);
        assert!(robot.click_at(link.x + link.width / 2.0, link.y + link.height / 2.0));
        robot.wait_for_idle();
        assert_eq!(
            TEST_ACTIVE_TAB_STATE.with(|state| state.borrow().map(|tab| tab.get())),
            Some(tab)
        );
        assert!(robot.get_all_text().iter().any(|label| label == "Tier"));
    }
}

#[test]
fn the_methodology_card_explains_external_measurement_and_toggles_details() {
    let mut robot = dashboard();
    let texts = robot.get_all_text();
    assert!(
        texts
            .iter()
            .any(|text| text == "How benchmarks are measured"),
        "{texts:?}"
    );
    assert!(
        texts.iter().any(
            |text| text.contains("FrameCount.app") && text.contains("SurfaceFlinger --latency")
        ),
        "{texts:?}"
    );
    assert!(
        texts.iter().any(|text| text == "Full methodology"),
        "{texts:?}"
    );
    assert!(
        !texts.iter().any(|text| text == "FrameCount.swift"),
        "details stay collapsed until opened: {texts:?}"
    );

    click_on(&mut robot, "More details");
    let expanded = robot.get_all_text();
    assert!(
        expanded.iter().any(|text| text == "Hide details"),
        "{expanded:?}"
    );
    for link in [
        "desktop.py",
        "FrameCount.swift",
        "perf_window.sh",
        "Benchmark README",
    ] {
        assert!(
            expanded.iter().any(|text| text == link),
            "missing {link}: {expanded:?}"
        );
    }

    click_on(&mut robot, "Hide details");
    let collapsed = robot.get_all_text();
    assert!(
        !collapsed.iter().any(|text| text == "FrameCount.swift"),
        "{collapsed:?}"
    );
}

#[test]
fn methodology_links_open_the_markdown_doc_and_harness_sources() {
    let opened = Arc::new(Mutex::new(Vec::new()));
    let handler: UriHandlerRef = Rc::new(RecordingUriHandler(Arc::clone(&opened)));
    let index = Rc::new(PerfIndex::parse(INDEX).expect("the fixture parses"));
    let source = frames();
    let mut robot = create_headless_robot_test(1100, 4000, move || {
        CompositionLocalProvider(vec![local_uri_handler().provides(Rc::clone(&handler))], {
            let index = Rc::clone(&index);
            let source = source.clone();
            move || PerformanceDashboard(Rc::clone(&index), None, source.clone())
        });
    });

    click_on(&mut robot, "ESP32 benchmark layouts");
    click_on(&mut robot, "Full methodology");
    click_on(&mut robot, "More details");
    click_on(&mut robot, "FrameCount.swift");

    let uris = opened.lock().expect("lock").clone();
    assert_eq!(
        uris,
        vec![
            "https://samoylenkodmitry.github.io/cranpose-esp32/benchmarks/",
            "https://github.com/samoylenkodmitry/Cranpose/blob/main/docs/performance_methodology.md",
            "https://github.com/samoylenkodmitry/Cranpose/blob/main/benchmarks/compose-vs-cranpose/framecount/FrameCount.swift",
        ]
    );
}

// A Linux run MangoHud counted: Cranpose's every present held a new frame,
// egui presented twice as many pictures as the frames it moved on to, the
// page wrote no frame it moved on to, MangoHud logged no present of Tauri,
// BUI drew on the CPU with no MangoHud in its processes, and Flutter did not
// build.
const LINUX_INDEX: &str = r#"{"runs": [{
  "file": "runs/2026-11-28-frameworks-abc123def-Intel-Linux.json", "kind": "frameworks",
  "started_at": "2026-11-28T02:00:00+00:00", "device": "12th Gen Intel Core i5-12400 · UHD Graphics 730 · Linux",
  "protocol": {"run_s": 5, "starts": ["first", "second"], "mangohud": "v0.8.4",
               "display": "DP-1 1920 x 1080 at 200 Hz",
               "present": "every subject presents with no wait for the display, on gauntlet"},
  "subjects": [{"name": "cranpose", "label": "Cranpose"}, {"name": "egui", "label": "egui 0.36.2"},
               {"name": "web", "label": "Web Chrome 156"}, {"name": "tauri", "label": "Tauri 2.9.0"},
               {"name": "bui", "label": "BUI 0.1.0"}, {"name": "flutter", "label": "Flutter 3.38.0"}],
  "scenarios": {"gauntlet": {"legs": 7, "starts": {
    "first": {"summary": {"cranpose": {"fps": 50.7, "mangohud_fps": 50.3, "presents_exceed_updates_legs": 0},
                          "egui": {"fps": 20.0, "mangohud_fps": 40.0, "presents_exceed_updates_legs": 1},
                          "web": {"mangohud_fps": 30.0}, "tauri": {"fps": 12.5}, "bui": {"fps": 10.4}},
              "no_presents": {"tauri": "MangoHud's gl hook loaded and logged no present",
                              "bui": "MangoHud loaded into none of its processes"},
              "cpu_drawn": {"bui": "drawn on the CPU: the GPU's render engine did no work for its processes"},
              "failures": {"flutter": "the app has no Linux runner (flutter-app/linux)"}},
    "second": {"summary": {"cranpose": {"fps": 50.3, "mangohud_fps": 49.9, "presents_exceed_updates_legs": 0},
                           "egui": {"fps": 21.0, "mangohud_fps": 42.0, "presents_exceed_updates_legs": 1}}}}}}
}]}"#;

#[test]
fn a_linux_card_shows_each_frame_rate_beside_mangohuds_and_marks_presents_that_held_no_new_frame() {
    let opened = Arc::new(Mutex::new(Vec::new()));
    let handler: UriHandlerRef = Rc::new(RecordingUriHandler(Arc::clone(&opened)));
    let index = Rc::new(PerfIndex::parse(LINUX_INDEX).expect("the fixture parses"));
    let mut robot = create_headless_robot_test(1100, 4000, move || {
        CompositionLocalProvider(vec![local_uri_handler().provides(Rc::clone(&handler))], {
            let index = Rc::clone(&index);
            move || PerformanceDashboard(Rc::clone(&index), None, FrameSource::Files(Rc::default()))
        });
    });
    let texts = robot.get_all_text();
    for shown in [
        "Provisional — Linux card numbers are under review",
        "• Recorded with an older Linux update reader (before protocol.update_reader 2): \
         concurrent MangoHud stderr could truncate an app's update count (such as the 1.6 \
         fps still-wall reading while MangoHud counted presents near 200 fps).",
        "• Recorded before display-refresh shown_fps capping (display_hz missing): uncapped \
         legs mix pacing models (apps drawing past the display's refresh rate rank beside \
         display-paced apps).",
        "• Recorded before per-frame GPU render time (gpu_ms_per_frame from Linux DRM fdinfo) \
         was collected.",
        "50.7 · MangoHud 50.3",
        "20.0 · MangoHud 40.0 · presents exceed updates",
        "– · MangoHud 30.0",
        "12.5 · MangoHud's gl hook loaded and logged no present",
        "10.4 · MangoHud loaded into none of its processes · drawn on the CPU: the GPU's render \
         engine did no work for its processes",
        "the app has no Linux runner (flutter-app/linux)",
        "Presents counted by MangoHud v0.8.4 on DP-1 1920 x 1080 at 200 Hz; every subject \
         presents with no wait for the display, on gauntlet. Each launch is measured for 5 s from \
         its start.",
        "Headline and cost: this run predates display_hz / shown_fps capping, so bars show raw \
         drawn updates/s with MangoHud presents beside them. CPU ms per frame sums all threads of \
         the app and the X server (this run did not record per-frame GPU render time).",
        "Repeat: just perf-linux benchmarks/compose-vs-cranpose/results/linux --run 5 --presents \
         uncapped",
    ] {
        assert!(shows(&texts, shown), "{shown}: {texts:?}");
    }
    for absent in [
        "a CPU profile is pending",
        "not on the card yet",
        "Gauntlet tier 16 CPU note",
    ] {
        assert!(
            !texts.iter().any(|text| text.contains(absent)),
            "old run must not show `{absent}`: {texts:?}"
        );
    }
    choose(&mut robot, "MangoHud fps", 0);
    let texts = robot.get_all_text();
    for shown in [
        "50.3",
        "40.0 · presents exceed updates, 20.0 updates/s",
        "– · MangoHud's gl hook loaded and logged no present",
        "the app has no Linux runner (flutter-app/linux)",
    ] {
        assert!(shows(&texts, shown), "{shown}: {texts:?}");
    }
    click_on(&mut robot, "MangoHud's raw log of each launch");
    assert_eq!(
        opened.lock().expect("lock").clone(),
        vec!["https://github.com/samoylenkodmitry/Cranpose/tree/perf-data/mangohud/2026-11-28-frameworks-abc123def-Intel-Linux"]
    );
    let mut mac = disturbed_dashboard();
    let mac_texts = mac.get_all_text();
    assert!(
        !shows(
            &mac_texts,
            "Provisional — Linux card numbers are under review"
        ),
        "non-Linux cards must not show the Linux provisional notice: {mac_texts:?}"
    );
}

fn disturbed_dashboard() -> RobotTestRule<TestRenderer> {
    let index = serde_json::json!({"runs": [{
        "file": "runs/disturbed.json",
        "kind": "frameworks",
        "started_at": "2026-11-27T02:54:00+00:00",
        "device": "Apple M3 Pro",
        "protocol": {"run_s": 10, "starts": ["first", "second"]},
        "subjects": [
            {"name": "cranpose", "label": "Cranpose"},
            {"name": "egui", "label": "egui 0.36.2"},
            {"name": "iced", "label": "iced 0.14.0"},
            {"name": "compose", "label": "Compose Multiplatform 1.12.1"},
            {"name": "avalonia", "label": "Avalonia 12.1.3"}
        ],
        "scenarios": {"gauntlet": {
            "legs": 8,
            "app_bytes": {
                "cranpose": 4_194_304,
                "egui": 5_242_880,
                "iced": 6_291_456,
                "compose": 7_340_032,
                "avalonia": 8_388_608
            },
            "starts": {
                "first": {
                    "summary": {
                        "cranpose": {"fps": 59.0},
                        "egui": {"fps": 45.0},
                        "iced": {"fps": 30.0},
                        "compose": {"fps": 20.0},
                        "avalonia": {}
                    },
                    "disturbed": ["cranpose"]
                },
                "second": {
                    "summary": {
                        "cranpose": {"fps": 56.0},
                        "egui": {"fps": 46.0},
                        "iced": {"fps": 31.0},
                        "compose": {"fps": 21.0},
                        "avalonia": {"fps": 18.0}
                    }
                }
            }
        }}
    }]});
    let steady = |first: f64, interval: f64| -> Vec<f64> {
        (0..)
            .map(|frame| first + f64::from(frame) * interval)
            .take_while(|time| *time < 3000.0)
            .collect()
    };
    let frames = serde_json::json!({"scenarios": [{"scenario": "gauntlet", "legs": [
        {"subject": "cranpose", "start": "first", "frame_ms": steady(500.0, 20.0), "disturbed": true},
        {"subject": "egui", "start": "first", "frame_ms": steady(500.0, 22.0)},
        {"subject": "iced", "start": "first", "frame_ms": steady(500.0, 40.0), "disturbed": true},
        {"subject": "iced", "start": "first", "frame_ms": steady(500.0, 33.3)},
        {"subject": "compose", "start": "first", "frame_ms": steady(500.0, 50.0)},
        {"subject": "avalonia", "start": "first", "frame_ms": steady(500.0, 60.0), "disturbed": true},
        {"subject": "avalonia", "start": "first", "frame_ms": steady(500.0, 62.0), "disturbed": true}
    ]}]});
    let source = FrameSource::Files(Rc::new(BTreeMap::from([(
        "runs/disturbed.json".to_string(),
        frames.to_string(),
    )])));
    dashboard_of(&index.to_string(), source)
}

#[test]
fn a_disturbed_subject_shows_its_mark_and_stays_out_of_the_ranking() {
    let mut robot = disturbed_dashboard();
    let shown = robot.get_all_text();
    let card = "Frameworks · Apple M3 Pro · 2026-11-27";

    let egui_at = after(&shown, card, "egui 0.36.2");
    let iced_at = after(&shown, card, "iced 0.14.0");
    let compose_at = after(&shown, card, "Compose Multiplatform 1.12.1");
    let cranpose_at = after(&shown, card, "Cranpose");
    let avalonia_at = after(&shown, card, "Avalonia 12.1.3");

    assert!(
        egui_at < iced_at && iced_at < compose_at,
        "undisturbed subjects rank best first (including iced with one clean retry): {shown:?}"
    );
    assert!(
        compose_at < cranpose_at && compose_at < avalonia_at,
        "both disturbed subjects stay out of the ranking after undisturbed subjects: {shown:?}"
    );
    assert_eq!(
        count(&shown, "disturbed"),
        2,
        "both index-marked cranpose and frames-marked avalonia show disturbed: {shown:?}"
    );
    assert!(
        !shows(&shown, "59.0"),
        "a disturbed subject's fps must not appear as a ranked bar: {shown:?}"
    );
    assert!(
        !shows(&shown, "no frames"),
        "a disturbed subject must show disturbed instead of no frames: {shown:?}"
    );

    // App size is unaffected by host CPU noise during a run.
    choose(&mut robot, "App size MiB", 0);
    let sizes = robot.get_all_text();
    assert!(
        shows(&sizes, "4.00"),
        "cranpose app size still renders when its legs were disturbed: {sizes:?}"
    );
}

const LINUX_V2_AND_ALL_CARDS_INDEX: &str = r#"{"runs": [
  {
    "file": "runs/2026-11-30-frameworks-def456abc-Intel-Linux.json", "kind": "frameworks",
    "started_at": "2026-11-30T02:00:00+00:00",
    "device": "12th Gen Intel Core i5-12400 · Intel(R) UHD Graphics 730 · Linux",
    "protocol": {
      "run_s": 5, "rounds": 1, "starts": ["first", "second"], "mangohud": "v0.8.4",
      "stop_below_fps": 10, "stop_seconds_in_a_row": 5,
      "display": "DP-1 1920 x 1080 at 200 Hz", "display_hz": 200.0,
      "update_reader": 2,
      "driver": "Mesa 26.3.1 (i915)",
      "mangohud_config": {"uncapped": "vsync=1,gl_vsync=0", "vsync": "vsync=3,gl_vsync=1"},
      "present": "every subject presents with no wait for the display, on wall; presents at the display's refresh, on wall-vsync"
    },
    "subjects": [
      {"name": "cranpose", "label": "Cranpose"},
      {"name": "freya", "label": "Freya 0.4.0"},
      {"name": "bui", "label": "BUI 0.1.0"}
    ],
    "scenarios": {"wall": {"legs": 6, "starts": {
      "first": {"summary": {
        "cranpose": {"fps": 188.0, "shown_fps": 188.0, "mangohud_fps": 187.8, "cpu_ms_per_frame": 1.2, "gpu_ms_per_frame": 0.4},
        "freya": {"fps": 1710.0, "shown_fps": 186.0, "mangohud_fps": 1709.4, "cpu_ms_per_frame": 0.4, "gpu_ms_per_frame": 0.3},
        "bui": {"fps": 2.0, "shown_fps": 2.0, "cpu_ms_per_frame": 630.0}
      },
      "cpu_drawn": {"bui": "drawn on the CPU: the GPU's render engine did no work for its processes"}},
      "second": {"summary": {
        "cranpose": {"fps": 192.0, "shown_fps": 192.0, "mangohud_fps": 191.6, "cpu_ms_per_frame": 1.1, "gpu_ms_per_frame": 0.4}
      }}
    }}}
  },
  {
    "file": "runs/2026-11-30-frameworks-def456abc-Apple-M3-Pro.json", "kind": "frameworks",
    "started_at": "2026-11-30T02:00:00+00:00", "device": "Apple M3 Pro",
    "protocol": {"run_s": 10, "starts": ["first", "second"], "max_other_cores": 1.5},
    "subjects": [{"name": "cranpose", "label": "Cranpose"}],
    "scenarios": {"gauntlet": {"legs": 2, "starts": {
      "first": {"summary": {"cranpose": {"fps": 55.0}}},
      "second": {"summary": {"cranpose": {"fps": 58.0}}}
    }}}
  },
  {
    "file": "runs/2026-11-30-browser-def456abc-EVR-AL00-Chrome.json", "kind": "browser",
    "started_at": "2026-11-30T02:00:00+00:00", "device": "EVR-AL00 · Chrome 157",
    "protocol": {"run_s": 10, "starts": ["first", "second"]},
    "subjects": [{"name": "cranpose", "label": "Cranpose"}],
    "scenarios": {"gauntlet": {"legs": 2, "starts": {
      "first": {"summary": {"cranpose": {"fps": 40.0}}},
      "second": {"summary": {"cranpose": {"fps": 45.0}}}
    }}}
  },
  {
    "file": "runs/2026-11-30-frameworks-def456abc-EVR-AL00.json", "kind": "frameworks",
    "started_at": "2026-11-30T02:00:00+00:00", "device": "EVR-AL00",
    "protocol": {"run_s": 10, "starts": ["first", "second"]},
    "subjects": [{"name": "cranpose", "label": "Cranpose"}],
    "scenarios": {"gauntlet": {"legs": 2, "starts": {
      "first": {"summary": {"cranpose": {"fps": 48.0}}},
      "second": {"summary": {"cranpose": {"fps": 52.0}}}
    }}}
  },
  {
    "file": "runs/2026-11-30-esp32-def456abc-ES3C35P.json", "kind": "esp32",
    "started_at": "2026-11-30T02:00:00+00:00", "device": "ES3C35P",
    "protocol": {"run_s": 5, "starts": ["first", "second"], "panel_hz": 59.9},
    "subjects": [{"name": "cranpose", "label": "Cranpose"}],
    "scenarios": {"animated": {"legs": 2, "starts": {
      "first": {"summary": {"cranpose": {"fps": 56.6, "shown_fps": 56.5}}},
      "second": {"summary": {"cranpose": {"fps": 56.0, "shown_fps": 56.0}}}
    }}}
  }
]}"#;

#[test]
fn a_linux_card_ranks_by_shown_fps_shows_frame_cost_and_explains_how_every_card_measures() {
    let index = Rc::new(PerfIndex::parse(LINUX_V2_AND_ALL_CARDS_INDEX).expect("fixture parses"));
    let mut robot = create_headless_robot_test(1100, 6000, move || {
        let index = Rc::clone(&index);
        PerformanceDashboard(index, None, FrameSource::Files(Rc::default()));
    });
    let texts = robot.get_all_text();
    assert!(
        !shows(&texts, "Provisional — Linux card numbers are under review"),
        "a Linux run with display_hz and shown_fps must not show the provisional banner: {texts:?}"
    );
    let linux_card = "Frameworks · 12th Gen Intel Core i5-12400 · Intel(R) UHD Graphics 730 · Linux · 2026-11-30";
    let cranpose_at = after(&texts, linux_card, "Cranpose");
    let freya_at = after(&texts, linux_card, "Freya 0.4.0");
    assert!(
        cranpose_at < freya_at,
        "shown_fps ranks 188.0 shown ahead of 186.0 shown even when drawn fps is 1710.0: {texts:?}"
    );
    for expected in [
        "188.0 shown · 188.0 drawn · 1.2 CPU, 0.4 GPU ms · MangoHud 187.8",
        "186.0 shown · 1710.0 drawn · 0.4 CPU, 0.3 GPU ms · MangoHud 1709.4",
        "2.0 shown · 2.0 drawn · 630.0 CPU ms · drawn on the CPU: the GPU's render engine did no work for its processes",
        "How this card measures",
        "Machine, display and window: 12th Gen Intel Core i5-12400 · Intel(R) UHD Graphics 730 · Linux, driver Mesa 26.3.1 (i915), on DP-1 1920 x 1080 at 200 Hz, in a 1280 × 820 window at scale 1.",
        "Starts and span: a cold first start with app caches, Mesa's shader cache and Chrome's \
         profile cleared, then a warm second start. Each launch runs for up to 5 s from launch \
         (ending early after 5 whole seconds in a row below 10 fps since the first frame), and \
         every frame from launch counts.",
        "Repeat: just perf-linux benchmarks/compose-vs-cranpose/results/linux --run 5 --rounds 1 --presents uncapped,vsync",
        "Machine and window: Apple M3 Pro on a 60 Hz 2x display in a 1280 × 820 window.",
        "Repeat: python3 benchmarks/compose-vs-cranpose/desktop.py --output \
         benchmarks/compose-vs-cranpose/results/desktop --tier 16 --run 10",
        "Repeat: just perf-browser SERIAL OUTPUT PAGES_DIR",
        "Repeat: just perf-frameworks SERIAL OUTPUT APKS",
        "Repeat: just perf-esp32 BOARD OUTPUT",
    ] {
        assert!(shows(&texts, expected), "missing `{expected}` in {texts:?}");
    }
    // Every one of the 5 framework cards shows a "How this card measures" section.
    assert_eq!(count(&texts, "How this card measures"), 5, "{texts:?}");
    // The Linux gauntlet profile note is omitted on Still Wall.
    assert!(
        !texts
            .iter()
            .any(|text| text.starts_with("Gauntlet tier 16 CPU note")),
        "gauntlet CPU profile note must only show on gauntlet legs: {texts:?}"
    );

    // GPU ms per frame chip shows GPU cost and explains why CPU-drawn apps have none.
    choose(&mut robot, "GPU ms per frame", 0);
    let gpu_texts = robot.get_all_text();
    assert!(shows(&gpu_texts, "0.3"), "{gpu_texts:?}");
    assert!(shows(&gpu_texts, "0.4"), "{gpu_texts:?}");
    assert!(
        shows(
            &gpu_texts,
            "– · drawn on the CPU: the GPU's render engine did no work for its processes"
        ),
        "{gpu_texts:?}"
    );
}

#[test]
fn a_linux_card_says_whether_its_first_frame_is_the_first_present_or_the_apps_line() {
    let run = |reader: &str| {
        format!(
            r#"{{"runs": [{{
      "file": "runs/2026-12-10-frameworks-abc-Intel-Linux.json", "kind": "frameworks",
      "started_at": "2026-12-10T02:00:00+00:00",
      "device": "12th Gen Intel Core i5-12400 · UHD Graphics 730 · Linux",
      "protocol": {{
        "run_s": 10, "rounds": 1, "starts": ["first", "second"], "mangohud": "v0.8.4",
        "display": "DP-1 1920 x 1080 at 60 Hz", "display_hz": 60.0, "update_reader": 2{reader},
        "mangohud_config": {{"vsync": "vsync=3,gl_vsync=1"}}
      }},
      "subjects": [{{"name": "cranpose", "label": "Cranpose"}}],
      "scenarios": {{"wall": {{"legs": 2, "starts": {{
        "first": {{"summary": {{"cranpose": {{"fps": 60.0, "shown_fps": 60.0, "first_frame_s": 1.08}}}}}},
        "second": {{"summary": {{"cranpose": {{"fps": 60.0, "shown_fps": 60.0, "first_frame_s": 0.91}}}}}}
      }}}}}}
    }}]}}"#
        )
    };
    let presented = labels_of(
        &run(r#", "first_frame_reader": 2"#),
        FrameSource::Files(Rc::default()),
    );
    assert!(
        presented.iter().any(|text| text.contains(
            "First frame: the first present the X server completed on a window of the app"
        )),
        "a run that reads presents says so: {presented:?}"
    );
    let logged = labels_of(&run(""), FrameSource::Files(Rc::default()));
    assert!(
        logged
            .iter()
            .any(|text| text.contains("First frame: the moment each app logged its first frame")),
        "an older run says its first frame is the app's own line: {logged:?}"
    );
}

#[test]
fn every_card_with_pages_says_whether_their_first_frames_compare_with_a_newer_run() {
    let texts = [
        "First frame of a page: read too early in this run",
        "First frame of a page: Cranpose's is read too early in this run",
        "First frame of a page: the first present with a picture of the app",
    ];
    // The Linux, the Mac's and the browser's cards; an Android app and a
    // board show no page of the harness.
    for (reader, cards) in [("", [3, 0, 0]), ("3", [0, 3, 0]), ("4", [0, 0, 3])] {
        let index = match reader {
            "" => LINUX_V2_AND_ALL_CARDS_INDEX.to_string(),
            _ => LINUX_V2_AND_ALL_CARDS_INDEX.replace(
                r#""protocol": {"#,
                &format!(r#""protocol": {{"first_frame_reader": {reader}, "#),
            ),
        };
        let labels = labels_of(&index, FrameSource::Files(Rc::default()));
        let shown = texts.map(|text| {
            labels
                .iter()
                .filter(|label| label.starts_with(text))
                .count()
        });
        assert_eq!(shown, cards, "reader {reader:?}: {labels:?}");
    }
}

#[test]
fn every_card_with_pages_says_how_their_files_were_sent() {
    let texts = [
        "Files of a page: sent without compression in this run",
        "Files of a page: the harness sends them compressed with gzip",
    ];
    let compressed = LINUX_V2_AND_ALL_CARDS_INDEX
        .replace(r#""protocol": {"#, r#""protocol": {"page_files": "gzip", "#);
    for (index, cards) in [
        (LINUX_V2_AND_ALL_CARDS_INDEX, [3, 0]),
        (compressed.as_str(), [0, 3]),
    ] {
        let labels = labels_of(index, FrameSource::Files(Rc::default()));
        let shown = texts.map(|text| {
            labels
                .iter()
                .filter(|label| label.starts_with(text))
                .count()
        });
        assert_eq!(shown, cards, "{labels:?}");
    }
}

#[test]
fn every_phone_card_tells_whether_its_first_frames_compare_with_a_newer_run() {
    let run = |file: &str, kind: &str, clock: &str| {
        format!(
            r#"{{"file": "runs/{file}.json", "kind": "{kind}", "started_at": "2026-12-23T04:00:00+00:00",
              "device": "{file}", "protocol": {{"run_s": 10, "starts": ["first", "second"]{clock}}},
              "subjects": [{{"name": "cranpose-release", "label": "v0.32.0"}}, {{"name": "cranpose", "label": "Cranpose"}}],
              "scenarios": {{"gauntlet": {{"legs": 4, "starts": {{
                "first": {{"summary": {{"cranpose-release": {{"fps": 55.0}}, "cranpose": {{"fps": 55.0}}}}}},
                "second": {{"summary": {{"cranpose-release": {{"fps": 56.0}}, "cranpose": {{"fps": 56.0}}}}}}
              }}}}}}}}"#
        )
    };
    let cards = |clock: &str| {
        let runs = [
            run("EVR-AL00", "nightly", clock),
            run("MiTV-AYFR0", "frameworks", clock),
            run("SM-T970 · Chrome 155", "browser", clock),
        ];
        let index = PerfIndex::parse(&format!(r#"{{"runs": [{}]}}"#, runs.join(",")));
        let index = Rc::new(index.expect("the fixture parses"));
        let mut robot = create_headless_robot_test(1100, 6000, move || {
            PerformanceDashboard(Rc::clone(&index), None, FrameSource::Files(Rc::default()));
        });
        let labels = robot.get_all_text();
        [
            "The method changed on 2026-12-23",
            "this run puts every frame too early",
            // A page in a phone's browser tells its first picture itself.
            "First frame: the first present that shows content",
            "First frame: the first present of any kind",
            "Disk: before each launch the device writes to its flash",
            "Disk: this run did not have the device write",
        ]
        .map(|text| labels.iter().filter(|label| label.contains(text)).count())
    };
    assert_eq!(cards(r#", "present_clock": 2"#), [3, 0, 0, 2, 0, 3]);
    assert_eq!(
        cards(r#", "present_clock": 2, "first_frame_reader": 5, "written_back": true"#),
        [3, 0, 2, 0, 3, 0]
    );
    assert_eq!(cards(""), [0, 3, 0, 2, 0, 3]);
}

#[test]
fn the_trend_marks_the_night_from_which_first_frames_have_content() {
    let night = |day: u32, protocol: &str, blank: &str| {
        format!(
            r#"{{"file": "runs/{day}.json", "kind": "nightly", "started_at": "2026-12-{day}T04:00:00+00:00",
              "device": "EVR-AL00", "protocol": {{"run_s": 10, "starts": ["first", "second"]{protocol}}},
              "subjects": [{{"name": "cranpose-release", "label": "v0.33.1"}}, {{"name": "cranpose", "label": "Cranpose"}}],
              "scenarios": {{"gauntlet": {{"legs": 4, "starts": {{
                "first": {{"summary": {{
                  "cranpose-release": {{"fps": 55.0, "first_frame_s": 0.33{blank}}},
                  "cranpose": {{"fps": 55.0, "first_frame_s": 0.31{blank}}}}}}},
                "second": {{"summary": {{"cranpose-release": {{"fps": 56.0}}, "cranpose": {{"fps": 56.0}}}}}}
              }}}}}}}}"#
        )
    };
    let any_present = |day| night(day, "", "");
    let content = |day| night(day, r#", "first_frame_reader": 5"#, r#", "blank_s": 0.1"#);
    let marks = |nights: &[String]| {
        let index = format!(r#"{{"runs": [{}]}}"#, nights.join(","));
        let mut robot = dashboard_of(&index, FrameSource::Files(Rc::default()));
        let mark = "An upright line marks a change of the method: from ";
        let marked = |robot: &mut RobotTestRule<TestRenderer>| -> Vec<String> {
            robot
                .get_all_text()
                .iter()
                .filter_map(|label| Some(label.strip_prefix(mark)?.split_once(' ')?.0.to_string()))
                .collect()
        };
        assert!(
            marked(&mut robot).is_empty(),
            "the frame rate kept its method"
        );
        choose(&mut robot, "first frame ms", 0);
        marked(&mut robot)
    };
    assert_eq!(
        marks(&[any_present(24), any_present(25), content(26), content(27)]),
        ["2026-12-26"]
    );
    assert!(
        marks(&[any_present(24), any_present(25)]).is_empty(),
        "no night changed the method"
    );
    assert!(
        marks(&[content(26), content(27)]).is_empty(),
        "no night changed the method"
    );
    // The night of the 27th could not copy the phone's screen.
    assert_eq!(
        marks(&[any_present(25), content(26), any_present(27), content(28)]),
        ["2026-12-26", "2026-12-27", "2026-12-28"]
    );
    // The watched starts of main did not agree on the place of its content.
    let unsteady = content(26).replace(
        r#""first": {"summary""#,
        r#""first": {"first_frame_spread_ms": {"cranpose": 665.9}, "summary""#,
    );
    let labels = labels_of(
        &format!(r#"{{"runs": [{unsteady}]}}"#),
        FrameSource::Files(Rc::default()),
    );
    assert!(
        labels.iter().any(|label| label
            .contains("The content of Cranpose came up to 666 ms apart in those starts")),
        "the card names the app: {labels:?}"
    );
    // How long the window stayed empty is a metric of its own from there on.
    let offers = |night: String| {
        let labels = labels_of(
            &format!(r#"{{"runs": [{night}]}}"#),
            FrameSource::Files(Rc::default()),
        );
        shows(&labels, "empty window ms")
    };
    assert!(offers(content(26)), "a run with the span offers it");
    assert!(!offers(any_present(25)), "a run without it does not");
}

#[test]
fn a_linux_run_without_update_reader_2_keeps_the_update_reader_provisional_warning() {
    let index = r#"{"runs": [{
      "file": "runs/2026-11-30-frameworks-abc-Intel-Linux.json", "kind": "frameworks",
      "started_at": "2026-11-30T02:00:00+00:00",
      "device": "12th Gen Intel Core i5-12400 · UHD Graphics 730 · Linux",
      "protocol": {
        "run_s": 10, "rounds": 2, "starts": ["first", "second"], "mangohud": "v0.8.4",
        "stop_below_fps": 10, "stop_seconds_in_a_row": 5,
        "display": "DP-1 1920 x 1080 at 200 Hz", "display_hz": 200.0,
        "mangohud_config": {"uncapped": "vsync=1,gl_vsync=0"}
      },
      "subjects": [{"name": "cranpose", "label": "Cranpose"}],
      "scenarios": {"wall": {"legs": 4, "starts": {
        "first": {"summary": {"cranpose": {"fps": 188.0, "shown_fps": 188.0, "gpu_ms_per_frame": 0.4}}},
        "second": {"summary": {"cranpose": {"fps": 192.0, "shown_fps": 192.0, "gpu_ms_per_frame": 0.4}}}
      }}}
    }]}"#;
    let labels = labels_of(index, FrameSource::Files(Rc::default()));
    assert!(shows(
        &labels,
        "Provisional — Linux card numbers are under review"
    ));
    assert!(
        labels
            .iter()
            .any(|text| text.contains("protocol.update_reader 2")),
        "missing update-reader warning: {labels:?}"
    );
    assert!(
        !labels
            .iter()
            .any(|text| text.contains("display_hz missing") || text.contains("lack shown_fps")),
        "shown_fps is present for every subject so its warning must not appear: {labels:?}"
    );
    assert!(
        !labels
            .iter()
            .any(|text| text.contains("gpu_ms_per_frame from Linux DRM fdinfo")),
        "gpu_ms_per_frame is present for every GPU subject so its warning must not appear: {labels:?}"
    );
    assert!(shows(
        &labels,
        "Repeat: just perf-linux benchmarks/compose-vs-cranpose/results/linux --run 10 --rounds 2 --presents uncapped"
    ));
}

#[test]
fn per_subject_missing_metrics_keep_provisional_warnings_and_accurate_method_text() {
    // Cranpose has shown_fps + gpu_ms_per_frame, while Freya lacks both;
    // the card must keep warnings for the missing subject fields and must not
    // claim raw drawn bars appear when display_hz is present.
    let partial = r#"{"runs": [{
      "file": "runs/2026-11-30-frameworks-partial-Linux.json", "kind": "frameworks",
      "started_at": "2026-11-30T02:00:00+00:00",
      "device": "12th Gen Intel Core i5-12400 · UHD Graphics 730 · Linux",
      "protocol": {
        "run_s": 0.04, "starts": ["first", "second"], "mangohud": "v0.8.4",
        "display": "DP-1 1920 x 1080 at 200 Hz", "display_hz": 200.0, "update_reader": 2
      },
      "subjects": [
        {"name": "cranpose", "label": "Cranpose"},
        {"name": "freya", "label": "Freya 0.4.0"}
      ],
      "scenarios": {"wall": {"legs": 4, "starts": {
        "first": {"summary": {
          "cranpose": {"fps": 188.0, "shown_fps": 188.0, "gpu_ms_per_frame": 0.4},
          "freya": {"fps": 1710.0}
        }},
        "second": {"summary": {
          "cranpose": {"fps": 190.0, "shown_fps": 190.0, "gpu_ms_per_frame": 0.4},
          "freya": {"fps": 1700.0}
        }}
      }}}
    }]}"#;
    let labels = labels_of(partial, FrameSource::Files(Rc::default()));
    assert!(shows(
        &labels,
        "Provisional — Linux card numbers are under review"
    ));
    assert!(
        labels.iter().any(|text| text.contains("lack shown_fps")),
        "missing shown_fps on one subject must keep its warning: {labels:?}"
    );
    assert!(
        labels.iter().any(|text| text
            .contains("One or more GPU-drawn subjects in this run lack per-frame GPU render time")),
        "missing gpu_ms_per_frame on one GPU subject must keep its warning: {labels:?}"
    );
    assert!(
        labels.iter().any(|text| {
            text.contains("new-frame content updates")
                && text.contains("not raw MangoHud presents")
                && text.contains("subjects without shown fps stay unranked")
        }),
        "method text must explain update-based shown fps and unranked behavior when display_hz is present: {labels:?}"
    );
    assert!(
        !labels
            .iter()
            .any(|text| text.contains("bars show raw drawn")),
        "method text must not claim raw drawn bars appear when display_hz is present: {labels:?}"
    );
    // Lossless recipe duration: 0.04 s must not round to --run 0.0.
    assert!(
        shows(
            &labels,
            "Repeat: just perf-linux benchmarks/compose-vs-cranpose/results/linux --run 0.04 --presents uncapped"
        ),
        "recipe must keep 0.04 without rounding loss: {labels:?}"
    );

    // When display_hz is set and NO subject recorded shown_fps, method text must
    // still say measured subjects stay unranked (never that raw bars appear).
    let none_shown = r#"{"runs": [{
      "file": "runs/2026-11-30-frameworks-noshown-Linux.json", "kind": "frameworks",
      "started_at": "2026-11-30T02:00:00+00:00",
      "device": "12th Gen Intel Core i5-12400 · UHD Graphics 730 · Linux",
      "protocol": {
        "run_s": 5, "starts": ["first", "second"], "mangohud": "v0.8.4",
        "display": "DP-1 1920 x 1080 at 200 Hz", "display_hz": 200.0, "update_reader": 2
      },
      "subjects": [{"name": "freya", "label": "Freya 0.4.0"}],
      "scenarios": {"wall": {"legs": 2, "starts": {
        "first": {"summary": {"freya": {"fps": 1710.0, "gpu_ms_per_frame": 0.3}}},
        "second": {"summary": {"freya": {"fps": 1700.0, "gpu_ms_per_frame": 0.3}}}
      }}}
    }]}"#;
    let none_labels = labels_of(none_shown, FrameSource::Files(Rc::default()));
    assert!(
        none_labels.iter().any(|text| text.contains(
            "no subject in this run recorded shown_fps, so measured subjects stay unranked"
        )),
        "all-missing shown_fps with display_hz must explain unranked rows: {none_labels:?}"
    );
    assert!(
        !none_labels
            .iter()
            .any(|text| text.contains("bars show raw drawn")),
        "must not claim raw drawn bars appear when display_hz is present: {none_labels:?}"
    );
}

#[test]
fn a_current_linux_run_with_null_display_hz_still_ranks_by_shown_fps() {
    // A current run whose protocol.display_hz is cleared (null) because one leg
    // ran on an unknown or different monitor must STILL rank by each subject's
    // recorded shown_fps, leave subjects without shown_fps unranked, and NOT
    // describe the current run as an old pre-shown_fps run.
    let mixed_monitor = r#"{"runs": [{
      "file": "runs/2026-11-30-frameworks-mixed-Linux.json", "kind": "frameworks",
      "started_at": "2026-11-30T02:00:00+00:00",
      "device": "12th Gen Intel Core i5-12400 · UHD Graphics 730 · Linux",
      "protocol": {
        "run_s": 5, "starts": ["first", "second"], "mangohud": "v0.8.4",
        "display": "DP-1 1920 x 1080 at 200 Hz, HDMI-1 2560 x 1440 at 60 Hz",
        "display_hz": null, "update_reader": 2
      },
      "subjects": [
        {"name": "freya", "label": "Freya 0.4.0"},
        {"name": "cranpose", "label": "Cranpose"}
      ],
      "scenarios": {"wall": {"legs": 4, "starts": {
        "first": {"summary": {
          "freya": {"fps": 1710.0, "mangohud_fps": 1709.4, "cpu_ms_per_frame": 0.4, "gpu_ms_per_frame": 0.3},
          "cranpose": {"fps": 188.0, "shown_fps": 188.0, "mangohud_fps": 187.8, "cpu_ms_per_frame": 1.2, "gpu_ms_per_frame": 0.4}
        }},
        "second": {"summary": {
          "freya": {"fps": 1700.0, "gpu_ms_per_frame": 0.3},
          "cranpose": {"fps": 190.0, "shown_fps": 190.0, "gpu_ms_per_frame": 0.4}
        }}
      }}}
    }]}"#;
    let mixed_labels = labels_of(mixed_monitor, FrameSource::Files(Rc::default()));
    let mixed_card =
        "Frameworks · 12th Gen Intel Core i5-12400 · UHD Graphics 730 · Linux · 2026-11-30";
    let mixed_cranpose = after(&mixed_labels, mixed_card, "Cranpose");
    let mixed_freya = after(&mixed_labels, mixed_card, "Freya 0.4.0");
    assert!(
        mixed_cranpose < mixed_freya,
        "recorded shown_fps must still rank ahead of missing shown_fps when protocol.display_hz is null: {mixed_labels:?}"
    );
    assert!(
        shows(
            &mixed_labels,
            "188.0 shown · 188.0 drawn · 1.2 CPU, 0.4 GPU ms · MangoHud 187.8"
        ),
        "subject with shown_fps must keep its shown_fps bar even when protocol.display_hz is null: {mixed_labels:?}"
    );
    assert!(
        shows(
            &mixed_labels,
            "no shown fps · 1710.0 drawn · MangoHud 1709.4"
        ),
        "subject missing shown_fps in a current report with null display_hz must stay unranked: {mixed_labels:?}"
    );
    assert!(
        !shows(&mixed_labels, "Freya 0.4.0 on the chart"),
        "missing shown_fps must not render a ranked bar: {mixed_labels:?}"
    );
    assert!(
        !mixed_labels
            .iter()
            .any(|text| text.contains("predates") || text.contains("Recorded before")),
        "current report with null display_hz must not be described as an old run: {mixed_labels:?}"
    );
    assert!(
        mixed_labels.iter().any(|text| {
            text.contains("the window's display refresh rate")
                && text.contains("subjects without shown fps stay unranked")
        }),
        "method text must explain per-window refresh capping and unranked rows: {mixed_labels:?}"
    );

    // Current report with display_hz: null and NO subject having shown_fps
    // (e.g., dual-monitor coordinates missing on every leg) must keep every
    // subject unranked and never describe itself as an old run.
    let current_all_unknown = r#"{"runs": [{
      "file": "runs/2026-11-30-frameworks-unknown-Linux.json", "kind": "frameworks",
      "started_at": "2026-11-30T02:00:00+00:00",
      "device": "12th Gen Intel Core i5-12400 · UHD Graphics 730 · Linux",
      "protocol": {
        "run_s": 5, "starts": ["first", "second"], "mangohud": "v0.8.4",
        "display": "DP-1 1920 x 1080 at 200 Hz, HDMI-1 2560 x 1440 at 60 Hz",
        "display_hz": null, "update_reader": 2
      },
      "subjects": [{"name": "freya", "label": "Freya 0.4.0"}],
      "scenarios": {"wall": {"legs": 2, "starts": {
        "first": {"summary": {"freya": {"fps": 1710.0, "gpu_ms_per_frame": 0.3}}},
        "second": {"summary": {"freya": {"fps": 1700.0, "gpu_ms_per_frame": 0.3}}}
      }}}
    }]}"#;
    let unknown_labels = labels_of(current_all_unknown, FrameSource::Files(Rc::default()));
    assert!(
        shows(&unknown_labels, "no shown fps · 1710.0 drawn"),
        "current run with null display_hz and missing shown_fps must leave subject unranked: {unknown_labels:?}"
    );
    assert!(
        !shows(&unknown_labels, "Freya 0.4.0 on the chart"),
        "missing shown_fps in current run must not draw a ranked bar: {unknown_labels:?}"
    );
    assert!(
        !unknown_labels
            .iter()
            .any(|text| text.contains("predates") || text.contains("Recorded before")),
        "current run with null display_hz must not be called an old run: {unknown_labels:?}"
    );
}

#[test]
fn a_subject_without_shown_fps_stays_unranked_on_linux_and_esp32() {
    let index = r#"{"runs": [
      {
        "file": "runs/2026-11-30-frameworks-abc-Intel-Linux.json", "kind": "frameworks",
        "started_at": "2026-11-30T02:00:00+00:00",
        "device": "12th Gen Intel Core i5-12400 · UHD Graphics 730 · Linux",
        "protocol": {
          "run_s": 5, "starts": ["first", "second"], "mangohud": "v0.8.4",
          "display": "DP-1 1920 x 1080 at 200 Hz", "display_hz": 200.0, "update_reader": 2
        },
        "subjects": [
          {"name": "freya", "label": "Freya 0.4.0"},
          {"name": "cranpose", "label": "Cranpose"}
        ],
        "scenarios": {"wall": {"legs": 4, "starts": {
          "first": {"summary": {
            "freya": {"fps": 1710.0, "mangohud_fps": 1709.4, "gpu_ms_per_frame": 0.3},
            "cranpose": {"fps": 188.0, "shown_fps": 188.0, "mangohud_fps": 187.8, "gpu_ms_per_frame": 0.4}
          }},
          "second": {"summary": {
            "freya": {"fps": 1700.0},
            "cranpose": {"fps": 190.0, "shown_fps": 190.0}
          }}
        }}}
      },
      {
        "file": "runs/2026-11-30-esp32-abc-ES3C35P.json", "kind": "esp32",
        "started_at": "2026-11-30T02:00:00+00:00", "device": "ES3C35P",
        "protocol": {"run_s": 5, "starts": ["first", "second"], "panel_hz": 59.9},
        "subjects": [
          {"name": "lvgl", "label": "LVGL 9.3.0"},
          {"name": "cranpose", "label": "Cranpose"}
        ],
        "scenarios": {"demo": {"legs": 4, "starts": {
          "first": {"summary": {
            "lvgl": {"fps": 90.0},
            "cranpose": {"fps": 56.6, "shown_fps": 56.5}
          }},
          "second": {"summary": {
            "lvgl": {"fps": 88.0},
            "cranpose": {"fps": 56.0, "shown_fps": 56.0}
          }}
        }}}
      }
    ]}"#;
    let labels = labels_of(index, FrameSource::Files(Rc::default()));
    let linux_card =
        "Frameworks · 12th Gen Intel Core i5-12400 · UHD Graphics 730 · Linux · 2026-11-30";
    let linux_cranpose = after(&labels, linux_card, "Cranpose");
    let linux_freya = after(&labels, linux_card, "Freya 0.4.0");
    assert!(
        linux_cranpose < linux_freya,
        "subject with shown_fps must rank ahead of subject missing shown_fps: {labels:?}"
    );
    assert!(
        shows(&labels, "no shown fps · 1710.0 drawn · MangoHud 1709.4"),
        "missing shown_fps must say so and never rank drawn fps: {labels:?}"
    );
    assert!(
        !shows(&labels, "Freya 0.4.0 on the chart"),
        "unranked subject without shown_fps must not draw a ranked bar: {labels:?}"
    );
    assert!(
        !labels.iter().any(|text| text.contains("1710.0 shown")),
        "drawn fps must never be labeled shown: {labels:?}"
    );

    let esp_card = "Frameworks · ES3C35P · 2026-11-30";
    let esp_cranpose = after(&labels, esp_card, "Cranpose");
    let esp_lvgl = after(&labels, esp_card, "LVGL 9.3.0");
    assert!(
        esp_cranpose < esp_lvgl,
        "ESP32 subject with shown_fps must rank ahead of subject missing shown_fps: {labels:?}"
    );
    assert!(
        shows(&labels, "90.0 drawn · no shown fps"),
        "ESP32 missing shown_fps must say so: {labels:?}"
    );
    assert!(
        !labels.iter().any(|text| text.contains("90.0 shown")),
        "ESP32 drawn fps must never be labeled shown: {labels:?}"
    );
    assert!(
        !shows(&labels, "LVGL 9.3.0 on the chart"),
        "unranked ESP32 subject must not draw a ranked bar: {labels:?}"
    );
}

#[test]
fn the_linux_gauntlet_profile_note_appears_only_for_the_profiled_run_and_links_evidence() {
    let make_index = |file: &str, main: &str, device: &str| {
        format!(
            r#"{{"runs": [{{
              "file": "{file}", "kind": "frameworks",
              "started_at": "2026-11-29T02:00:00+00:00", "main": "{main}", "device": "{device}",
              "protocol": {{
                "run_s": 5, "starts": ["first", "second"], "mangohud": "v0.8.4",
                "display": "DP-1 1920 x 1080 at 200 Hz", "display_hz": 200.0, "update_reader": 2
              }},
              "subjects": [{{"name": "cranpose", "label": "Cranpose"}}],
              "scenarios": {{"gauntlet": {{"legs": 2, "starts": {{
                "first": {{"summary": {{"cranpose": {{"fps": 62.5, "shown_fps": 62.5, "gpu_ms_per_frame": 5.7}}}}}},
                "second": {{"summary": {{"cranpose": {{"fps": 63.5, "shown_fps": 63.5, "gpu_ms_per_frame": 5.7}}}}}}
              }}}}}}
            }}]}}"#
        )
    };
    let profiled = make_index(
        "runs/2026-11-29-frameworks-b4780d118-12th-Gen-Intel-Core-i5-12400-·-Intel(R)-UHD-Graphics-730-(ADL-S-GT1)-·-Linux.json",
        "b4780d1180810c1737d3f98bc9dcffbecf0bb993",
        "12th Gen Intel Core i5-12400 · Intel(R) UHD Graphics 730 (ADL-S GT1) · Linux",
    );
    let opened = Arc::new(Mutex::new(Vec::new()));
    let handler: UriHandlerRef = Rc::new(RecordingUriHandler(Arc::clone(&opened)));
    let index = Rc::new(PerfIndex::parse(&profiled).expect("fixture parses"));
    let mut robot = create_headless_robot_test(1100, 4000, move || {
        CompositionLocalProvider(vec![local_uri_handler().provides(Rc::clone(&handler))], {
            let index = Rc::clone(&index);
            move || PerformanceDashboard(Rc::clone(&index), None, FrameSource::Files(Rc::default()))
        });
    });
    let texts = robot.get_all_text();
    assert!(
        texts.iter().any(|text| {
            text.starts_with("Gauntlet tier 16 CPU note (for this 2026-11-29 b4780d118 run")
                && text.contains("excludes first-frame recomposition")
                && text.contains("outer frame/wgpu submit work")
        }),
        "exact profiled b4780d118 run must show note with explicit measurement scope: {texts:?}"
    );
    click_on(&mut robot, "Gauntlet tier 16 CPU profile evidence");
    assert_eq!(
        opened.lock().expect("lock").clone(),
        vec!["https://github.com/samoylenkodmitry/Cranpose/blob/main/docs/benchmarks/linux_gauntlet_t16_profile.md"]
    );

    // Even with the same SHA and CPU model, a different run file must NOT inherit the note.
    let other_run = make_index(
        "runs/2026-12-01-frameworks-b4780d118-12th-Gen-Intel-Core-i5-12400-·-Linux.json",
        "b4780d1180810c1737d3f98bc9dcffbecf0bb993",
        "12th Gen Intel Core i5-12400 · Intel(R) UHD Graphics 730 (ADL-S GT1) · Linux",
    );
    let other_labels = labels_of(&other_run, FrameSource::Files(Rc::default()));
    assert!(
        !other_labels
            .iter()
            .any(|text| text.starts_with("Gauntlet tier 16 CPU note")),
        "a different run file must not inherit the pinned profile note: {other_labels:?}"
    );
}

#[test]
fn a_phones_browser_card_names_a_page_measured_again_and_says_why() {
    let repeated = BROWSER_INDEX
        .replace(
            r#""first": {"summary": {"web": {"fps": 13.5}}}"#,
            r#""first": {"summary": {"web": {"fps": 13.5}}, "attempts": {"web": 2}}"#,
        )
        .replace(
            r#""device": "Apple M3 Pro · Chrome 156", "protocol": {"#,
            r#""device": "Apple M3 Pro · Chrome 156", "protocol": {"max_other_cores": 1.5, "#,
        )
        .replace(
            r#""device": "Apple M3 Pro · Chrome 155", "protocol": {"#,
            r#""device": "Apple M3 Pro · Chrome 155", "protocol": {"max_other_cores": 1.5, "#,
        );
    let shown = labels_of(&repeated, FrameSource::Files(Rc::default()));
    assert!(
        shown
            .iter()
            .any(|label| label.contains("13.5 · 2 attempts")),
        "the bar of the page measured again says so: {shown:?}"
    );
    // The phone's card explains it. The Mac's harness repeats a leg for other
    // reasons.
    let explained = shown
        .iter()
        .filter(|label| label.starts_with("Marks: 2 attempts means the browser hid the page"))
        .count();
    assert_eq!(explained, 1, "{shown:?}");
}

#[test]
fn a_linux_card_shows_retry_attempts_and_names_persistent_disturbers() {
    let index = serde_json::json!({"runs": [{
        "file": "runs/linux-disturbed.json",
        "kind": "frameworks",
        "started_at": "2026-11-30T02:00:00+00:00",
        "device": "12th Gen Intel Core i5-12400 · Intel(R) UHD Graphics 730 · Linux",
        "protocol": {
            "run_s": 10, "rounds": 1, "starts": ["first", "second"],
            "max_other_cores": 1.5, "mangohud": "v0.8.4",
            "display": "DP-1 1920 x 1080 at 200 Hz", "display_hz": 200.0,
            "update_reader": 2
        },
        "subjects": [
            {"name": "cranpose", "label": "Cranpose"},
            {"name": "egui", "label": "egui 0.36.2"},
            {"name": "zgui", "label": "zgui 0.1.0"}
        ],
        "scenarios": {"gauntlet": {
            "legs": 6,
            "starts": {
                "first": {
                    "summary": {
                        "cranpose": {"fps": 62.0, "shown_fps": 62.0, "mangohud_fps": 62.0, "cpu_ms_per_frame": 16.0, "gpu_ms_per_frame": 5.5},
                        "egui": {"fps": 55.0, "shown_fps": 55.0, "mangohud_fps": 55.0, "cpu_ms_per_frame": 18.0, "gpu_ms_per_frame": 4.2},
                        "zgui": {}
                    },
                    "disturbed": ["zgui"],
                    "attempts": {"egui": 2},
                    "disturbers": {"zgui": [
                        {"command": "rustc", "user": "s", "cores": 6.4},
                        {"command": "cargo", "user": "s", "cores": 1.2}
                    ]}
                },
                "second": {
                    "summary": {
                        "cranpose": {"fps": 63.0, "shown_fps": 63.0, "mangohud_fps": 63.0, "cpu_ms_per_frame": 15.8, "gpu_ms_per_frame": 5.4},
                        "egui": {"fps": 56.0, "shown_fps": 56.0, "mangohud_fps": 56.0, "cpu_ms_per_frame": 17.8, "gpu_ms_per_frame": 4.1},
                        "zgui": {"fps": 40.0, "shown_fps": 40.0, "mangohud_fps": 40.0, "cpu_ms_per_frame": 20.0, "gpu_ms_per_frame": 3.0}
                    }
                }
            }
        }}
    }]});
    let shown = labels_of(&index.to_string(), FrameSource::Files(Rc::default()));
    assert!(
        shown
            .iter()
            .any(|text| text.contains("55.0 shown") && text.contains("2 attempts")),
        "recovered retried subject must show its undisturbed fps and attempt count: {shown:?}"
    );
    assert!(
        !shown
            .iter()
            .any(|text| text.contains("62.0 shown") && text.contains("attempts")),
        "a clean single-attempt subject must not carry a retry label: {shown:?}"
    );
    assert!(
        shown
            .iter()
            .any(|text| text == "disturbed: rustc (s, 6.4 cores), cargo (s, 1.2 cores)"),
        "a persistently disturbed subject must name the top disturbers on its mark: {shown:?}"
    );
}

#[test]
fn a_linux_card_reads_round_and_attempt_for_failed_middle_attempt_and_two_rounds() {
    let run_file = "runs/linux-rounds-attempts.json";
    let index = serde_json::json!({"runs": [{
        "file": run_file,
        "kind": "frameworks",
        "started_at": "2026-11-30T03:00:00+00:00",
        "device": "12th Gen Intel Core i5-12400 · Intel(R) UHD Graphics 730 · Linux",
        "protocol": {
            "run_s": 10, "rounds": 2, "starts": ["first", "second"],
            "max_other_cores": 1.5, "mangohud": "v0.8.4",
            "display": "DP-1 1920 x 1080 at 200 Hz", "display_hz": 200.0,
            "update_reader": 2
        },
        "subjects": [
            {"name": "cranpose", "label": "Cranpose"},
            {"name": "egui", "label": "egui 0.36.2"},
            {"name": "floem", "label": "Floem 0.1.0"}
        ],
        "scenarios": {"gauntlet": {
            "legs": 7,
            "starts": {
                "first": {
                    "summary": {
                        "cranpose": {"fps": 62.0, "shown_fps": 62.0, "mangohud_fps": 62.0},
                        "egui": {"fps": 55.0, "shown_fps": 55.0, "mangohud_fps": 55.0},
                        "floem": {"fps": 48.0, "shown_fps": 48.0, "mangohud_fps": 48.0}
                    }
                },
                "second": {
                    "summary": {
                        "cranpose": {"fps": 63.0, "shown_fps": 63.0, "mangohud_fps": 63.0},
                        "egui": {"fps": 56.0, "shown_fps": 56.0, "mangohud_fps": 56.0},
                        "floem": {"fps": 49.0, "shown_fps": 49.0, "mangohud_fps": 49.0}
                    }
                }
            }
        }}
    }]});
    let frames_json = serde_json::json!({
        "scenarios": [{
            "scenario": "gauntlet",
            "extras": "tier 16, 1280 x 820 window",
            "legs": [
                {"subject": "cranpose", "round": 0, "start": "first", "attempt": 1, "disturbed": false, "present_ms": [100.0, 200.0]},
                {"subject": "cranpose", "round": 1, "start": "first", "attempt": 1, "disturbed": false, "present_ms": [100.0, 200.0]},
                {"subject": "egui", "round": 0, "start": "first", "attempt": 1, "disturbed": true, "present_ms": [100.0, 200.0]},
                {"subject": "egui", "round": 0, "start": "first", "attempt": 3, "disturbed": false, "present_ms": [100.0, 200.0]},
                {"subject": "floem", "round": 0, "start": "first", "attempt": 1, "disturbed": false, "present_ms": [100.0, 200.0]},
                {"subject": "floem", "round": 1, "start": "first", "attempt": 1, "disturbed": true, "present_ms": [100.0, 200.0]},
                {"subject": "floem", "round": 1, "start": "first", "attempt": 2, "disturbed": false, "present_ms": [100.0, 200.0]}
            ],
            "failures": [
                {"subject": "egui", "round": 0, "start": "first", "attempt": 2, "error": "window closed"}
            ]
        }]
    });
    let mut files = BTreeMap::new();
    files.insert(run_file.to_string(), frames_json.to_string());
    let shown = labels_of(&index.to_string(), FrameSource::Files(Rc::new(files)));
    assert!(
        shown
            .iter()
            .any(|text| text.contains("55.0 shown") && text.contains("3 attempts")),
        "failed middle attempt (launch 1 disturbed, launch 2 failed, launch 3 clean) must report 3 attempts: {shown:?}"
    );
    assert!(
        shown
            .iter()
            .any(|text| text.contains("48.0 shown") && text.contains("2 attempts")),
        "two rounds with one retry must report 2 attempts, not 3: {shown:?}"
    );
    assert!(
        !shown
            .iter()
            .any(|text| text.contains("48.0 shown") && text.contains("3 attempts")),
        "two rounds with one retry must not sum legs across rounds: {shown:?}"
    );
    assert!(
        !shown
            .iter()
            .any(|text| text.contains("62.0 shown") && text.contains("attempts")),
        "two clean single-attempt rounds must not show a retry count: {shown:?}"
    );
}

#[test]
fn macos_card_shows_retry_labels_from_published_index() {
    let index = serde_json::json!({"runs": [{
        "file": "runs/macos-retry.json",
        "kind": "frameworks",
        "started_at": "2026-11-30T03:00:00+00:00",
        "device": "Apple M3 Pro",
        "protocol": {"run_s": 10, "rounds": 2, "starts": ["first", "second"], "max_other_cores": 1.5},
        "subjects": [
            {"name": "cranpose", "label": "Cranpose"},
            {"name": "egui", "label": "egui 0.36.2"},
            {"name": "fyne", "label": "Fyne 2.5"}
        ],
        "scenarios": {"gauntlet": {
            "legs": 6,
            "starts": {
                "first": {
                    "summary": {
                        "cranpose": {"fps": 60.0},
                        "egui": {"fps": 52.0},
                        "fyne": {"fps": 44.0}
                    },
                    "attempts": {"egui": 3, "fyne": 2}
                },
                "second": {
                    "summary": {
                        "cranpose": {"fps": 60.0},
                        "egui": {"fps": 53.0},
                        "fyne": {"fps": 45.0}
                    }
                }
            }
        }}
    }]});
    let shown = labels_of(&index.to_string(), FrameSource::Files(Rc::default()));
    assert!(
        shown.iter().any(|text| text == "52.0 · 3 attempts"),
        "macOS card must show 3 attempts from published index: {shown:?}"
    );
    assert!(
        shown.iter().any(|text| text == "44.0 · 2 attempts"),
        "macOS card must show 2 attempts from published index: {shown:?}"
    );
    assert!(
        shown.iter().any(|text| text == "60.0")
            && !shown
                .iter()
                .any(|text| text.starts_with("60.0") && text.contains("attempts")),
        "clean macOS subject must not show retry label: {shown:?}"
    );
}

#[test]
fn browser_card_shows_retry_labels_from_frames_fallback() {
    let browser_file = "runs/browser-retry.json";
    let index = serde_json::json!({"runs": [{
        "file": browser_file,
        "kind": "browser",
        "started_at": "2026-11-30T03:10:00+00:00",
        "device": "Apple M3 Pro · Chrome 156",
        "protocol": {"run_s": 10, "rounds": 2, "starts": ["first", "second"], "max_other_cores": 1.5},
        "subjects": [
            {"name": "cranpose", "label": "Cranpose"},
            {"name": "web", "label": "Web Chrome 156"},
            {"name": "flutter", "label": "Flutter 3.50"}
        ],
        "scenarios": {"gauntlet": {
            "legs": 7,
            "starts": {
                "first": {
                    "summary": {
                        "cranpose": {"fps": 58.0},
                        "web": {"fps": 47.0},
                        "flutter": {"fps": 39.0}
                    }
                },
                "second": {
                    "summary": {
                        "cranpose": {"fps": 59.0},
                        "web": {"fps": 48.0},
                        "flutter": {"fps": 40.0}
                    }
                }
            }
        }}
    }]});
    let browser_frames = serde_json::json!({
        "scenarios": [{
            "scenario": "gauntlet",
            "extras": "tier 16, 1280 x 820 browser window",
            "legs": [
                {"subject": "cranpose", "round": 0, "start": "first", "attempt": 1, "disturbed": false, "frame_ms": [100.0, 200.0]},
                {"subject": "cranpose", "round": 1, "start": "first", "attempt": 1, "disturbed": false, "frame_ms": [100.0, 200.0]},
                {"subject": "web", "round": 0, "start": "first", "attempt": 1, "disturbed": true, "frame_ms": [100.0, 200.0]},
                {"subject": "web", "round": 0, "start": "first", "attempt": 3, "disturbed": false, "frame_ms": [100.0, 200.0]},
                {"subject": "flutter", "round": 0, "start": "first", "attempt": 1, "disturbed": false, "frame_ms": [100.0, 200.0]},
                {"subject": "flutter", "round": 1, "start": "first", "attempt": 1, "disturbed": true, "frame_ms": [100.0, 200.0]},
                {"subject": "flutter", "round": 1, "start": "first", "attempt": 2, "disturbed": false, "frame_ms": [100.0, 200.0]}
            ],
            "failures": [
                {"subject": "web", "round": 0, "start": "first", "attempt": 2, "error": "page closed"}
            ]
        }]
    });
    let mut files = BTreeMap::new();
    files.insert(browser_file.to_string(), browser_frames.to_string());
    let shown = labels_of(&index.to_string(), FrameSource::Files(Rc::new(files)));
    assert!(
        shown.iter().any(|text| text == "47.0 · 3 attempts"),
        "browser card must show 3 attempts across failed middle attempt: {shown:?}"
    );
    assert!(
        shown.iter().any(|text| text == "39.0 · 2 attempts"),
        "browser card must show 2 attempts across two rounds with one retry: {shown:?}"
    );
    assert!(
        shown.iter().any(|text| text == "58.0")
            && !shown
                .iter()
                .any(|text| text.starts_with("58.0") && text.contains("attempts")),
        "clean browser subject must not show retry label: {shown:?}"
    );
}

const LINUX_SIZE_CLOCKS_INDEX: &str = r#"{"runs": [{
    "file": "runs/linux-size-clocks.json",
    "kind": "frameworks",
    "started_at": "2026-11-30T04:00:00+00:00",
    "device": "12th Gen Intel Core i5-12400 · Intel(R) UHD Graphics 730 (ADL-S GT1) · Linux",
    "protocol": {
        "run_s": 5, "rounds": 1, "starts": ["first", "second"],
        "max_other_cores": 1.5, "mangohud": "v0.8.4",
        "display": "DP-1 1920 x 1080 at 200 Hz", "display_hz": 200.0,
        "update_reader": 2, "driver": "Mesa 26.3.1 (i915)"
    },
    "subjects": [
        {"name": "cranpose", "label": "Cranpose"},
        {"name": "egui", "label": "egui 0.36.2"},
        {"name": "bui", "label": "BUI 0.1.0"}
    ],
    "scenarios": {"gauntlet": {
        "legs": 4,
        "app_bytes": {"cranpose": 12582912, "egui": 8388608},
        "starts": {
            "first": {"summary": {
                "cranpose": {
                    "fps": 182.2, "shown_fps": 182.2, "mangohud_fps": 181.4,
                    "cpu_ms_per_frame": 6.1, "gpu_ms_per_frame": 3.4,
                    "ram_mb": 140.0, "gpu_ram_mb": 64.0,
                    "cpu_mhz": 4120.0, "gpu_mhz": 1350.0
                },
                "egui": {
                    "fps": 119.4, "shown_fps": 119.4, "mangohud_fps": 119.0,
                    "cpu_ms_per_frame": 9.2, "gpu_ms_per_frame": 2.1,
                    "ram_mb": 95.0, "gpu_ram_mb": 42.0,
                    "cpu_mhz": 3980.0, "gpu_mhz": 1150.0
                }
            }},
            "second": {"summary": {
                "cranpose": {
                    "fps": 183.0, "shown_fps": 183.0, "mangohud_fps": 182.5,
                    "cpu_ms_per_frame": 6.0, "gpu_ms_per_frame": 3.3,
                    "ram_mb": 138.0, "gpu_ram_mb": 62.0,
                    "cpu_mhz": 4150.0, "gpu_mhz": 1400.0
                },
                "egui": {
                    "fps": 120.0, "shown_fps": 120.0, "mangohud_fps": 119.6,
                    "cpu_ms_per_frame": 9.1, "gpu_ms_per_frame": 2.0,
                    "ram_mb": 94.0, "gpu_ram_mb": 40.0,
                    "cpu_mhz": 4010.0, "gpu_mhz": 1200.0
                }
            }}
        }
    }}
}]}"#;

const LINUX_SIZE_CLOCKS_FRAMES: &str = r#"{"scenarios": [{
    "scenario": "gauntlet",
    "extras": "tier 11, 1280 x 820 window",
    "legs": [
        {
            "subject": "cranpose", "start": "first",
            "frame_ms": [200.0, 500.0, 1000.0, 2000.0, 3000.0, 4000.0],
            "present_ms": [200.0, 500.0, 1000.0, 2000.0, 3000.0, 4000.0],
            "samples": {
                "t_ms": [1000.0, 2000.0, 3000.0, 4000.0, 5000.0],
                "cpu_mhz": [3800, 4100, 4200, 4200, 4300],
                "gpu_mhz": [900, 1300, 1450, 1450, 1400]
            }
        },
        {
            "subject": "egui", "start": "first",
            "frame_ms": [200.0, 500.0, 1000.0, 2000.0, 3000.0, 4000.0],
            "present_ms": [200.0, 500.0, 1000.0, 2000.0, 3000.0, 4000.0],
            "samples": {
                "t_ms": [1000.0, 2000.0, 3000.0, 4000.0, 5000.0],
                "cpu_mhz": [3700, 3950, 4000, 4050, 4100],
                "gpu_mhz": [850, 1100, 1200, 1250, 1200]
            }
        }
    ]
}]}"#;

#[test]
fn a_linux_card_shows_app_size_drm_gpu_memory_and_mangohud_clocks() {
    let mut files = BTreeMap::new();
    files.insert(
        "runs/linux-size-clocks.json".to_string(),
        LINUX_SIZE_CLOCKS_FRAMES.to_string(),
    );
    let mut robot = dashboard_of(LINUX_SIZE_CLOCKS_INDEX, FrameSource::Files(Rc::new(files)));

    let initial = robot.get_all_text();
    assert!(
        initial.iter().any(|text| text.contains("Size, memory and clocks:")
            && text.contains("DRM clients")
            && text.contains("no separate VRAM")),
        "Linux card method text must document app size, DRM client GPU memory, and clocks: {initial:?}"
    );
    assert!(
        shows(&initial, "This run recorded no measurement for BUI 0.1.0"),
        "Linux omitted subject must not be mislabeled as unimplemented when app_bytes is present: {initial:?}"
    );

    choose(&mut robot, "App size MiB", 0);
    let texts = robot.get_all_text();
    assert!(
        shows(&texts, "12.00") && shows(&texts, "8.00"),
        "Linux card must display App size MiB from app_bytes: {texts:?}"
    );

    choose(&mut robot, "GPU RAM MB", 0);
    let texts = robot.get_all_text();
    assert!(
        shows(&texts, "64") && shows(&texts, "42"),
        "Linux card must display GPU RAM MB from DRM fdinfo: {texts:?}"
    );
    assert!(
        texts
            .iter()
            .any(|text| text.contains("drm-resident-*") && text.contains("no separate VRAM")),
        "Linux GPU RAM method text must describe DRM fdinfo resident memory: {texts:?}"
    );

    choose(&mut robot, "CPU MHz", 0);
    let texts = robot.get_all_text();
    assert!(
        shows(&texts, "4120") && shows(&texts, "3980"),
        "Linux card must display CPU MHz from MangoHud log: {texts:?}"
    );
    assert!(
        texts.iter().any(|text| text == "4000"),
        "Linux CPU MHz chart must draw per-second samples from MangoHud log: {texts:?}"
    );

    choose(&mut robot, "GPU MHz", 0);
    let texts = robot.get_all_text();
    assert!(
        shows(&texts, "1350") && shows(&texts, "1150"),
        "Linux card must display active GPU MHz from MangoHud log: {texts:?}"
    );
    assert!(
        shows(&texts, "500") && shows(&texts, "1000") && shows(&texts, "1500"),
        "Linux GPU MHz chart must draw per-second samples from MangoHud log: {texts:?}"
    );
}

#[test]
fn a_linux_card_shows_a_dash_and_never_zero_when_gpu_memory_or_clocks_are_absent() {
    let index = serde_json::json!({"runs": [{
        "file": "runs/linux-missing-clocks.json",
        "kind": "frameworks",
        "started_at": "2026-11-30T04:10:00+00:00",
        "device": "12th Gen Intel Core i5-12400 · Intel(R) UHD Graphics 730 (ADL-S GT1) · Linux",
        "protocol": {
            "run_s": 5, "rounds": 1, "starts": ["first", "second"],
            "max_other_cores": 1.5, "mangohud": "v0.8.4",
            "display": "DP-1 1920 x 1080 at 200 Hz", "display_hz": 200.0,
            "update_reader": 2
        },
        "subjects": [
            {"name": "cranpose", "label": "Cranpose"},
            {"name": "bui", "label": "BUI 0.1.0"}
        ],
        "scenarios": {"gauntlet": {
            "legs": 4,
            "app_bytes": {"cranpose": 12_582_912, "bui": 4_194_304},
            "starts": {
                "first": {
                    "summary": {
                        "cranpose": {
                            "fps": 180.0, "shown_fps": 180.0, "mangohud_fps": 179.8,
                            "cpu_ms_per_frame": 6.0, "gpu_ms_per_frame": 3.5, "ram_mb": 140.0
                        },
                        "bui": {
                            "fps": 15.0, "shown_fps": 15.0,
                            "cpu_ms_per_frame": 65.0, "ram_mb": 80.0
                        }
                    },
                    "cpu_drawn": {
                        "bui": "drawn on the CPU: the GPU's render engine did no work for its processes"
                    }
                },
                "second": {
                    "summary": {
                        "cranpose": {
                            "fps": 180.0, "shown_fps": 180.0, "mangohud_fps": 179.8,
                            "cpu_ms_per_frame": 6.0, "gpu_ms_per_frame": 3.5, "ram_mb": 140.0
                        },
                        "bui": {
                            "fps": 15.0, "shown_fps": 15.0,
                            "cpu_ms_per_frame": 65.0, "ram_mb": 80.0
                        }
                    }
                }
            }
        }}
    }]});
    let mut robot = dashboard_of(&index.to_string(), FrameSource::Files(Rc::default()));
    for metric in ["GPU RAM MB", "CPU MHz", "GPU MHz"] {
        choose(&mut robot, metric, 0);
        let texts = robot.get_all_text();
        assert_eq!(
            count(&texts, "–"),
            2,
            "{metric} absent on both subjects must show two dashes: {texts:?}"
        );
        assert!(
            !shows(&texts, "0"),
            "{metric} absent must never show 0: {texts:?}"
        );
    }
}

const LINUX_VSYNC_PRESENT_MODE_INDEX: &str = r#"{"runs": [{
    "file": "runs/linux-vsync-10s.json",
    "kind": "frameworks",
    "started_at": "2026-11-30T05:00:00+00:00",
    "device": "12th Gen Intel Core i5-12400 · Intel(R) UHD Graphics 730 (ADL-S GT1) · Linux",
    "protocol": {
        "run_s": 10, "rounds": 1, "starts": ["first", "second"],
        "max_other_cores": 1.5, "mangohud": "v0.8.4",
        "mangohud_config": {"vsync": "no_display,vsync=3,gl_vsync=1"},
        "requested_presents": ["vsync"],
        "present": "every subject requests the display's refresh: Vulkan FIFO, GL swap interval 1 (MangoHud vsync=3, gl_vsync=1), on gauntlet, wall and patchwork",
        "display": "DP-1 1920 x 1080 at 200 Hz", "display_hz": 200.0,
        "update_reader": 2, "driver": "Mesa 26.3.1 (i915)"
    },
    "subjects": [
        {"name": "cranpose", "label": "Cranpose"},
        {"name": "vizia", "label": "Vizia 0.4.0"},
        {"name": "freya", "label": "Freya 0.5.4"},
        {"name": "egui", "label": "egui 0.36.2"},
        {"name": "bui", "label": "BUI 0.1.0"},
        {"name": "tauri", "label": "Tauri 2.0"}
    ],
    "scenarios": {"wall": {
        "legs": 12,
        "starts": {
            "first": {
                "summary": {
                    "cranpose": {"fps": 182.0, "shown_fps": 182.0, "mangohud_fps": 181.5, "cpu_ms_per_frame": 1.4, "gpu_ms_per_frame": 0.4},
                    "vizia": {"fps": 187.6, "shown_fps": 187.6, "mangohud_fps": 187.2, "cpu_ms_per_frame": 0.9, "gpu_ms_per_frame": 0.3},
                    "freya": {"fps": 260.0, "shown_fps": 195.0, "mangohud_fps": 259.4, "cpu_ms_per_frame": 0.7, "gpu_ms_per_frame": 0.2},
                    "egui": {"fps": 25.0, "shown_fps": 25.0, "mangohud_fps": 24.8, "cpu_ms_per_frame": 38.0, "gpu_ms_per_frame": 6.1},
                    "bui": {"fps": 1.6, "shown_fps": 1.6, "cpu_ms_per_frame": 620.0},
                    "tauri": {"fps": 24.4, "shown_fps": 24.4, "cpu_ms_per_frame": 41.0, "gpu_ms_per_frame": 1.2}
                },
                "present_mode": {
                    "cranpose": "Vulkan FIFO",
                    "vizia": "vsync",
                    "freya": "no vsync",
                    "egui": "unverified",
                    "bui": "CPU",
                    "tauri": "unverified"
                },
                "cpu_drawn": {"bui": "drawn on the CPU: the GPU's render engine did no work for its processes"},
                "no_presents": {"tauri": "MangoHud's gl hook loaded and logged no present"}
            },
            "second": {
                "summary": {
                    "cranpose": {"fps": 183.0, "shown_fps": 183.0, "mangohud_fps": 182.5, "cpu_ms_per_frame": 1.3, "gpu_ms_per_frame": 0.4},
                    "vizia": {"fps": 187.6, "shown_fps": 187.6, "mangohud_fps": 187.2, "cpu_ms_per_frame": 0.9, "gpu_ms_per_frame": 0.3},
                    "freya": {"fps": 260.0, "shown_fps": 195.0, "mangohud_fps": 259.4, "cpu_ms_per_frame": 0.7, "gpu_ms_per_frame": 0.2},
                    "egui": {"fps": 25.0, "shown_fps": 25.0, "mangohud_fps": 24.8, "cpu_ms_per_frame": 38.0, "gpu_ms_per_frame": 6.1},
                    "bui": {"fps": 1.6, "shown_fps": 1.6, "cpu_ms_per_frame": 620.0},
                    "tauri": {"fps": 24.4, "shown_fps": 24.4, "cpu_ms_per_frame": 41.0, "gpu_ms_per_frame": 1.2}
                },
                "present_mode": {
                    "cranpose": "Vulkan FIFO",
                    "vizia": "vsync",
                    "freya": "no vsync",
                    "egui": "unverified",
                    "bui": "CPU",
                    "tauri": "unverified"
                },
                "cpu_drawn": {"bui": "drawn on the CPU: the GPU's render engine did no work for its processes"},
                "no_presents": {"tauri": "MangoHud's gl hook loaded and logged no present"}
            }
        }
    }}
}]}"#;

#[test]
fn a_linux_card_shows_each_subjects_present_mode_and_10s_vsync_recipe_without_provisional_notice() {
    let mut robot = dashboard_of(
        LINUX_VSYNC_PRESENT_MODE_INDEX,
        FrameSource::Files(Rc::default()),
    );
    let texts = robot.get_all_text();
    assert!(
        !shows(&texts, "Provisional — Linux card numbers are under review"),
        "complete Linux vsync run must not show the provisional notice: {texts:?}"
    );
    for expected in [
        "182.0 shown · 182.0 drawn · 1.4 CPU, 0.4 GPU ms · MangoHud 181.5 · Vulkan FIFO",
        "187.6 shown · 187.6 drawn · 0.9 CPU, 0.3 GPU ms · MangoHud 187.2 · vsync",
        "195.0 shown · 260.0 drawn · 0.7 CPU, 0.2 GPU ms · MangoHud 259.4 · no vsync",
        "25.0 shown · 25.0 drawn · 38.0 CPU, 6.1 GPU ms · MangoHud 24.8 · unverified",
        "1.6 shown · 1.6 drawn · 620.0 CPU ms · drawn on the CPU: the GPU's render engine did no work for its processes",
        "24.4 shown · 24.4 drawn · 41.0 CPU, 1.2 GPU ms · MangoHud's gl hook loaded and logged no present",
        "Repeat: just perf-linux benchmarks/compose-vs-cranpose/results/linux --run 10 --rounds 1 --presents vsync",
    ] {
        assert!(shows(&texts, expected), "missing `{expected}` in {texts:?}");
    }
    assert!(
        texts
            .iter()
            .any(|text| text.contains("Each launch runs for 10 s from launch")),
        "10 s span must appear in card method text: {texts:?}"
    );
    choose(&mut robot, "MangoHud fps", 0);
    let mh_texts = robot.get_all_text();
    for expected in [
        "181.5 · Vulkan FIFO",
        "187.2 · vsync",
        "259.4 · no vsync",
        "24.8 · unverified",
    ] {
        assert!(
            shows(&mh_texts, expected),
            "MangoHud fps bar missing `{expected}` in {mh_texts:?}"
        );
    }
}

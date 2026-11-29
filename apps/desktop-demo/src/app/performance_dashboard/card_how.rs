// Per-card "How this card measures" sections and Linux provisional/profile notes.

use std::rc::Rc;

use cranpose_services::local_uri_handler;
use cranpose_ui::{
    composable, text::FontWeight, Column, ColumnSpec, LinearArrangement, Modifier, Text,
};

use super::{text_style, Palette, PerfRun, DATA_TREE_URL};

// Marks an older Linux card (measured before shown_fps, gpu_ms_per_frame and
// the atomic update reader landed) as provisional.
const LINUX_PROVISIONAL_NOTES: [&str; 4] = [
    "Cranpose's second start on the still wall stops counting updates after 2 s (1.6 fps) while \
     MangoHud counts presents near 200 fps; the cause is not yet fixed.",
    "Uncapped legs mix pacing models (Freya and Vizia draw past the 200 Hz display while \
     Cranpose and Slint pace to it); shown fps and per-frame CPU/GPU cost are pending.",
    "Cranpose's gauntlet reads 62-64 fps on the 200 Hz display with one CPU core busy (about \
     16 ms a frame at tier 16), not a 60 Hz cap; a CPU profile is pending.",
    "A \"How this card measures\" section (machine, display, start rules, app updates against \
     MangoHud presents, marks, and rerun recipe) is not on the card yet.",
];

#[composable]
pub(super) fn LinuxProvisionalNotice(palette: Palette, run: Rc<PerfRun>) {
    if run.protocol.mangohud.is_none() || run.protocol.display_hz.is_some() {
        return;
    }
    Column(
        Modifier::empty()
            .fill_max_width()
            .background(palette.background)
            .rounded_corners(10.0)
            .padding(10.0),
        ColumnSpec::new().vertical_arrangement(LinearArrangement::SpacedBy(4.0)),
        move || {
            Text(
                "Provisional — Linux card numbers are under review",
                Modifier::empty(),
                text_style(12.5, palette.open, Some(FontWeight::BOLD)),
            );
            for note in LINUX_PROVISIONAL_NOTES {
                Text(
                    format!("• {note}"),
                    Modifier::empty(),
                    text_style(12.0, palette.muted, None),
                );
            }
        },
    );
}

#[composable]
pub(super) fn LinuxGauntletProfileNote(palette: Palette, run: Rc<PerfRun>, scenario: &str) {
    if run.protocol.mangohud.is_none() || !scenario.starts_with("gauntlet") {
        return;
    }
    Text(
        "Gauntlet tier 16 CPU note: Cranpose runs near 62–64 fps on the 200 Hz display because \
         one CPU thread takes about 15.7 ms a frame on this i5-12400 (not a 60 Hz cap; GPU \
         render time is 5.7 ms a frame). Profile on samarch-1 (65.6M instructions/frame): scene \
         rebuild 9.4 ms / 44.3% (update_named_nodes 5.5%, record_path_fill 4.9%, LineRun::push \
         4.5%), layout 6.3 ms / 23.5% (measure_node_untimed 5.1%, FlexMeasurePolicy 2.4%), wgpu \
         packet collect 19.3% (push_content 3.9%, collect_into 2.6%), recomposition 9.2%.",
        Modifier::empty(),
        text_style(12.0, palette.muted, None),
    );
}

#[composable]
pub(super) fn CardHowItMeasures(palette: Palette, run: Rc<PerfRun>) {
    if run.protocol.mangohud.is_some() {
        LinuxHowItMeasures(palette, run);
    } else if run.kind == "esp32" {
        Esp32HowItMeasures(palette, run);
    } else if run.kind == "browser" {
        BrowserHowItMeasures(palette, run);
    } else if run.protocol.max_other_cores.is_some() {
        MacOsHowItMeasures(palette, run);
    } else {
        AndroidHowItMeasures(palette, run);
    }
}

#[composable]
pub(super) fn NightlyHowItMeasures(palette: Palette, run: Rc<PerfRun>) {
    let span = run.duration_ms() / 1000.0;
    let lines = vec![
        format!(
            "Machine and setup: {} comparing the latest release against main in alternating pairs \
             (up to four pairs per scenario).",
            run.device
        ),
        format!(
            "Starts and span: a cold first start after pm clear, then a warm second start. Each \
             launch runs for {span} s from the start command, with every frame from launch counted."
        ),
        "Counters: on-device perf_window.sh polls dumpsys SurfaceFlinger --latency for present \
         times and reads /proc CPU ticks, dumpsys meminfo memory and sysfs clocks."
            .to_string(),
        "Repeat: just perf-nightly SERIAL OUTPUT".to_string(),
    ];
    HowBox(palette, lines, None);
}

#[composable]
fn LinuxHowItMeasures(palette: Palette, run: Rc<PerfRun>) {
    let version = run.protocol.mangohud.as_deref().unwrap_or("MangoHud");
    let display = run.protocol.display.as_deref().unwrap_or("X11 display");
    let driver = run
        .protocol
        .driver
        .as_deref()
        .map_or_else(String::new, |driver| format!(", driver {driver}"));
    let present = run
        .protocol
        .present
        .as_deref()
        .unwrap_or("uncapped (no wait: Vulkan IMMEDIATE, GL swap interval 0) and vsync (Vulkan FIFO, GL swap interval 1)");
    let span = run.duration_ms() / 1000.0;
    let lines = vec![
        format!(
            "Machine, display and window: {}{driver}, on {display}, in a 1280 × 820 window at \
             scale 1.",
            run.device
        ),
        format!(
            "Starts and span: a cold first start with app caches, Mesa's shader cache and Chrome's \
             profile cleared, then a warm second start. Each launch runs for {span} s from launch \
             and every frame from launch counts."
        ),
        format!(
            "Present modes and clocks: {present}. Each framework keeps its own frame clock \
             (display-paced or uncapped loop)."
        ),
        format!(
            "Counters: the harness counts frames whose picture is new, reported by each app; \
             MangoHud {version} counts presents outside the app in Vulkan or OpenGL calls."
        ),
        "Headline and cost: shown fps caps each second's frames at the display's refresh rate so \
         pacing models stay comparable; drawn fps appears beside it. CPU ms per frame sums all \
         threads of the app and the X server; GPU ms per frame reads Linux DRM fdinfo \
         (drm-engine-render)."
            .to_string(),
        "Marks: drawn on the CPU means no GPU render time or a software renderer; presents exceed \
         updates means more presents than new frames; updates exceed presents means new frames \
         never presented; a failed leg states no first frame or why MangoHud logged no present."
            .to_string(),
        "Repeat: just perf-linux benchmarks/compose-vs-cranpose/results/linux".to_string(),
    ];
    let raw_logs = run.mangohud_logs().map(|logs| {
        (
            "MangoHud's raw log of each launch",
            format!("{DATA_TREE_URL}/{logs}"),
        )
    });
    HowBox(palette, lines, raw_logs);
}

#[composable]
fn MacOsHowItMeasures(palette: Palette, run: Rc<PerfRun>) {
    let span = run.duration_ms() / 1000.0;
    let lines = vec![
        format!(
            "Machine and window: {} on a 60 Hz 2x display in a 1280 × 820 window.",
            run.device
        ),
        format!(
            "Starts and span: a cold first start after clearing app caches and re-signing a fresh \
             bundle copy, then a warm second start. Each launch runs for {span} s from launch and \
             every frame from launch counts."
        ),
        "Counters: FrameCount.app captures each window externally via ScreenCaptureKit and hashes \
         pixels at 1/8 scale so only changed pictures count. CPU sums the app, child processes, \
         WebKit services and WindowServer; memory uses footprint and clocks use macmon."
            .to_string(),
        "Repeat: python3 benchmarks/compose-vs-cranpose/desktop.py --output \
         benchmarks/compose-vs-cranpose/results/desktop --tier 16"
            .to_string(),
    ];
    HowBox(palette, lines, None);
}

#[composable]
fn BrowserHowItMeasures(palette: Palette, run: Rc<PerfRun>) {
    let span = run.duration_ms() / 1000.0;
    let desktop = run.protocol.max_other_cores.is_some();
    let counter = if desktop {
        "FrameCount.app captures Chrome's 1280 × 820 window externally and hashes pixels so only \
         changed pictures count; CPU and memory sum all Chrome processes and WindowServer."
    } else {
        "On-device perf_window.sh polls SurfaceFlinger --latency on Chrome's page surface; CPU \
         and memory sum all Chrome processes."
    };
    let recipe = if desktop {
        "Repeat: python3 benchmarks/compose-vs-cranpose/desktop.py --browser PAGES_DIR --output \
         benchmarks/compose-vs-cranpose/results/browser"
    } else {
        "Repeat: just perf-browser SERIAL OUTPUT PAGES_DIR"
    };
    let lines = vec![
        format!("Browser and machine: {}.", run.device),
        format!(
            "Starts and span: a cold first start with browser data and compiled shader caches \
             cleared, then a warm second start from cache. Each launch runs for {span} s from \
             launch and every frame counts."
        ),
        format!("Counters: {counter}"),
        recipe.to_string(),
    ];
    HowBox(palette, lines, None);
}

#[composable]
fn AndroidHowItMeasures(palette: Palette, run: Rc<PerfRun>) {
    let span = run.duration_ms() / 1000.0;
    let lines = vec![
        format!(
            "Device and window: {} at 60 Hz fullscreen, all Java apps AOT-compiled with speed.",
            run.device
        ),
        format!(
            "Starts and span: a cold first start after pm clear, then a warm second start. Each \
             launch runs for {span} s from launch and every frame from launch counts."
        ),
        "Counters: on-device perf_window.sh polls dumpsys SurfaceFlinger --latency with no adb \
         round trips during the run, reads CPU from /proc, PSS and GL/EGL GPU memory from \
         dumpsys meminfo, and clocks from sysfs."
            .to_string(),
        "Repeat: just perf-android-devices OUTPUT SERIAL".to_string(),
    ];
    HowBox(palette, lines, None);
}

#[composable]
fn Esp32HowItMeasures(palette: Palette, run: Rc<PerfRun>) {
    let span = run.duration_ms() / 1000.0;
    let rate = run.protocol.panel_hz.map_or_else(
        || "the panel's scan rate".to_string(),
        |hz| format!("{hz:.2} Hz"),
    );
    let lines = vec![
        format!(
            "Board and display: {} driving a fixed 320 × 480 panel at {rate}.",
            run.device
        ),
        format!(
            "Starts and span: the first boot after flashing, then the next reset, measured for \
             {span} s from ESP timer startup."
        ),
        "Counters: each firmware counts completed draws each second; shown fps caps each second \
         at the panel's refresh rate, with drawn fps beside it."
            .to_string(),
        "Repeat: just perf-esp32 BOARD OUTPUT".to_string(),
    ];
    HowBox(palette, lines, None);
}

#[composable]
fn HowBox(palette: Palette, lines: Vec<String>, link: Option<(&'static str, String)>) {
    Column(
        Modifier::empty()
            .fill_max_width()
            .background(palette.background)
            .rounded_corners(10.0)
            .padding(10.0),
        ColumnSpec::new().vertical_arrangement(LinearArrangement::SpacedBy(4.0)),
        move || {
            Text(
                "How this card measures",
                Modifier::empty(),
                text_style(12.5, palette.text, Some(FontWeight::BOLD)),
            );
            for line in &lines {
                Text(
                    line.clone(),
                    Modifier::empty(),
                    text_style(12.0, palette.muted, None),
                );
            }
            if let Some((label, url)) = &link {
                let uri_handler = local_uri_handler().current();
                let url = url.clone();
                Text(
                    *label,
                    Modifier::empty().clickable(move |_| {
                        if let Err(error) = uri_handler.open_uri(&url) {
                            log::error!("Could not open {url}: {error:#}");
                        }
                    }),
                    text_style(12.0, palette.accent, None),
                );
            }
        },
    );
}

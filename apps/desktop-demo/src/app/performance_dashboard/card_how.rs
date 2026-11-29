// Per-card "How this card measures" sections and Linux provisional/profile notes.

use std::rc::Rc;

use cranpose_services::local_uri_handler;
use cranpose_ui::{
    composable, text::FontWeight, Column, ColumnSpec, LinearArrangement, Modifier, Text,
};

use super::{text_style, Palette, PerfProtocol, PerfRun, DATA_TREE_URL, SOURCE_URL};

// Version of `linux.py`'s update reader that validates split lines and pairs
// with the atomic single-write update emitters.
const VALIDATED_UPDATE_READER: u32 = 2;

const GAUNTLET_PROFILE_DOC_PATH: &str = "docs/benchmarks/linux_gauntlet_t16_profile.md";
const PROFILED_LINUX_GAUNTLET_RUN: &str =
    "runs/2026-11-29-frameworks-b4780d118-12th-Gen-Intel-Core-i5-12400-·-Intel(R)-UHD-Graphics-730-(ADL-S-GT1)-·-Linux.json";

fn linux_provisional_warnings(run: &PerfRun) -> Vec<&'static str> {
    let mut warnings = Vec::new();
    let older_reader = run.protocol.update_reader.unwrap_or(1) < VALIDATED_UPDATE_READER;
    if older_reader {
        warnings.push(
            "Recorded with an older Linux update reader (before protocol.update_reader 2): \
             concurrent MangoHud stderr could truncate an app's update count (such as the 1.6 \
             fps still-wall reading while MangoHud counted presents near 200 fps).",
        );
    }
    if !run.uses_shown_fps() {
        warnings.push(
            "Recorded before display-refresh shown_fps capping (display_hz missing): uncapped \
             legs mix pacing models (apps drawing past the display's refresh rate rank beside \
             display-paced apps).",
        );
    } else if run.any_subject_missing_shown_fps() {
        warnings.push(
            "One or more measured subjects in this run lack shown_fps; those subjects stay \
             unranked instead of ranking raw drawn fps beside shown fps.",
        );
    }
    if run.any_gpu_subject_missing_gpu_ms() {
        if !older_reader || run.any_gpu_subject_has_gpu_ms() {
            warnings.push(
                "One or more GPU-drawn subjects in this run lack per-frame GPU render time \
                 (gpu_ms_per_frame from Linux DRM fdinfo).",
            );
        } else {
            warnings.push(
                "Recorded before per-frame GPU render time (gpu_ms_per_frame from Linux DRM \
                 fdinfo) was collected.",
            );
        }
    }
    warnings
}

#[composable]
pub(super) fn LinuxProvisionalNotice(palette: Palette, run: Rc<PerfRun>) {
    if run.protocol.mangohud.is_none() {
        return;
    }
    let warnings = linux_provisional_warnings(&run);
    if warnings.is_empty() {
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
            for warning in &warnings {
                Text(
                    format!("• {warning}"),
                    Modifier::empty(),
                    text_style(12.0, palette.muted, None),
                );
            }
        },
    );
}

fn matches_profiled_linux_gauntlet(run: &PerfRun, scenario: &str) -> bool {
    run.file == PROFILED_LINUX_GAUNTLET_RUN && matches!(scenario, "gauntlet" | "gauntlet-vsync")
}

#[composable]
pub(super) fn LinuxGauntletProfileNote(palette: Palette, run: Rc<PerfRun>, scenario: &str) {
    if !matches_profiled_linux_gauntlet(&run, scenario) {
        return;
    }
    let url = format!("{SOURCE_URL}/main/{GAUNTLET_PROFILE_DOC_PATH}");
    Column(
        Modifier::empty().fill_max_width(),
        ColumnSpec::new().vertical_arrangement(LinearArrangement::SpacedBy(4.0)),
        move || {
            Text(
                "Gauntlet tier 16 CPU note (for this 2026-11-29 b4780d118 run; profiled on \
                 samarch-1 i5-12400, 1280 × 820 at scale 1, framework b7054bdf3 / b311be024): \
                 Cranpose runs near 62–64 fps on the 200 Hz display because one CPU thread \
                 limits it (not a 60 Hz cap; GPU render time is 5.7 ms a frame). The in-app stage \
                 timer (CRANPOSE_FRAME_STAGE_TELEMETRY_MS=0, 73 steady frames) measures 15.7 \
                 ms/frame inside AppShell::update (scene rebuild 9.4 ms / 59.8%, layout 6.3 ms / \
                 39.8%, dispatch 0.05 ms) and excludes first-frame recomposition (95.5 ms \
                 CPU-only first screen) and outer frame/wgpu submit work. Steady CPU-only \
                 callgrind (steady_frames, 20 frames after warmup, no GPU submit) measures 65.6M \
                 instructions/frame: scene rebuild 44.3%, layout 23.5%, wgpu packet collect \
                 19.3%, recomposition 9.2%.",
                Modifier::empty(),
                text_style(12.0, palette.muted, None),
            );
            LinkText(
                palette,
                "Gauntlet tier 16 CPU profile evidence",
                url.clone(),
            );
        },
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

fn format_seconds(seconds: f64) -> String {
    if seconds.fract() == 0.0 && seconds.abs() < 1e15 {
        format!("{seconds:.0}")
    } else {
        seconds.to_string()
    }
}

fn span_sentence(protocol: &PerfProtocol) -> String {
    let span = format_seconds(protocol.run_s.unwrap_or(10.0));
    match (protocol.stop_below_fps, protocol.stop_seconds_in_a_row) {
        (Some(fps), Some(seconds)) => format!(
            "Each launch runs for up to {span} s from launch (ending early after {seconds} whole \
             seconds in a row below {fps} fps since the first frame), and every frame from launch \
             counts."
        ),
        _ => {
            format!("Each launch runs for {span} s from launch and every frame from launch counts.")
        }
    }
}

fn linux_presents(run: &PerfRun) -> Vec<&'static str> {
    if !run.protocol.mangohud_config.is_empty() {
        let mut presents = Vec::new();
        for key in ["uncapped", "vsync"] {
            if run.protocol.mangohud_config.contains_key(key) {
                presents.push(key);
            }
        }
        if !presents.is_empty() {
            return presents;
        }
    }
    let has_vsync = run
        .scenarios
        .keys()
        .any(|scenario| scenario.ends_with("-vsync"));
    let has_uncapped = run
        .scenarios
        .keys()
        .any(|scenario| !scenario.ends_with("-vsync"));
    match (has_uncapped, has_vsync) {
        (true, true) => vec!["uncapped", "vsync"],
        (false, true) => vec!["vsync"],
        _ => vec!["uncapped"],
    }
}

fn linux_repeat_recipe(run: &PerfRun) -> String {
    let mut command =
        String::from("Repeat: just perf-linux benchmarks/compose-vs-cranpose/results/linux");
    if let Some(run_s) = run.protocol.run_s {
        command.push_str(&format!(" --run {}", format_seconds(run_s)));
    }
    if let Some(rounds) = run.protocol.rounds {
        command.push_str(&format!(" --rounds {rounds}"));
    }
    let presents = linux_presents(run);
    command.push_str(&format!(" --presents {}", presents.join(",")));
    command
}

#[composable]
pub(super) fn NightlyHowItMeasures(palette: Palette, run: Rc<PerfRun>) {
    let span = span_sentence(&run.protocol);
    let lines = vec![
        format!(
            "Machine and setup: {} comparing the latest release against main in alternating pairs \
             (up to four pairs per scenario).",
            run.device
        ),
        format!(
            "Starts and span: a cold first start after pm clear, then a warm second start. {span}"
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
    let span = span_sentence(&run.protocol);
    let any_shown = run.has_metric("shown_fps");
    let missing_shown = run.any_subject_missing_shown_fps();
    let rate = run.protocol.display_hz.map_or_else(
        || "the window's display refresh rate".to_string(),
        |hz| format!("{} Hz", format_seconds(hz)),
    );
    let headline = if !run.uses_shown_fps() {
        "this run predates display_hz / shown_fps capping, so bars show raw drawn updates/s with \
         MangoHud presents beside them."
            .to_string()
    } else if any_shown && !missing_shown {
        format!(
            "shown fps caps each second's frames at {rate} from the first frame on so pacing \
             models stay comparable; drawn fps appears beside it."
        )
    } else if any_shown {
        format!(
            "bars rank by shown fps (each second capped at {rate} from the first frame on); \
             subjects without shown fps stay unranked and show \"no shown fps\" beside their \
             drawn or MangoHud rate."
        )
    } else {
        format!(
            "bars rank only by shown fps (capped at {rate}); no subject in this run recorded \
             shown_fps, so measured subjects stay unranked with \"no shown fps\"."
        )
    };
    let older_reader = run.protocol.update_reader.unwrap_or(1) < VALIDATED_UPDATE_READER;
    let cost = if !run.has_gpu_drawn_subject() {
        "CPU ms per frame sums all threads of the app and the X server (no GPU-drawn subject in \
         this run)."
    } else if !run.any_gpu_subject_missing_gpu_ms() {
        "CPU ms per frame sums all threads of the app and the X server; GPU ms per frame reads \
         Linux DRM fdinfo (drm-engine-render)."
    } else if !older_reader || run.any_gpu_subject_has_gpu_ms() {
        "CPU ms per frame sums all threads of the app and the X server; GPU ms per frame reads \
         Linux DRM fdinfo (drm-engine-render) where recorded (missing for one or more GPU-drawn \
         subjects in this run)."
    } else {
        "CPU ms per frame sums all threads of the app and the X server (this run did not record \
         per-frame GPU render time)."
    };
    let lines = vec![
        format!(
            "Machine, display and window: {}{driver}, on {display}, in a 1280 × 820 window at \
             scale 1.",
            run.device
        ),
        format!(
            "Starts and span: a cold first start with app caches, Mesa's shader cache and Chrome's \
             profile cleared, then a warm second start. {span}"
        ),
        format!(
            "Present modes and clocks: {present}. Each framework keeps its own frame clock \
             (display-paced or uncapped loop)."
        ),
        format!(
            "Counters: the harness counts frames whose picture is new, reported by each app; \
             MangoHud {version} counts presents outside the app in Vulkan or OpenGL calls."
        ),
        format!("Headline and cost: {headline} {cost}"),
        "Marks: drawn on the CPU means no GPU render time or a software renderer; presents exceed \
         updates means more presents than new frames; updates exceed presents means new frames \
         never presented; a failed leg states no first frame or why MangoHud logged no present."
            .to_string(),
        linux_repeat_recipe(&run),
    ];
    let raw_logs = run.mangohud_logs().map(|logs| {
        (
            "MangoHud's raw log of each launch",
            format!("{DATA_TREE_URL}/{logs}"),
        )
    });
    HowBox(palette, lines, raw_logs);
}

fn desktop_repeat_recipe(base: &str, protocol: &PerfProtocol) -> String {
    let mut command = format!("Repeat: {base}");
    if let Some(run_s) = protocol.run_s {
        command.push_str(&format!(" --run {}", format_seconds(run_s)));
    }
    if let Some(rounds) = protocol.rounds {
        command.push_str(&format!(" --rounds {rounds}"));
    }
    command
}

#[composable]
fn MacOsHowItMeasures(palette: Palette, run: Rc<PerfRun>) {
    let span = span_sentence(&run.protocol);
    let lines = vec![
        format!(
            "Machine and window: {} on a 60 Hz 2x display in a 1280 × 820 window.",
            run.device
        ),
        format!(
            "Starts and span: a cold first start after clearing app caches and re-signing a fresh \
             bundle copy, then a warm second start. {span}"
        ),
        "Counters: FrameCount.app captures each window externally via ScreenCaptureKit and hashes \
         pixels at 1/8 scale so only changed pictures count. CPU sums the app, child processes, \
         WebKit services and WindowServer; memory uses footprint and clocks use macmon."
            .to_string(),
        desktop_repeat_recipe(
            "python3 benchmarks/compose-vs-cranpose/desktop.py --output \
             benchmarks/compose-vs-cranpose/results/desktop --tier 16",
            &run.protocol,
        ),
    ];
    HowBox(palette, lines, None);
}

#[composable]
fn BrowserHowItMeasures(palette: Palette, run: Rc<PerfRun>) {
    let span = span_sentence(&run.protocol);
    let desktop = run.protocol.max_other_cores.is_some();
    let counter = if desktop {
        "FrameCount.app captures Chrome's 1280 × 820 window externally and hashes pixels so only \
         changed pictures count; CPU and memory sum all Chrome processes and WindowServer."
    } else {
        "On-device perf_window.sh polls SurfaceFlinger --latency on Chrome's page surface; CPU \
         and memory sum all Chrome processes."
    };
    let recipe = if desktop {
        desktop_repeat_recipe(
            "python3 benchmarks/compose-vs-cranpose/desktop.py --browser PAGES_DIR --output \
             benchmarks/compose-vs-cranpose/results/browser",
            &run.protocol,
        )
    } else {
        "Repeat: just perf-browser SERIAL OUTPUT PAGES_DIR".to_string()
    };
    let lines = vec![
        format!("Browser and machine: {}.", run.device),
        format!(
            "Starts and span: a cold first start with browser data and compiled shader caches \
             cleared, then a warm second start from cache. {span}"
        ),
        format!("Counters: {counter}"),
        recipe,
    ];
    HowBox(palette, lines, None);
}

#[composable]
fn AndroidHowItMeasures(palette: Palette, run: Rc<PerfRun>) {
    let span = span_sentence(&run.protocol);
    let lines = vec![
        format!(
            "Device and window: {} at 60 Hz fullscreen, all Java apps AOT-compiled with speed.",
            run.device
        ),
        format!(
            "Starts and span: a cold first start after pm clear, then a warm second start. {span}"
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
    let span = format_seconds(run.protocol.run_s.unwrap_or(5.0));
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
                LinkText(palette, label, url.clone());
            }
        },
    );
}

#[composable]
fn LinkText(palette: Palette, label: &'static str, url: String) {
    let uri_handler = local_uri_handler().current();
    Text(
        label,
        Modifier::empty().clickable(move |_| {
            if let Err(error) = uri_handler.open_uri(&url) {
                log::error!("Could not open {url}: {error:#}");
            }
        }),
        text_style(12.0, palette.accent, None),
    );
}

// Per-card "How this card measures" sections and Linux provisional/profile notes.

use cranpose_core::with_key;
use cranpose_services::local_uri_handler;
use cranpose_ui::{text::FontWeight, Color, Column, ColumnSpec, LinearArrangement, Modifier, Text};

use super::{
    text_style, AccessibilityLegs, Palette, PerfProtocol, PerfRun, DATA_TREE_URL, SOURCE_URL,
};

// Version of `linux.py`'s update reader that validates split lines and pairs
// with the atomic single-write update emitters.
const VALIDATED_UPDATE_READER: u32 = 2;
const PRESENTED_FIRST_FRAME_READER: u32 = 2;
const PICTURED_PAGE_READER: u32 = 3;
const SHOWN_PAGE_READER: u32 = 4;
// `PRESENT_CLOCK_VERSION` of the benchmark's `measure.py`.
const EXACT_PRESENT_CLOCK: u32 = 2;

const GAUNTLET_PROFILE_DOC_PATH: &str = "docs/benchmarks/linux_gauntlet_t16_profile.md";
const PROFILED_LINUX_GAUNTLET_RUN: &str =
    "runs/2026-11-29-frameworks-b4780d118-12th-Gen-Intel-Core-i5-12400-·-Intel(R)-UHD-Graphics-730-(ADL-S-GT1)-·-Linux.json";

pub(super) struct NoteContent {
    title: Option<(&'static str, Color)>,
    lines: Vec<String>,
    link: Option<(&'static str, String)>,
    framed: bool,
}

fn cat(parts: &[&str]) -> String {
    let mut out = String::with_capacity(parts.iter().map(|part| part.len()).sum());
    for part in parts {
        out.push_str(part);
    }
    out
}

fn linux_provisional_warnings(run: &PerfRun) -> Vec<&'static str> {
    let mut warnings = Vec::new();
    let summary = run.measured_summary();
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
    } else if summary.missing_shown_fps {
        warnings.push(
            "One or more measured subjects in this run lack shown_fps; those subjects stay \
             unranked instead of ranking raw drawn fps beside shown fps.",
        );
    }
    if summary.missing_gpu_ms {
        if !older_reader || summary.has_gpu_ms {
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

fn linux_first_frame(run: &PerfRun) -> &'static str {
    if run.protocol.first_frame_reader.unwrap_or(1) >= PRESENTED_FIRST_FRAME_READER {
        "First frame: the first present the X server completed on a window of the app that \
         shows more than one color."
    } else {
        "First frame: the moment each app logged its first frame (before \
         protocol.first_frame_reader 2, which reads the first present that shows more than one \
         color from the X server and comes later)."
    }
}

// The harness reads every page the same way, on each machine.
fn page_first_frame(run: &PerfRun) -> &'static str {
    let reader = run.protocol.first_frame_reader.unwrap_or(1);
    if reader >= SHOWN_PAGE_READER {
        "First frame of a page: the first present with a picture of the app, which is its first \
         draw to a GPU canvas or, on a page of elements, its first paint after the app logged its \
         first frame. Loading texts, clears and blank frames do not count."
    } else if reader >= PICTURED_PAGE_READER {
        "First frame of a page: Cranpose's is read too early in this run (before \
         protocol.first_frame_reader 4). A frame that Cranpose cleared again, because a shader \
         was not ready, counted as its first picture. Do not compare it with a newer run. The \
         first frames of the other apps are right."
    } else {
        "First frame of a page: read too early in this run (before protocol.first_frame_reader 3). \
         A blank frame after the app logged its first frame could count, on a phone up to 1.2 s \
         before the app showed. Do not compare it with a newer run."
    }
}

fn page_files(run: &PerfRun) -> &'static str {
    if run.protocol.page_files.is_some() {
        "Files of a page: the harness sends them compressed with gzip, as a web host does, for \
         every app alike. It compresses them before the first start."
    } else {
        "Files of a page: sent without compression in this run (before protocol.page_files). A \
         web host compresses them. A large page waits longer for its files here, so do not \
         compare the first start of a page with a newer run."
    }
}

fn phone_first_frame(run: &PerfRun) -> String {
    if !run.counts_from_content() {
        return "First frame: the first present of any kind (before protocol.first_frame_reader 5). \
                Cranpose, React Native and the web page first present an empty window. Flutter and \
                Lynx first present under Android's starting window. So their first frames are too \
                early in this run: Cranpose's by 0.05 to 0.2 s, React Native's by 2 s or more. Do \
                not compare them with a newer run."
            .to_string();
    }
    let mut text = "First frame: the first present that shows content, for every app. The method \
                    changed on 2026-12-26: earlier runs counted an app's first present of any kind, \
                    an empty window too, so a later first frame than in an earlier run is no loss of \
                    speed. A present says nothing of its picture. So the harness starts each app \
                    again after its measured launches, reads a small copy of the screen and counts \
                    the presents before the content. Those starts are not part of the numbers."
        .to_string();
    for (label, spread) in run.unsteady_first_frames() {
        text.push_str(&format!(
            " The content of {label} came up to {spread:.0} ms apart in those starts, so its first \
             frame here can be wrong by as much."
        ));
    }
    text
}

fn phone_disk(run: &PerfRun) -> &'static str {
    if run.protocol.written_back {
        "Disk: before each launch the device writes to its flash what it still holds in memory \
         (sync), the same for every app and page. A launch creates files. Android holds it up while \
         it writes many of its own."
    } else {
        "Disk: this run did not have the device write what it still held in memory before a \
         launch (before protocol.written_back). A launch could wait for those writes, on the Mi TV \
         Stick for up to a second."
    }
}

fn phone_clock(run: &PerfRun) -> &'static str {
    if run.protocol.present_clock.unwrap_or(1) >= EXACT_PRESENT_CLOCK {
        "Clock: the phone tells its two clocks at one moment, so every frame counts from the start \
         command to a hundredth of a second. The method changed on 2026-12-23: earlier runs put \
         every frame too early, on the Mi TV Stick by up to 0.13 s. A later first frame than in \
         an earlier run is no loss of speed."
    } else {
        "Clock: this run puts every frame too early (before protocol.present_clock 2), on the Mi \
         TV Stick by up to 0.13 s. Do not compare its first frames with those of a newer run."
    }
}

pub(super) fn provisional_note(palette: Palette, run: &PerfRun) -> Option<NoteContent> {
    run.protocol.mangohud.as_ref()?;
    let warnings = linux_provisional_warnings(run);
    if warnings.is_empty() {
        return None;
    }
    Some(NoteContent {
        title: Some((
            "Provisional — Linux card numbers are under review",
            palette.open,
        )),
        lines: warnings.into_iter().map(|w| cat(&["• ", w])).collect(),
        link: None,
        framed: true,
    })
}

// Which subjects of each of `scenarios` ran with an accessibility service
// bound, where they did not all run alike.
pub(super) fn accessibility_note<'a>(
    palette: Palette,
    run: &PerfRun,
    scenarios: impl IntoIterator<Item = &'a String>,
    start: &str,
) -> Option<NoteContent> {
    let mut lines: Vec<String> = Vec::new();
    for scenario in scenarios {
        let Some(states) = run.start(scenario, start).map(|entry| &entry.accessibility) else {
            continue;
        };
        for subject in &run.subjects {
            let legs = match states.get(&subject.name) {
                None => continue,
                Some(AccessibilityLegs::Bound) => "bound",
                Some(AccessibilityLegs::Unbound) => "not bound",
                Some(AccessibilityLegs::Both) => "bound for a part of its launches",
            };
            lines.push(cat(&["• ", scenario, ", ", &subject.label, ": ", legs]));
        }
    }
    if lines.is_empty() {
        return None;
    }
    lines.insert(
        0,
        "An app builds its accessibility tree while a service is bound. The tree costs memory and \
         CPU, so the numbers of these subjects do not compare."
            .to_string(),
    );
    Some(NoteContent {
        title: Some((
            "An accessibility service was bound for some subjects only",
            palette.open,
        )),
        lines,
        link: None,
        framed: true,
    })
}

pub(super) fn gauntlet_profile_note(run: &PerfRun, scenario: &str) -> Option<NoteContent> {
    if run.file != PROFILED_LINUX_GAUNTLET_RUN || !matches!(scenario, "gauntlet" | "gauntlet-vsync")
    {
        return None;
    }
    Some(NoteContent {
        title: None,
        lines: vec![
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
             19.3%, recomposition 9.2%."
                .to_string(),
        ],
        link: Some((
            "Gauntlet tier 16 CPU profile evidence",
            cat(&[SOURCE_URL, "/main/", GAUNTLET_PROFILE_DOC_PATH]),
        )),
        framed: false,
    })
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
        (Some(fps), Some(seconds)) => {
            let fps_s = fps.to_string();
            let sec_s = seconds.to_string();
            cat(&[
                "Each launch runs for up to ",
                &span,
                " s from launch (ending early after ",
                &sec_s,
                " whole seconds in a row below ",
                &fps_s,
                " fps since the first frame), and every frame from launch counts.",
            ])
        }
        _ => cat(&[
            "Each launch runs for ",
            &span,
            " s from launch and every frame from launch counts.",
        ]),
    }
}

fn linux_presents(run: &PerfRun) -> &'static str {
    if !run.protocol.mangohud_config.is_empty() {
        let u = run.protocol.mangohud_config.contains_key("uncapped");
        let v = run.protocol.mangohud_config.contains_key("vsync");
        if u || v {
            return match (u, v) {
                (true, true) => "uncapped,vsync",
                (false, true) => "vsync",
                _ => "uncapped",
            };
        }
    }
    let has_vsync_suffix = run
        .scenarios
        .keys()
        .any(|scenario| scenario.ends_with("-vsync"));
    let has_uncapped_suffix = run
        .scenarios
        .keys()
        .any(|scenario| scenario.ends_with("-uncapped"));
    if has_uncapped_suffix {
        let has_plain = run
            .scenarios
            .keys()
            .any(|scenario| !scenario.ends_with("-uncapped"));
        return if has_plain {
            "uncapped,vsync"
        } else {
            "uncapped"
        };
    }
    if has_vsync_suffix {
        let has_plain = run
            .scenarios
            .keys()
            .any(|scenario| !scenario.ends_with("-vsync"));
        return if has_plain { "uncapped,vsync" } else { "vsync" };
    }
    if run
        .protocol
        .present
        .as_deref()
        .is_some_and(|text| text.contains("display's refresh") && !text.contains("no wait"))
    {
        return "vsync";
    }
    "uncapped"
}

fn repeat_recipe(base: &str, protocol: &PerfProtocol) -> String {
    let mut command = cat(&["Repeat: ", base]);
    if let Some(run_s) = protocol.run_s {
        command.push_str(" --run ");
        command.push_str(&format_seconds(run_s));
    }
    if let Some(rounds) = protocol.rounds {
        command.push_str(" --rounds ");
        command.push_str(&rounds.to_string());
    }
    command
}

fn how_content(
    palette: Palette,
    lines: Vec<String>,
    link: Option<(&'static str, String)>,
) -> NoteContent {
    NoteContent {
        title: Some(("How this card measures", palette.text)),
        lines,
        link,
        framed: true,
    }
}

pub(super) fn nightly_how_note(palette: Palette, run: &PerfRun) -> NoteContent {
    let span = span_sentence(&run.protocol);
    how_content(
        palette,
        vec![
            cat(&[
                "Machine and setup: ",
                &run.device,
                " comparing the latest release against main in alternating pairs (up to four pairs per scenario).",
            ]),
            cat(&[
                "Starts and span: a cold first start after pm clear, then a warm second start. ",
                &span,
            ]),
            "Counters: on-device perf_window.sh polls dumpsys SurfaceFlinger --latency for present \
             times and reads /proc CPU ticks, dumpsys meminfo memory and sysfs clocks."
                .to_string(),
            "CPU: judged in cycles where the phone tells them for both builds, else in \
             milliseconds. A phone that lowers its clock takes more milliseconds for the same work. \
             Beside cycles, a rise of the milliseconds is a loss only where main also showed fewer \
             frames in every launch."
                .to_string(),
            phone_first_frame(run),
            phone_disk(run).to_string(),
            phone_clock(run).to_string(),
            "Repeat: just perf-nightly SERIAL OUTPUT".to_string(),
        ],
        None,
    )
}

fn linux_headline(run: &PerfRun, summary: super::runs::MeasuredSummary) -> String {
    if !run.uses_shown_fps() {
        return "this run predates display_hz / shown_fps capping, so bars show raw drawn \
                updates/s with MangoHud presents beside them."
            .to_string();
    }
    let rate = run.protocol.display_hz.map_or_else(
        || "the window's display refresh rate".to_string(),
        |hz| cat(&[&format_seconds(hz), " Hz"]),
    );
    if summary.has_shown_fps && !summary.missing_shown_fps {
        cat(&[
            "bars rank by shown fps, which caps each second's new-frame content updates (not raw MangoHud presents) at ",
            &rate,
            " from the first frame on so pacing models stay comparable; drawn fps and MangoHud presents appear beside it.",
        ])
    } else if summary.has_shown_fps {
        cat(&[
            "bars rank by shown fps (each second's new-frame content updates, not raw MangoHud presents, capped at ",
            &rate,
            " from the first frame on); subjects without shown fps stay unranked and show \"no shown fps\" beside their drawn or MangoHud rate.",
        ])
    } else {
        cat(&[
            "bars rank only by shown fps (new-frame content updates, not raw MangoHud presents, capped at ",
            &rate,
            "); no subject in this run recorded shown_fps, so measured subjects stay unranked with \"no shown fps\".",
        ])
    }
}

// What the marks beside the names say of the pictures, where the run compared
// them.
fn picture_line(run: &PerfRun) -> Option<String> {
    let pictures = run.pictures()?;
    Some(format!(
        "Pictures: each subject's window stopped on frame {} is compared with {}'s, tile by tile. \
         A subject with more than {}% of its tiles changed is marked with the share that differs: \
         its numbers belong to another picture. One without a comparison is marked too.",
        pictures.frame, pictures.reference, pictures.limit_pct
    ))
}

fn linux_how_note(palette: Palette, run: &PerfRun) -> NoteContent {
    let version = run.protocol.mangohud.as_deref().unwrap_or("MangoHud");
    let display = run.protocol.display.as_deref().unwrap_or("X11 display");
    let driver = run
        .protocol
        .driver
        .as_deref()
        .map_or_else(String::new, |driver| cat(&[", driver ", driver]));
    let present = run
        .protocol
        .present
        .as_deref()
        .unwrap_or("vsync (Vulkan FIFO, GL swap interval 1)");
    let span = span_sentence(&run.protocol);
    let summary = run.measured_summary();
    let headline = linux_headline(run, summary);
    let older_reader = run.protocol.update_reader.unwrap_or(1) < VALIDATED_UPDATE_READER;
    let cost_tail = if !summary.has_gpu_drawn {
        " (no GPU-drawn subject in this run)."
    } else if !summary.missing_gpu_ms {
        "; GPU ms per frame reads Linux DRM fdinfo (drm-engine-render)."
    } else if !older_reader || summary.has_gpu_ms {
        "; GPU ms per frame reads Linux DRM fdinfo (drm-engine-render) where recorded (missing for one or more GPU-drawn subjects in this run)."
    } else {
        " (this run did not record per-frame GPU render time)."
    };
    let mut recipe = repeat_recipe(
        "just perf-linux benchmarks/compose-vs-cranpose/results/linux",
        &run.protocol,
    );
    recipe.push_str(" --presents ");
    recipe.push_str(linux_presents(run));
    let mut lines = vec![
        cat(&[
            "Machine, display and window: ",
            &run.device,
            &driver,
            ", on ",
            display,
            ", in a 1280 × 820 window at scale 1.",
        ]),
        cat(&[
            "Starts and span: a cold first start with app caches, Mesa's shader cache and Chrome's profile cleared, then a warm second start. ",
            &span,
        ]),
        cat(&[
            "Present modes and clocks: ",
            present,
            ". Each bar labels the mode observed from the app's log or its presents (unverified when neither proves it), and each framework keeps its own frame clock.",
        ]),
        cat(&[
            "Counters: the harness counts frames whose picture is new, reported by each app; MangoHud ",
            version,
            " counts presents outside the app in Vulkan or OpenGL calls.",
        ]),
        linux_first_frame(run).to_string(),
        page_first_frame(run).to_string(),
        page_files(run).to_string(),
        cat(&[
            "Headline and cost: ",
            &headline,
            " CPU ms per frame sums all threads of the app and the X server",
            cost_tail,
        ]),
        "Size, memory and clocks: App size counts the launched build and supplied resources \
         before any leg runs; GPU RAM MB reads resident memory of the app's DRM clients from \
         Linux DRM fdinfo (integrated GPUs like UHD 730 have no separate VRAM); CPU MHz and \
         active GPU MHz come from MangoHud's per-frame log (omitted when unavailable or in RC6 \
         sleep)."
            .to_string(),
        "Marks: drawn on the CPU means no GPU render time or a software renderer; presents exceed \
         updates means more presents than new frames; updates exceed presents means new frames \
         never presented; disturbed means other processes spent more than the limit (retried up to \
         three times, with persistent disturbers named); a failed leg states no first frame or why \
         MangoHud logged no present."
            .to_string(),
    ];
    lines.extend(picture_line(run));
    lines.push(recipe);
    let raw_logs = run.mangohud_logs().as_deref().map(|logs| {
        (
            "MangoHud's raw log of each launch",
            cat(&[DATA_TREE_URL, "/", logs]),
        )
    });
    how_content(palette, lines, raw_logs)
}

fn macos_how_note(palette: Palette, run: &PerfRun) -> NoteContent {
    let span = span_sentence(&run.protocol);
    how_content(
        palette,
        vec![
            cat(&[
                "Machine and window: ",
                &run.device,
                " on a 60 Hz 2x display in a 1280 × 820 window.",
            ]),
            cat(&[
                "Starts and span: a cold first start after clearing app caches and re-signing a fresh bundle copy, then a warm second start. ",
                &span,
            ]),
            "Counters: FrameCount.app captures each window externally via ScreenCaptureKit and hashes \
             pixels at 1/8 scale so only changed pictures count. CPU sums the app, child processes, \
             WebKit services and WindowServer; memory uses footprint and clocks use macmon."
                .to_string(),
            page_first_frame(run).to_string(),
            page_files(run).to_string(),
            repeat_recipe(
                "python3 benchmarks/compose-vs-cranpose/desktop.py --output \
                 benchmarks/compose-vs-cranpose/results/desktop --tier 16",
                &run.protocol,
            ),
        ],
        None,
    )
}

fn browser_how_note(palette: Palette, run: &PerfRun) -> NoteContent {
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
        repeat_recipe(
            "python3 benchmarks/compose-vs-cranpose/desktop.py --browser PAGES_DIR --output \
             benchmarks/compose-vs-cranpose/results/browser",
            &run.protocol,
        )
    } else {
        "Repeat: just perf-browser SERIAL OUTPUT PAGES_DIR".to_string()
    };
    let mut lines = vec![
        cat(&["Browser and machine: ", &run.device, "."]),
        cat(&[
            "Starts and span: a cold first start with browser data and compiled shader caches cleared, then a warm second start from cache. ",
            &span,
        ]),
        cat(&["Counters: ", counter]),
        page_first_frame(run).to_string(),
        page_files(run).to_string(),
    ];
    if !desktop {
        lines.push(phone_disk(run).to_string());
        lines.push(phone_clock(run).to_string());
        lines.push(
            "Marks: 2 attempts means the browser hid the page in the first launch or stopped its \
             frames for good; that launch stays in the data, out of the medians. A page stalled in \
             both launches counts as it drew."
                .to_string(),
        );
    }
    lines.push(recipe);
    how_content(palette, lines, None)
}

fn android_how_note(palette: Palette, run: &PerfRun) -> NoteContent {
    let span = span_sentence(&run.protocol);
    how_content(
        palette,
        vec![
            cat(&[
                "Device and window: ",
                &run.device,
                " at 60 Hz fullscreen, all Java apps AOT-compiled with speed.",
            ]),
            cat(&[
                "Starts and span: a cold first start after pm clear, then a warm second start. ",
                &span,
            ]),
            "Counters: on-device perf_window.sh polls dumpsys SurfaceFlinger --latency with no adb \
             round trips during the run, reads CPU from /proc, PSS and GL/EGL GPU memory from \
             dumpsys meminfo, and clocks from sysfs."
                .to_string(),
            phone_first_frame(run),
            phone_disk(run).to_string(),
            phone_clock(run).to_string(),
            "Repeat: just perf-frameworks SERIAL OUTPUT APKS".to_string(),
        ],
        None,
    )
}

fn esp32_how_note(palette: Palette, run: &PerfRun) -> NoteContent {
    let span = format_seconds(run.protocol.run_s.unwrap_or(5.0));
    let rate = run.protocol.panel_hz.map_or_else(
        || "the panel's scan rate".to_string(),
        |hz| format!("{hz:.2} Hz"),
    );
    how_content(
        palette,
        vec![
            cat(&[
                "Board and display: ",
                &run.device,
                " driving a fixed 320 × 480 panel at ",
                &rate,
                ".",
            ]),
            cat(&[
                "Starts and span: the first boot after flashing, then the next reset, measured for ",
                &span,
                " s from ESP timer startup.",
            ]),
            "Counters: each firmware counts completed draws each second; shown fps caps each second \
             at the panel's refresh rate, with drawn fps beside it."
                .to_string(),
            "Repeat: just perf-esp32 BOARD OUTPUT".to_string(),
        ],
        None,
    )
}

pub(super) fn card_how_note(palette: Palette, run: &PerfRun) -> NoteContent {
    if run.protocol.mangohud.is_some() {
        linux_how_note(palette, run)
    } else if run.kind == "esp32" {
        esp32_how_note(palette, run)
    } else if run.kind == "browser" {
        browser_how_note(palette, run)
    } else if run.protocol.max_other_cores.is_some() {
        macos_how_note(palette, run)
    } else {
        android_how_note(palette, run)
    }
}

pub(super) fn render_note_box(palette: Palette, key: u64, content: Option<NoteContent>) {
    let Some(content) = content else {
        return;
    };
    with_key(&key, move || {
        let modifier = if content.framed {
            Modifier::empty()
                .fill_max_width()
                .background(palette.background)
                .rounded_corners(10.0)
                .padding(10.0)
        } else {
            Modifier::empty().fill_max_width()
        };
        Column(
            modifier,
            ColumnSpec::new().vertical_arrangement(LinearArrangement::SpacedBy(4.0)),
            move || {
                if let Some((title, color)) = content.title {
                    Text(
                        title,
                        Modifier::empty(),
                        text_style(12.5, color, Some(FontWeight::BOLD)),
                    );
                }
                for line in &content.lines {
                    Text(
                        line.clone(),
                        Modifier::empty(),
                        text_style(12.0, palette.muted, None),
                    );
                }
                if let Some((label, url)) = content.link.clone() {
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
            },
        );
    });
}

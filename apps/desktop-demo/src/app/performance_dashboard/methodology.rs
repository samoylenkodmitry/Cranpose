// In-app measurement explainability card and links to the methodology doc and
// external benchmark harnesses.

use std::rc::Rc;

use cranpose_core::rememberMutableStateOf;
use cranpose_services::local_uri_handler;
use cranpose_ui::{
    composable,
    text::FontWeight,
    widgets::{FlowRow, FlowSpec},
    Button, ButtonSpec, Color, Column, ColumnSpec, LinearArrangement, Modifier, Row, RowSpec, Text,
    VerticalAlignment,
};

use super::{
    super::demo_tab::{local_active_tab, DemoTab},
    text_style, Palette, SOURCE_URL,
};

const METHODOLOGY_URL: &str =
    "https://github.com/samoylenkodmitry/Cranpose/blob/main/docs/performance_methodology.md";

#[derive(Clone, Copy, PartialEq)]
enum ChipStyle {
    Accent,
    Plain,
}

const HARNESS_LINKS: [(&str, &str); 5] = [
    ("desktop.py", "benchmarks/compose-vs-cranpose/desktop.py"),
    ("linux.py", "benchmarks/compose-vs-cranpose/linux.py"),
    (
        "FrameCount.swift",
        "benchmarks/compose-vs-cranpose/framecount/FrameCount.swift",
    ),
    (
        "perf_window.sh",
        "benchmarks/compose-vs-cranpose/perf_window.sh",
    ),
    (
        "Benchmark README",
        "benchmarks/compose-vs-cranpose/README.md",
    ),
];

#[composable]
pub(super) fn MethodologyCard(palette: Palette) {
    let expanded = rememberMutableStateOf(|| false);
    Column(
        Modifier::empty()
            .fill_max_width()
            .background(palette.surface)
            .rounded_corners(14.0)
            .padding(14.0),
        ColumnSpec::new().vertical_arrangement(LinearArrangement::SpacedBy(8.0)),
        move || {
            Row(
                Modifier::empty().fill_max_width(),
                RowSpec::new()
                    .horizontal_arrangement(LinearArrangement::SpaceBetween)
                    .vertical_alignment(VerticalAlignment::CenterVertically),
                move || {
                    Text(
                        "How benchmarks are measured",
                        Modifier::empty(),
                        text_style(15.0, palette.text, Some(FontWeight::BOLD)),
                    );
                    Row(
                        Modifier::empty(),
                        RowSpec::new()
                            .horizontal_arrangement(LinearArrangement::SpacedBy(8.0))
                            .vertical_alignment(VerticalAlignment::CenterVertically),
                        move || {
                            render_link_chip(
                                palette,
                                "Full methodology",
                                METHODOLOGY_URL,
                                ChipStyle::Accent,
                            );
                            let is_open = expanded.get();
                            Button(
                                Modifier::empty()
                                    .background(palette.background)
                                    .rounded_corners(14.0)
                                    .padding_symmetric(10.0, 4.0),
                                ButtonSpec::default(),
                                move || expanded.set(!is_open),
                                move || {
                                    Text(
                                        if is_open {
                                            "Hide details"
                                        } else {
                                            "More details"
                                        },
                                        Modifier::empty(),
                                        text_style(12.0, palette.text, None),
                                    );
                                },
                            );
                        },
                    );
                },
            );
            Text(
                "External tools measure desktop and Android apps. macOS runs \
                 use FrameCount.app (ScreenCaptureKit pixel-change hashing), libproc, footprint, \
                 and macmon. Android runs use SurfaceFlinger --latency, /proc, dumpsys meminfo, \
                 sysfs clocks, and thermalservice.",
                Modifier::empty(),
                text_style(12.5, palette.muted, None),
            );
            Text(
                "The ESP32 firmware counts completed frames each second. The layout previews show the animated bar and dashboard on a 320 × 480 panel.",
                Modifier::empty(),
                text_style(12.5, palette.muted, None),
            );
            if expanded.get() {
                render_expanded_details(palette);
            }
        },
    );
}

#[composable]
pub(super) fn LayoutLinks(palette: Palette) {
    let active = local_active_tab().current();
    FlowRow(
        Modifier::empty().fill_max_width(),
        FlowSpec::default()
            .main_axis_spacing(6.0)
            .cross_axis_spacing(6.0),
        move || {
            if let Some(active) = active {
                for (tab, label) in [
                    (DemoTab::Gauntlet, "Open Gauntlet"),
                    (DemoTab::StillWall, "Open Still Wall"),
                    (DemoTab::Patchwork, "Open Patchwork"),
                ] {
                    render_action_chip(
                        palette,
                        label,
                        ChipStyle::Plain,
                        Rc::new(move || {
                            active.set(tab);
                        }),
                    );
                }
            }
            render_link_chip(
                palette,
                "ESP32 benchmark layouts",
                "https://samoylenkodmitry.github.io/cranpose-esp32/benchmarks/",
                ChipStyle::Plain,
            );
        },
    );
}

fn render_expanded_details(palette: Palette) {
    Column(
        Modifier::empty().fill_max_width(),
        ColumnSpec::new().vertical_arrangement(LinearArrangement::SpacedBy(6.0)),
        move || {
            render_detail_line(
                palette,
                "macOS desktop & browser: ",
                "FrameCount.app captures each window externally and hashes pixels at 1/8 scale so \
                 only changed frames count. CPU includes child processes, WebKit services, and \
                 WindowServer.",
            );
            render_detail_line(
                palette,
                "Android native & browser: ",
                "perf_window.sh polls SurfaceFlinger --latency on the device for actual present \
                 timestamps and reads /proc, meminfo, devfreq, and thermalservice.",
            );
            render_detail_line(
                palette,
                "Reading the numbers: ",
                "Every leg runs for a fixed span from launch (startup included) on a 60 Hz \
                 display. When top frameworks saturate 60 fps, CPU ms per frame separates \
                 steady-state cost.",
            );
            FlowRow(
                Modifier::empty().fill_max_width(),
                FlowSpec::default()
                    .main_axis_spacing(6.0)
                    .cross_axis_spacing(6.0),
                move || {
                    for (label, path) in HARNESS_LINKS {
                        let url = format!("{SOURCE_URL}/main/{path}");
                        render_link_chip(palette, label, &url, ChipStyle::Plain);
                    }
                },
            );
        },
    );
}

fn render_detail_line(palette: Palette, heading: &'static str, body: &'static str) {
    Text(
        format!("{heading}{body}"),
        Modifier::empty(),
        text_style(12.0, palette.muted, None),
    );
}

fn render_link_chip(palette: Palette, label: &'static str, url: &str, style: ChipStyle) {
    let uri_handler = local_uri_handler().current();
    let target = url.to_string();
    render_action_chip(
        palette,
        label,
        style,
        Rc::new(move || {
            if let Err(error) = uri_handler.open_uri(&target) {
                log::error!("Could not open {target}: {error:#}");
            }
        }),
    );
}

fn render_action_chip(
    palette: Palette,
    label: &'static str,
    style: ChipStyle,
    action: Rc<dyn Fn()>,
) {
    let primary = style == ChipStyle::Accent;
    Button(
        Modifier::empty()
            .height_in(32.0, f32::INFINITY)
            .background(if primary {
                palette.accent
            } else {
                palette.background
            })
            .rounded_corners(14.0)
            .padding_symmetric(10.0, 4.0),
        ButtonSpec::default(),
        move || action(),
        move || {
            Text(
                label,
                Modifier::empty(),
                text_style(
                    12.0,
                    if primary {
                        Color::WHITE
                    } else {
                        palette.accent
                    },
                    primary.then_some(FontWeight::BOLD),
                ),
            );
        },
    );
}

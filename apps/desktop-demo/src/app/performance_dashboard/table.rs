// The nightly table of the Performance tab.

use std::rc::Rc;

use cranpose_ui::{
    composable, text::FontWeight, Color, Column, ColumnSpec, LinearArrangement, Modifier, Row,
    RowSpec, Text,
};

use super::{figure, text_style, Metric, Palette, PerfRun, PerfStart};

/// Each scenario's medians for one `start`: main's value over the
/// release's, coloured by its verdicts. CPU cycles have a column where the
/// phone told them, and a line where they and the milliseconds disagree.
#[composable]
pub(super) fn NightlyTable(palette: Palette, run: Rc<PerfRun>, start: &'static str) {
    let cycles = Metric::CpuCyclesPerFrame.key();
    let has_cycles = run.has_metric(cycles);
    let headers = ["scenario", "fps", "change", "CPU ms"]
        .into_iter()
        .chain(has_cycles.then_some("CPU M cycles"))
        .chain(["latency ms", "app MiB"])
        .map(|header| TableCell::new(header.to_string(), palette.muted))
        .collect();
    render_table_row(palette, headers, true);
    for scenario in run.scenarios.keys() {
        let night = Night {
            palette,
            run: &run,
            scenario,
            start,
            entry: run.start(scenario, start),
        };
        let fps_change = night.change("fps");
        let fps_change = fps_change.map_or_else(|| "–".to_string(), |by| format!("{by:+.1}%"));
        let cells = [
            night.name(),
            night.pair("fps"),
            TableCell::new(fps_change, night.verdict("fps")),
            night.pair("cpu_ms_per_frame"),
        ]
        .into_iter()
        .chain(has_cycles.then(|| night.pair(cycles)))
        .chain([
            night.pair("desired_to_present_p50_ms"),
            night.pair("app_mib"),
        ])
        .collect();
        render_table_row(palette, cells, false);
        let clock = night
            .change("cpu_ms_per_frame")
            .zip(night.change(cycles))
            .and_then(|(time, cycles)| clock_line(time, cycles));
        if let Some(line) = clock {
            Text(
                line,
                Modifier::empty(),
                text_style(11.0, palette.muted, None),
            );
        }
    }
}

// A scenario's launches of one start in a nightly run.
struct Night<'a> {
    palette: Palette,
    run: &'a PerfRun,
    scenario: &'a str,
    start: &'static str,
    entry: Option<&'a PerfStart>,
}

impl Night<'_> {
    fn name(&self) -> TableCell {
        let scenario = self.scenario;
        let regressed = self.entry.is_some_and(|entry| !entry.confirmed.is_empty());
        let mut name = if regressed {
            TableCell::new(format!("{scenario} ⚠"), self.palette.worse)
        } else {
            TableCell::new(scenario.to_string(), self.palette.text)
        };
        if self
            .entry
            .is_some_and(|entry| !entry.accessibility.is_empty())
        {
            name.under = Some("not alike, see below".to_string());
        }
        name
    }

    fn verdict(&self, metric: &str) -> Color {
        let verdict = self.entry.and_then(|entry| entry.verdicts.get(metric));
        self.palette.verdict(verdict)
    }

    // Main's median, and the release's under it.
    fn pair(&self, metric: &str) -> TableCell {
        let (text, main_disturbed) = self.median(1, metric);
        TableCell {
            text,
            under: Some(self.median(0, metric).0),
            color: if main_disturbed {
                self.palette.open
            } else {
                self.verdict(metric)
            },
        }
    }

    // A build's median as the table shows it, and whether its launches were
    // disturbed. No launch changes the size of an app.
    fn median(&self, subject: usize, metric: &str) -> (String, bool) {
        let (run, scenario, start) = (self.run, self.scenario, self.start);
        let disturbed = metric != "app_mib"
            && run
                .subjects
                .get(subject)
                .is_some_and(|entry| run.is_disturbed(scenario, start, &entry.name));
        let text = if disturbed {
            "disturbed".to_string()
        } else {
            figure(run.median(scenario, start, subject, metric))
        };
        (text, disturbed)
    }

    // How much more main's median is than the release's, in percent.
    fn change(&self, metric: &str) -> Option<f64> {
        let median = |subject| {
            self.run
                .undisturbed_median(self.scenario, self.start, subject, metric)
        };
        let (before, after) = (median(0)?, median(1)?);
        (before > 0.0).then(|| (after - before) / before * 100.0)
    }
}

// What main's CPU time does not show of its work: its change in percent beside
// that of its cycles, where they went apart and one of them is no noise.
fn clock_line(time: f64, cycles: f64) -> Option<&'static str> {
    if time.abs().max(cycles.abs()) < 3.0 {
        None
    } else if time >= 0.0 && cycles <= 0.0 {
        Some("less work on a slower clock")
    } else if time <= 0.0 && cycles >= 0.0 {
        Some("more work on a faster clock")
    } else {
        None
    }
}

// A table cell: its text, and the release's value under main's.
#[derive(Clone, Debug, PartialEq)]
struct TableCell {
    text: String,
    under: Option<String>,
    color: Color,
}

impl TableCell {
    fn new(text: String, color: Color) -> Self {
        Self {
            text,
            under: None,
            color,
        }
    }
}

fn render_table_row(palette: Palette, cells: Vec<TableCell>, header: bool) {
    Row(
        Modifier::empty().fill_max_width(),
        RowSpec::new().horizontal_arrangement(LinearArrangement::SpacedBy(8.0)),
        move || {
            for (index, cell) in cells.iter().enumerate() {
                let cell = cell.clone();
                Column(
                    Modifier::empty().weight(if index == 0 { 1.4 } else { 1.0 }),
                    ColumnSpec::default(),
                    move || {
                        Text(
                            cell.text.clone(),
                            Modifier::empty(),
                            text_style(
                                13.0,
                                cell.color,
                                (header || index == 0).then_some(FontWeight::BOLD),
                            ),
                        );
                        if let Some(under) = cell.under.clone() {
                            Text(
                                under,
                                Modifier::empty(),
                                text_style(11.0, palette.muted, None),
                            );
                        }
                    },
                );
            }
        },
    );
}

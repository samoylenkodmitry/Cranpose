// The run index the nightly publishes on the perf-data branch, and a run's
// own file with every leg's frames.

use std::collections::BTreeMap;

use serde::Deserialize;

// `FIRST_FRAME_READER_VERSION` of the benchmark's `browser.py` from which an
// Android app's first frame is its first present with content.
const CONTENT_FIRST_FRAME_READER: u32 = 5;

/// `index.json` on the perf-data branch.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct PerfIndex {
    pub runs: Vec<PerfRun>,
}

/// One comparison: two builds on one device, scenario by scenario.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct PerfRun {
    /// The run's own file on the branch, which holds every leg's frames.
    #[serde(default)]
    pub file: String,
    pub kind: String,
    pub started_at: String,
    pub device: String,
    #[serde(default)]
    pub main: Option<String>,
    #[serde(default)]
    pub release: Option<String>,
    pub subjects: Vec<PerfSubject>,
    pub scenarios: BTreeMap<String, PerfScenario>,
    #[serde(default)]
    pub protocol: PerfProtocol,
}

/// How a run measured each launch.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct PerfProtocol {
    /// Seconds each launch was measured for, from its start.
    #[serde(default)]
    pub run_s: Option<f64>,
    // Rounds of first+second starts measured per subject.
    #[serde(default)]
    pub rounds: Option<u32>,
    // Early-stop rule: ends a leg after `stop_seconds_in_a_row` whole seconds
    // below `stop_below_fps` since the first frame.
    #[serde(default)]
    pub stop_below_fps: Option<u32>,
    #[serde(default)]
    pub stop_seconds_in_a_row: Option<u32>,
    // The desktop sampler's limit on CPU use by other processes.
    #[serde(default)]
    pub max_other_cores: Option<f64>,
    /// The starts each round measured of every subject: its first after its
    /// install and its second. An older run did not keep them apart, and the
    /// dashboard leaves it out.
    #[serde(default)]
    pub starts: Vec<String>,
    // The MangoHud that counted every present of a Linux run, as `mangohud
    // --version` names it, the present setting every subject had on each
    // screen, and the display's mode.
    #[serde(default)]
    pub mangohud: Option<String>,
    #[serde(default)]
    pub mangohud_config: BTreeMap<String, String>,
    #[serde(default)]
    pub present: Option<String>,
    #[serde(default)]
    pub display: Option<String>,
    // Refresh rate in Hz of the Linux display's active mode from xrandr.
    #[serde(default)]
    pub display_hz: Option<f64>,
    // Version of the Linux `PERF update` reader that counted this run (2 =
    // atomic writer + validated split-line reader).
    #[serde(default)]
    pub update_reader: Option<u32>,
    // What a leg's first frame reads: `FIRST_FRAME_READER_VERSION` of the
    // benchmark's `browser.py` (5 = on Android, an app's first present with
    // content; 3 = a page's first picture of the app; 2 = on Linux, the first
    // present with more than one color; before them, the app's own first-frame
    // line).
    #[serde(default)]
    pub first_frame_reader: Option<u32>,
    // How the harness sent a page's files: `PAGE_FILES` of the benchmark's
    // `browser.py`. A run without it sent them as they are on the disk.
    #[serde(default)]
    pub page_files: Option<String>,
    // How an Android run puts its presents on the clock of the start command
    // (2 = by the phone's two clocks read at one moment; before it, by its
    // latency polls).
    #[serde(default)]
    pub present_clock: Option<u32>,
    // Whether an Android device wrote back to its flash what it held in
    // memory before each start.
    #[serde(default)]
    pub written_back: bool,
    // Graphics driver logged by MangoHud and Linux DRM fdinfo.
    #[serde(default)]
    pub driver: Option<String>,
    // How many pictures a second a board's panel scans onto its glass: no
    // more of the frames an app draws a second show whole.
    #[serde(default)]
    pub panel_hz: Option<f64>,
}

/// A run's own file: every leg, with the time of each frame it presented.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct PerfRunFrames {
    pub scenarios: Vec<PerfFramesScenario>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct PerfFramesScenario {
    pub scenario: String,
    #[serde(default)]
    extras: String,
    pub legs: Vec<PerfFramesLeg>,
    #[serde(default)]
    failures: Vec<PerfFramesFailure>,
}

// One failed launch recorded in a run file.
#[derive(Clone, Debug, PartialEq, Deserialize)]
struct PerfFramesFailure {
    subject: String,
    #[serde(default)]
    start: String,
    #[serde(default)]
    attempt: Option<u32>,
}

impl PerfFramesScenario {
    fn tier(&self) -> Option<u16> {
        let mut words = self.extras.split(|c: char| c.is_whitespace() || c == ',');
        words.find(|word| *word == "tier")?;
        words.next()?.parse().ok()
    }
}

// A busy process outside the benchmarked app recorded during a disturbed leg.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Disturber {
    pub command: String,
    pub user: String,
    pub cores: f64,
}

/// One launch of one subject.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct PerfFramesLeg {
    pub subject: String,
    // Which round of the run the launch belonged to, counted from zero.
    #[serde(default)]
    pub round: Option<u32>,
    /// Which start of its round the launch was: `first`, after the subject's
    /// data was cleared as its install leaves it, or `second`.
    #[serde(default)]
    pub start: String,
    // Which launch attempt within that round this leg was, counted from one.
    #[serde(default)]
    pub attempt: Option<u32>,
    /// When each frame was presented, in milliseconds since the launch.
    // On Linux, when the app moved on to each frame; `present_ms` holds when
    // MangoHud counted each present.
    #[serde(default)]
    pub frame_ms: Vec<f64>,
    #[serde(default)]
    pub present_ms: Vec<f64>,
    /// Another process spent more than the run allows in this leg, or the
    /// leg's page was hidden: it is shown, and left out of the medians.
    #[serde(default)]
    pub disturbed: bool,
    // Top busy processes recorded when this leg was disturbed.
    #[serde(default)]
    pub disturbers: Vec<Disturber>,
    /// The run at each of the sampler's intervals; none in a run before the
    /// sampler.
    #[serde(default)]
    pub samples: LegSamples,
}

/// A launch sampled at each interval of its run, each sample standing for
/// the interval since the one before; the first since the launch.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct LegSamples {
    /// When each sample was taken, in milliseconds since the launch.
    #[serde(default)]
    pub t_ms: Vec<f64>,
    /// Each metric's value at each sample, by its key; none where it was not
    /// read.
    #[serde(flatten)]
    pub values: BTreeMap<String, Vec<Option<f64>>>,
}

impl LegSamples {
    /// The metric under `key` every `step_ms` up to `run_ms`: at each moment
    /// the sample whose interval holds it; not a number past the last
    /// sample, or where the sample has no value.
    pub fn every(&self, key: &str, run_ms: f64, step_ms: f64) -> Vec<f64> {
        let Some(values) = self.values.get(key) else {
            return Vec::new();
        };
        let mut sample = 0;
        (0..=(run_ms / step_ms) as usize)
            .map(|step| {
                let now = step as f64 * step_ms;
                while sample < self.t_ms.len() && self.t_ms[sample] < now {
                    sample += 1;
                }
                values.get(sample).copied().flatten().unwrap_or(f64::NAN)
            })
            .collect()
    }
}

impl PerfRunFrames {
    pub(super) fn tier(&self, scenario: &str) -> Option<u16> {
        self.scenarios
            .iter()
            .find(|case| case.scenario == scenario)?
            .tier()
    }

    pub(super) fn is_disturbed(&self, scenario: &str, start: &str, subject: &str) -> bool {
        let Some(entry) = self.scenarios.iter().find(|case| case.scenario == scenario) else {
            return false;
        };
        let mut legs = entry
            .legs
            .iter()
            .filter(|leg| leg.subject == subject && leg.start == start)
            .peekable();
        legs.peek().is_some() && legs.all(|leg| leg.disturbed)
    }

    pub(super) fn attempts(&self, scenario: &str, start: &str, subject: &str) -> Option<u32> {
        let entry = self
            .scenarios
            .iter()
            .find(|case| case.scenario == scenario)?;
        let mut has_clean = false;
        let mut max_attempt = 0u32;
        for leg in entry
            .legs
            .iter()
            .filter(|leg| leg.subject == subject && leg.start == start)
        {
            if !leg.disturbed {
                has_clean = true;
            }
            if let Some(attempt) = leg.attempt {
                max_attempt = max_attempt.max(attempt);
            }
        }
        if !has_clean {
            return None;
        }
        for failure in entry
            .failures
            .iter()
            .filter(|failure| failure.subject == subject && failure.start == start)
        {
            if let Some(attempt) = failure.attempt {
                max_attempt = max_attempt.max(attempt);
            }
        }
        (max_attempt > 1).then_some(max_attempt)
    }

    pub(super) fn disturbers(&self, scenario: &str, start: &str, subject: &str) -> Vec<Disturber> {
        let Some(entry) = self.scenarios.iter().find(|case| case.scenario == scenario) else {
            return Vec::new();
        };
        let legs: Vec<&PerfFramesLeg> = entry
            .legs
            .iter()
            .filter(|leg| leg.subject == subject && leg.start == start)
            .collect();
        if legs.is_empty() || !legs.iter().all(|leg| leg.disturbed) {
            return Vec::new();
        }
        let mut ranked: Vec<Disturber> = Vec::new();
        for leg in legs {
            for proc in &leg.disturbers {
                if let Some(existing) = ranked
                    .iter_mut()
                    .find(|item| item.command == proc.command && item.user == proc.user)
                {
                    existing.cores = existing.cores.max(proc.cores);
                } else {
                    ranked.push(proc.clone());
                }
            }
        }
        ranked.sort_by(|a, b| {
            b.cores
                .total_cmp(&a.cores)
                .then_with(|| a.command.cmp(&b.command))
                .then_with(|| a.user.cmp(&b.user))
        });
        ranked.truncate(3);
        ranked
    }

    pub fn parse(json: &str) -> Result<Self, String> {
        serde_json::from_str(json)
            .map_err(|error| format!("The run's frames did not parse: {error}"))
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct PerfSubject {
    pub name: String,
    /// The framework and the version measured, as `egui 0.36.2`.
    pub label: String,
    /// The file the app draws the gauntlet in, from the repository's root.
    #[serde(default)]
    pub source: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct PerfScenario {
    pub legs: usize,
    /// Packaged app size in bytes for each subject that builds this screen.
    #[serde(default)]
    pub app_bytes: BTreeMap<String, u64>,
    // Subjects whose benchmark app lacked this layout at the measured revision.
    #[serde(default)]
    pub unimplemented: Vec<String>,
    // How far each subject's picture of the screen is from the expected one;
    // none in a run that compared no pictures.
    #[serde(default)]
    pub pictures: Option<PerfPictures>,
    /// The results of each start, by its name in [`STARTS`].
    #[serde(default)]
    pub starts: BTreeMap<String, PerfStart>,
}

// Every subject's window on one frozen frame, held tile by tile to the
// reference's.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct PerfPictures {
    pub reference: String,
    pub frame: u32,
    // The percent of changed tiles past which a picture differs.
    pub limit_pct: f64,
    #[serde(default)]
    pub changed_pct: BTreeMap<String, f64>,
    // Why a subject has no comparison.
    #[serde(default)]
    pub missing: BTreeMap<String, String>,
    // Where the branch keeps the windows' pictures, `reference.webp` and one a
    // compared subject; none in a run that published none, or once a later run
    // took its place.
    #[serde(default)]
    pub folder: Option<String>,
}

impl PerfPictures {
    // What the subject's row says of its picture; nothing where it matches.
    fn mark(&self, subject: &str) -> Option<String> {
        if self.missing.contains_key(subject) {
            return Some("picture not compared".to_string());
        }
        let changed = *self.changed_pct.get(subject)?;
        (changed > self.limit_pct).then(|| format!("picture differs {changed:.0}%"))
    }
}

impl PerfScenario {
    pub(super) fn includes(&self, name: &str) -> bool {
        if self.unimplemented.iter().any(|subject| subject == name) {
            return false;
        }
        self.app_bytes.is_empty()
            || self.app_bytes.contains_key(name)
            || self.starts.values().any(|start| {
                start.summary.contains_key(name)
                    || start.failures.contains_key(name)
                    || start.disturbed.iter().any(|subject| subject == name)
            })
    }
}

/// One start's results in a scenario.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct PerfStart {
    /// Each subject's medians over its legs of the start.
    pub summary: BTreeMap<String, BTreeMap<String, f64>>,
    /// Between two builds, each deciding metric's verdict on the second.
    #[serde(default)]
    pub verdicts: BTreeMap<String, String>,
    /// Why a subject has no legs of the start: its first failure there.
    #[serde(default)]
    pub failures: BTreeMap<String, String>,
    // Subjects whose legs of the start all stayed disturbed.
    #[serde(default)]
    pub disturbed: Vec<String>,
    // Whether an accessibility service was bound in each subject's legs, in a
    // start whose legs did not all have the same state.
    #[serde(default)]
    pub accessibility: BTreeMap<String, AccessibilityLegs>,
    // How many milliseconds apart a subject's watched starts put its first
    // content, where they did not agree on its place.
    #[serde(default)]
    pub first_frame_spread_ms: BTreeMap<String, f64>,
    // Attempt counts for subjects that recovered on a retry after a disturbed leg.
    #[serde(default)]
    pub attempts: BTreeMap<String, u32>,
    // Top busy processes recorded for subjects whose legs of the start all stayed disturbed.
    #[serde(default)]
    pub disturbers: BTreeMap<String, Vec<Disturber>>,
    /// The metrics a second run judged worse again.
    #[serde(default)]
    pub confirmed: Vec<String>,
    // Subjects MangoHud logged no present of, with what it did in their
    // processes, subjects that drew on the CPU, and each subject's present mode.
    #[serde(default)]
    pub no_presents: BTreeMap<String, String>,
    #[serde(default)]
    pub cpu_drawn: BTreeMap<String, String>,
    #[serde(default)]
    pub present_mode: BTreeMap<String, String>,
}

// In which of a subject's legs an accessibility service was bound.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AccessibilityLegs {
    Bound,
    Unbound,
    Both,
}

/// The starts a run measures of every subject in each round, each with its
/// title: its first start after its install, its data cleared as the install
/// leaves it, and its second start.
pub const STARTS: [(&str, &str); 2] = [("first", "First start"), ("second", "Second start")];

// Aggregate presence of `shown_fps` and `gpu_ms_per_frame` across every
// undisturbed measured subject in a run.
#[derive(Clone, Copy, Default)]
pub(super) struct MeasuredSummary {
    pub has_shown_fps: bool,
    pub missing_shown_fps: bool,
    pub has_gpu_drawn: bool,
    pub has_gpu_ms: bool,
    pub missing_gpu_ms: bool,
}

impl PerfRun {
    // Whether an installed app's first frame is its first present with
    // content. An older run on a phone counted an empty present too.
    pub(super) fn counts_from_content(&self) -> bool {
        self.protocol.first_frame_reader.unwrap_or(1) >= CONTENT_FIRST_FRAME_READER
    }

    // The labels of the subjects whose first content came at another place in
    // each watched start, each with the most milliseconds between two of them.
    pub(super) fn unsteady_first_frames(&self) -> Vec<(&str, f64)> {
        let mut most: BTreeMap<&str, f64> = BTreeMap::new();
        for scenario in self.scenarios.values() {
            for (name, spread) in scenario
                .starts
                .values()
                .flat_map(|start| &start.first_frame_spread_ms)
            {
                let known = most.entry(self.label_of(name)).or_default();
                *known = known.max(*spread);
            }
        }
        most.into_iter().collect()
    }

    /// The day the run started, as its start time writes it.
    pub(super) fn date(&self) -> &str {
        self.started_at.get(..10).unwrap_or(&self.started_at)
    }

    pub(super) fn duration_ms(&self) -> f64 {
        self.protocol.run_s.unwrap_or(10.0) * 1000.0
    }

    pub(super) fn refresh_hz(&self) -> Option<f64> {
        self.protocol.panel_hz.or(self.protocol.display_hz)
    }

    pub(super) fn uses_shown_fps(&self) -> bool {
        self.refresh_hz().is_some()
            || self.protocol.update_reader.unwrap_or(1) >= 2
            || self.has_metric("shown_fps")
    }

    pub(super) fn has_metric(&self, metric: &str) -> bool {
        for scenario in self.scenarios.values() {
            for start in scenario.starts.values() {
                for (subject, metrics) in &start.summary {
                    if !start.disturbed.iter().any(|name| name == subject)
                        && (metrics.contains_key("fps") || metrics.contains_key("mangohud_fps"))
                        && metrics.contains_key(metric)
                    {
                        return true;
                    }
                }
            }
        }
        false
    }

    pub(super) fn measured_summary(&self) -> MeasuredSummary {
        let mut summary = MeasuredSummary::default();
        for scenario in self.scenarios.values() {
            for start in scenario.starts.values() {
                for (subject, metrics) in &start.summary {
                    if start.disturbed.iter().any(|name| name == subject)
                        || !(metrics.contains_key("fps") || metrics.contains_key("mangohud_fps"))
                    {
                        continue;
                    }
                    if metrics.contains_key("shown_fps") {
                        summary.has_shown_fps = true;
                    } else {
                        summary.missing_shown_fps = true;
                    }
                    if !start.cpu_drawn.contains_key(subject.as_str()) {
                        summary.has_gpu_drawn = true;
                        if metrics.contains_key("gpu_ms_per_frame") {
                            summary.has_gpu_ms = true;
                        } else {
                            summary.missing_gpu_ms = true;
                        }
                    }
                }
            }
        }
        summary
    }

    pub(super) fn omission(&self, scenario: &str, subject: &PerfSubject) -> String {
        let measured = &self.scenarios[scenario];
        // The desktop sampler first recorded only the app sizes of supported layouts.
        let desktop = self.kind == "frameworks"
            && self.protocol.max_other_cores.is_some()
            && self.protocol.mangohud.is_none();
        if measured.unimplemented.contains(&subject.name)
            || (desktop && !measured.app_bytes.is_empty())
        {
            let layout = match scenario {
                "gauntlet" => "Gauntlet",
                "patchwork" => "Patchwork",
                "wall" => "Still Wall",
                name => name,
            };
            format!(
                "The {} benchmark app did not implement {layout} in this run",
                subject.label
            )
        } else {
            format!("This run recorded no measurement for {}", subject.label)
        }
    }

    pub(super) fn compared_pictures(&self, scenario: &str) -> Option<&PerfPictures> {
        self.scenarios.get(scenario)?.pictures.as_ref()
    }

    pub(super) fn picture_mark(&self, scenario: &str, subject: &str) -> Option<String> {
        self.compared_pictures(scenario)?.mark(subject)
    }

    // The subject's label, or its name where the run lists no such subject.
    pub(super) fn label_of<'a>(&'a self, name: &'a str) -> &'a str {
        self.subjects
            .iter()
            .find(|subject| subject.name == name)
            .map_or(name, |subject| &subject.label)
    }

    // The comparison of pictures the run made, the same on each screen.
    pub(super) fn pictures(&self) -> Option<&PerfPictures> {
        self.scenarios
            .values()
            .find_map(|case| case.pictures.as_ref())
    }

    pub(super) fn start(&self, scenario: &str, start: &str) -> Option<&PerfStart> {
        self.scenarios.get(scenario)?.starts.get(start)
    }

    pub(super) fn is_disturbed(&self, scenario: &str, start: &str, subject: &str) -> bool {
        self.start(scenario, start)
            .is_some_and(|entry| entry.disturbed.iter().any(|name| name == subject))
    }

    pub(super) fn attempts(&self, scenario: &str, start: &str, subject: &str) -> Option<u32> {
        self.start(scenario, start)?
            .attempts
            .get(subject)
            .copied()
            .filter(|&count| count > 1)
    }

    pub(super) fn disturbers(&self, scenario: &str, start: &str, subject: &str) -> &[Disturber] {
        self.start(scenario, start)
            .and_then(|entry| entry.disturbers.get(subject))
            .map_or(&[], Vec::as_slice)
    }

    pub(super) fn undisturbed_median(
        &self,
        scenario: &str,
        start: &str,
        subject: usize,
        metric: &str,
    ) -> Option<f64> {
        if metric != "app_mib"
            && self
                .subjects
                .get(subject)
                .is_some_and(|entry| self.is_disturbed(scenario, start, &entry.name))
        {
            return None;
        }
        self.median(scenario, start, subject, metric)
    }

    pub(super) fn median(
        &self,
        scenario: &str,
        start: &str,
        subject: usize,
        metric: &str,
    ) -> Option<f64> {
        let name = &self.subjects.get(subject)?.name;
        if metric == "app_mib" {
            return self
                .scenarios
                .get(scenario)?
                .app_bytes
                .get(name)
                .map(|bytes| *bytes as f64 / 1_048_576.0);
        }
        self.start(scenario, start)?
            .summary
            .get(name)?
            .get(metric)
            .copied()
    }

    // Where a leg of the subject presented more pictures than the frames it
    // moved on to, by MangoHud's count against the app's own, or moved on to
    // frames it never presented: what the subject's rates must say.
    pub(super) fn count_mismatch(
        &self,
        scenario: &str,
        start: &str,
        subject: usize,
    ) -> Option<&'static str> {
        let marked = |key| {
            self.median(scenario, start, subject, key)
                .is_some_and(|legs| legs > 0.0)
        };
        if marked("presents_exceed_updates_legs") {
            Some("presents exceed updates")
        } else if marked("updates_exceed_presents_legs") {
            Some("updates exceed presents")
        } else {
            None
        }
    }

    // What a subject's rates must say beside them: what MangoHud did in its
    // processes when it logged no present of its launches, and that it drew
    // on the CPU.
    pub(super) fn notes(&self, scenario: &str, start: &str, subject: usize) -> Vec<&str> {
        let (Some(subject), Some(start)) =
            (self.subjects.get(subject), self.start(scenario, start))
        else {
            return Vec::new();
        };
        [&start.no_presents, &start.cpu_drawn]
            .into_iter()
            .filter_map(|notes| notes.get(&subject.name).map(String::as_str))
            .collect()
    }

    // The graphics present mode observed for `subject` in this start (e.g.
    // `Vulkan FIFO`, `vsync`, `no vsync`, or `unverified`).
    pub(super) fn present_mode(&self, scenario: &str, start: &str, subject: usize) -> Option<&str> {
        let subject = self.subjects.get(subject)?;
        self.start(scenario, start)?
            .present_mode
            .get(&subject.name)
            .map(String::as_str)
    }

    pub(super) fn has_no_presents(&self, scenario: &str, start: &str, subject: usize) -> bool {
        let Some(subject) = self.subjects.get(subject) else {
            return false;
        };
        self.start(scenario, start)
            .is_some_and(|entry| entry.no_presents.contains_key(&subject.name))
    }

    pub(super) fn is_cpu_drawn(&self, scenario: &str, start: &str, subject: usize) -> bool {
        let Some(subject) = self.subjects.get(subject) else {
            return false;
        };
        self.start(scenario, start)
            .is_some_and(|entry| entry.cpu_drawn.contains_key(&subject.name))
    }

    // The folder on the perf-data branch that holds MangoHud's raw log of
    // each leg of the run, beside the run's own file.
    pub(super) fn mangohud_logs(&self) -> Option<String> {
        self.protocol.mangohud.as_ref()?;
        let stem = self.file.strip_prefix("runs/")?.strip_suffix(".json")?;
        Some(format!("mangohud/{stem}"))
    }

    /// Whether the run kept each subject's first and second starts apart, as
    /// every chart shows them.
    pub(super) fn keeps_starts(&self) -> bool {
        STARTS
            .iter()
            .all(|(start, _)| self.protocol.starts.iter().any(|kept| kept == start))
    }

    // Older framework comparisons can be identified by the Compose subject.
    pub(super) fn compares_frameworks(&self) -> bool {
        matches!(self.kind.as_str(), "browser" | "frameworks" | "esp32")
            || self
                .subjects
                .iter()
                .any(|subject| subject.name == "compose")
    }

    // Where the run measured: the machine, and whether in the browser. A
    // browser run's device also names the browser's version, as `Apple M3
    // Pro · Chrome 156` does, and a new version takes the card of the old.
    fn place(&self) -> (&str, bool) {
        let machine = self.device.split(" · ").next().unwrap_or(&self.device);
        (machine, self.kind == "browser")
    }

    // Whether the run measured any launch: a run whose every launch failed
    // has nothing to show.
    fn measured(&self) -> bool {
        self.scenarios.values().any(|scenario| scenario.legs > 0)
    }
}

impl PerfIndex {
    /// Parses `index.json`.
    pub fn parse(json: &str) -> Result<Self, String> {
        serde_json::from_str(json).map_err(|error| format!("The run index did not parse: {error}"))
    }

    pub(super) fn nightly(&self) -> Vec<&PerfRun> {
        self.runs
            .iter()
            .filter(|run| run.kind == "nightly" && run.keeps_starts())
            .collect()
    }

    /// The latest framework comparison in each place that measured a launch.
    pub(super) fn latest_framework_runs(&self) -> Vec<&PerfRun> {
        let mut places = Vec::new();
        self.runs
            .iter()
            .rev()
            .filter(|run| {
                let first = run.compares_frameworks()
                    && run.keeps_starts()
                    && run.measured()
                    && !places.contains(&run.place());
                if first {
                    places.push(run.place());
                }
                first
            })
            .collect()
    }
}

pub(super) fn format_disturbers(disturbers: &[Disturber]) -> String {
    let mut out = String::new();
    for (index, proc) in disturbers.iter().enumerate() {
        if index > 0 {
            out.push_str(", ");
        }
        let cores = format!("{:.2}", proc.cores);
        let cores = cores.trim_end_matches('0').trim_end_matches('.');
        out.push_str(&proc.command);
        out.push_str(" (");
        out.push_str(&proc.user);
        out.push_str(", ");
        out.push_str(cores);
        out.push_str(" cores)");
    }
    out
}

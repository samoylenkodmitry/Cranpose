use std::{collections::BTreeSet, fs, path::Path};

use yaml_rust2::{Yaml, YamlLoader};

const WORKFLOWS: &str = ".github/workflows";
const PUBLISH_TAG: &str =
    "${{ github.event_name == 'workflow_dispatch' && inputs.tag || github.ref_name }}";
const DEFAULT_BRANCH: &str = "${{ github.event.repository.default_branch }}";
const RESOLVED_TAG: &str = "${{ github.event_name == 'workflow_dispatch' && inputs.tag || github.event.workflow_run.head_branch }}";
const FINALIZED_TAG: &str = "${{ needs.create-release.outputs.tag }}";
const NIGHTLY_GATE: &str = "needs.decide.outputs.run == 'true'";
const NIGHTLY_DECIDE: &str = "nightly-decide.yml";
// The workflows a samarch-1 crontab dispatches beside their GitHub schedule.
const NIGHT_BOARDS: [&str; 2] = ["nightly.yml", "perf-nightly.yml"];
// scripts/ci/pr_budget_test.sh reads these exact conditions as "no normal pull
// request waits for this job".
const NOT_ON_PULL_REQUESTS: &str = "github.event_name != 'pull_request'";
const OPT_IN_PULL_REQUEST: &str = "github.event_name != 'pull_request' || (github.event.pull_request.head.repo.full_name == github.repository && contains(github.event.pull_request.labels.*.name, 'ci-full'))";
// GitHub's Linux machine, or the runner that the owner's repository variable
// names while GitHub has a bad day.
const CHECKS_RUNNER: &str = "${{ fromJSON(vars.CRANPOSE_CHECKS_RUNNER || '[\"ubuntu-26.04\"]') }}";
const RELEASE_ASSETS: [&str; 4] = [
    "cranpose-demo-linux-x86_64.tar.gz",
    "cranpose-demo-macos-aarch64.tar.gz",
    "cranpose-demo-windows-x86_64.zip",
    "apps/android-demo/android/app/build/outputs/apk/release/app-release.apk",
];
const PULL_REQUEST_RECIPES: [&str; 11] = [
    "fmt-check",
    "typos",
    "versions",
    "test",
    "clippy-linux",
    "doc",
    "clippy-wasm",
    "web",
    "clippy-ios",
    "clippy-android",
    "clippy-windows",
];
const HEAVY_AND_NIGHTLY_RECIPES: [&str; 11] = [
    "test",
    "test-forks",
    "clippy",
    "watchos",
    "robot-linux-fast",
    "test-watchos",
    "test-localization",
    "test-features-ui",
    "test-features-platform",
    "budgets",
    "android",
];

type Check = fn(&Workflows, &Path, &mut Vec<String>) -> Result<(), String>;

pub(crate) fn problems(root: &Path) -> Result<Vec<String>, String> {
    let workflows = Workflows::load(&root.join(WORKFLOWS))?;
    let checks: [Check; 13] = [
        overlapping_runs,
        pushes_go_first,
        fsmonitor,
        publish_checkout,
        release_trigger,
        release_jobs,
        release_assets,
        nightly_duplicate_check,
        pinned_actions,
        merge_board,
        robot_suite_split,
        provisioning,
        device_measures_follow_the_upload,
    ];
    let mut problems = Vec::new();
    for check in checks {
        check(&workflows, root, &mut problems)?;
    }
    Ok(problems)
}

struct Workflow {
    file: String,
    yaml: Yaml,
}

impl Workflow {
    fn parse(file: String, text: &str) -> Result<Self, String> {
        let mut documents =
            YamlLoader::load_from_str(text).map_err(|error| format!("{file}: {error}"))?;
        if documents.len() != 1 {
            return Err(format!("{file} holds {} YAML documents", documents.len()));
        }
        Ok(Self {
            file,
            yaml: documents.remove(0),
        })
    }

    fn job(&self, name: &str) -> Result<&Yaml, String> {
        let job = &self.yaml["jobs"][name];
        if job.is_badvalue() {
            return Err(format!(
                "{} has no job `{name}`; the checks on it would read nothing",
                self.file
            ));
        }
        Ok(job)
    }

    fn jobs(&self) -> impl Iterator<Item = (&str, &Yaml)> {
        self.yaml["jobs"]
            .as_hash()
            .into_iter()
            .flatten()
            .filter_map(|(name, job)| Some((name.as_str()?, job)))
    }

    fn steps(&self) -> impl Iterator<Item = &Yaml> {
        self.jobs().flat_map(|(_, job)| steps(job))
    }

    fn triggers(&self) -> Vec<&str> {
        match &self.yaml["on"] {
            Yaml::String(trigger) => vec![trigger.as_str()],
            Yaml::Array(triggers) => triggers.iter().filter_map(Yaml::as_str).collect(),
            Yaml::Hash(triggers) => triggers.keys().filter_map(Yaml::as_str).collect(),
            _ => Vec::new(),
        }
    }

    fn runs_recipe(&self, recipe: &[&str]) -> bool {
        self.jobs().any(|(_, job)| runs_recipe(job, recipe))
    }
}

struct Workflows(Vec<Workflow>);

impl Workflows {
    fn load(directory: &Path) -> Result<Self, String> {
        let entries = fs::read_dir(directory)
            .map_err(|error| format!("cannot read {}: {error}", directory.display()))?;
        let mut workflows = Vec::new();
        for entry in entries {
            let path = entry.map_err(|error| error.to_string())?.path();
            let Some(file) = path.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            if !file.ends_with(".yml") {
                continue;
            }
            let text = fs::read_to_string(&path)
                .map_err(|error| format!("cannot read {}: {error}", path.display()))?;
            workflows.push(Workflow::parse(file.to_owned(), &text)?);
        }
        workflows.sort_by(|left, right| left.file.cmp(&right.file));
        Ok(Self(workflows))
    }

    fn named(&self, file: &str) -> Result<&Workflow, String> {
        self.0
            .iter()
            .find(|workflow| workflow.file == file)
            .ok_or_else(|| format!("{WORKFLOWS}/{file} is missing"))
    }
}

fn steps(job: &Yaml) -> impl Iterator<Item = &Yaml> {
    job["steps"].as_vec().into_iter().flatten()
}

fn checkout_refs(job: &Yaml) -> impl Iterator<Item = &str> {
    steps(job)
        .filter(|step| {
            step["uses"]
                .as_str()
                .is_some_and(|uses| uses.starts_with("actions/checkout@"))
        })
        .filter_map(|step| step["with"]["ref"].as_str())
}

fn runs(job: &Yaml) -> impl Iterator<Item = &str> {
    steps(job).filter_map(|step| step["run"].as_str())
}

// A job runs `recipe` when one of its shell lines is `just` followed by the
// recipe's words, with any further arguments after them.
fn runs_recipe(job: &Yaml, recipe: &[&str]) -> bool {
    runs(job).flat_map(str::lines).any(|line| {
        let mut words = line.split_whitespace();
        words.next() == Some("just") && recipe.iter().all(|word| words.next() == Some(word))
    })
}

fn needs(job: &Yaml) -> Vec<&str> {
    match &job["needs"] {
        Yaml::String(need) => vec![need.as_str()],
        Yaml::Array(needs) => needs.iter().filter_map(Yaml::as_str).collect(),
        _ => Vec::new(),
    }
}

fn mentions(yaml: &Yaml, needle: &str) -> bool {
    match yaml {
        Yaml::String(text) => text.contains(needle),
        Yaml::Array(items) => items.iter().any(|item| mentions(item, needle)),
        Yaml::Hash(entries) => entries
            .iter()
            .any(|(key, value)| mentions(key, needle) || mentions(value, needle)),
        _ => false,
    }
}

fn strings(yaml: &Yaml) -> Vec<&str> {
    match yaml {
        Yaml::String(text) => vec![text.as_str()],
        Yaml::Array(items) => items.iter().filter_map(Yaml::as_str).collect(),
        _ => Vec::new(),
    }
}

// The labels a job's runner is chosen by: its `runs-on`, or for
// `${{ matrix.NAME }}` the labels of every matrix entry's NAME.
fn runner_labels(job: &Yaml) -> Vec<&str> {
    let runs_on = &job["runs-on"];
    let Some(name) = runs_on
        .as_str()
        .and_then(|text| text.strip_prefix("${{ matrix."))
        .and_then(|text| text.strip_suffix(" }}"))
    else {
        return strings(runs_on);
    };
    let matrix = &job["strategy"]["matrix"];
    let listed = matrix[name].as_vec().into_iter().flatten();
    let included = matrix["include"]
        .as_vec()
        .into_iter()
        .flatten()
        .map(|entry| &entry[name]);
    listed.chain(included).flat_map(strings).collect()
}

// Whether a job runs on one of the owner's machines: a runner label that
// names no GitHub-hosted image (`self-hosted`, or a device's own label).
fn runs_self_hosted(job: &Yaml) -> bool {
    runner_labels(job).iter().any(|label| {
        !["ubuntu-", "macos-", "windows-"]
            .iter()
            .any(|image| label.starts_with(image))
    })
}

// A newer push replaces the older run of a pull request at once, and the older
// run of main only once it failed or while it is young; nightly runs
// uncancelled.
fn overlapping_runs(
    workflows: &Workflows,
    _root: &Path,
    problems: &mut Vec<String>,
) -> Result<(), String> {
    // A merge that replaced main's running checks left main without a verdict
    // for a day of quick merges: a run on main finishes, the newest merge waits.
    // Without the second half, a merge seconds after another waited out the
    // whole run of a commit nobody needed.
    // A pull request that conflicts with main sends no event when it closes,
    // so the push also sweeps the runs of closed ones.
    let superseded = workflows.named("cancel-superseded.yml")?;
    for script in [
        "scripts/ci/cancel_young_main_runs.sh",
        "scripts/ci/cancel_pr_runs.sh --repo \"$GITHUB_REPOSITORY\" --closed",
        "scripts/ci/start_heavy_if_due.sh",
    ] {
        let runs_it = superseded
            .jobs()
            .any(|(_, job)| runs(job).any(|run| run.contains(script)));
        if !runs_it || !superseded.triggers().contains(&"push") {
            problems.push(format!(
                "cancel-superseded.yml: a push to main must run {script}"
            ));
        }
    }
    const KEEPS_MAIN: &str = "${{ github.ref != 'refs/heads/main' }}";
    for (file, cancels) in [
        ("rust.yml", Yaml::String(KEEPS_MAIN.to_owned())),
        ("heavy-selfhosted.yml", Yaml::String(KEEPS_MAIN.to_owned())),
        ("build-one.yml", Yaml::Boolean(true)),
    ] {
        let concurrency = &workflows.named(file)?.yaml["concurrency"];
        if !concurrency["group"]
            .as_str()
            .is_some_and(|group| group.contains("github.ref"))
        {
            problems.push(format!(
                "{file}: the concurrency group must be per ref, so a newer push supersedes the older run"
            ));
        }
        if concurrency["cancel-in-progress"] != cancels {
            problems.push(format!(
                "{file}: cancel-in-progress must be {cancels:?}: a pull request's older run yields \
                 to the newer push, and a run on main finishes"
            ));
        }
    }
    for file in [
        "nightly.yml",
        "publish.yml",
        "release.yml",
        "deploy-pages.yml",
        "cancel-superseded.yml",
    ] {
        let concurrency = &workflows.named(file)?.yaml["concurrency"];
        if concurrency["group"].as_str().is_none_or(str::is_empty) {
            problems.push(format!(
                "{file} must name its concurrency group, so two of its runs cannot overlap"
            ));
        }
        if concurrency["cancel-in-progress"] != Yaml::Boolean(false) {
            problems.push(format!(
                "{file} publishes or deploys; cancelling a run halfway leaves the result half written"
            ));
        }
    }
    Ok(())
}

// The nightly's two dozen jobs once held the runners and the host lock that a
// push waits for. They ask for the runners that the hour leaves to them, and the
// boards of a push pass a measurement that waits for the lock until it is overdue.
fn pushes_go_first(
    workflows: &Workflows,
    _root: &Path,
    problems: &mut Vec<String>,
) -> Result<(), String> {
    const NIGHT: &str = "cranpose-night";
    // The Macs whose Xcode can test in a simulator, which not each of them can.
    const SIMULATOR: &str = "ios-simulator";
    const FIRST: &str = "CRANPOSE_HOST_LOCK_FIRST";
    for workflow in &workflows.0 {
        let file = workflow.file.as_str();
        for (name, job) in workflow.jobs() {
            let labels = runner_labels(job);
            for (system, output) in [("Linux", "linux"), ("macOS", "mac")] {
                let by_hour = match file {
                    "nightly.yml" => Some(format!("${{{{ needs.decide.outputs.{output} }}}}")),
                    "runtime-matrix.yml" => {
                        Some(format!("${{{{ inputs.{output} || '{NIGHT}' }}}}"))
                    }
                    _ => None,
                };
                let asks = match by_hour {
                    Some(label) => labels.contains(&label.as_str()) || labels.contains(&SIMULATOR),
                    None => !labels.contains(&NIGHT),
                };
                if labels.contains(&system) && !asks {
                    problems.push(format!(
                        "{file}: {name} asks for a wrong {system} runner: the nightly's jobs take \
                         those of nightly_labels.sh or `{SIMULATOR}`, and no other job takes `{NIGHT}`"
                    ));
                }
            }
        }
        let first = workflow.yaml["env"][FIRST].as_str() == Some("1");
        if first != ["rust.yml", "heavy-selfhosted.yml"].contains(&file) {
            problems.push(format!(
                "{file}: rust.yml and heavy-selfhosted.yml, and no other board, set {FIRST}: \"1\""
            ));
        }
    }
    Ok(())
}

// The self-hosted Macs' runner user has `core.fsmonitor` on, and
// actions/checkout copies that config: every checkout left a watcher daemon
// behind, and one hung behind a busy daemon for its whole job (nightly
// 38862621908).
fn fsmonitor(
    workflows: &Workflows,
    _root: &Path,
    problems: &mut Vec<String>,
) -> Result<(), String> {
    let mut checked = 0;
    for workflow in &workflows.0 {
        let self_hosted = workflow.jobs().any(|(_, job)| runs_self_hosted(job));
        if !self_hosted || workflow.triggers().contains(&"pull_request_target") {
            continue;
        }
        checked += 1;
        let env = &workflow.yaml["env"];
        let disabled = !env["GIT_CONFIG_COUNT"].is_badvalue()
            && env["GIT_CONFIG_KEY_0"].as_str() == Some("core.fsmonitor")
            && env["GIT_CONFIG_VALUE_0"].as_str() == Some("false");
        if !disabled {
            problems.push(format!(
                "{} runs on a self-hosted machine and must set GIT_CONFIG_COUNT, \
                 GIT_CONFIG_KEY_0: core.fsmonitor and GIT_CONFIG_VALUE_0: \"false\" in its env",
                workflow.file
            ));
        }
    }
    if checked == 0 {
        return Err("found no self-hosted workflow; the fsmonitor check has drifted".to_owned());
    }
    Ok(())
}

// sync_versions lands the version bump on the default branch and moves the tag
// onto it. Checking out the branch afterwards published whatever main was:
// for v0.1.139 a pull request that merged in between (#714).
fn publish_checkout(
    workflows: &Workflows,
    _root: &Path,
    problems: &mut Vec<String>,
) -> Result<(), String> {
    let publish = workflows.named("publish.yml")?;
    let job = publish.job("publish")?;
    let publish_refs: Vec<&str> = checkout_refs(job).collect();
    if publish_refs.is_empty()
        || !publish_refs
            .iter()
            .all(|&reference| reference == PUBLISH_TAG)
    {
        problems.push(format!(
            "publish.yml: the publish job must check out `{PUBLISH_TAG}`; every release races every merge"
        ));
    }
    if publish_refs.contains(&DEFAULT_BRANCH) {
        problems.push("publish.yml: the publish job must not follow the default branch".to_owned());
    }
    // The isolated demo pointer is a commit on the branch, so that job checks
    // the branch out.
    let bump = publish.job("bump_isolated_demo")?;
    let bump_refs: Vec<&str> = checkout_refs(bump).collect();
    if bump_refs.is_empty()
        || !bump_refs
            .iter()
            .all(|&reference| reference == DEFAULT_BRANCH)
    {
        problems.push(
            "publish.yml: bump_isolated_demo commits on the default branch and must check it out"
                .to_owned(),
        );
    }
    Ok(())
}

// A Publish recovered by dispatch carries `main` in workflow_run.head_branch,
// so the board skipped every job and v0.1.139 got no GitHub Release and no
// binaries (#715). Release builds start only after Publish finalized the tag.
fn release_trigger(
    workflows: &Workflows,
    _root: &Path,
    problems: &mut Vec<String>,
) -> Result<(), String> {
    let release = workflows.named("release.yml")?;
    let on = &release.yaml["on"];
    if on["workflow_dispatch"]["inputs"]["tag"].is_badvalue() {
        problems.push(
            "release.yml must take a tag by dispatch, or a recovered publish leaves no release"
                .to_owned(),
        );
    }
    if strings(&on["workflow_run"]["workflows"]) != ["Publish"]
        || strings(&on["workflow_run"]["types"]) != ["completed"]
        || !on["push"].is_badvalue()
    {
        problems.push(
            "release.yml must start only from a completed Publish run, which finalizes the tag"
                .to_owned(),
        );
    }

    let create = release.job("create-release")?;
    let condition = create["if"].as_str().unwrap_or_default();
    if !condition.contains("github.event.workflow_run.conclusion == 'success'")
        || !condition.contains("startsWith(github.event.workflow_run.head_branch, 'v')")
    {
        problems.push(
            "release.yml: create-release must skip a failed Publish and one that did not run from a tag"
                .to_owned(),
        );
    }
    if create["outputs"]["tag"].as_str() != Some(RESOLVED_TAG) {
        problems.push(format!(
            "release.yml: create-release must output the resolved tag `{RESOLVED_TAG}`"
        ));
    }
    if !runs(create).any(|run| run.contains(r"^v[0-9]+\.[0-9]+\.[0-9]+$")) {
        problems.push(
            "release.yml: create-release must check a dispatched tag's shape before it opens a release"
                .to_owned(),
        );
    }
    Ok(())
}

// Every job below create-release reads the one tag it resolved.
fn release_jobs(
    workflows: &Workflows,
    _root: &Path,
    problems: &mut Vec<String>,
) -> Result<(), String> {
    let release = workflows.named("release.yml")?;
    for (name, job) in release.jobs().filter(|(name, _)| *name != "create-release") {
        if !needs(job).contains(&"create-release") {
            problems.push(format!(
                "release.yml: {name} must need create-release to read its tag"
            ));
        }
        if mentions(job, "github.event.workflow_run.head_branch") {
            problems.push(format!(
                "release.yml: {name} must take the tag from create-release, not from the event"
            ));
        }
        let mut checkouts = checkout_refs(job).peekable();
        if checkouts.peek().is_none() || checkouts.any(|reference| reference != FINALIZED_TAG) {
            problems.push(format!(
                "release.yml: {name} must check out the finalized tag `{FINALIZED_TAG}`"
            ));
        }
    }
    for (name, job) in release.jobs() {
        let expected = if name == "create-release" {
            RESOLVED_TAG
        } else {
            FINALIZED_TAG
        };
        for step in steps(job) {
            let tag = &step["with"]["tag_name"];
            if !tag.is_badvalue() && tag.as_str() != Some(expected) {
                problems.push(format!(
                    "release.yml: a release step in {name} must target `{expected}`"
                ));
            }
        }
    }
    if mentions(&release.yaml, "github.ref_name") {
        problems.push(
            "release.yml must not read github.ref_name: on workflow_run it names the default branch"
                .to_owned(),
        );
    }
    Ok(())
}

fn release_assets(
    workflows: &Workflows,
    _root: &Path,
    problems: &mut Vec<String>,
) -> Result<(), String> {
    let release = workflows.named("release.yml")?;
    let mut uploaded = BTreeSet::new();
    for step in release.steps() {
        let Some(files) = step["with"]["files"].as_str() else {
            continue;
        };
        if files.contains('*') {
            problems.push(format!(
                "release.yml uploads `{files}`; a glob can silently match no file"
            ));
        }
        if step["with"]["fail_on_unmatched_files"] != Yaml::Boolean(true) {
            problems.push(format!(
                "release.yml: the upload of `{files}` must set fail_on_unmatched_files: true"
            ));
        }
        uploaded.insert(files);
    }
    for asset in RELEASE_ASSETS {
        if !uploaded.contains(asset) {
            problems.push(format!("release.yml no longer uploads `{asset}`"));
        }
    }
    Ok(())
}

// The night boards have two triggers: GitHub's schedule, which comes hours
// late or never, and a crontab on samarch-1. Every job waits on `decide`, or
// two triggers run a board twice (#716).
fn nightly_duplicate_check(
    workflows: &Workflows,
    _root: &Path,
    problems: &mut Vec<String>,
) -> Result<(), String> {
    let nightly = workflows.named("nightly.yml")?;
    if nightly.yaml["on"]["workflow_dispatch"]["inputs"]["force"].is_badvalue() {
        problems.push(
            "nightly.yml must take a `force` input, so a person can run a night that is covered"
                .to_owned(),
        );
    }
    let shared = workflows.named(NIGHTLY_DECIDE)?;
    let check = shared.job("check")?;
    if check["runs-on"].as_str() != Some("ubuntu-latest") {
        problems.push(format!(
            "{NIGHTLY_DECIDE}: check must run on ubuntu-latest, not on a self-hosted runner"
        ));
    }
    if check["outputs"]["run"].as_str() != Some("${{ steps.check.outputs.run }}")
        || shared.yaml["on"]["workflow_call"]["outputs"]["run"]["value"].as_str()
            != Some("${{ jobs.check.outputs.run }}")
        || !runs(check).any(|run| run.contains("scripts/ci/nightly_should_run.sh"))
    {
        problems.push(format!(
            "{NIGHTLY_DECIDE} must publish the answer of scripts/ci/nightly_should_run.sh"
        ));
    }
    let shared_path = format!("./{WORKFLOWS}/{NIGHTLY_DECIDE}");
    for board in NIGHT_BOARDS {
        let workflow = workflows.named(board)?;
        let decide = workflow.job("decide")?;
        if decide["uses"].as_str() != Some(shared_path.as_str())
            || decide["with"]["workflow"].as_str() != Some(board)
        {
            problems.push(format!(
                "{board}: decide must call {NIGHTLY_DECIDE} with `workflow: {board}`"
            ));
        }
        for (name, job) in workflow.jobs().filter(|(name, _)| *name != "decide") {
            let gated = needs(job).contains(&"decide")
                && job["if"]
                    .as_str()
                    .is_some_and(|condition| condition.contains(NIGHTLY_GATE));
            if !gated {
                problems.push(format!(
                    "{board}: {name} must need decide and run only if `{NIGHTLY_GATE}`"
                ));
            }
        }
    }
    Ok(())
}

fn pinned_actions(
    workflows: &Workflows,
    _root: &Path,
    problems: &mut Vec<String>,
) -> Result<(), String> {
    let mut seen = 0;
    for workflow in &workflows.0 {
        let references = workflow
            .jobs()
            .filter_map(|(_, job)| job["uses"].as_str())
            .chain(workflow.steps().filter_map(|step| step["uses"].as_str()));
        for reference in references {
            seen += 1;
            if reference.starts_with("./") {
                continue;
            }
            let pinned = reference.split_once('@').is_some_and(|(_, git_ref)| {
                git_ref.len() == 40 && git_ref.chars().all(|c| c.is_ascii_hexdigit())
            });
            if !pinned {
                problems.push(format!(
                    "{}: `{reference}` must be pinned to a 40-character commit SHA",
                    workflow.file
                ));
            }
        }
    }
    if seen < 10 {
        return Err(format!(
            "found only {seen} action references; the pinned-action check has drifted"
        ));
    }
    Ok(())
}

// Pull requests run fast Linux and wasm checks only; Mac, mobile, robot and budget
// jobs live on main (or opt-in `ci-full` PR label / workflow_dispatch) and nightly.
fn merge_board(
    workflows: &Workflows,
    _root: &Path,
    problems: &mut Vec<String>,
) -> Result<(), String> {
    let pull_request = workflows.named("rust.yml")?;
    let heavy = workflows.named("heavy-selfhosted.yml")?;
    let nightly = workflows.named("nightly.yml")?;
    check_pr_lane_leaves_macs(pull_request, problems);
    check_heavy_opt_in(heavy, problems);
    check_lane_recipes(pull_request, heavy, nightly, problems);
    Ok(())
}

// The main lane fills the `cranpose-mac` runners for half an hour a merge; the
// wasm jobs of a pull request ask for macm3's `cranpose-wasm` runners instead.
fn check_pr_lane_leaves_macs(pull_request: &Workflow, problems: &mut Vec<String>) {
    for (name, job) in pull_request.jobs() {
        let runs_on = &job["runs-on"];
        let leaves_macs = matches!(runs_on.as_str(), Some("cranpose-wasm" | CHECKS_RUNNER));
        if !leaves_macs && !mentions(runs_on, "Linux") {
            problems.push(format!(
                "rust.yml: {name} must ask for Linux, for `cranpose-wasm` alone or for the checks' \
                 runner: the main lane fills the Mac runners"
            ));
        }
    }
}

fn check_heavy_opt_in(heavy: &Workflow, problems: &mut Vec<String>) {
    for (name, job) in heavy.jobs() {
        let guard = job["if"].as_str().unwrap_or_default();
        if guard != NOT_ON_PULL_REQUESTS && guard != OPT_IN_PULL_REQUEST {
            problems.push(format!(
                "heavy-selfhosted.yml: {name} must not run on a normal pull request"
            ));
        }
    }
}

fn check_lane_recipes(
    pull_request: &Workflow,
    heavy: &Workflow,
    nightly: &Workflow,
    problems: &mut Vec<String>,
) {
    for recipe in PULL_REQUEST_RECIPES {
        if !pull_request.runs_recipe(&[recipe]) {
            problems.push(format!("rust.yml no longer runs `just {recipe}`"));
        }
    }
    if pull_request.runs_recipe(&["budgets"]) {
        problems.push("rust.yml runs `just budgets`; no pull request waits for it".to_owned());
    }
    for recipe in HEAVY_AND_NIGHTLY_RECIPES {
        if !heavy.runs_recipe(&[recipe]) {
            problems.push(format!(
                "heavy-selfhosted.yml no longer runs `just {recipe}`"
            ));
        }
        if !nightly.runs_recipe(&[recipe]) {
            problems.push(format!("nightly.yml no longer runs `just {recipe}`"));
        }
    }
}

// The heavy lane runs the parallel robot class; the nightly runs the
// measuring half alone, one example at a time on an emptied machine.
fn robot_suite_split(
    workflows: &Workflows,
    _root: &Path,
    problems: &mut Vec<String>,
) -> Result<(), String> {
    let heavy = workflows.named("heavy-selfhosted.yml")?;
    let nightly = workflows.named("nightly.yml")?;
    if !nightly.runs_recipe(&["robot-linux", "serial"]) {
        problems.push("nightly.yml no longer runs `just robot-linux serial`".to_owned());
    }
    let whole_suite = |workflow: &Workflow| {
        workflow
            .jobs()
            .flat_map(|(_, job)| runs(job))
            .flat_map(str::lines)
            .any(|line| {
                let words: Vec<&str> = line.split_whitespace().collect();
                words == ["just", "robot-linux"]
                    || words.starts_with(&["just", "robot-linux", "all"])
            })
    };
    if whole_suite(nightly) || whole_suite(heavy) {
        problems.push(
            "the whole robot suite runs again: main runs its parallel class and the nightly its serial class"
                .to_owned(),
        );
    }
    Ok(())
}

// The Mate and the stick measure the APKs that cranpose-apks uploads. A
// comparison, publish or report that fails after the upload must not keep
// them from it, as the job's own result would (review of #2926).
fn device_measures_follow_the_upload(
    workflows: &Workflows,
    _root: &Path,
    problems: &mut Vec<String>,
) -> Result<(), String> {
    const UPLOADER: &str = "cranpose-apks";
    const UPLOADED: &str = "needs.cranpose-apks.outputs.apks == 'success'";
    let perf = workflows.named("perf-nightly.yml")?;
    let uploader = perf.job(UPLOADER)?;
    let upload = steps(uploader).find(|step| step["id"].as_str() == Some("apks"));
    let uploads = upload.is_some_and(|step| {
        step["uses"]
            .as_str()
            .is_some_and(|uses| uses.starts_with("actions/upload-artifact@"))
    });
    if !uploads || uploader["outputs"]["apks"].as_str() != Some("${{ steps.apks.outcome }}") {
        problems.push(format!(
            "perf-nightly.yml: {UPLOADER} must output `apks`, the outcome of its upload step `apks`"
        ));
    }
    let mut measures = 0;
    for (name, job) in perf
        .jobs()
        .filter(|(_, job)| needs(job).contains(&UPLOADER))
    {
        let job_condition = job["if"].as_str().unwrap_or_default();
        let (fetches, gated) = fetches_gated(job, UPLOADER, UPLOADED);
        measures += fetches;
        if !job_condition.contains("!cancelled()")
            || !gated
            || mentions(job, "needs.cranpose-apks.result")
        {
            problems.push(format!(
                "perf-nightly.yml: {name} must run once {UPLOADER} uploaded: `!cancelled()` and \
                 each fetch of its APKs and each step that reads them on `{UPLOADED}`, never \
                 its result"
            ));
        }
    }
    if measures == 0 {
        return Err(format!(
            "perf-nightly.yml: no job fetches the {UPLOADER} artifact; the check has drifted"
        ));
    }
    Ok(())
}

// The steps of `job` that fetch `uploader`'s artifact, and whether each of
// them and each step that reads the folder one writes run only on
// `uploaded`, the job's condition or their own.
fn fetches_gated(job: &Yaml, uploader: &str, uploaded: &str) -> (usize, bool) {
    let job_condition = job["if"].as_str().unwrap_or_default();
    let fetches: Vec<&Yaml> = steps(job)
        .filter(|step| step["with"]["name"].as_str() == Some(uploader))
        .collect();
    // Where the fetches put the artifact, as a step's shell names it.
    let places: Vec<String> = fetches
        .iter()
        .filter_map(|step| step["with"]["path"].as_str())
        .map(shell_path)
        .collect();
    let readers = steps(job).filter(|step| {
        step["run"]
            .as_str()
            .is_some_and(|run| places.iter().any(|place| run.contains(place.as_str())))
    });
    let gated = fetches.iter().copied().chain(readers).all(|step| {
        job_condition.contains(uploaded)
            || step["if"]
                .as_str()
                .is_some_and(|condition| condition.contains(uploaded))
    });
    (fetches.len(), gated)
}

// A workflow path as a step's shell names it: `${{ env.NAME }}` is `$NAME`.
fn shell_path(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    let mut rest = path;
    while let Some((before, after)) = rest.split_once("${{ env.") {
        out.push_str(before);
        let Some((name, tail)) = after.split_once(" }}") else {
            out.push_str("${{ env.");
            out.push_str(after);
            return out;
        };
        out.push('$');
        out.push_str(name);
        rest = tail;
    }
    out.push_str(rest);
    out
}

fn provisioning(
    workflows: &Workflows,
    root: &Path,
    problems: &mut Vec<String>,
) -> Result<(), String> {
    let pull_request = workflows.named("rust.yml")?;
    let heavy = workflows.named("heavy-selfhosted.yml")?;
    let release = workflows.named("release.yml")?;
    if !pull_request
        .jobs()
        .any(|(_, job)| runs(job).any(|run| run == "scripts/ci/provision_toolchain.sh"))
    {
        problems.push("rust.yml must provision the toolchain before its recipes".to_owned());
    }
    // The broad action installs SDK packages no job uses.
    for workflow in [pull_request, release] {
        let broad = workflow.steps().any(|step| {
            step["uses"]
                .as_str()
                .is_some_and(|uses| uses.starts_with("android-actions/setup-android@"))
        });
        if broad {
            problems.push(format!(
                "{} runs android-actions/setup-android; install the required SDK packages alone",
                workflow.file
            ));
        }
    }
    let publish = workflows.named("publish.yml")?;
    ndk_version(root, heavy, [release, publish], problems)
}

fn ndk_version(
    root: &Path,
    heavy: &Workflow,
    by_script: [&Workflow; 2],
    problems: &mut Vec<String>,
) -> Result<(), String> {
    let android_env = root.join("scripts/ci/android_env.sh");
    let text = fs::read_to_string(&android_env)
        .map_err(|error| format!("cannot read {}: {error}", android_env.display()))?;
    let version = text
        .split("/ndk/")
        .nth(1)
        .and_then(|rest| {
            rest.split(|c: char| !(c.is_ascii_digit() || c == '.'))
                .next()
        })
        .filter(|version| !version.is_empty())
        .ok_or_else(|| "scripts/ci/android_env.sh names no NDK version".to_owned())?;
    let heavy_installs = heavy
        .jobs()
        .flat_map(|(_, job)| runs(job))
        .any(|run| run.contains(&format!("sdkmanager \"ndk;{version}\"")));
    let scripts_install = by_script.iter().all(|workflow| {
        workflow
            .jobs()
            .flat_map(|(_, job)| runs(job))
            .any(|run| run.contains(&format!("install_android_ndk.sh {version}")))
    });
    if !heavy_installs || !scripts_install {
        problems.push(format!(
            "scripts/ci/android_env.sh points at NDK {version}; heavy-selfhosted.yml, release.yml \
             and publish.yml must install that version"
        ));
    }
    Ok(())
}

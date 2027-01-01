# Agent Notes for Cranpose

- You are the repository's sole owner: nobody else finishes what you leave. Take every change from its root cause to merged, measured and cleaned up. Run the gates a change touches before you push it. Close open threads, such as an unpushed branch or a stale issue checkbox, without waiting to be asked.
- Handle all platforms, always. A change is not done while any platform Cranpose ships lacks it: Android, iOS, watchOS, macOS, Windows, Linux, the web (WebGPU and WebGL) and CranOS (`target_os = "zkvm"`: one thread, the GPU behind `wgpu::custom`; `just check-cranos`).
- Never write absurd, wasteful code, and remove any you spot in the codebase as soon as you spot it.
- Tests: write only e2e and integration tests through public entry points, plus tests for corner cases that can break behavior. No unit tests of implementation details (private state or storage, internal structure, call order, type sizes, allocation capacities, pointer reuse): they test nothing and duplicate the code. Put integration tests in `tests/`. Test bodies go under `/test*/`, never beside implementation: declare them with `#[cfg(test)] #[path = "tests/<name>.rs"] mod tests;` (`scripts/dev/move_inline_tests.py <file>...` moves an inline module out). Measure performance with benchmarks and profiles.
- Check branch/status at start and completion and after relevant git operations; isolate concurrent work. Never use `git reset`; preserve work with a stash when needed. Preserve unrelated and uncommitted work.
- Merge a reviewed pull request straight into main without waiting for its CI: no combined branch, no rebase and no new run after another PR of the batch lands. Rebase only for a conflict. Then check main's CI once for the batch and fix what it finds.
- When done with a worktree (any repository's), push its work and run `just worktree-done <path>`, from another repository `just -f <Cranpose checkout>/justfile worktree-done <path>`; it removes the worktree and its branch or says what would be lost. It removes a linked worktree only when nothing uncommitted remains, every commit is on a remote and no process uses it. A worktree idle for a day is a leftover: `just gc-apply` and each new worktree (at most hourly) remove it, its uncommitted work and unpushed commits saved to `~/.cache/cranpose/worktree-salvage`, the stash and `refs/salvage/`. The same sweep removes the build output of any checkout of the owner's repositories, a separate clone too, that nobody built in or used for a day. Reclaim disk with `just gc-apply`. Never `rm` a worktree, `target/` or `build/`.
- Keep tool results near 2,000 tokens by default; return relevant excerpts, failures and changed results. Save full logs to files and expand only when needed. Discover only needed tool schemas; reuse unchanged instructions and evidence.
- Batch independent reads/checks. Wait 30–60 seconds for long jobs when supported; report progress between waits. Avoid tight polling, repeated status checks and unchanged log dumps.
- Before a push, run only the checks that exercise the changed code: its tests, the clippy recipes of the touched targets and `just precommit`. Never run a whole suite or a CI job's recipe locally to prove a change; CI runs the rest. Rerun only for changed code, failures or new risks. Documentation-only edits need link/format validation, not product builds.
- Work without subagents unless requested. When requested, use bounded tasks and minimal context; use only small, fast, inexpensive models. After two passes with no measurable progress, revisit the hypothesis or reference and change approach. Do not declare unfinished work complete.

Code rules (lints and gates check the rest; follow their errors):

- KISS, DRY and SOLID; ten or more duplicated lines need a shared abstraction. Fix root causes and audit every consumer of a wrong value. Leave no partial fixes, deprecated paths or compatibility layers in this pre-alpha repo. Review architecture, correctness and maintainability before completion.
- One concept per module, named after its main item; a parent module holds only `mod` and `pub use`. Name the owning module before adding code. Split a file over its budget first, in its own commit.
- Types carry the rules: newtypes for ids and units, an enum for an argument that selects behavior, a field valid in one state inside that enum variant, `Option` for absence and never a sentinel. Give a function a new type before it reaches 8 arguments.
- Never clone, copy or allocate to satisfy the borrow checker; rearchitect, even with a big refactoring. Fix a borrow conflict in this order: a shorter borrow or a named `let`; `mem::take`; split the struct into parts and move the method onto the part; indices into an owning `Vec`.
- Several maps with one key become one map of a struct.
- Items are private, then `pub(crate)`; `pub` is the crate API only, and a public signature holds no `Rc`, `RefCell` or `Box`. A `RefCell` borrow or a lock lasts a few lines and never spans a callback.
- Names: use idiomatic Rust names (composable functions use CamelCase); no `get_` prefix; `as_` is free, `to_` costs, `into_` consumes; no `Manager`, `Helper` or `Util` types; no module name repeated in a type name. A trait exists for generic or `dyn` use, never to group methods; a function with a clear receiver is a method.
- Public API matches Jetpack Compose in names and behavior, so Google's Compose documentation serves developers who move to Cranpose. Modifiers use snake case (`Modifier.focusRestorer()` is `Modifier::focus_restorer()`); composables, types and enum variants keep Compose's names. Where Compose uses a bit mask or a sentinel, an enum of the same name takes its place.
- `let _guard = x` keeps a guard alive; `let _ = x` drops it at once.
- Doc comments go on public API only: document every public API reachable from a published crate root. `scripts/dev/strip_private_docs.py <file>...` removes doc comments from everything else; `--check` counts them. A `//` comment states a reason the code cannot show, never history.
- A refactor keeps behavior and output bytes identical; untested behavior gets a test first.
- `thiserror` in libraries, `anyhow` in applications; a specific `Result` error for failure, `Option` for absence.
- Use `cargo add` for dependencies and `cargo upgrade` for upgrades.
- A dependency that is slow or bulky may give way to code of our own. Measure its share of a shipped build, of a frame or of a start first. Write the part that Cranpose uses, prove equal output against the crate, and delete the crate in the same pull request.
- Suppress a lint with `#[expect]`, which fails once nothing needs it; use `#[allow]` only where the lint fires in some build configurations and not in others.
- Prefer `async`/`await` and Tokio for asynchronous work.
- Do not hardcode configuration; consider parallelism and SIMD where measured benefits hold, including wasm.
- `#[cfg(feature = "robot-app")]` is forbidden.
- Use plain, direct explanations about current behavior; omit historical or transitional labels and conditional offers to fix known problems.

Performance rules:

- Design data-oriented; read the hot path and its allocations per iteration before changing it. Smells: a hash table where a flat array by slot would do, a pointer where an index would do (pack the hottest data in its upper bits), an array of structures a pass reads one field of, an array of bools instead of a bitset, a heap list instead of inline capacity or an arena, a cache with no measured win (delete it; redesign the slow path instead).
- Do not allocate on hot paths.
- Benchmark on the slowest shipped device against the last release before merging. Desktop numbers do not count.
- Amplify every loss you spot, always, however small: a plus inside a row's spread, a memory plus and a plus the owner accepted count too. Craft a UI layout that makes the loss enormous, then work on it with that layout. Add the layout as a new row of the steady ledger gate, with its budget, in the pull request that uses it, so a regression of the same kind fails the gate at once.
- Keep every test, benchmark and device run as short as physically possible. Alternate A and B, read the result after each pair, and stop as soon as it clearly shows the answer: a difference well past the noise, or clearly no difference. Never run long fixed batches.
- Measuring and housekeeping take at most a fifth of the work; design and code take the rest. A measure lasts at most two minutes and runs once: no repeat and no loop once its first result answers.
- A tracking issue holds decisions and current state, one number for each claim. Run logs and tables of readings stay in evidence files.
- One issue holds one theme, with a box for each piece of work. New work that fits a theme becomes a box there and no issue of its own: #3295 performance and architecture, #2059 single follow-ups, #2058 text, #2292 Liquid controls, #2765 3D and XR. Remove a box when its work is in main, and close an issue with its last box.
- Benchmarks measure each launch from its start, warm-up included, over the same span for every subject, and keep the fps of every second of the run. Every graph shows those seconds; no data is dropped or hidden, and frameworks are compared on the same full runs. Every report shows each subject's first start after install (its data and caches cleared) and its second start apart, for every framework, case and metric.
- When moving work between CPU, GPU or threads, measure the unit that bounds that device.
- Gate every new shader or per-frame feature so code that does not use it compiles or skips it out. Compare malioc registers and cycles per variant.
- In shaders, test pipeline constants with `&`, `|` or `if (CONST)`, never `&&` or `||`. Call large functions from one site.
- No extra pass, offscreen copy, isolation or synchronous compile without a per-case proof that it is needed. A missing opt-in must not add cost.
- No sleep or blocking wait in the frame loop.
- Every pacing or heuristic branch must be reachable on a real device and covered by a test of that state.
- Schedulers choose a job's work when the job starts, from current demand. Bound the queues and drop stale jobs.
- Key each cache artifact separately (plans vs compiled binaries). Persist entries created after startup.
- Recycle per-frame storage on the thread that produced it. Growth across frames is a leak.
- Debug order: diff against the release, offline proxies (malioc, spirv-opt, frame replay), then one ABAB device run on a frozen commit.

## Performance coding guide

Identical pictures; less work per frame; Jetpack Compose API. Apply these rules to framework code, generated code and shaders. Each rule names the evidence that proves it. Use the [mobile acceptance protocol](docs/mobile_60fps_architecture.md).

- Work: remove repeated computation, traversal and representation conversion. Give each prepared result one owner. Evidence: calls/frame, affected frames and saved time. A branch that never runs cannot explain a gain.
- Builds: inspect the consuming workspace's effective profile, features, target and flags. Dependency profiles are ignored. Compare optimization level, LTO and codegen units separately. Evidence: source, lockfile, command and installed-library hashes; matching profiling symbols. Cranpose's profile cannot tune an unchanged external app. [Build configuration][build]
- Allocation: borrow within a phase; reuse owned collections across phases. Avoid temporary `collect`, boxed iterators and duplicate shared wrappers. Reserve from measured lengths; bound retention. Evidence: allocation count, bytes, lifetimes and time. `SmallVec`, arenas and `clone_from` need a measured fit. Preserve destruction and observation leases. [Heap allocation][heap]
- Allocators: attribute allocation cost before comparing supported alternatives. Keep process allocator selection explicit at the executable boundary. Evidence: separate Rust, driver and platform allocations; include RSS, faults and heat. A Rust global allocator does not replace the GPU driver's allocator. No allocator imposed by a reusable library. [Alternative allocators][build]
- Layout and cache: keep hot fields together; separate cold payloads. Prefer dense storage and sequential traversal when access patterns fit. Evidence: bytes touched and target layouts; cache/refill counters where available. No assumed cache-line size, universal copy threshold or automatic benefit from padding. [Cache effects][cache], [type sizes][sizes]
- Copying: pass small values directly; borrow large data when it removes copies. Share immutable data across actual ownership boundaries. Evidence: attributed copy sites and byte counts. A `memcpy` sample without a usable caller does not identify a structure. [Ownership][cheats]
- Bounds: use slices, iterators, exact chunks and necessary range checks before loops. Handle tails and unequal lengths. Evidence: target assembly and unchanged error behavior. No silent `zip` truncation, masked invalid indices, or `debug_assert!` as a release invariant. No `unsafe` in this repository. A breakthrough data structure that needs `unsafe` lives in a separate repository of the owner's account made for such structures, proven safe there with Miri, fuzzing, property tests and loom where threads matter; Cranpose depends on it as a crate. [Bounds checks][bounds]
- Inlining: expose small hot helpers to cross-crate optimization. Keep large generic wrappers thin; outline cold work. Evidence: caller assembly, runtime and code size. Inlining is a non-transitive hint and can worsen code generation. No blanket `inline(always)`. [Inlining][inline], [current reference][codegen]
- Collections: choose algorithms from actual key/cardinality distributions. Use lazy fallbacks. Discard ordering only when it has no meaning. Evidence: complexity at realistic sizes; collision and ordering correctness. Keep the project hashing abstraction and untrusted-input protection. [Collections/state machines][book]
- SIMD and math: batch independent work; inspect auto-vectorization first. Use safe abstractions that support shipped targets. Evidence: ARMv7, AArch64 and wasm results, including remainders. Preserve rounding, NaNs, signed zero, blending and clipping. Never cross-compile with host `target-cpu=native`. [Batching/SIMD][cheats]
- Concurrency: use async for waiting. Parallelize when transfer, synchronization and thermal costs pay. Keep mutation local; avoid per-item shared counters. Evidence: critical path, queues, waits, wakeups and hot throughput. Relaxed atomics still transfer cache lines. More threads and lock-free code are hypotheses. [Cache sharing][cache], [threads/async][cheats]
- I/O and diagnostics: buffer repeated I/O, reuse parsing buffers and keep disabled logging cheap. Preserve validation and errors. Evidence: syscalls and instrumentation overhead. Group counters used in ratios; check running coverage and output freshness. Disable instrumentation for acceptance. [I/O][io]
- Macros and tooling: inspect expansion, monomorphization and build timings when they dominate. Use maintained APIs and existing `just` gates. Evidence: separate build-time gains from runtime gains. PGO needs representative training and a reproducible consuming build. [Compile times][compile], [macros][book]
- GPU: count shaded pixels, samples, transferred bytes and attachment loads/stores. Preserve dependencies and blend order. Evidence: exact captures and device timing. Fewer passes can repeat shading; fewer vertices can increase overdraw. CPU savings cannot resolve a saturated GPU.

Experiment contract: name the cost, remove it diagnostically, confirm the path runs, then implement. Use integration tests to preserve observable behavior and benchmarks to measure performance; do not assert implementation details. Use a focused check before paired device acceptance. Retain failed legs and temperatures. Publish the decision and evidence, not a diary. Run required repository gates on the final change; avoid repeated whole suites per hypothesis.

Sources: all [Performance Book](https://nnethercote.github.io/perf-book/introduction.html) topics, including compilation; the cheat-sheet language, layout, ownership and API design pages; all seven cache examples; both the inlining and the bounds articles. The 265-page 2018 book was surveyed across eleven chapters: compiler, types/collections, memory, lints, profiling, benchmarks, macros, threads and async. Its compiler-plugin, futures and nightly instructions are dated, not current dependency advice. Source speedup percentages are not Cranpose forecasts.

[build]: https://nnethercote.github.io/perf-book/build-configuration.html#alternative-allocators
[heap]: https://nnethercote.github.io/perf-book/heap-allocations.html
[sizes]: https://nnethercote.github.io/perf-book/type-sizes.html
[io]: https://nnethercote.github.io/perf-book/io.html
[compile]: https://nnethercote.github.io/perf-book/compile-times.html
[cheats]: https://cheats.rs/
[cache]: https://igoro.com/archive/gallery-of-processor-cache-effects/
[inline]: https://matklad.github.io/2021/07/09/inline-in-rust.html
[bounds]: https://shnatsel.medium.com/how-to-avoid-bounds-checks-in-rust-without-unsafe-f65e618b4c1e
[codegen]: https://doc.rust-lang.org/reference/attributes/codegen.html#the-inline-attribute
[book]: https://github.com/goldcoders/Rust/blob/master/Eguia%20Moraza%2C%20Iban%20-%20Rust%20high%20performance_%20learn%20to%20skyrocket%20the%20performance%20of%20your%20Rust%20applications-Packt%20Publishing%20%282018%29.pdf

## Workflows

Each section holds the rules for one kind of operation. They are project requirements.

### Code tools

- Prefer RustRover MCP (`mcp__rustrover__*`) for semantic navigation, types/usages, call graphs, analysis and refactoring when ready: `search_symbol`, `get_symbol_info` and `analyze_calls` for code intelligence; `rename_refactoring` for semantic renames; `get_file_problems`, `lint_files` and `run_inspection_kts` for analysis. Pass `projectPath` on every IDE call.
- Use direct file tools for known-file reads, literal searches, documentation and simple edits. IDE `apply_patch`, `create_new_file` and `reformat_file` are optional when useful.
- Run build, test, Git, SSH and other shell commands directly through the shell/exec tool. RustRover's MCP terminal is not required; use it only for a specific IDE-terminal need or an explicit request. Respect project host and execution limits; follow [Builds and shell](#builds-and-shell).
- Open RustRover only when semantic work warrants the setup. If IDE access fails, explain the limitation once and use an appropriate fallback without compulsory reopening or repeated retries. The `scripts/dev/ide_search.py text|regex|symbol|file <query> [--in <glob>]... [--context N]` helper queries the same IDE server and is optional when that server is ready and useful.

### Git and CI

- Before diagnosing a red test, fetch `origin main` and rebase; confirm claimed fixes are ancestors of `HEAD`.
- After a push, arm a CI watcher before the turn ends (`gh pr checks <n> --watch` under a monitor, or the desktop app's Auto-fix) and act on each result; a wait with no watcher is a stale session.
- Keep related fixes in one PR; finish requested code changes before optional measurements or PR prose.
- Before opening a PR, run `/simplify` on the diff, or review it the same way where that command is missing: the gates check shape, and review catches renamed copies and code in the wrong module.
- Cut budgets in cleanup PRs of their own, with no feature work. A count under its budget passes with a note, so a PR leaves the budget file alone; the recipes `source-budgets-lower`, `clippy-budget-lower`, `dylint-lower` and `steady-ledger-lower` write the counts that fell before a release.
- CI lanes:
  - Pull request lane (`rust.yml`): `clippy (linux)`, `docs (linux)` and `dylint (linux)` run on GitHub's machines, `tests (linux)` on samarch-1, `wasm build (cpu)`, there without the web demo unless `Cargo.lock` changes, and `clippy (Mac, iOS, Android, Windows)` on macm3's `cranpose-wasm` runners. Open a pull request when it can merge. Until then its branch is pushed without one: a draft that waits for days goes stale. The `ci-full` label counts only when it is there before the pull request is ready. Create that pull request with `--draft --label ci-full` and run `gh pr ready` at once. The label adds the jobs that run on main alone: `lint + gates` (on GitHub's machines too), `wasm clippy + emscripten`, `wasm build (gpu)`, `web checks` (which packages both wasm builds and checks them in Chrome) and `web pages` (which builds the small pages of the framework's own tests and checks them in Chrome). No job here waits for a `cranpose-mac` runner. Each push cancels older runs of the same branch. Host-lock waiting does not count against the 20-minute work budget (`CRANPOSE_HOST_WORK_BUDGET_SECS=1200`, 65-minute wall cap); past a load average of 1 per CPU, a second counts for `CPUs / load`, or for the job's own share of the CPUs when that is more (`scripts/ci/work_timeout.py`).
  - Main lane (`heavy-selfhosted.yml`): a push to main starts it when no run of it works there and the last verdict is a failure or began three hours ago (`scripts/ci/start_heavy_if_due.sh`); a run on a release branch counts too. It runs `tests (mac)`, `feature tests (mac)`, `clippy + docs (mac)`, `robot suite (self-hosted Linux)`, `iOS build`, `watchOS`, `ESP32 firmware in QEMU`, `Android release build`, `architecture budgets (linux)` and `Android release APK (macOS)`. Add the `ci-full` label to a pull request or run `workflow_dispatch` on a branch to request these jobs before merge.
  - A push to main cancels an older run there that has a failed job, or whose first job started under 4 minutes ago (`cancel-superseded.yml`, `scripts/ci/cancel_young_main_runs.sh`). Any other run finishes, and so does a young one while its lane has given main no verdict for 30 minutes. The newest merge waits behind it and replaces a merge that waited there. This holds for `rust.yml` alone.
  - `.github/actions/checks-machine` prepares the machine of the four jobs on GitHub's: the target of main's last run comes from a cache, which pushes to main alone write, and `scripts/ci/content_times.py` keeps cargo from building an unchanged crate again. A tool of these jobs has its version in `scripts/ci/provision_hosted.sh` and in the `justfile`. On a bad day of GitHub `gh variable set CRANPOSE_CHECKS_RUNNER --body '["self-hosted","Linux","cranpose-linux"]'` sends them to samarch-1, and `gh variable delete CRANPOSE_CHECKS_RUNNER` sends them back.
  - A job with `CRANPOSE_CI_KEEP_TARGET` builds into a target that lasts between its runs on a runner (`scripts/ci/keep_target.sh`), where 40 GB stay free. The targets of one runner take 80 GB before a build at most, and those of `mac-idle-Cranpose` 10 (`CRANPOSE_CI_KEEP_TARGET_MAX_GB` in its `.env`); the nightly builds from nothing. A push to main also cancels the runs of closed pull requests, because one that conflicts with main sends no event when it closes.
  - Dispatch a performance run (`perf-linux.yml` and the like) at night: it takes samarch-1's exclusive lock again and again, and every CI job waits while it holds the lock. A job of the two lanes above goes ahead of a measurement that has waited under 20 minutes (`CRANPOSE_HOST_LOCK_FIRST`), or under 5 for the nightly's from 1 to 5 UTC (`CRANPOSE_HOST_LOCK_NIGHT_OVERDUE_SECS`). The builds of workers pass it too while such a job works.
  - Nightly lane (`nightly.yml`): runs the full Mac, iOS, watchOS, Android release and Linux robot checks, except the jobs the main lane already passed on the same commit (`scripts/ci/heavy_passed.sh`), alongside the measuring robot half, ESP32 QEMU, MSRV, layout parity, steady-frame ledger, mutants and the runtime matrix with `cancel-in-progress: false`. A crontab on samarch-1 dispatches it at 03:37 UTC. GitHub's schedule arrives 5 to 11 hours later and runs only if no run of the night did any work. From 0 to 5 UTC its jobs take two Linux runners and every Mac runner. At any other hour they take `samarch-1-cranpose-night`, which has no other jobs, and one runner of macm3, so a push keeps the others (`scripts/ci/nightly_labels.sh`). The limit of a Linux job there counts its work and not its wait for the host lock (`CRANPOSE_HOST_WORK_BUDGET_SECS`).
  - GitHub cancels a job that got no hosted machine for 15 minutes. `rerun-unacquired.yml` restarts such jobs of the nightly, of the runtime matrix, of `rust.yml` and of `release.yml`, up to six attempts, and leaves a run that a newer push replaced (`scripts/ci/rerun_unacquired.sh`). A real failure stays red.
  - Time a new check locally before choosing its lane. Keep pull request work under 20 minutes and the nightly under an hour.
- Worktrees share stashes: inspect contents, resolve the immutable stash hash, and apply only the intended work.
- Install hooks once per clone with `just hooks`; stage new files before `just precommit` so diff checks include them.
- On GitHub 404 or unexpected permission errors, check `gh auth status`. This Mac's `gh` holds two accounts and other sessions switch the active one. Never run `gh auth switch`, which changes every session. Scope the account to one command: `GH_TOKEN=$(gh auth token --user samoylenkodmitry) gh ...`. For git pushes, scope a credential helper that prints that token.

### Builds and shell

- Run each `rm` as a standalone command, then verify separately; never chain it with another operation or loop body.
- Never run ad hoc complex shell commands or pipelines; write a reusable script for the job, keep it under `scripts/` when it serves the repository, and run that.
- Reclaim build artifacts only with `just gc` and `just gc-apply`: they sweep cargo target dirs and Gradle build dirs of this repository's worktrees and of the checkouts beside it, primary checkouts protected. Never remove `target/`, `build/`, source or uncommitted work by hand.
- A new worktree starts with a copy of the target of the closest worktree, the one whose files differ least ([cargo-seed](https://github.com/samoylenkodmitry/cargo-seed), run by the post-checkout hook). On APFS the copy shares disk blocks, and cargo rebuilds only what differs. `just seed` fills a worktree that has no target.
- Use the exact CI recipes and shipped features; change checks in `justfile`, never inline in workflows.
- `just web` always uses release mode; `just android` assembles the Android demo release; root `perf*.sh` scripts run performance checks.
- Prefer SSH builds on `samarch-1` or `macm3`; follow [Hosts](#hosts). More traps are in [development troubleshooting](docs/development_troubleshooting.md).
- Both SSH hosts use zsh: upload a script and run it with Bash, or quote `bash -lc` without premature variable expansion.
- On samarch-1, use `scripts/ci/with_host_lock.sh --shared` for builds and `--exclusive` for measurements; acquire the lock instead of polling load. Every build, test and profile (callgrind, gdb) of a worker goes through it: at most three shared commands outside CI work there at once, and the others wait in the order in which they came and print their place once a minute (`scripts/ci/worker_slot.py`). Outside CI, `--exclusive` ends with status 75 while a job of CI works there, and so does `run_robot_test.sh` before its measured robots; run it later. A shared command outside CI runs in the slice `cranposeworkers.slice`, which has a low CPU weight and a quarter of the threads while a CI job works there; the holder of `fatlto.lock` gets two thirds of that share in a slice of its own (`scripts/ci/worker_share.sh`).
- Invoke `run_robot_test.sh` bare: it takes the host lock itself, and an outer lock self-deadlocks.
- Preserve command failures and stderr; a pipeline's final command or an absent error message does not prove success.

### Hosts

- samarch-1 provides Linux/X11 and Android SDK `/home/s/develop/sdk`; macm3 provides Apple toolchains and SDK `~/Library/Android/sdk`.
- Add `~/.cargo/bin` to noninteractive SSH PATH; inspect remote checkouts because a copied `.git` may point to another host.
- Write `scp` targets as `host:relative/path`: a `~` in a local variable expands to the local home, and the copy lands on a path the other host does not have; assert `git status` on the host shows the files you changed before a run.
- Linux runners are `samarch-1-cranpose`, `samarch-1-cranpose-2` and `samarch-1-cranpose-3` (a user unit; stop it with `systemctl --user stop actions-runner-cranpose-3` when a Rust job runs over its 20-minute budget). `samarch-1-cranpose-night` (a user unit too, with half the CPU weight) carries `cranpose-night` for the nightly by day. It and `samarch-1-cranpose-3` carry `cranpose-night-pair` for the nightly at night. macm3 runners are `dmitriis-mac-Cranpose` and `macm3-cranpose-2` for `cranpose-mac` jobs and, alone, for the two longest and the iOS build (`cranpose-mac-long`), `macm3-cranpose-2` for the nightly's Mac jobs by day (`cranpose-night`), `macm3-wasm-1` and `macm3-wasm-2` for `cranpose-wasm` ones. While macm3 is down, give a samarch-1 runner the `cranpose-wasm` label and `mac-idle-Cranpose` the `cranpose-mac-long` one. A new runner folder there gets its service with `scripts/ci/install_mac_runner_agent.sh DIR NODE`, where NODE is the one of an older runner that the owner allowed on `/Volumes/files` (`launchctl print` of its service names it): macOS asks about each other program in a dialog, which stops every runner of the host until the owner allows it. Open no app or browser there with files on that disk.
- `mac-idle-Cranpose` is the user's signing Mac: its gatekeeper (`~/actions-runner/gatekeeper.sh`) lets it listen only while the Mac sits idle on power, processes outside the runner take under four cores and the load average is under 4 per CPU (agents build there without touching the keyboard), and it then takes `cranpose-mac` jobs. The owner's Agree and `run-now.sh` lift the idle rule and never the load rule; do not force it online with `run-now.sh` for extra CI capacity.
- samarch is the owner's notebook, where CranOS is developed: it runs no CI, and it may be booted to Windows or CranOS at any time.
- Never reboot samarch while a Thorium browser is open on it.
- Each measuring device and display has a perf runner with only its own label, so no CI job takes it and devices measure in parallel: `mac-idle-device-mate` (`device-mate`) and `mac-idle-device-mitv` (`device-mitv`) on the signing Mac under its gatekeeper; `samarch-1-device-es3c35p` (`device-es3c35p`), `samarch-1-device-e32r35t` (`device-e32r35t`) and `samarch-1-display` (`display-samarch1`) as user systemd units on samarch-1; `macm3-display` (`display-macm3`) as a LaunchAgent on macm3. `scripts/ci/register_runner.sh` registers one from an existing runner folder; `scripts/ci/install_user_runner_unit.sh` installs its unit on samarch-1.
- Keep CI from push to green under 20 minutes: when a pool's queue grows, add capacity to it from these hosts before waiting on it.
- Diagnose queued CI from runner `_diag/Runner_*.log` JobDispatcher entries; the jobs API can lag actual execution.
- Host capacity locking uses native `flock(1)` when available and Python `fcntl.flock` otherwise, on the same host-wide lock files. Only updated scripts that take these locks participate; coordinate old checkouts and direct commands separately.

### Bugs and performance

- Follow the [performance coding guide](#performance-coding-guide); reduce measured work and preserve exact pictures on shipped targets.
- A change that moves pixels is judged by eye: render the scene before and after at full size, with crops of the most changed region and an amplified diff, and look at them. A difference the eye cannot see and that shows no artifact (no seam, block, edge, banding or shift) is accepted; record the images with the decision.
- For nontrivial bugs: explore, record evidence, rank causes, compare architecture options, implement, verify and iterate.
- Start bugs with a failing integration regression that exercises observable behavior; for a device UI bug, write the robot e2e test first.
- Verify optimizations with integration tests of observable behavior and measured performance. When using a deliberate correctness mutation, it must change an observable result rather than an internal representation.
- Get the steady ledger of a performance pull request with `scripts/perf/ledger_ab.sh BASE HEAD [ROW...]`, both commits pushed. Its table names the functions behind each change of the instructions. Each run has machines of its own on GitHub (`ledger-ab.yml`), so no lane waits for another. Its counts repeat to the digit from run to run, except in the `-present` rows. samarch-1 has another C library, so its instruction counts differ. `steady_ledger.sh --ab` does the same on one host, one side at a time.
- `just mutants-diff` mutates the lines a branch changed; a mutant no test caught is changed code no test checks.
- Hold the shared per-device lock for the entire FPS sequence; run ABAB without cooling waits, add BABA only while the result is still unclear, and log temperatures and the battery level before and after every run.
- Measure production FPS on a physical display; Xvfb presentation measures software presentation.

### UI and platform references

- Check draggable and droppable windows with `scripts/dev/drag_window.sh` (launch, windows, oswindows, screenwindows, shotwindow, drag, drag-pane, snap, key, cpu, trace, shot); never drive the pointer or the keyboard with ad hoc `cliclick` calls. `scripts/dev/check_tool_tear.sh <out-dir>` is the whole tear of a tool pane as one check: it reads the traces back and pictures only the torn window's region, never the whole screen.
- Check system dialogs with device UI tests; iOS tests require USB and Settings > Developer > Enable UI Automation.
- Check Jetpack Compose sources at ssh samarch `/media/huge/projects/android/androidx`; verify freshness before treating this mid-2023 checkout as current.

### New Cranpose apps

Agents writing or structuring a new Cranpose application follow [docs/app_architecture.md](docs/app_architecture.md), this repository's `AGENTS.md` and [cranpose-showcase](https://github.com/samoylenkodmitry/cranpose-showcase).

- Structure the app into `data`, `presentation` and UI layers on `coroflow`, `cranpose-coroflow` and `cranpose-navigation`. Keep repositories and view models free of Cranpose imports (`rules/ast-grep/presentation-imports-cranpose.yml`).
- Scope screen view models to `NavHost` entries. Wrap dialogs and standalone panes in `ViewModelStoreOwner`. Resolve stateful child parts with keyed `viewModel(key, |scope| ...)`. Route sibling events through a store-scoped bus view model (`SharedFlow`). Collect `StateFlow` with `collectAsStateWithLifecycle()` or `collectAsState()`. Observe UI text and state inputs with `snapshotFlow` and `CollectFlow`. Never poll a raw `Rc<RefCell<Service>>` inside a root composable `LaunchedEffect`.
- Copy Cranpose's `[workspace.lints]`, `clippy.toml`, `rustfmt.toml`, `rust-toolchain*.toml`, `sgconfig.yml` and applicable `rules/ast-grep/` rules (including `presentation-imports-cranpose.yml` and `state-holder-rebuilt.yml`). Carry `dylint` where applicable.
- Include GitHub Actions CI checking `fmt`, `ast-grep`, `clippy --workspace --all-targets -- -D warnings` and every shipped target platform. Include a tag-driven `.github/workflows/release.yml` with `scripts/verify-release-version.sh`.
- Configure `cranpose-build` with `CranposeBuild.toml` and `.github/workflows/cranpose-build.yml` (`cranpose-build init-ci`) for cross-platform packaging and device launch.

### Release and lessons

- Release: a bare `v*` tag at green main, never a hand bump: [runbook](docs/release.md).
- Route new lessons through [TIME_WASTERS.md](TIME_WASTERS.md); use short one-liners and remove duplicates or resolved incident notes.

## Simple speech

Never leave prepositions trailing at the ends of clauses (e.g., use "the version by which..." instead of "the version... by"), and keep modifiers close to the words they modify. Use simple words in their original meaning. no poetic, no jargon. No contrastive sentences. No special symbols. No Trailing Participial Phrases. NO for any of these: Overused Buzzwords, Empty Transition Openers, unnecessary adjectives that try to sell an ordinary fact, list things in triples (e.g., "fast, efficient, and reliable" or "streamline, optimize, and scale")., Not only... but also..., wrap-up summaries that don't add actual data. | **No sales pitch or hype:** Adopt a neutral, engineering-first tone. Never use marketing fluff, exclamation points for enthusiasm, or words designed to "sell" a feature (e.g., *effortless, supercharge, magical, lightning-fast*). State facts and mechanics directly.

Never connect sentences with ", and". If you want to add something to the current sentence, then make it the next sentence, not a part connected with ", and bla bla bla". That is a bad antipattern.

Never use the verb-noun pair, like "a home Jack built" or "the dots Jack connects". That is a perversion. Use the correct order of words: "a home built by Jack", "the dots connected by Jack".

Write every sentence in canonical Subject-Verb-Object order. Put the subject first. Put the verb right after the subject. Put the object after the verb: "The compiler rejects the call." Never put the object, an adverb or a complement before the subject, like "Rejected by the compiler is the call" or "Into the cache goes the entry". Never invert the subject and the verb. Put no long insertion between the subject and the verb.

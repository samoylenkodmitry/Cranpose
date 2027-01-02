# Every gate this repo enforces, in one place.
#
# CI calls these recipes rather than spelling commands inline, so a gate cannot
# drift between what a developer runs locally and what a pull request is
# measured against. If you change a gate, change it here.
#
# Scope: developer-facing gates -- format, lint, test, docs, budgets, builds,
# robot, perf. Release plumbing (version syncing, `cargo publish`, tag moves,
# Pages deployment) stays inline in its workflow: nobody runs it locally, so
# wrapping it here would add indirection without removing any divergence.
#
# `just` alone lists every recipe.

# The pinned nightly, read from its toolchain file so the version lives in
# exactly one place. `sed -n 's/.../\1/p'` rather than `sed -nr`: BSD sed on the
# macOS runners has no `-r`.
nightly := `sed -n 's/^channel = "\(.*\)"/\1/p' rust-toolchain-nightly.toml`
stable := `sed -n 's/^channel = "\(.*\)"/\1/p' rust-toolchain.toml`
benchmark_python := "target/python-benchmark/bin/python"

default:
    @just --list --unsorted

# --- toolchain -------------------------------------------------------------

# Print the pinned stable toolchain.
rv:
    @echo '{{stable}}'

# Print the pinned nightly toolchain (used by fmt and dist-min).
rv-nightly:
    @echo '{{nightly}}'

# Install both pinned toolchains and the components the gates need.
[unix]
toolchains:
    scripts/ci/install_toolchains.sh

[windows]
toolchains:
    rustup toolchain install {{stable}} --profile minimal --component clippy --component rustfmt --component rust-src
    rustup toolchain install {{nightly}} --profile minimal --component rustfmt --component rust-src

# --- format ----------------------------------------------------------------

# rustfmt.toml sets unstable import options, so formatting is the one gate that
# runs on nightly rather than on the pinned stable.

# Format the workspace and the benchmark apps, each its own workspace. One at a
# time: some share source files.
fmt: (_fmt "1")

# Verify formatting without touching the tree. This is the CI gate.
fmt-check: (_fmt "6" "--check")

_fmt jobs *check:
    #!/usr/bin/env bash
    set -euo pipefail
    {
        echo "cargo fmt --all {{check}}"
        echo "cargo fmt --all {{check}} --manifest-path apps/isolated-demo/Cargo.toml"
        for app in \
            apps/esp32-demo \
            benchmarks/esp32/slint-app \
            benchmarks/compose-vs-cranpose/cranpose-app \
            benchmarks/compose-vs-cranpose/perf-data \
            benchmarks/compose-vs-cranpose/egui-app \
            benchmarks/compose-vs-cranpose/slint-app \
            benchmarks/compose-vs-cranpose/iced-app \
            benchmarks/compose-vs-cranpose/gpui-app \
            benchmarks/compose-vs-cranpose/tauri-app \
            benchmarks/compose-vs-cranpose/dioxus-app \
            benchmarks/compose-vs-cranpose/xilem-app \
            benchmarks/compose-vs-cranpose/rune-app \
            benchmarks/compose-vs-cranpose/bui-app \
            benchmarks/compose-vs-cranpose/ferro-app \
            benchmarks/compose-vs-cranpose/zgui-app \
            benchmarks/compose-vs-cranpose/floem-app \
            benchmarks/compose-vs-cranpose/freya-app \
            benchmarks/compose-vs-cranpose/vizia-app \
            benchmarks/compose-vs-cranpose/makepad-app \
            benchmarks/compose-vs-cranpose/skjar-app/scenes \
            benchmarks/layout-parity/cranpose-app \
            benchmarks/shopbench
        do
            echo "cargo fmt {{check}} --manifest-path $app/Cargo.toml"
        done
    } | RUSTUP_TOOLCHAIN={{nightly}} scripts/ci/in_parallel.py --jobs {{jobs}}

# --- lint ------------------------------------------------------------------

# Lint the whole workspace, every target, then `cranpose` alone on its default
# features. The workspace build unifies the desktop features other members
# turn on, so it never compiles `cranpose` or its tests without them. The
# workspace run also counts the lints that still have sites left against
# scripts/ci/clippy_budget.toml.
clippy: _disk-guard
    python3 scripts/ci/clippy_budget.py
    cargo clippy -p cranpose --all-targets -- -D warnings

# Lint the whole workspace against the Linux-calibrated counts in
# scripts/ci/clippy_budget.toml (`[lints]` plus `[linux_offset]`), then lint
# `cranpose` alone.
clippy-linux: _disk-guard
    python3 scripts/ci/clippy_budget.py
    cargo clippy -p cranpose --all-targets --features installed-fonts -- -D warnings

# Write the lint counts that fell below their budget, for the commit that
# removed the sites.
clippy-budget-lower:
    python3 scripts/ci/clippy_budget.py --lower

# The type-aware lints of lints/ (cargo-dylint, on the pinned nightly): the
# UI test of each lint, then each lint's sites against
# scripts/ci/dylint_budget.toml. Both builds go under `target`, which CI's jobs
# keep: 10 minutes at three cores from nothing, 2 to 4 on a kept build.
dylint: _dylint-tools
    cd lints/guard_across_callback && CARGO_TARGET_DIR={{quote(justfile_directory() / "target/dylint-lint")}} cargo test
    python3 scripts/ci/dylint_budget.py

# Write the dylint counts that fell below their budget.
dylint-lower: _dylint-tools
    python3 scripts/ci/dylint_budget.py --lower

_dylint-tools:
    @command -v cargo-dylint >/dev/null && command -v dylint-link >/dev/null || cargo install --locked cargo-dylint dylint-link
    @scripts/ci/install_toolchains.sh rustc-dev llvm-tools

# A plain build does not catch `Arc<dyn Trait>` values that pay for
# synchronisation the single-threaded wasm target cannot use; only clippy does.

# Wasm clippy and the Emscripten checks build into a target of their own, so
# they do not share a cargo lock with `web`, which builds into the workspace's.
wasm_checks_target := env("CARGO_TARGET_DIR", "target") / "wasm-checks"

# The small pages build in their own folders, so these paths are whole ones.
workspace_target := join(justfile_directory(), env("CARGO_TARGET_DIR", "target"))
web_pages_target := workspace_target / "web-pages"
web_isolated_target := web_pages_target / "isolated-demo"

# Lint the exact package and feature sets the web demo ships, plus the
# single-module web+wgpu configuration third-party web apps use.
clippy-wasm:
    scripts/ci/rustup_locked.sh target add wasm32-unknown-unknown
    CARGO_TARGET_DIR={{quote(wasm_checks_target)}} scripts/ci/with_host_lock.sh --shared \
      cargo clippy --target wasm32-unknown-unknown -p desktop-app-platform --no-default-features --features web-shell,renderer-wgpu -- -D warnings
    CARGO_TARGET_DIR={{quote(wasm_checks_target)}} scripts/ci/with_host_lock.sh --shared \
      cargo clippy --target wasm32-unknown-unknown -p desktop-app-platform --no-default-features --features web-shell,renderer-pixels -- -D warnings
    CARGO_TARGET_DIR={{quote(wasm_checks_target)}} scripts/ci/with_host_lock.sh --shared \
      cargo clippy --target wasm32-unknown-unknown -p desktop-app-platform --no-default-features --features web,renderer-wgpu -- -D warnings
    CARGO_TARGET_DIR={{quote(wasm_checks_target)}} scripts/ci/with_host_lock.sh --shared \
      cargo clippy --target wasm32-unknown-unknown -p desktop-app-platform --no-default-features --features web,renderer-wgpu,cranpose/localization -- -D warnings

# Type-check the Emscripten build an engine's web export loads, such as a
# Godot extension: wasm32 without the browser's wasm-bindgen. The target has
# no prebuilt std, so a nightly with rust-src builds it.
check-emscripten:
    scripts/ci/rustup_locked.sh toolchain install nightly-2026-10-03 --profile minimal --component rust-src
    CARGO_TARGET_DIR={{quote(wasm_checks_target)}} RUSTFLAGS="-D warnings" cargo +nightly-2026-10-03 check -Zbuild-std=std,panic_abort --target wasm32-unknown-emscripten -p cranpose --features renderer-wgpu,embedded-default-font

# Type-check the build of CranOS (github.com/samoylenkodmitry/cranos), a
# bare-metal OS whose GUI and apps run on Cranpose: `target_os = "hermit"` with
# `target_vendor = "cranos"`, std built from rust-src and the GPU driver behind
# `wgpu::custom`. scripts/ci/x86_64-cranos.json is a copy of CranOS's target
# file; the features are the ones CranOS turns on.
check-cranos:
    scripts/ci/rustup_locked.sh toolchain install nightly-2026-10-03 --profile minimal --component rust-src
    CARGO_TARGET_DIR={{quote(wasm_checks_target)}} RUSTFLAGS='-D warnings --cfg getrandom_backend="custom"' cargo +nightly-2026-10-03 check -Zbuild-std=std,panic_abort -Zbuild-std-features=compiler-builtins-mem -Zjson-target-spec --target scripts/ci/x86_64-cranos.json -p cranpose -p desktop-app -p cranpose-audio --no-default-features --features cranpose/renderer-pixels,cranpose/native-windows,cranpose/host-global-shortcuts,cranpose/embedded-default-font,cranpose/host-timers,cranpose/wgpu-custom,desktop-app/renderer-pixels

# Run in Node the core tests whose paths differ under Emscripten: delays the
# host's drains fire and work launched on the runtime. Installs Emscripten
# 4.0.20, the version of Godot 4.7's web templates, on first use.
test-emscripten: check-emscripten
    #!/usr/bin/env bash
    set -euo pipefail
    export CARGO_TARGET_DIR={{quote(wasm_checks_target)}}
    source "$(scripts/ci/emsdk_env.sh 4.0.20)" >/dev/null
    CARGO_TARGET_WASM32_UNKNOWN_EMSCRIPTEN_RUNNER=node cargo +nightly-2026-10-03 test -Zbuild-std --target wasm32-unknown-emscripten -p cranpose-core --test integration -- a_delay_resolves a_coroutine_scope

# Lint the iOS simulator binary.
clippy-ios:
    cargo clippy -p desktop-app --bin cranpose-ios --bin cranpose-liquid-reference --target aarch64-apple-ios-sim --no-default-features --features ios -- -D warnings
    cargo clippy -p cranpose --target aarch64-apple-ios-sim --no-default-features --features ios,renderer-wgpu,storage-space,device-auth,device-motion,video,installed-fonts -- -D warnings

# The feature set `clippy-optional-backends` and `clippy-release` both lint.
optional_backend_features := "desktop,renderer-wgpu,camera-desktop,robot,audio-desktop,media,storekit,playbilling,embed,video,global-shortcuts,screen-capture-desktop"

# Portable checks for the experimental watchOS runtime and packager.
test-watchos:
    cargo test --profile ci -p cranpose --no-default-features --features watchos,embedded-default-font --test integration -- --test-threads=1
    cargo test --profile ci -p cranpose --no-default-features --features watchos,embedded-default-font,video --test integration -- --test-threads=1
    cargo test --profile ci -p cranpose --no-default-features --features framebuffer,embedded-default-font,cranpose-core/fixed-hash-seed --test framebuffer_memory
    cargo clippy -p cranpose --no-default-features --features watchos,embedded-default-font,video --all-targets -- -D warnings
    python3 -m unittest discover -s crates/cranpose/watchos/tests -v

# Native simulator and arm64 device builds, with a simulator launch on macOS.
watchos:
    python3 crates/cranpose/watchos/check.py

# Lint the framebuffer host for a CPU without 64-bit atomics, as the ESP32-S3
# is, with the pinned stable toolchain. The ESP32 build itself needs the esp
# toolchain and ESP-IDF, so it runs nightly; this catches on every push what it
# would not compile.
clippy-no-atomic64:
    scripts/ci/rustup_locked.sh target add armv5te-unknown-linux-gnueabi
    scripts/ci/with_host_lock.sh --shared \
      cargo clippy --target armv5te-unknown-linux-gnueabi -p cranpose --no-default-features --features framebuffer,embedded-default-font -- -D warnings

esp32_toolchain := "esp-1.100.0"
esp32_demo := "apps/esp32-demo"
esp32_elf := esp32_demo + "/target/xtensa-esp32s3-espidf/release/esp32-demo"
# The demo's busy screen for the classic ESP32.
esp32_busy_elf := "target/esp32-qemu-esp32/xtensa-esp32-espidf/release/esp32-demo"
esp32_hot_code := "crates/cranpose-platform/esp-idf/components/cranpose_hot_code"
# The fewest bytes of the main task's stack that the QEMU checks let a screen
# leave unused. The stack sits above the heap's control block, so an overflow
# shows as a heap fault in another function; this floor names it first.
esp32_stack_floor := "2048"

# Installs the ESP32-S3 Rust toolchain, espflash, ldproxy and Espressif's QEMU.
esp32-setup:
    scripts/esp32/setup.sh

# Builds the ESP32-S3 demo firmware. The first build downloads ESP-IDF.
esp32-build: _disk-guard
    . "$HOME/export-{{esp32_toolchain}}.sh" && cd {{esp32_demo}} && python3 {{justfile_directory()}}/scripts/esp32/sdk_locked.py cargo build --release

# Builds the demo for the Hosyond ES3C35P board: an ESP32-S3 with a display
# and a touch panel.
esp32-build-es3c35p: _disk-guard
    . "$HOME/export-{{esp32_toolchain}}.sh" && cd {{esp32_demo}} && ESP_IDF_SDKCONFIG_DEFAULTS="sdkconfig.defaults;sdkconfig.es3c35p" python3 {{justfile_directory()}}/scripts/esp32/sdk_locked.py cargo build --release --features es3c35p

# Builds the demo for the 3.5-inch ESP32-32E board (E32R35T): a classic ESP32
# with a display and a touch panel.
esp32-build-e32r35t: _disk-guard
    . "$HOME/export-{{esp32_toolchain}}.sh" && cd {{esp32_demo}} && ESP_IDF_SDKCONFIG_DEFAULTS="sdkconfig.defaults;sdkconfig.e32r35t" MCU=esp32 python3 {{justfile_directory()}}/scripts/esp32/sdk_locked.py cargo build --release --target xtensa-esp32-espidf --features e32r35t

# The bootloader ESP-IDF built turns the flash's quad mode on; espflash's own
# does not. Its header says DIO, as ESP-IDF writes it for a QIO app.
# Flashes the ES3C35P demo with its bootloader to the board on `port`, shows the log,
# holding the board's lock as the measuring scripts do.
esp32-flash-es3c35p port: esp32-build-es3c35p
    . "$HOME/export-{{esp32_toolchain}}.sh" && cd {{esp32_demo}} && python3 {{justfile_directory()}}/scripts/esp32/board_locked.py {{port}} espflash flash --monitor --port {{port}} --flash-mode dio --flash-freq 80mhz --bootloader target/xtensa-esp32s3-espidf/release/build/bootloader.bin --partition-table partitions.csv target/xtensa-esp32s3-espidf/release/esp32-demo

# Flashes the E32R35T demo with its bootloader to the board on `port`, shows the log,
# holding the board's lock as the measuring scripts do.
esp32-flash-e32r35t port: esp32-build-e32r35t
    . "$HOME/export-{{esp32_toolchain}}.sh" && cd {{esp32_demo}} && python3 {{justfile_directory()}}/scripts/esp32/board_locked.py {{port}} espflash flash --monitor --baud 460800 --port {{port}} --flash-mode dio --flash-freq 80mhz --bootloader target/xtensa-esp32-espidf/release/build/bootloader.bin --partition-table partitions_4mb.csv target/xtensa-esp32-espidf/release/esp32-demo

# Compares revisions of the demo on a board, every screen over 4 placements
# of the code, the base first: `just esp32-ab e32r35t origin/main HEAD`.
# `--no-hot-code` among the revisions compares them with the hot-code lists
# off; `--null NAME` names the null leg and adds each screen's verdict.
# `--port <port>` among the revisions names the board's serial port when
# another device's name matches it. See benchmarks/esp32/README.md.
esp32-ab board +args: _disk-guard
    . "$HOME/export-{{esp32_toolchain}}.sh" && python3 scripts/esp32/board_ab.py --board {{board}} {{args}}

# `app` is demo or lvgl, `board` es3c35p or e32r35t. See benchmarks/esp32/README.md.
# Runs an app on a board and prints its frame time, instructions and stall cycles.
# `port` names the board's serial port when another device's name matches it.
esp32-bench board app="demo" port="": _disk-guard
    . "$HOME/export-{{esp32_toolchain}}.sh" && python3 scripts/esp32/board_run.py --board {{board}} --app {{app}} {{ if port == "" { "" } else { "--port " + port } }} --component benchmarks/esp32/perfstats --seconds 22 --log target/esp32/bench-{{app}}-{{board}}.log && python3 benchmarks/esp32/summary.py target/esp32/bench-{{app}}-{{board}}.log

# Runs without the per-frame code in IRAM. See
# crates/cranpose-platform/esp-idf/components/cranpose_hot_code/README.md.
# `mode` drawn or composed shows a line of text that changes every frame
# (the demo's text-drawn or text-composed feature), workload the work of a
# busier screen (its workload feature), dashboard, paths, moves and wall the
# benchmarks' screens of those names.
# Profiles the demo on a board with the sampler and prints the hottest functions.
# `port` as for esp32-bench.
esp32-profile board mode="demo" seconds="40" port="": _disk-guard
    . "$HOME/export-{{esp32_toolchain}}.sh" && python3 scripts/esp32/board_run.py --board {{board}} {{ if port == "" { "" } else { "--port " + port } }} {{ if mode == "demo" { "" } else if mode == "workload" { "--feature workload" } else if mode == "dashboard" { "--feature dashboard" } else if mode == "paths" { "--feature changing-paths" } else if mode == "moves" { "--feature deep-moves" } else if mode == "wall" { "--feature still-wall" } else { "--feature text-" + mode } }} --component scripts/esp32/sampler --sdkconfig scripts/esp32/sdkconfig.no_hot_code --seconds {{seconds}} --log target/esp32/profile-{{board}}-{{mode}}.log && python3 scripts/esp32/profile.py target/esp32/profile-{{board}}-{{mode}}.elf target/esp32/profile-{{board}}-{{mode}}.log --crates

# For the ES3C35P's IRAM list (see crates/cranpose-platform/esp-idf/
# components/cranpose_hot_code/README.md): builds the demo for QEMU's ESP32-S3
# without the IRAM section and counts the misses of 120 frames. Needs
# scripts/esp32/cache/setup.sh once. `mode` as for esp32-profile.
# Profiles the demo in QEMU by its instruction cache misses, without a board;
# with cache="data", by the data cache's misses at the code that made them,
# into target/esp32/sim-<mode>-data.log.
esp32-sim-profile mode="demo" cache="instructions": (_esp32-sim-build mode)
    . "$HOME/export-{{esp32_toolchain}}.sh" && python3 scripts/esp32/sim_profile.py target/esp32/sim-{{mode}}.elf target/esp32/sim-{{mode}}{{ if cache == "data" { "-data" } else { "" } }}.log --cache {{cache}} --bootloader target/esp32-sim/xtensa-esp32s3-espidf/release/build/bootloader.bin

# Profiles the six screens of the ES3C35P's lists as esp32-sim-profile does:
# builds them one after another, then runs their QEMUs at once, a core each,
# so the set takes about as long as its slowest screen.
esp32-sim-profiles cache="instructions": (_esp32-sim-build "demo") (_esp32-sim-build "drawn") (_esp32-sim-build "composed") (_esp32-sim-build "workload") (_esp32-sim-build "dashboard") (_esp32-sim-build "wall")
    . "$HOME/export-{{esp32_toolchain}}.sh" && pids="" && for mode in demo drawn composed workload dashboard wall; do python3 scripts/esp32/sim_profile.py target/esp32/sim-$mode.elf target/esp32/sim-$mode{{ if cache == "data" { "-data" } else { "" } }}.log --cache {{cache}} --bootloader target/esp32-sim/xtensa-esp32s3-espidf/release/build/bootloader.bin > target/esp32/sim-$mode.out 2>&1 & pids="$pids $!"; done; status=0; for pid in $pids; do wait $pid || status=1; done; exit $status

_esp32-sim-build mode: _disk-guard
    . "$HOME/export-{{esp32_toolchain}}.sh" && cd {{esp32_demo}} && ESP_IDF_SDKCONFIG_DEFAULTS="sdkconfig.defaults;{{justfile_directory()}}/scripts/esp32/sdkconfig.no_hot_code" CARGO_WORKSPACE_DIR={{justfile_directory()}}/{{esp32_demo}} CARGO_TARGET_DIR={{justfile_directory()}}/target/esp32-sim python3 {{justfile_directory()}}/scripts/esp32/sdk_locked.py cargo build --release {{ if mode == "demo" { "" } else if mode == "workload" { "--features workload" } else if mode == "dashboard" { "--features dashboard" } else if mode == "paths" { "--features changing-paths" } else if mode == "moves" { "--features deep-moves" } else if mode == "wall" { "--features still-wall" } else { "--features text-" + mode } }}
    mkdir -p target/esp32 && cp target/esp32-sim/xtensa-esp32s3-espidf/release/esp32-demo target/esp32/sim-{{mode}}.elf

# Lints the ESP-IDF platform crate and the demo for the ESP32-S3.
esp32-clippy: _disk-guard
    . "$HOME/export-{{esp32_toolchain}}.sh" && cd {{esp32_demo}} && python3 {{justfile_directory()}}/scripts/esp32/sdk_locked.py cargo clippy --workspace --release -- -D warnings

# Boots the demo in QEMU until its first statistics, about 5 s in, and saves
# the virtual panel to target/esp32/qemu.png. Fails when the demo leaves
# fewer than `esp32_stack_floor` bytes of the main task's stack unused.
esp32-qemu-check: esp32-build
    python3 scripts/esp32/qemu_run.py --elf {{esp32_elf}} --partitions {{esp32_demo}}/partitions.csv --until "bytes never used" --stack-floor {{esp32_stack_floor}} --timeout 120 --screenshot target/esp32/qemu.png

# Runs the demo's busy screen (its workload feature) for 15 s on QEMU's
# classic ESP32, the chip with the least memory. Fails when the screen runs
# out of memory, panics or leaves fewer than `esp32_stack_floor` bytes of the
# main task's stack unused.
esp32-qemu-check-esp32: _disk-guard
    . "$HOME/export-{{esp32_toolchain}}.sh" && cd {{esp32_demo}} && ESP_IDF_SDKCONFIG_DEFAULTS="sdkconfig.defaults;sdkconfig.qemu_esp32" MCU=esp32 CARGO_WORKSPACE_DIR={{justfile_directory()}}/{{esp32_demo}} CARGO_TARGET_DIR={{justfile_directory()}}/target/esp32-qemu-esp32 python3 {{justfile_directory()}}/scripts/esp32/sdk_locked.py cargo build --release --target xtensa-esp32-espidf --features workload
    python3 scripts/esp32/qemu_run.py --chip esp32 --elf {{esp32_busy_elf}} --partitions {{esp32_demo}}/partitions_4mb.csv --flash-size 4mb --until "bytes never used" --until-count 3 --stack-floor {{esp32_stack_floor}} --timeout 240 --log target/esp32/qemu-esp32-workload.log

# Fails when more than 5% of a hot code list's patterns name functions that
# neither image of the two QEMU checks holds: that code runs from flash, and
# the lists want to be made again (crates/cranpose-platform/esp-idf/
# components/cranpose_hot_code/README.md). Run it after both checks.
esp32-hot-code-check:
    python3 scripts/esp32/hot_code.py --stale 5 --image {{esp32_elf}} --image {{esp32_busy_elf}} {{esp32_hot_code}}/esp32s3.ld {{esp32_hot_code}}/esp32s3.order {{esp32_hot_code}}/esp32.ld {{esp32_hot_code}}/esp32.order

# The boards' firmware checks of the main lane and the nightly.
esp32-check: esp32-clippy esp32-qemu-check esp32-qemu-check-esp32 esp32-size-budget esp32-hot-code-check

# Shows the demo on QEMU's virtual panel in a window.
esp32-qemu: esp32-build
    python3 scripts/esp32/qemu_run.py --elf {{esp32_elf}} --partitions {{esp32_demo}}/partitions.csv --window

# Lint the desktop-only backends that ship off by default: the macOS camera
# capture path, the cpal audio output device, the in-process media backend
# and the StoreKit purchase bridge.
#
# `just clippy` builds default features, and none of these are on by
# default, so their code would reach main unlinted without this. That is the
# same shape of hole `clippy-android` was added to close. Runs on any host:
# off a Mac the Apple-only backends compile away and this only proves the
# features still resolve.
#
# `robot` rides along because no default build turns it on, so this is the
# only recipe that lints the desktop shell's robot driver and its tests.
# `playbilling` rides along too: it is Android-only and compiles away on every
# other target, so there is no per-target recipe for it to join instead.
# `embed` rides along because no workspace member turns it on; the host that
# uses it, the IntelliJ plugin template, lives in its own repository.
# `global-shortcuts` and `screen-capture-desktop` ride along for the same
# reason: only applications outside the workspace turn them on.
clippy-optional-backends:
    cargo clippy -p cranpose --no-default-features --features {{optional_backend_features}} --all-targets -- -D warnings

# Lint the workspace and the optional backends in the release profile, which
# every shipped binary builds with. Every other gate builds with
# `debug_assertions` on, so code whose shape changes under
# `cfg(debug_assertions)` -- a `#[cfg(debug_assertions)]` block that was the
# only thing after an early `return`, or an `#[expect]` only the debug branch
# fulfils -- warned in every release build and in no gate.
clippy-release: _disk-guard
    cargo clippy --workspace --all-targets --release -- -D warnings
    cargo clippy -p cranpose --no-default-features --features {{optional_backend_features}} --all-targets --release -- -D warnings

# Lint the SVG image painter. `svg` is off by default and no crate in the
# workspace ever turns it on, so `just clippy` never builds `image_svg.rs`
# and `svg_painter_integration.rs` never compiles either.
clippy-svg:
    cargo clippy -p cranpose-ui --features svg --all-targets -- -D warnings

# Lint hyphenation. `text-hyphenation` is off by default and no crate in the
# workspace ever turns it on, so `just clippy` never builds it.
clippy-hyphenation:
    cargo clippy -p cranpose-ui --features text-hyphenation --all-targets -- -D warnings

# Lint the robot runners, which `just clippy` cannot reach.
#
# `cargo clippy --workspace --all-targets` silently SKIPS a target whose
# `required-features` are not enabled, and the `robot` example that holds every
# runner requires `robot-app`. Skipping is not
# an error, so the omission never surfaced: `cargo check -p desktop-app
# --examples` finishes in a fraction of a second having compiled nothing. The
# runners went unlinted from the day the feature gate was added until #575.
clippy-robot:
    cargo clippy -p desktop-app --examples --features robot-app -- -D warnings

# Lint the exact package, features and ABIs the Android build ships.
#
# `just android` runs Gradle, which does not deny warnings, so Android was the
# one shipped target with no zero-warning gate: anything behind an
# android-only `cfg` reached main unlinted. The package, `--lib`,
# `--no-default-features` and the feature list mirror what
# `CranposeAndroidPlugin` passes to `cargo ndk` (its `features` convention is
# `android,renderer-wgpu` and `defaultFeatures` is false); `--platform` is the
# demo's `minSdk`. Change them together or this stops checking what ships.
#
# Every ABI `releaseAbis` builds under CI is linted, not just arm64. The
# 32-bit ones are not redundant: `libc::timespec::tv_sec` is `i64` on
# aarch64 and `i32` on armeabi-v7a and x86, so a width assumption that is
# invisible on a 64-bit ABI is a type error on a 32-bit one. An arm64-only
# gate reported an `as i64` on that field as an unnecessary cast, and taking
# that advice would have broken the shipped 32-bit build.
#
# `missing_const_for_thread_local` is allowed here only. `thread_local!`
# expands differently per target, and the Android expansion defeats the
# lint's const detection: on the same pinned toolchain and the same source it
# fires 16 times here and never on host, including on initializers already
# written as `const {}` and on one that cannot be const at all
# (`HashMap::default()`). It stays enabled everywhere else, so a genuine
# non-const initializer is still caught by `just clippy`.
#
# The second line builds `android` with no renderer at all. Every other
# android job pairs the feature with renderer-wgpu, which is how #631 stayed
# hidden: two gates named `android` alone and reached for renderer-wgpu items,
# so a configuration the manifest offers was one no build ever tried. One
# crate, one ABI, with warnings denied: the Android host needs the renderer,
# so an item only that host uses gates on renderer-wgpu, or it is dead code
# in this build.
#
# The third line lints the Android media backend, which no in-repo app
# enables: it gathered lint errors unseen until an app turned `media` on. It
# also lints the video import, which the demo's platform crate leaves out.
#
# One ABI of each pointer width: no Android source asks for x86.
clippy-android:
    python3 scripts/ci/check_android_call_ui.py
    cargo ndk --platform 24 -t arm64-v8a -t armeabi-v7a clippy -p desktop-app-platform --lib --no-default-features --features android,renderer-wgpu -- -D warnings -A clippy::missing_const_for_thread_local
    cargo clippy --target aarch64-linux-android -p cranpose --no-default-features --features android -- -D warnings -A clippy::missing_const_for_thread_local
    cargo ndk --platform 24 -t arm64-v8a clippy -p cranpose --no-default-features --features android,renderer-wgpu,media,video,installed-fonts -- -D warnings -A clippy::missing_const_for_thread_local

# --- code quality gates -----------------------------------------------------
#
# Both gates below are scoped to the diff against `base`, not the whole
# workspace: a function or a clone already there is left alone unless this
# change touches it. See the `gate_diff` module in xtask/src/main.rs for how
# "touches" is derived from the merge base, and
# scripts/ci/code_quality_gates.toml for the thresholds. `base` defaults to
# `origin/main` so the same recipe means the same thing for a developer
# comparing a local branch and for CI comparing a pull request.

# Unit tests for the diff-scoping logic itself -- synthetic diffs and
# synthetic tool output, no git history or external tool required.
# The gates' own tests. `ci` does not name this and neither does the lint
# board: xtask is a workspace member, so `just test` already runs exactly
# these. Kept as its own recipe for running them alone while changing a gate.
test-quality-gates:
    cargo test -p xtask

# Cyclomatic complexity ceiling for functions the diff adds or modifies.
# Installs its own tool on demand, the way `typos` does -- see
# gate_diff::resolve_cargo_tool for why that install is pinned to a cargo
# path rather than trusting whatever `rust-code-analysis-cli` is on $PATH.
complexity-gate base="origin/main":
    cargo xtask complexity-gate --base {{base}}

# The wgpu forks as publishing verifies them: each from its own manifest with
# its default features, which the workspace never builds (it turns on `std`
# and a backend). `f64::fract` without `std` failed v0.9.24's publish this way.
# Runs when the diff against `base` touches `forks/`.
check-forks base="origin/main":
    #!/usr/bin/env bash
    set -euo pipefail
    if git diff --quiet "$(git merge-base HEAD {{quote(base)}})" -- forks; then
        echo "check-forks: forks/ unchanged against {{base}}"
        exit 0
    fi
    for crate in wgpu/naga wgpu/wgpu-naga-bridge wgpu/wgpu-hal wgpu/wgpu-core wgpu/wgpu basisu/basisu tiny-skia/tiny-skia; do
        cargo check --manifest-path "forks/$crate/Cargo.toml" --target-dir target/forks
    done

# The wgpu fork's own tests, the Metal backend's among them, which only a Mac
# compiles, the GL backend's, a device imported from wgpu-hal in builds with and
# without `ray-tracing`, and the text of an error in both profiles: the
# workspace leaves the forks out, so `test` runs none of them. Runs when the
# diff against `base` touches `forks/`.
test-forks base="origin/main":
    #!/usr/bin/env bash
    set -euo pipefail
    if git diff --quiet "$(git merge-base HEAD {{quote(base)}})" -- forks; then
        echo "test-forks: forks/ unchanged against {{base}}"
        exit 0
    fi
    cargo test --manifest-path forks/wgpu/wgpu-hal/Cargo.toml --features metal,gles --target-dir target/forks --lib
    for features in std,noop std,noop,ray-tracing; do
        cargo test --manifest-path forks/wgpu/wgpu/Cargo.toml --no-default-features --features "$features" --target-dir target/forks --test hal_import_ray_tracing --test hal_import_buffer_cleanup --test queue_submit_batch
    done
    for profile in dev release; do
        cargo test --manifest-path forks/wgpu/wgpu/Cargo.toml --no-default-features --features std,noop,wgsl --target-dir target/forks --profile "$profile" --test error_text
    done

# Copy-paste budget for a block the diff adds, at either end of the copy.
# Same on-demand install as above, through the same pinned-path resolver.
duplication-gate base="origin/main":
    cargo xtask duplication-gate --base {{base}}

# A function the diff adds that is only a second name for one call.
#
# Diff-based like the two above, and for the same reason: the tree still has
# some, and a gate that has to be switched off on the day it lands is not a
# gate. A `// forwards on purpose:` comment opts one out where the name is
# load-bearing -- in a composable tree an extra function is an extra
# recomposition scope, and then forwarding is the whole point. It is a comment
# rather than an attribute because `#[allow(..)]` of a lint rustc has never
# heard of is an error in its own right.
wrapper-gate base="origin/main":
    python3 scripts/ci/pointless_wrapper_gate.py --base {{base}}

# Every `thread_local!` static in the framework crates takes one of the
# process's pthread keys on Android, where bionic allows about 128 for the
# whole process and std aborts once they run out. New per-thread state goes
# into the crate's existing thread-state struct; this fails when the count of
# statics differs from the budget in xtask/src/thread_local_budget.rs.
thread-local-budget:
    cargo xtask thread-local-budget

# Counts that written rules keep low, each with a budget that only goes down:
# lines per file, `too_many_arguments` suppressions, private doc comments,
# `*_for_test` functions, `CRANPOSE_*` names in library crates, source-text
# checks in tests and the sites of each structural rule in rules/ast-grep.
# See scripts/ci/source_budgets.toml.
source-budgets:
    @command -v ast-grep >/dev/null || cargo install ast-grep --locked --version 0.51.0
    python3 scripts/ci/source_budgets.py

# Write the source budget counts that fell, for the commit that cut them.
source-budgets-lower:
    python3 scripts/ci/source_budgets.py --lower

# Licenses, bans and sources of the dependency graph, as deny.toml allows
# them. Reads Cargo.lock and the manifests, builds nothing: about 4 seconds.
deny:
    @command -v cargo-deny >/dev/null || cargo install cargo-deny --locked --version 0.20.2
    cargo deny check bans licenses sources

# The advisory database, nightly: a new advisory cannot block a merge.
deny-advisories:
    @command -v cargo-deny >/dev/null || cargo install cargo-deny --locked --version 0.20.2
    cargo deny check advisories

# Fails when `path` is over `max` bytes. The size budgets below call it on
# what their build already produced, so a check costs no build of its own.
_size-ceiling path max what:
    #!/usr/bin/env bash
    set -euo pipefail
    size=$(wc -c < {{quote(path)}} | tr -d ' ')
    if [ "$size" -gt {{max}} ]; then
      echo "size budget: the {{what}} is $size bytes, over its ceiling of {{max}}; cut what grew it, or raise the ceiling in the justfile with the reason"
      exit 1
    fi
    echo "size budget: the {{what}} is $size bytes, within {{max}}"

# The web demo's wasm after `just web`: 16.1 MiB. It was 13.3 MiB and 13.25 MiB
# before, the size of 2026-10-29 (13,784,385 bytes) and about 0.8%; the
# Backrooms tab of #2118 took the demo to about 13,923,000 bytes with its
# rooms, shader and HUD. The Performance tab of #2162 (hover, pick and
# animated charts) took it to 13,997,201 bytes. The text engine of #1961 added
# 800 KB: HarfRust shapes every script on the web and read-fonts reads every
# outline format, in place of ttf-parser's 125 KB. The Patchwork tab of #2165
# (the nine patches of the comparison's third screen) took it to 14,051,422
# bytes. The chat of that screen took it to 14,197,518 bytes: the SVG reader
# of its spinner and the GIF decoder of its picture. The Music tab took it to
# 14,480,645 bytes, about 237 KB: its composables and synth, the MIDI reader
# with its 17 KB song, and the Web Audio backend. Its two rain shaders add
# their WGSL sources, 27,026 bytes. The module took 906,317 bytes more, from
# 14,507,657 to 15,413,974, when wasm-opt kept to the features of Safari 15:
# without typed function references, its merge-similar-functions pass merges
# no function whose copies call different targets. WebKit before Safari 18
# rejects a module with those references, in every iOS browser. The scene
# store of #2158 adds about 30 KB over main's demo: the store's records, draw
# specs, layer references, reach and content hashes. The owner allowed that
# growth of 30 KB. The XR tab of #2240 took the module to 15,494,505 bytes:
# its scene, its eye cameras and the WebXR frame source. The owner asked for
# the XR tab. On 2026-11-17 two shares took the module to 16,870,975 bytes, as
# samarch builds it with wasm-opt 130, the version of CI. The merges of the
# hot path program (#2254 to #2307) and the device unlock of #2263 took it
# from 15,491,984 bytes (CI at 00019ff3e) to 15,509,856 bytes just
# before #2284. From there to the release candidate e80419469 it grew
# 1,361,119 bytes: the Explainer tab of #2284, its screens and shaders, and
# `cranpose/localization`, which #2284 turned on in the web demo, with the
# program's merges after it. The release owner allowed both shares on
# 2026-11-17 for the v0.26.0 release. The Video Playground showcase tab and
# `cranpose/video` (WebCodecs player, zero-copy GPU surface intake, HLS/DASH,
# 64-video wall, WGSL shaders; offline clips are served statically outside wasm)
# took the CI wasm-opt 130 module to 17,481,430 bytes (+610,455 bytes).
# Adding the Video Playground vertical Reels gallery (`VerticalPager` +
# `PlayerPool`), interactive `Slider` seek bar, player error/speed hooks,
# fixed-duration DASH / fMP4 HLS audio MSE support, and 8K/4K open catalog
# brought the CI module to ~17.63 MB (+149 KB after de-monomorphizing chips
# and sharing video frame intake). Subsequent merges through #2632 (clipboard,
# IME, WebKit WebGPU atlas viewport probe #2623, wheel-hover and monotone
# path fill/stroke slicing #2622/#2632) brought CI to 17,731,519 bytes
# (+14,073 bytes in #2632 over 17,717,446 at a1fe017cb). PR #2679 added
# pre-folded WebGPU Liquid Glass presets (+178 KB), build-time WebGL GLSL
# templates for all 10 built-in runtime shaders (+132 KB), and browser
# IndexedDB persistence for first-screen pipelines and kept pixels (+46 KB),
# bringing CI to 18,087,987 bytes (+356,468 bytes).
web-size-budget variant="all":
    #!/usr/bin/env bash
    set -euo pipefail
    case {{quote(variant)}} in
        all)
            just _size-ceiling "apps/desktop-demo/pkg/desktop_app_bg.wasm" "18200000" "web demo GPU wasm"
            just _size-ceiling "apps/desktop-demo/pkg/cpu/desktop_app_bg.wasm" "14500000" "web demo CPU wasm"
            ;;
        gpu)
            just _size-ceiling "apps/desktop-demo/pkg/desktop_app_bg.wasm" "18200000" "web demo GPU wasm"
            ;;
        cpu)
            just _size-ceiling "apps/desktop-demo/pkg/cpu/desktop_app_bg.wasm" "14500000" "web demo CPU wasm"
            ;;
        *)
            echo "unknown web-size-budget variant: {{variant}} (expected all, gpu, or cpu)" >&2
            exit 2
            ;;
    esac

# Fail when a built wasm module needs a WebAssembly feature past Safari 15.
# WebKit rejects such a module whole, in Safari and in every other iOS browser.
wasm-feature-floor module="":
    #!/usr/bin/env bash
    set -euo pipefail
    if [ -n {{quote(module)}} ]; then
        scripts/ci/wasm_feature_floor.sh {{quote(module)}}
    else
        scripts/ci/wasm_feature_floor.sh apps/desktop-demo/pkg/desktop_app_bg.wasm
        scripts/ci/wasm_feature_floor.sh apps/desktop-demo/pkg/cpu/desktop_app_bg.wasm
    fi

# The ESP32-S3 app image after `just esp32-build`: 3,188,656 bytes and 1%. The
# panic messages hold no path of the checkout (`trim-paths` of the demo), so
# the image has one size in every folder. The factory partition holds 8,323,072
# bytes.
esp32-size-budget:
    mkdir -p target/esp32
    . "$HOME/export-{{esp32_toolchain}}.sh" && espflash save-image --chip esp32s3 --flash-mode dio --flash-size 8mb --partition-table {{esp32_demo}}/partitions.csv {{esp32_elf}} target/esp32/app.bin
    just _size-ceiling target/esp32/app.bin 3220000 "ESP32-S3 app image"

# Each feature of the framework crates built alone, so a feature that only
# compiles beside another is found. About 12 minutes: the nightly runs it.
# Target-only features are left to their own builds.
features:
    @command -v cargo-hack >/dev/null || cargo install cargo-hack --locked --version 0.6.45
    cargo hack check --each-feature --no-dev-deps --workspace --keep-going \
      --exclude desktop-app --exclude desktop-app-platform --exclude xtask \
      --exclude coroflow-demo --exclude coroflow-demo-web --exclude coroflow-demo-android \
      --exclude cranpose-render-wgpu-shared-device-web --exclude cranpose-services-web \
      --exclude cranpose-one-text-web --exclude cranpose-effects-web \
      --exclude effect-layers-bench \
      --exclude cranpose-native-demo --exclude perf-compare-cranpose --exclude perf-data \
      --exclude-features android,ios,watchos,web,web-shell,cranpose-platform-android,cranpose-platform-web,native-windows,uri-android,uri-web,file-picker-web,preferences-web,system-theme-web,web-http,wearable,heart-rate,device-auth,device-motion,storekit,playbilling,aaudio,avaudio

# The generic functions that copy most LLVM IR into the desktop binary, the
# 40 largest. A report for the nightly summary.
llvm-lines:
    @command -v cargo-llvm-lines >/dev/null || cargo install cargo-llvm-lines --locked --version 0.4.48
    cargo llvm-lines -p desktop-app --bin desktop-app --release | head -43

# Mutation testing of the Rust lines main changed in the last day: lists the
# mutants no test caught. A nightly report, stopped after 25 minutes.
mutants-nightly:
    @command -v cargo-mutants >/dev/null || cargo install cargo-mutants --locked --version 27.1.0
    scripts/ci/mutants_since.sh "24 hours ago" 25

# Mutation testing of the Rust lines this branch changed against main: the
# mutants no test caught are changed code no test checks. Stops after the
# given minutes.
mutants-diff minutes="15":
    @command -v cargo-mutants >/dev/null || cargo install cargo-mutants --locked --version 27.1.0
    scripts/ci/mutants_since.sh origin/main {{minutes}}

# The public API each published crate the branch changed gains or loses,
# against the merge base. A report: about 30 seconds for each changed crate.
public-api-diff base="origin/main":
    @command -v cargo-public-api >/dev/null || cargo install cargo-public-api --locked --version 0.52.0
    scripts/ci/public_api_diff.sh {{base}}

# Dependencies that no code uses. Parses the sources, builds nothing: about
# 2 seconds. A dependency named only to turn on a feature goes in its
# manifest's [package.metadata.cargo-shear] ignored list, with the reason.
shear:
    @command -v cargo-shear >/dev/null || cargo install cargo-shear --locked --version 1.14.0
    cargo shear

# The modifier matrix's Cranpose and Compose halves are generated from one
# description (tools/compose-twin/matrix.toml); a hand edit to either, or a
# description changed without generating, fails here.
twin-matrix-check:
    python3 tools/compose-twin/generate_matrix.py --check

# Validate every GitHub Actions workflow file with pinned actionlint.
workflow-lint *files:
    @scripts/ci/workflow_lint.sh {{files}}

# The gates fast enough to run before every commit: what `.githooks/pre-commit`
# runs. Everything here finishes in seconds against a warm xtask build.
precommit: fmt-check typos lock-files workflow-lint complexity-gate duplication-gate wrapper-gate thread-local-budget source-budgets shear twin-matrix-check ci-contract-gates

# The gates that describe CI to itself: which scheduling class each robot
# example is in, what a parallel worker can reach, and the twenty-minute cap
# on a pull request. Under five seconds together, and in `precommit` because
# a change to one of those answers is exactly the kind that looks harmless
# and is not -- widening the load-sensitive predicate without rerunning this
# took main red.
ci-contract-gates:
    #!/usr/bin/env bash
    set -euo pipefail
    scripts/ci/in_parallel.py --jobs 6 <<'COMMANDS'
    scripts/ci/robot_scheduling_classes_test.sh
    scripts/ci/robot_worker_contract_test.sh
    scripts/ci/pr_budget_test.sh
    scripts/ci/terminate_descendants_test.sh
    scripts/ci/with_window_manager_test.sh
    scripts/ci/cancel_pr_runs_test.sh
    scripts/ci/cancel_young_main_runs_test.sh
    scripts/ci/nightly_should_run_test.sh
    scripts/ci/heavy_passed_test.sh
    scripts/ci/start_heavy_if_due_test.sh
    scripts/ci/rerun_unacquired_test.sh
    scripts/ci/hosted_packages_test.sh
    scripts/ci/provision_hosted_test.sh
    scripts/ci/download_checked_test.sh
    scripts/ci/drop_replaced_caches_test.sh
    scripts/ci/install_toolchains_test.sh
    scripts/ci/tree_memo_test.sh
    scripts/ci/so_crate_sizes_test.sh
    scripts/ci/msrv_toolchain_test.sh
    scripts/ci/release_sync_test.sh
    scripts/ci/workflow_lint_test.sh
    COMMANDS

# Check the workspace with the oldest toolchain the crates declare
# (`rust-version`), so the declared minimum stays true.
# The benchmark app (benchmarks/compose-vs-cranpose/cranpose-app), a Cargo
# project of its own that the workspace's checks do not reach: its lints and
# its tests. Nightly runs it.
bench-app-check:
    cargo clippy --manifest-path benchmarks/compose-vs-cranpose/cranpose-app/Cargo.toml --all-targets -- -D warnings
    cargo test --manifest-path benchmarks/compose-vs-cranpose/cranpose-app/Cargo.toml

# Fast static check for benchmarks/layout-parity: clippy on the standalone
# Cranpose app plus unit tests for the divergence ledger comparator.
layout-parity-check:
    cargo clippy --manifest-path benchmarks/layout-parity/cranpose-app/Cargo.toml --all-targets -- -D warnings
    python3 benchmarks/layout-parity/tests/test_compare.py

# End-to-end Compose Desktop vs Cranpose 20-zone layout atlas (1.0x and 1.75x)
# and behavioral stress suite, checked against divergences.toml. Nightly runs it.
layout-parity out="target/layout-parity": _benchmark-python layout-parity-check
    {{benchmark_python}} benchmarks/layout-parity/compare.py --run --check-ledger --out {{out}}

# The steady-frame ledger (#2247): the `malloc` and `realloc` calls, the
# blocks left live and the bytes copied a steady frame of every bench layout,
# and the still wall's start a layout node, against
# scripts/perf/steady_ledger_budget.txt. It fails when a row rises past its
# budget plus its spread (and 2% for bytes). Linux with valgrind; nightly
# runs it. `--ab BASE HEAD` prints the difference a row between two commits
# with the callgrind instructions of seven windows, reusing BASE when the host
# measured it before (`--base BASE` measures it alone); `--host H` runs that
# on H; `--repeats 3` measures the spread for the budget file.
steady-ledger *args:
    scripts/perf/steady_ledger.sh {{args}}

# Write the ledger's budgets that fell in every one of these rows files, which
# `just steady-ledger --repeats 3` leaves in target/steady-ledger.
steady-ledger-lower +rows:
    scripts/perf/steady_ledger.sh --lower scripts/perf/steady_ledger_budget.txt {{rows}}

# Arena occlusion-cut scan benchmark (#2616): mixed segments with many small
# shapes, large strokes and late large fills. Nightly runs it.
bench-occlusion-cut-scan *args:
    cargo bench -p cranpose-render-wgpu --bench occlusion_cut_scan -- {{args}}

# Stacked LiquidCard scroll and keyboard snippet scroll over glass keys (#2779).
# Nightly runs it.
bench-liquid-card-scroll *args:
    cargo bench -p cranpose-render-wgpu --bench liquid_card_scroll -- {{args}}

# Scrolled column of charts and hoverable text rows (#2576): wheel scroll
# without synthetic hover or Canvas redraws, and animated translucent curves
# without CPU coverage-mask fallback. Nightly runs it.
bench-scrolled-charts *args:
    cargo bench -p cranpose-app-shell --bench scrolled_charts -- {{args}}

# Phone-viewport touch scroll over chart cards, clickable bars and 16 lit
# Scene3d stages (#2682): zero touch hover, scroll claim Cancel stopping child
# Move delivery, and off-screen 3D scene scrolling. Nightly runs it.
bench-touch-scroll *args:
    cargo bench -p cranpose-app-shell --bench touch_scroll_charts_and_scenes -- {{args}}

# Touch scroll inside the real Explainer tab (Paint and Silk sections, #2682).
# Nightly runs it.
bench-explainer-scroll *args:
    cargo bench -p desktop-app --bench explainer_scroll -- {{args}}

# Full repaint and resize upload/draw budget on the real still wall at tier 20 (#2192).
# Nightly runs it.
bench-wall-full-repaint *args:
    cargo bench -p desktop-app --bench wall_full_repaint -- {{args}}

# Minimal single-node per-frame submit overhead and Callgrind instruction gate (#2192):
# checks draws/uploads and gates the Ir/frame of the measured frames, every
# object counted less the allocator calls, and their frees against
# scripts/perf/minimal_submit_budget.txt. Linux with valgrind; nightly runs it.
minimal-submit-gate *args:
    scripts/perf/minimal_submit_gate.sh {{args}}

# Build the native many-effect-layers launch bench (#2513).
build-effect-launch:
    cargo build --locked --release -p effect-layers-bench --features renderer-wgpu --bin effect-layers-launch

# Many-effect-layers launch pass count and footprint gate (#2513) for Linux and macOS.
# Measures separate cold (`first`) and warm (`second`) launches against
# scripts/perf/effect_launch_budget.txt. Nightly runs it.
effect-launch-gate output="target/effect-launch" *args: build-effect-launch
    python3 scripts/perf/effect_launch_gate.py run-native --binary "${CARGO_TARGET_DIR:-target}/release/effect-layers-launch" --output {{quote(output)}} {{args}}

# Build what `lone-gates` measures.
build-lone-gates: build-effect-launch
    scripts/perf/minimal_submit_gate.sh --build

# The submit gate and the launch gate, which need the host for themselves: both
# in one hold of its exclusive lock, for a second one may wait an hour. Nightly
# runs it.
lone-gates:
    #!/usr/bin/env bash
    set -euo pipefail
    status=0
    just minimal-submit-gate || status=1
    just effect-launch-gate || status=1
    exit "$status"

# Windows variant of `effect-launch-gate` (#2513). Runtime matrix runs it nightly.
effect-launch-windows output="target/effect-launch" *args:
    python scripts/ci/with_github_curl_auth.py -- cargo build --locked --release -p effect-layers-bench --features renderer-wgpu --bin effect-layers-launch
    python scripts/perf/effect_launch_gate.py run-native --platform windows-dx12 --binary target/release/effect-layers-launch.exe --output {{quote(output)}} {{args}}

# Build the iOS simulator binary of the many-effect-layers launch bench (#2513).
build-effect-launch-ios-sim output:
    #!/usr/bin/env bash
    set -euo pipefail
    sdk="$(xcrun --sdk iphonesimulator --show-sdk-path)"
    SDKROOT="$sdk" IPHONEOS_DEPLOYMENT_TARGET=15.0 \
        cargo build --locked --release --target aarch64-apple-ios-sim \
            -p effect-layers-bench --features renderer-wgpu --bin effect-layers-launch
    mkdir -p "$(dirname {{quote(output)}})"
    cp "${CARGO_TARGET_DIR:-target}/aarch64-apple-ios-sim/release/effect-layers-launch" {{quote(output)}}

# Run the prebuilt iOS simulator many-effect-layers launch bench in an isolated device set (#2513).
effect-launch-ios-sim binary output="target/ios/evidence/effect-launch" *args:
    python3 scripts/perf/effect_launch_gate.py run-native --platform ios-sim-metal --ios-sim --binary {{quote(binary)}} --output {{quote(output)}} {{args}}

# Build the Android binary of the many-effect-layers launch bench (#2513).
build-effect-launch-android output abi="x86_64":
    #!/usr/bin/env bash
    set -euo pipefail
    case "{{abi}}" in
        x86_64)
            triple="x86_64-linux-android"
            clang_prefix="x86_64-linux-android24-clang"
            env_key="X86_64_LINUX_ANDROID"
            cc_key="x86_64_linux_android"
            ;;
        arm64-v8a|aarch64)
            triple="aarch64-linux-android"
            clang_prefix="aarch64-linux-android24-clang"
            env_key="AARCH64_LINUX_ANDROID"
            cc_key="aarch64_linux_android"
            ;;
        *)
            echo "unsupported Android ABI: {{abi}} (expected x86_64 or arm64-v8a)" >&2
            exit 2
            ;;
    esac
    ndk="${ANDROID_NDK_HOME:-}"
    if [[ -z "$ndk" ]]; then
        sdk="${ANDROID_SDK_ROOT:-${ANDROID_HOME:-$HOME/Library/Android/sdk}}"
        ndk="$(ls -d "$sdk/ndk/"* 2>/dev/null | sort -V | tail -1 || true)"
    fi
    test -d "$ndk" || { echo "Android NDK not found (set ANDROID_NDK_HOME)" >&2; exit 2; }
    case "$(uname -s)" in
        Darwin) host_tag="darwin-x86_64" ;;
        Linux) host_tag="linux-x86_64" ;;
        *) echo "unsupported host OS for NDK build: $(uname -s)" >&2; exit 2 ;;
    esac
    bin_dir="$ndk/toolchains/llvm/prebuilt/$host_tag/bin"
    env "CARGO_TARGET_${env_key}_LINKER=$bin_dir/$clang_prefix" \
        "CC_${cc_key}=$bin_dir/$clang_prefix" \
        "AR_${cc_key}=$bin_dir/llvm-ar" \
        cargo build --locked --release --target "$triple" \
            -p effect-layers-bench --features backend-gles --bin effect-layers-launch
    mkdir -p "$(dirname {{quote(output)}})"
    cp "${CARGO_TARGET_DIR:-target}/$triple/release/effect-layers-launch" {{quote(output)}}

# Run the prebuilt Android many-effect-layers launch bench over adb against its budget (#2513).
effect-launch-android binary serial output *args:
    python3 scripts/perf/effect_launch_gate.py run-native --platform android-emu --binary {{quote(binary)}} --android-serial {{quote(serial)}} --output {{quote(output)}} {{args}}

# Build the standalone wasm many-effect-layers launch bench into `output` (#2513).
build-effect-launch-web output: _disk-guard
    #!/usr/bin/env bash
    set -euo pipefail
    mkdir -p {{quote(output)}}
    cp apps/effect-layers-bench/web/index.html {{quote(output)}}/index.html
    CARGO_PROFILE_RELEASE_OPT_LEVEL="${CARGO_PROFILE_RELEASE_OPT_LEVEL:-z}" \
    CARGO_PROFILE_RELEASE_LTO="${CARGO_PROFILE_RELEASE_LTO:-thin}" \
    CARGO_PROFILE_RELEASE_CODEGEN_UNITS="${CARGO_PROFILE_RELEASE_CODEGEN_UNITS:-16}" \
    WASM_PACK_SKIP_UPDATE_CHECK=1 WASM_PACK_DISABLE_UPDATE_CHECK=1 \
        wasm-pack --log-level error build --release --target web \
            --out-dir {{quote(output)}}/pkg apps/effect-layers-bench \
            -- --locked --no-default-features --features web

# Run the standalone wasm many-effect-layers launch bench and gate WebGPU or WebGL2 (#2513).
# Pass a prebuilt `site` from `just build-effect-launch-web` to avoid rebuilding wasm twice.
effect-launch-web backend output site="" *args: _disk-guard
    #!/usr/bin/env bash
    set -euo pipefail
    case "{{backend}}" in
        webgpu|webgl) ;;
        *) echo "unsupported web backend: {{backend}} (expected webgpu or webgl)" >&2; exit 2 ;;
    esac
    stage={{quote(site)}}
    if [[ -z "$stage" ]]; then
        stage="$(mktemp -d "${TMPDIR:-/tmp}/effect-launch-web.XXXXXX")"
        trap 'rm -rf "$stage"' EXIT
        just build-effect-launch-web "$stage"
    fi
    launch() {
        python3 scripts/a11y/web_robot.py --check "effect-launch-{{backend}}" --site "$stage" --output {{quote(output)}} \
            && python3 scripts/perf/effect_launch_gate.py check-report {{quote(output)}}/report.json --rows-out {{quote(output)}}/rows.txt {{args}}
    }
    # The browser can keep more memory while other programs take the
    # processor. A page that grew fails both runs.
    if ! launch; then
        echo "effect-launch-web: the check failed, so the page runs once more"
        mv {{quote(output)}} {{quote(output)}}"-first"
        launch
    fi

# The WebGPU and the WebGL2 launch gate, for one hold of the host's exclusive lock.
effect-launch-web-both output site:
    #!/usr/bin/env bash
    set -euo pipefail
    status=0
    for backend in webgpu webgl; do
        just effect-launch-web "$backend" {{quote(output)}}"-$backend" {{quote(site)}} || status=1
    done
    exit "$status"

# Build the watchOS simulator CPU framebuffer many-effect-layers launch bench (#2513).
build-effect-launch-watchos:
    #!/usr/bin/env bash
    set -euo pipefail
    scripts/ci/rustup_locked.sh target add aarch64-apple-watchos-sim
    sdk="$(xcrun --sdk watchsimulator --show-sdk-path)"
    SDKROOT="$sdk" WATCHOS_DEPLOYMENT_TARGET=10.0 \
        cargo build --locked --release --target aarch64-apple-watchos-sim \
            -p effect-layers-bench --features renderer-pixels --bin effect-layers-launch-pixels

# Build and run the watchOS simulator CPU framebuffer many-effect-layers launch gate (#2513).
effect-launch-watchos output="target/watchos/evidence/effect-launch" *args: build-effect-launch-watchos
    python3 scripts/perf/effect_launch_gate.py run-native \
        --platform watchos-sim-pixels --watchos-sim \
        --binary "${CARGO_TARGET_DIR:-target}/aarch64-apple-watchos-sim/release/effect-layers-launch-pixels" \
        --output {{quote(output)}} {{args}}

# Video playback steady-frame 0-allocation and 100-swipe vertical feed memory gate.
test-player-memory:
    cargo test --locked --profile ci -p cranpose --features desktop,renderer-wgpu,video --test player_memory -- --nocapture

# Live Linux VA-API DMABUF + FFmpeg zero-copy Player e2e (MP4 TTFF, seek, HLS headers, HDR PQ/HLG).
test-video-linux:
    cargo test --locked --profile ci -p cranpose --features desktop,renderer-wgpu,video --test linux_player -- --nocapture

# The shop app benchmark's Everbloom app (benchmarks/shopbench), a Cargo
# project of its own: Everbloom.app for an iPhone, or for the Simulator with
# target=aarch64-apple-ios-sim. CODESIGN_IDENTITY and PROVISIONING_PROFILE
# sign it for a device.
shopbench-ios target="aarch64-apple-ios":
    benchmarks/shopbench/ios/build-app.sh {{target}}

msrv-check:
    #!/usr/bin/env bash
    set -euo pipefail
    msrv="$(sed -n '/^\[workspace.package\]/,/^\[/s/^rust-version = "\(.*\)"/\1/p' Cargo.toml)"
    scripts/ci/rustup_locked.sh toolchain install "$msrv" --profile minimal
    cargo "+$msrv" check --workspace --all-targets --locked

# Point git at the repository's hooks. Once per clone.
hooks:
    git config core.hooksPath .githooks

# --- test ------------------------------------------------------------------

# `--profile ci` keeps the line tables of dependencies that the local dev
# profile strips, so a backtrace from a failing gate is readable.

# The workspace test suite.
#
# `--no-fail-fast` because nextest otherwise stops at the first failing test,
# and everything after it reports nothing. On samarch-1 that is not
# hypothetical: `cranpose-render-wgpu`'s `pass_timing_report` tests can segfault
# from an environmental GPU fault; nextest runs every test in its own process,
# so the crash fails that test alone, but without this flag the rest of the run
# silently never executes while the gate reports one failure. The same shape as
# a step that stops its job -- one problem hides the rest, and the fix costs a
# full second run to find the second one.
#
# On a Mac the GPU tests run one at a time (.config/nextest.toml) and leave the
# other cores idle for minutes, so what needs no GPU builds and runs beside
# the workspace's tests.
#
# `launch_counting` needs the bench's own feature, which changes no other
# crate of the workspace build. A build of the bench alone compiles the
# renderer again.
#
# cargo runs one build at a time in a target directory. The build of the doc
# tests compiles only the libraries, one after another. While it came first,
# 180 test binaries waited 90 s for it and ten of twelve cores idled. So the
# test binaries build first, and the doc tests start beside their run.
test: _disk-guard
    scripts/ci/side_by_side.sh -- \
        cargo nextest run --cargo-profile release-tests -p cranpose-core --no-fail-fast -- \
        just _test-workspace

workspace-tests := "--workspace --features effect-layers-bench/renderer-wgpu,cranpose-render-pixels/installed-fonts,cranpose-app-shell/installed-fonts"

_test-workspace:
    cargo nextest run --cargo-profile ci {{workspace-tests}} --no-run
    scripts/ci/side_by_side.sh -- \
        cargo test --profile ci {{workspace-tests}} --exclude desktop-app-platform --doc -- \
        cargo nextest run --cargo-profile ci {{workspace-tests}} --no-fail-fast

# Feature permutations that the default build does not cover. The workspace
# build turns on the desktop features of `cranpose`, so `cranpose` on its own
# default features is one of them.
test-ide:
    cargo test --profile ci -p cranpose-core --features inspection
    cargo test --release -p cranpose-core --features inspection --test integration recomposition_inspection
    cargo test --profile ci -p cranpose-macros preview_tests::
    cargo test --profile ci -p cranpose --no-default-features --features desktop,preview -- embed::tests:: inspection::tests:: recomposition_inspection preview::tests:: desktop_launcher_uses_embed_endpoint_before_event_loop

test-features: test-watchos test-localization test-features-ui test-features-platform

test-features-ui:
    cargo test --profile ci -p cranpose-core --features std-hash
    cargo test --profile ci -p cranpose-core --features fixed-hash-seed --test integration fixed_hash_seed
    cargo test --profile ci -p cranpose-core --features internal
    cargo test --profile ci -p cranpose-core --features host-timers --test integration host_timers
    cargo clippy -p cranpose-core --all-targets --features host-timers -- -D warnings
    cargo test --profile ci -p cranpose-ui --features svg
    cargo test --profile ci -p cranpose-ui --features text-hyphenation
    cargo test --profile ci -p cranpose-text --features hyphenation --test text_engine --test allocations hyphenation
    cargo clippy -p cranpose-text -p cranpose-ui --all-targets --features cranpose-text/hyphenation,cranpose-ui/text-hyphenation -- -D warnings
    cargo test --profile ci -p cranpose-ui --features southeast-asian-line-breaks --test integration thai_line_breaks
    cargo clippy -p cranpose-ui --all-targets --features southeast-asian-line-breaks -- -D warnings
    cargo test --profile ci -p cranpose-text --features whole-advances --test text_engine advance_rounding
    cargo test --profile ci -p cranpose-ui --features whole-advances --test integration static_text_advances
    cargo clippy -p cranpose-text -p cranpose-ui --all-targets --features cranpose-text/whole-advances,cranpose-ui/whole-advances -- -D warnings
    cargo test --profile ci -p cranpose-text --features japanese-phrase-line-breaks --test text_engine line_break

test-features-platform:
    # The pixel host alone builds the scene store without window damage.
    cargo test --profile ci -p cranpose-render-pixels
    cargo test --profile ci -p cranpose-render-common --features color-glyphs --test integration color_glyphs
    cargo test --profile ci -p cranpose-render-wgpu --features color-glyphs --test integration text_images_in_a_list
    cargo clippy -p cranpose-render-common --all-targets --features color-glyphs -- -D warnings
    cargo test --profile ci -p cranpose-render-common --features font-hinting --test integration font_hinting
    cargo test --profile ci -p cranpose-render-wgpu --features font-hinting --test integration font_hinting
    cargo clippy -p cranpose-text -p cranpose-render-common -p cranpose-render-wgpu --all-targets --features cranpose-text/font-hinting,cranpose-render-common/font-hinting,cranpose-render-wgpu/font-hinting -- -D warnings
    cargo test --profile ci -p cranpose-render-pixels --features installed-fonts,cranpose-app-shell/installed-fonts --test installed_fonts --test system_fallback -- --test-threads=1
    cargo test --profile ci -p cranpose-render-wgpu --features installed-fonts,cranpose-app-shell/installed-fonts --test installed_fonts
    cargo clippy -p cranpose-render-pixels -p cranpose-render-wgpu --all-targets --features cranpose-render-pixels/installed-fonts,cranpose-render-wgpu/installed-fonts,cranpose-app-shell/installed-fonts -- -D warnings
    cargo clippy -p cranpose --features installed-fonts -- -D warnings
    cargo test --profile ci -p cranpose
    cargo clippy -p cranpose --no-default-features --features webview -- -D warnings
    cargo test --profile ci -p cranpose --no-default-features --features embed
    cargo test --profile ci -p cranpose --no-default-features --features desktop,renderer-wgpu,camera-desktop,robot,audio-desktop,media,storekit,playbilling,video
    cargo test --profile ci -p cranpose-services --features image-loading,http-native --test integration image_loading
    cargo test --profile ci -p cranpose-services --features storage-space --lib storage
    cargo test --profile ci -p cranpose-testing --features image-loading --test integration async_image
    cargo clippy -p cranpose-services --all-targets --features image-loading,http-native -- -D warnings
    cargo clippy -p cranpose-services --target wasm32-unknown-unknown --features image-loading,web-http -- -D warnings

# Localization contracts, embedded catalogs, optional feature, and public UI integration.
test-localization: check-localization
    cargo test --profile ci -p cranpose --no-default-features --features localization --test integration system_languages
    cargo test --profile ci -p cranpose-localization --features tooling,formatting
    cargo test --profile ci -p cranpose-ui --features localization
    cargo test --profile ci -p cranpose-liquid --features localization
    cargo test --profile ci -p cranpose-liquid --features localization-formatting --test integration date_picker
    cargo test --profile ci -p cranpose-liquid --features localization-formatting --test integration time_picker
    cargo test --profile ci -p cranpose-fonts --all-features

# Compile and lint both localization-enabled and ordinary consumers.
check-localization:
    cargo clippy -p cranpose-localization -p cranpose-ui -p cranpose-liquid -p cranpose-fonts --all-targets --features cranpose-localization/tooling,cranpose-ui/localization-formatting,cranpose-liquid/localization-formatting,cranpose-fonts/arabic,cranpose-fonts/devanagari,cranpose-fonts/cjk -- -D warnings
    cargo check -p cranpose-ui --no-default-features
    cargo check -p cranpose --example localization --features desktop,renderer-wgpu,localization
    cargo run -p cranpose-localization --features tooling --bin cranpose-l10n -- check --catalogs crates/cranpose-ui/locales --fallback en
    cargo run -p cranpose-localization --features tooling --bin cranpose-l10n -- check --catalogs crates/cranpose/examples/localization/locales --fallback en

# Diagnostic CPU benchmark; mobile acceptance still uses the physical-device protocol.
bench-localization:
    cargo bench -p cranpose-ui --features localization --bench localization

# The docs-only trigger filter that lets the heavy jobs skip a prose diff.
# A wrong answer there disables the robot suite silently, so the predicate is
# pinned by the same gate that runs everywhere else.
test-ci-filters:
    scripts/ci/docs_only_change_test.sh

# run_robot_test.sh's example discovery: which robot_*.rs files it asks
# cargo to build. A wrong answer there either drops a robot test silently or
# demands a binary cargo never builds and fails the whole suite -- see
# scripts/ci/robot_test_discovery_test.sh for the outage that predicate once
# caused.
test-robot-discovery:
    scripts/ci/robot_test_discovery_test.sh

_benchmark-python:
    test -x {{benchmark_python}} || python3 -m venv target/python-benchmark
    {{benchmark_python}} -m pip install --disable-pip-version-check --requirement scripts/android_benchmark_requirements.txt

# The shell helpers agents run by hand, pinned so they cannot rot.
test-shell-helpers: _benchmark-python ci-contract-gates
    #!/usr/bin/env bash
    set -euo pipefail
    # The longest go first: one that starts late runs on alone.
    scripts/ci/in_parallel.py --jobs 6 <<'COMMANDS'
    python3 benchmarks/compose-vs-cranpose/tests/test_linux_cli.py
    {{benchmark_python}} benchmarks/compose-vs-cranpose/tests/test_parity_compare.py
    python3 scripts/perf/tests/test_effect_launch_gate.py
    python3 scripts/ci/tests/test_host_lock.py
    python3 scripts/ci/tests/test_rustup_lock.py
    python3 scripts/ci/tests/test_wasm_feature_floor.py
    python3 scripts/ci/tests/test_side_by_side.py
    python3 scripts/ci/tests/test_content_times.py
    python3 scripts/ci/tests/test_in_parallel.py
    python3 scripts/ci/tests/test_with_github_curl_auth.py
    python3 scripts/ci/tests/test_run_mac_runner.py
    python3 benchmarks/layout-parity/tests/test_compare.py
    scripts/ci/clippy_budget_test.sh
    scripts/ci/source_budgets_test.sh
    bash scripts/ci/sccache_lifetime_test.sh
    bash scripts/ci/start_sccache_test.sh
    bash scripts/dev_build_common_test.sh
    scripts/wait_until_quiet_test.sh
    scripts/dev/target_gc_test.sh
    scripts/dev/disk_guard_test.sh
    scripts/ci/trim_ci_target_test.sh
    scripts/ci/keep_target_test.sh
    scripts/dev/worktree_done_test.sh
    node scripts/web/embed_first_screen_test.mjs
    scripts/dev/stale_worktrees_test.sh
    python3 scripts/dev/move_inline_tests_test.py
    scripts/ci/commit_msg_hook_test.sh
    {{benchmark_python}} scripts/android_benchmark_test.py
    {{benchmark_python}} scripts/android_visual_contract_test.py
    python3 scripts/perf_report_test.py
    python3 scripts/native_bindings_test.py
    scripts/perf/steady_ledger_test.sh
    scripts/perf/ledger_ab_test.sh
    scripts/perf/minimal_submit_gate_test.sh
    python3 benchmarks/compose-vs-cranpose/tests/test_surfaceflinger_report.py
    python3 benchmarks/compose-vs-cranpose/tests/test_first_content.py
    python3 benchmarks/compose-vs-cranpose/tests/test_clock_samples.py
    python3 benchmarks/compose-vs-cranpose/tests/test_run_samples.py
    python3 benchmarks/compose-vs-cranpose/tests/test_memory_readings.py
    python3 benchmarks/compose-vs-cranpose/tests/test_ab_decisions.py
    python3 benchmarks/compose-vs-cranpose/tests/test_desktop_accounting.py
    python3 benchmarks/compose-vs-cranpose/tests/test_cpu_counters.py
    python3 benchmarks/compose-vs-cranpose/tests/test_desktop_replay.py
    python3 benchmarks/compose-vs-cranpose/tests/test_linux_mangohud.py
    cargo test --manifest-path benchmarks/compose-vs-cranpose/perf-data/Cargo.toml
    python3 scripts/esp32/board_ab_test.py
    python3 scripts/esp32/board_run_test.py
    python3 scripts/esp32/hot_code_test.py
    python3 scripts/esp32/nightly_test.py
    python3 scripts/esp32/qemu_run_test.py
    python3 scripts/esp32/release_ab_test.py
    python3 scripts/esp32/sdk_locked_test.py
    python3 benchmarks/compose-vs-cranpose/tests/test_display_state.py
    python3 benchmarks/compose-vs-cranpose/tests/test_adb_recovery.py
    python3 benchmarks/compose-vs-cranpose/tests/test_chrome_first_run.py
    python3 benchmarks/compose-vs-cranpose/tests/test_browser_server.py
    python3 benchmarks/compose-vs-cranpose/tests/test_page_record_in_chrome.py
    python3 benchmarks/compose-vs-cranpose/tests/test_browser_tiers.py
    python3 benchmarks/compose-vs-cranpose/tests/test_shared_apks.py
    python3 benchmarks/compose-vs-cranpose/tests/test_starts.py
    python3 benchmarks/compose-vs-cranpose/tests/test_accessibility_state.py
    python3 benchmarks/compose-vs-cranpose/tests/test_present_clock.py
    python3 benchmarks/compose-vs-cranpose/tests/test_android_span.py
    python3 benchmarks/compose-vs-cranpose/tests/test_window_launch.py
    python3 benchmarks/compose-vs-cranpose/tests/test_window_titles.py
    python3 benchmarks/compose-vs-cranpose/tests/test_release_tree.py
    python3 benchmarks/compose-vs-cranpose/tests/test_git_pins.py
    python3 benchmarks/compose-vs-cranpose/tests/test_bump_resolve.py
    {{benchmark_python}} benchmarks/compose-vs-cranpose/tests/test_pictures.py
    python3 scripts/perf/tests/test_publish.py
    python3 scripts/perf/release_tag_test.py
    python3 scripts/perf/nightly_test.py
    python3 scripts/perf/adreno_start_test.py
    python3 scripts/perf/report_test.py
    python3 scripts/perf/drift_test.py
    python3 scripts/perf/propose_versions_test.py
    COMMANDS

# Covers the shared/exclusive lock that keeps builds off the machine while a
# measurement runs, and the turnstile that keeps a stream of builds from
# starving that measurement. It drives the real scripts against a private
# lock pair under a scratch directory, so a run here cannot disturb -- or be
# disturbed by -- a job actually holding the machine's lock.

# The host capacity lock's own suite; `test-shell-helpers` runs it too.
test-host-lock:
    python3 scripts/ci/tests/test_host_lock.py

# Every `just <recipe>` this repo's rust.yml invokes, checked against `ci`
# and `ci-full`'s own dependency graph in this file. `clippy-wasm` reached
# main unlinted (#593) because `wasm-build` gated every pull request on it
# while `ci` -- documented as "what a pull request is gated on" -- did not
# contain it, so no local command could have caught the break before it
# reached main. This is the property behind that instance, not a fix for it
# alone: it fails on any future recipe CI runs that `ci`/`ci-full` cannot
# reach, not just this one.
# `robot-gpu` and `robot-captures` partition the robot suite. Nothing made
# the two lists agree, so an example dropped from one and not added to the
# other would stop running anywhere without a gate going red.
test-robot-suite-partition:
    cargo xtask robot-suite-partition

test-ci-gate-reachability:
    cargo xtask ci-gate-reachability

# Each crate links its integration tests into one binary, and every robot runner
# is a module of the one `robot` binary; a test file left out of its
# tests/integration.rs, or a runner left out of the runners! table, would
# compile and run nothing.
test-layout:
    cargo xtask test-layout

# The rules that each guard a past failure of a CI board or an Android
# bridge, read from the parsed workflows and manifests and the Java sources.
platform-contracts:
    cargo xtask platform-contracts

# The deterministic slot-table model check, at the frame count CI uses.
test-property:
    cargo test --profile ci -p cranpose-core deterministic_model_render_frames_match_slot_table

# The same check at stress depth: release codegen and 10k frames.
test-property-stress frames="10000":
    CRANPOSE_SLOT_MODEL_STRESS_FRAMES={{frames}} cargo test --release -p cranpose-core deterministic_model_render_frames_match_slot_table -- --nocapture

# A broken intra-doc link is a broken published page. `--all-features` so the
# feature-gated APIs are covered here too, not just the default set.

# The demo apps are excluded: `desktop-app` and `desktop-app-platform` both
# build a lib called `desktop_app`, so rustdoc writes them to the same path and
# refuses. They are demos, not published API, so the gate loses nothing.
documented_crates := "--no-deps --workspace --all-features --exclude desktop-app --exclude desktop-app-platform --exclude effect-layers-bench --exclude xtask"

# It writes no page. rustdoc joins the search index of all crates in one folder,
# one crate after the other: that took 16 s for each of 52 crates.

# Check the docs of the published crates, denying every rustdoc warning.
doc:
    RUSTDOCFLAGS="-D warnings --emit=dep-info" cargo doc --keep-going {{documented_crates}}

# Open the docs locally.
doc-open:
    RUSTDOCFLAGS="-D warnings" cargo doc {{documented_crates}} --open

# --- architecture budgets --------------------------------------------------

# Check that every crate still builds with no features on.
featureless:
    cargo build --workspace --no-default-features
    cargo check -p cranpose-platform-desktop-winit --no-default-features --features x11
    cargo check -p cranpose-platform-desktop-winit --no-default-features --features wayland
    cargo check -p cranpose --no-default-features
    cargo check -p cranpose-app-shell --no-default-features
    cargo check -p cranpose-testing --no-default-features
    cargo check -p cranpose-testing --all-features
    cargo check --workspace --all-features

# Duplicate-dependency budget, resolved for every shipped target so the
# verdict is identical on every host. Any duplicate version family must either
# be collapsed or recorded as upstream debt in xtask; stale debt entries fail
# the gate too.
dep-budget:
    cargo xtask dependency-budget --explain

# Desktop binary size ceiling, measured against the isolated demo.
# 16 MiB rather than 15 because the per-pass GPU timestamp profiler and its
# scene diagnostics (+84,440 bytes) do not fit under 15 -- runtime-gated but
# compiled in, the same property-backed-toggle shape every other shipped
# instrument uses.
#
# No measurement is quoted here on purpose. A byte count in prose reads like a
# live reading of main long after it stopped being one, and one quoted here
# was still being compared against months later, which is how a change that
# actually moved the binary by 119,576 bytes first got reported as 16,720.
# Run the recipe for the current number.
size-budget:
    scripts/ci/with_host_lock.sh --shared \
      cargo xtask binary-size --manifest-path apps/isolated-demo/Cargo.toml --package isolated-demo --bin isolated-demo --profile release-small --patch-workspace-cranpose --max-bytes 16777216

# Spell-check prose and identifiers. Runs in about a tenth of a second; the
# domain-term allowlist is in _typos.toml.

# Spell-check the repository.
#
# Installed on demand, the way the workflow provisions sccache and just. A
# gate that assumes a tool is already on the machine is a gate that passes or
# fails on which machine ran it: this one failed on a self-hosted mac with
# `typos: command not found` while passing everywhere the tool happened to be
# installed.
typos:
    @command -v typos >/dev/null || cargo install typos-cli --locked
    typos

# Workspace, lockfile and isolated-demo versions must agree.
versions:
    cargo xtask versions
    cargo xtask publish-order > /dev/null

# The lock files of the benchmark apps and the demos name every dependency of
# the crates that they build: eight seconds, one when nothing is to download.
lock-files:
    scripts/ci/lock_files_current.sh

# Everything the architecture-budget job enforces.
# This is the heavy job on the machine the robot suite measures on --
# `featureless` alone builds the workspace three ways -- so it takes the
# shared side of the host lock for its whole run rather than per recipe.

# Every architecture budget.
budgets:
    scripts/ci/with_host_lock.sh --shared just budgets-here

# The budgets themselves, once `budgets` holds the host lock.
budgets-here: featureless dep-budget size-budget

# --- builds ----------------------------------------------------------------

# Its default features already select the desktop platform and the wgpu
# renderer, so no --features is needed.

# Run the workspace demo.
run:
    cargo run -p desktop-app

# Run the starter template that depends only on published crates.
run-isolated:
    cargo run --manifest-path apps/isolated-demo/Cargo.toml --features desktop,renderer-wgpu

# Always `--release`: the unoptimised path skips the wasm size budget entirely,
# so a "passing" fast build proves nothing that CI actually checks.

# Build the web demo (`all`, `gpu`, or `cpu`).
web variant="all": _disk-guard
    #!/usr/bin/env bash
    set -euo pipefail
    case {{quote(variant)}} in
        all) args=(--release) ;;
        gpu) args=(--release --gpu-only) ;;
        cpu) args=(--release --cpu-only) ;;
        *) echo "unknown web variant: {{variant}} (expected all, gpu, or cpu)" >&2; exit 2 ;;
    esac
    scripts/ci/with_host_lock.sh --shared apps/desktop-demo/build-web.sh "${args[@]}"

# Build the starter template for web from the published crates.
web-isolated:
    CARGO_TARGET_DIR={{quote(web_isolated_target)}} apps/isolated-demo/build-web.sh

# Build the starter template for web and let its page ask for the module early,
# as a packaged app does. Check in headless Chrome that the page asks once, that
# it finds the code compiled at an earlier visit and that it draws its texts.
web-isolated-check output: web-isolated
    #!/usr/bin/env bash
    set -euo pipefail
    stage="$(mktemp -d "${TMPDIR:-/tmp}/web-isolated.XXXXXX")"
    trap 'rm -rf "$stage"' EXIT
    cp -R apps/isolated-demo/index.html apps/isolated-demo/pkg "$stage"
    scripts/web/request_early.sh . "$stage/index.html" "$stage/pkg/isolated_demo_bg.wasm"
    python3 scripts/a11y/web_robot.py --check page-text --site "$stage" --output {{quote(output)}}
    python3 scripts/a11y/web_robot.py --check early-request --site "$stage" --output {{quote(output / "early-request")}}

test-web-accessibility url:
    node scripts/a11y/web-page-check.mjs {{quote(url)}}

robot-accessibility-web site output:
    python3 scripts/a11y/web_robot.py --site {{quote(site)}} --output {{quote(output)}}

# naga accepts WGSL that Chrome's compiler rejects, and only a browser on WebGPU
# sees it. `site` is the output of apps/desktop-demo/package-web.sh; the check
# fails on a GPU validation error, a panic or a blank page.
# Open every page of a packaged web demo on WebGPU in headless Chrome.
web-webgpu-smoke site output:
    python3 scripts/a11y/web_robot.py --check webgpu --site {{quote(site)}} --output {{quote(output)}}

# The same pages on WebGL2, which phones without WebGPU use.
web-webgl-smoke site output:
    python3 scripts/a11y/web_robot.py --check webgl --site {{quote(site)}} --output {{quote(output)}}

# Press Play on the Music tab of a packaged web demo in headless Chrome, muted,
# and check the page schedules the piece through Web Audio.
web-music-check site output:
    python3 scripts/a11y/web_robot.py --check music --site {{quote(site)}} --output {{quote(output)}}

# Touch-drag over a Performance tab chart, a Performance tab bar and the
# Explainer tab in a phone-sized headless Chrome viewport, holding rAF frame
# times under budget (#2682).
web-touch-scroll-check site output:
    python3 scripts/a11y/web_robot.py --check touch-scroll --site {{quote(site)}} --output {{quote(output)}}

# Open a packaged web demo in headless Chrome across boot-failure and CPU
# fallback paths: Lockdown Mode (no WebAssembly), noscript, no-GPU CPU 2D
# canvas fallback, forced GPU backend errors, and native-vs-browser CPU
# frame-hash parity. Then put a newer release of the demo on the server between
# two visits. Last, open the demo's GPU module from a document that asks early
# for it and for the files of its first screen, as a packaged app's does.
web-boot-check site output:
    #!/usr/bin/env bash
    set -euo pipefail
    python3 scripts/a11y/web_robot.py --check boot --site {{quote(site)}} --output {{quote(output)}}
    python3 scripts/a11y/web_robot.py --check page-releases --site {{quote(site)}} --output {{quote(output / "page-releases")}}
    stage="$(mktemp -d "${TMPDIR:-/tmp}/web-boot.XXXXXX")"
    trap 'rm -rf "$stage"' EXIT
    cp scripts/a11y/tests/early-links.html "$stage/index.html"
    links="$(ls {{quote(site)}}/assets/*/first_screen_glsl.txt)"
    cp -R "$(dirname "$links")" "$stage/pkg"
    scripts/web/request_early.sh . "$stage/index.html" "$stage/pkg/desktop_app_bg.wasm" "$stage/pkg/$(basename "$links")" "$stage/pkg/first_screen_webgpu.json"
    python3 scripts/a11y/web_robot.py --check early-links --site "$stage" --output {{quote(output / "early-links")}}

# Open a built Cranpose gauntlet web page in headless Chrome on WebGL2 across
# all 16 phone and desktop tiers and fail if any tier links an unrecorded
# program inside a frame.
web-gauntlet-programs-check site output:
    python3 scripts/a11y/web_robot.py --check gauntlet-programs --site {{quote(site)}} --output {{quote(output)}}

# The code that a first visit to the gauntlet page compiles until its first
# picture, functions and bytes, against scripts/perf/first_picture_code_budget.txt:
# a browser compiles a function whole at its first call, on a Mate 20 X at
# about 0.1 ms a KiB. `site` is a built page, such as the `cranpose` folder of
# `build_apps.sh browser`; without one the recipe builds this commit's. The
# performance nightly counts the page it measured.
web-first-picture-code output site="":
    #!/usr/bin/env bash
    set -euo pipefail
    site={{quote(site)}}
    if [ -z "$site" ]; then
        stage="$(mktemp -d "${TMPDIR:-/tmp}/first-picture-code.XXXXXX")"
        trap 'rm -rf "$stage"' EXIT
        site="$stage/page"
        scripts/ci/with_host_lock.sh --shared benchmarks/compose-vs-cranpose/build_apps.sh cranpose-page "$site"
    fi
    python3 scripts/a11y/web_robot.py --check first-picture-code --site "$site" --output {{quote(output)}}

# Build a crate's page into `pkg` with the web demo's profile. Pages differ in
# the features of the framework, so each has a target of its own.
_web-page crate pkg target=(web_pages_target / file_name(crate)):
    WASM_PACK_SKIP_UPDATE_CHECK=1 WASM_PACK_DISABLE_UPDATE_CHECK=1 \
        just _in-web-page {{quote(crate)}} {{quote(target)}} \
        wasm-pack --log-level error build --release --target web --out-dir {{quote(pkg)}}

_compile-web-page crate:
    just _in-web-page {{quote(crate)}} {{quote(web_pages_target / file_name(crate))}} \
        cargo build --lib --release --target wasm32-unknown-unknown

_in-web-page crate target +command:
    cd {{quote(crate)}} && CARGO_TARGET_DIR={{quote(target)}} \
    CARGO_PROFILE_RELEASE_OPT_LEVEL="${CARGO_PROFILE_RELEASE_OPT_LEVEL:-z}" \
    CARGO_PROFILE_RELEASE_LTO="${CARGO_PROFILE_RELEASE_LTO:-thin}" \
    CARGO_PROFILE_RELEASE_CODEGEN_UNITS="${CARGO_PROFILE_RELEASE_CODEGEN_UNITS:-16}" \
        {{command}}

# Compile the pages of the checks below at once. wasm-pack starts cargo in the
# same way, so each check finds its page compiled and only packs it.
web-pages-build: _disk-guard
    #!/usr/bin/env bash
    set -euo pipefail
    scripts/ci/in_parallel.py --jobs 5 <<COMMANDS
    just _compile-web-page apps/coroflow-demo/web
    just _compile-web-page crates/cranpose-render/wgpu/tests/shared-device-web
    just _compile-web-page crates/cranpose-services/tests/services-web
    just _compile-web-page crates/cranpose/tests/effects-web
    cd apps/isolated-demo && CARGO_TARGET_DIR={{quote(web_isolated_target)}} cargo build --lib --release --target wasm32-unknown-unknown --no-default-features --features web,renderer-wgpu
    COMMANDS

# Build the page of one text, the least that a web application downloads, with
# its functions in the order that `just web` gives them, and compare its size
# and its parts with scripts/perf/one_text_page_budget.txt. It links as an
# application's release does, with fat LTO of one codegen unit: thin LTO copies
# functions between its units, by another choice after every change of the code.
web-one-text-page: _disk-guard
    #!/usr/bin/env bash
    set -euo pipefail
    stage="$(mktemp -d "${TMPDIR:-/tmp}/web-one-text.XXXXXX")"
    trap 'rm -rf "$stage"' EXIT
    CARGO_PROFILE_RELEASE_LTO=fat CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1 \
        just _web-page crates/cranpose/tests/one-text-web "$stage/pkg" {{quote(workspace_target)}}
    scripts/web/order_functions.sh . "$stage"/pkg/*_bg.wasm
    scripts/ci/one_text_page.py "$stage/pkg" scripts/perf/one_text_page_budget.txt

# Build a page of the framework's effects without a shader of its own and check
# in headless Chrome that WebGL draws each from the GLSL that the build wrote,
# without a wait where a program holds the browser's GPU process as it compiles,
# and that WebGPU compiles a few programs at once at most.
web-effects-check output: _disk-guard
    #!/usr/bin/env bash
    set -euo pipefail
    stage="$(mktemp -d "${TMPDIR:-/tmp}/web-effects.XXXXXX")"
    trap 'rm -rf "$stage"' EXIT
    cp crates/cranpose/tests/effects-web/index.html "$stage/index.html"
    just _web-page crates/cranpose/tests/effects-web "$stage/pkg"
    python3 scripts/a11y/web_robot.py --check web-effects --site "$stage" --output {{quote(output)}}
    python3 scripts/a11y/web_robot.py --check web-held-links --site "$stage" --output {{quote(output / "held-links")}}
    python3 scripts/a11y/web_robot.py --check web-held-pipelines --site "$stage" --output {{quote(output / "held-pipelines")}}
    python3 scripts/a11y/web_robot.py --check web-held-paths --site "$stage" --output {{quote(output / "held-paths")}}

# Build the combined-bundle Coroflow web demo (WebGPU + CPU in one module) and
# check that a post-probe GPU failure swaps the canvas and keeps drawing when
# floated into another window while the original page is hidden. The demo names
# no font, so its page also shows that text then draws in the embedded face.
web-combined-check output: _disk-guard
    #!/usr/bin/env bash
    set -euo pipefail
    stage="$(mktemp -d "${TMPDIR:-/tmp}/web-combined.XXXXXX")"
    trap 'rm -rf "$stage"' EXIT
    cp apps/coroflow-demo/web/index.html "$stage/index.html"
    just _web-page apps/coroflow-demo/web "$stage/pkg"
    python3 scripts/a11y/web_robot.py --check combined-floating --site "$stage" --output {{quote(output)}}
    python3 scripts/a11y/web_robot.py --check page-text --site "$stage" --output {{quote(output / "text")}}

# Build the standalone two-renderer WebGPU probe and verify independent per-renderer
# submit validation pools and error recovery on one shared browser GPUDevice. The
# page also takes a WebGL device, hands it WGSL before and after
# `wgpu::enable_wgsl_on_gl()` and reads back what queued writes left in buffers.
web-shared-device-check output: _disk-guard
    #!/usr/bin/env bash
    set -euo pipefail
    stage="$(mktemp -d "${TMPDIR:-/tmp}/web-shared-device.XXXXXX")"
    trap 'rm -rf "$stage"' EXIT
    cp crates/cranpose-render/wgpu/tests/shared-device-web/index.html "$stage/index.html"
    just _web-page crates/cranpose-render/wgpu/tests/shared-device-web "$stage/pkg"
    python3 scripts/a11y/web_robot.py --check shared-device --site "$stage" --output {{quote(output)}}
    python3 scripts/a11y/web_robot.py --check webgl-errors --site "$stage" --output {{quote(output)}}/webgl-errors
    python3 scripts/a11y/web_robot.py --check webgl-buffer-writes --site "$stage" --output {{quote(output)}}/webgl-buffer-writes

# Build a page that uses what a browser has for the services and check in
# headless Chrome that each works without a setup call and stays cleared.
web-services-check output: _disk-guard
    #!/usr/bin/env bash
    set -euo pipefail
    stage="$(mktemp -d "${TMPDIR:-/tmp}/web-services.XXXXXX")"
    trap 'rm -rf "$stage"' EXIT
    cp crates/cranpose-services/tests/services-web/index.html "$stage/index.html"
    just _web-page crates/cranpose-services/tests/services-web "$stage/pkg"
    python3 scripts/a11y/web_robot.py --check web-services --site "$stage" --output {{quote(output)}}

# Kill a script that started headless Chrome with SIGKILL, as a CI cancel does.
# Check that its Chrome exits as well. Check too that the recording of a page's
# first screen starts a Chrome that failed again, and what a build does without
# a recording.
web-chrome-lifeline:
    node scripts/a11y/tests/chrome-lifeline.mjs
    node scripts/a11y/tests/first-screen-recording.mjs

# Build and package the web demo, then open every page on WebGPU and on WebGL2,
# play the Music tab and open the page without WebAssembly and without scripts.
web-backends: web
    #!/usr/bin/env bash
    set -euo pipefail
    run="$(mktemp -d "${TMPDIR:-/tmp}/web-backends.XXXXXX")"
    apps/desktop-demo/package-web.sh "$run/site"
    just web-webgpu-smoke "$run/site" "$run/webgpu"
    just web-webgl-smoke "$run/site" "$run/webgl"
    just web-music-check "$run/site" "$run/music"
    just web-touch-scroll-check "$run/site" "$run/touch-scroll"
    just web-boot-check "$run/site" "$run/boot"
    just web-pages-build
    just web-combined-check "$run/combined"
    just web-shared-device-check "$run/shared-device"
    just web-services-check "$run/services"
    just web-effects-check "$run/effects"
    just web-isolated-check "$run/isolated"
    just web-chrome-lifeline

test-web-ime-webdriver endpoint browser url output *args:
    python3 scripts/a11y/web_ime_robot.py --endpoint {{quote(endpoint)}} --browser {{quote(browser)}} --url {{quote(url)}} --output {{quote(output)}} {{args}}

# Serve a packaged web demo and run the keyboard checks in Firefox or Safari.
test-web-ime browser site output:
    bash scripts/a11y/run_webdriver.sh {{quote(browser)}} {{quote(site)}} {{quote(output)}}

test-web-ime-android serial endpoint url output keyboard_layout:
    node scripts/a11y/android-ime.mjs {{quote(serial)}} {{quote(endpoint)}} {{quote(url)}} {{quote(output)}} {{quote(keyboard_layout)}}

build-accessibility-desktop: _disk-guard
    cargo build --profile ci -p desktop-app --bin desktop-app

clippy-windows: _disk-guard
    python3 scripts/ci/with_github_curl_auth.py -- cargo xwin clippy --locked --target x86_64-pc-windows-msvc -p desktop-app --bin desktop-app --features cranpose/installed-fonts -- -D warnings

robot-accessibility-macos binary output:
    python3 -m venv target/a11y-python
    target/a11y-python/bin/pip install --quiet -r scripts/a11y/requirements-macos.txt
    target/a11y-python/bin/python scripts/a11y/desktop_robot.py --binary {{quote(binary)}} --output {{quote(output)}}

robot-accessibility-linux binary output:
    scripts/ci/with_host_lock.sh --exclusive dbus-run-session -- scripts/a11y/linux_a11y_bus.sh scripts/ci/with_private_display.sh 1280x1024x24 python3 scripts/a11y/desktop_robot.py --binary {{quote(binary)}} --output {{quote(output)}}

# Runtime robots for the Linux desktop under Xvfb: the menu bar the shell
# draws in the window and `WindowMenuBar`, windows that let go of their
# surfaces when they leave the composition, drags with the X server's pointer,
# secure and Unicode text input, and navigation that restores a covered screen.
# The last robots run under a window manager: a window opens at its level and
# leaves the focus alone, and a drag outlives the focus of its window.
robot-runtime-linux: _disk-guard
    cargo build --locked --profile ci -p desktop-app --features robot-app --example robot
    for runner in robot_desktop_menus robot_application_presence robot_global_shortcut robot_shortcut_over_own_window robot_screens robot_window_menu_bar robot_window_release robot_drag_over_focus_loss robot_press_during_slow_frame robot_secure_unicode_input robot_navigation_restoration; do \
        dbus-run-session -- scripts/ci/with_private_display.sh 1280x800x24 target/ci/examples/robot "$runner" || exit 1; \
    done
    for runner in robot_window_opens_on_top robot_drag_over_new_window; do \
        dbus-run-session -- scripts/ci/with_private_display.sh 1280x800x24 scripts/ci/with_window_manager.sh target/ci/examples/robot "$runner" || exit 1; \
    done

# Runtime robots for the macOS desktop, from a prebuilt robot binary: the
# native menu bar and `WindowMenuBar`, a click with Control held, windows that
# let go of their surfaces when they leave the composition, a drag over which a
# new window takes the focus, secure and Unicode text input, navigation that
# restores a covered screen, and recovery from a lost GPU device.
robot-runtime-macos binary:
    for runner in robot_desktop_menus robot_control_click robot_application_presence robot_global_shortcut robot_shortcut_over_own_window robot_screens robot_window_menu_bar robot_window_release robot_drag_over_new_window robot_secure_unicode_input robot_navigation_restoration robot_gpu_device_loss; do \
        echo "robot: $runner"; \
        {{quote(binary)}} "$runner" || exit 1; \
    done

# Copies the crash reports macOS wrote after `since` was modified into `dir`.
# macOS writes a report seconds after the crash, so this waits up to a minute
# for the first one.
macos-crash-reports since dir:
    mkdir -p {{quote(dir)}}
    for _ in $(seq 30); do \
        find "$HOME/Library/Logs/DiagnosticReports" -name '*.ips' -newer {{quote(since)}} | grep -q . && break; \
        sleep 2; \
    done
    find "$HOME/Library/Logs/DiagnosticReports" -name '*.ips' -newer {{quote(since)}} -exec cp {} {{quote(dir)}} \;

robot-accessibility-windows binary output:
    python scripts/a11y/desktop_robot.py --binary {{quote(binary)}} --output {{quote(output)}}

test-windows-accessibility:
    python scripts/ci/with_github_curl_auth.py -- cargo build --locked --profile ci -p desktop-app --features robot-app --bin desktop-app --example robot
    python scripts/a11y/windows_suite.py

test-windows-lib filter:
    python scripts/ci/with_github_curl_auth.py -- cargo test --locked --profile ci -p cranpose --lib --features desktop,renderer-wgpu {{quote(filter)}}

test-windows-delays:
    python scripts/ci/with_github_curl_auth.py -- cargo test --locked --profile ci -p cranpose-core --test integration short_delays

test-windows-video:
    python scripts/ci/with_github_curl_auth.py -- cargo test --locked --profile ci -p cranpose-services --test integration video_encoder -- --nocapture

test-windows-fonts:
    python scripts/ci/with_github_curl_auth.py -- cargo test --locked --profile ci -p cranpose-render-pixels --features installed-fonts,cranpose-app-shell/installed-fonts --test system_fallback -- --test-threads=1

# `--no-daemon` keeps a shared Gradle daemon on the self-hosted boxes from
# serving a foreign project's build.

# Run the plugin tests through the same included build as the Android demo.
android-plugin-check:
    cd apps/android-demo/android && ./gradlew --no-daemon :cranpose-gradle-plugin:test

android: _disk-guard
    cd apps/android-demo/android && ../../../scripts/ci/with_host_lock.sh --shared \
      ./gradlew --no-daemon :app:assembleRelease

# Per-crate size of the demo's arm64 library, as Markdown: the same build
# `android` runs, with its symbols kept for the report to read. The report
# strips a copy to give the size the APK carries. Only the report goes to
# stdout, so a caller can append it to a Markdown summary.
android-size-report: _disk-guard
    cd apps/android-demo/android && CI=true CARGO_PROFILE_RELEASE_STRIP=false \
      ../../../scripts/ci/with_host_lock.sh --shared \
      ./gradlew --no-daemon :app:cranposeBuildNativeRelease -PcranposeReleaseAbis=arm64-v8a >&2
    python3 scripts/ci/so_crate_sizes.py \
      "${CARGO_TARGET_DIR:-target}/aarch64-linux-android/release/libdesktop_app.so" \
      --llvm-bin "$(echo "$ANDROID_NDK_HOME"/toolchains/llvm/prebuilt/*/bin)"

# Build the coroflow demo for Android through the same Gradle project.
android-coroflow: _disk-guard
    cd apps/android-demo/android && ../../../scripts/ci/with_host_lock.sh --shared \
      ./gradlew --no-daemon :app:assembleRelease \
      -PcranposeCargoPackage=coroflow-demo-android -PcranposeLibraryName=coroflow_notes \
      -PcranposeLabel="Coroflow Notes" -PcranposeApplicationId=io.cranpose.coroflow \
      -PcranposeServices=

# Build the player demo for Android: apps/player-demo through the same Android project. It plays
# the H.264 and HEVC test clips through the hardware decoder and PlayerSurface.
android-player: _disk-guard
    cd apps/android-demo/android && ../../../scripts/ci/with_host_lock.sh --shared \
      ./gradlew --no-daemon :app:assembleRelease \
      -PcranposeCargoPackage=player-demo-android -PcranposeLibraryName=player_demo_app \
      -PcranposeLabel="Player demo" -PcranposeApplicationId=dev.cranpose.playerdemo \
      -PcranposeServices=

# Build the XR demo for headsets such as a Meta Quest: apps/xr-demo through the
# same Android project, as an immersive app.
android-xr: _disk-guard
    cd apps/android-demo/android && ../../../scripts/ci/with_host_lock.sh --shared \
      ./gradlew --no-daemon :app:assembleRelease \
      -PcranposeCargoPackage=xr-demo -PcranposeLibraryName=xr_demo \
      -PcranposeLabel="Cranpose XR" -PcranposeApplicationId=dev.cranpose.xrdemo \
      -PcranposeServices=xr

# Build the XR demo with the entitlement check of the Meta Horizon Store. The recipe sets the
# `meta-entitlement` feature, lists the Gradle service that downloads the Meta Platform SDK and
# passes the app's id. The SDK is under the Meta Platform Technologies SDK License Agreement,
# which binds whoever downloads it.
android-xr-entitlement app_id: _disk-guard
    cd apps/android-demo/android && ../../../scripts/ci/with_host_lock.sh --shared \
      ./gradlew --no-daemon :app:assembleRelease \
      -PcranposeCargoPackage=xr-demo -PcranposeLibraryName=xr_demo \
      -PcranposeLabel="Cranpose XR" -PcranposeApplicationId=dev.cranpose.xrdemo \
      -PcranposeServices=xr,meta-entitlement -PcranposeFeatures=meta-entitlement \
      -PcranposeMetaAppId={{app_id}}

# Run apps/xr-demo against Monado's simulated headset with its null compositor and print the
# frames it ran. Needs `monado-service` and the OpenXR loader on the machine.
xr-smoke seconds="8":
    scripts/ci/with_host_lock.sh --shared scripts/dev/xr_monado_smoke.sh {{seconds}}

# The same run with the session on OpenGL ES, as an Android headset draws: an EGL context on
# Mesa's display without a window system, whose swapchain images the demo imports as GL textures.
xr-smoke-gles seconds="8":
    EGL_PLATFORM=surfaceless scripts/ci/with_host_lock.sh --shared scripts/dev/xr_monado_smoke.sh {{seconds}} cranpose-xr/linux-gles

# Build the shippable Android release artifact: every architecture it carries.
# `android` above builds the one a development device runs, because each extra
# architecture is another full native build of the workspace, run in turn.
android-release:
    cd apps/android-demo/android && ../../../scripts/ci/with_host_lock.sh --shared \
      ./gradlew --no-daemon :app:assembleRelease \
      -PcranposeReleaseAbis=arm64-v8a,armeabi-v7a,x86,x86_64

# Build the starter template for Android, the way the publish canary does.
android-isolated:
    apps/isolated-demo/android/gradlew -p apps/isolated-demo/android :app:assembleRelease

# Build the native mobile embedding demos and their generated language bindings.
native-demo-bindings:
    bash scripts/native_demo.sh bindings

android-native-demo:
    bash scripts/native_demo.sh android

ios-native-demo target="aarch64-apple-ios-sim":
    bash scripts/native_demo.sh ios {{quote(target)}}

test-native-demo:
    cargo test --locked -p cranpose-native --test integration
    cargo test --locked -p cranpose --features renderer-wgpu,renderer-pixels --test integration
    cargo test --locked -p cranpose-native-demo --test integration
    cargo test --locked -p cranpose --no-default-features --features embed --lib

test-native-demo-ios device:
    xcrun simctl install {{quote(device)}} "${CARGO_TARGET_DIR:-target}/aarch64-apple-ios-sim/debug/CranposeNativeDemo.app"
    xcodebuild -project apps/liquid-reference/LiquidReference.xcodeproj -scheme LiquidReference -configuration Release -destination 'platform=iOS Simulator,id={{device}}' -derivedDataPath target/native-demo-ui-tests -parallel-testing-enabled NO -only-testing:LiquidReferenceTests/NativeEmbeddingTests test

test-native-demo-android device:
    bash scripts/native_demo.sh android-test {{quote(device)}}

test-webview-ios device:
    xcrun simctl install {{quote(device)}} "${CARGO_TARGET_DIR:-target}/aarch64-apple-ios-sim/debug/CranposeDemo.app"
    xcodebuild -project apps/liquid-reference/LiquidReference.xcodeproj -scheme LiquidReference -configuration Release -destination 'platform=iOS Simulator,id={{device}}' -derivedDataPath target/webview-ui-tests -parallel-testing-enabled NO -only-testing:LiquidReferenceTests/WebViewTabTests test

test-webview-android device:
    cd apps/android-demo/android && ANDROID_SERIAL={{quote(device)}} ./gradlew --no-daemon :app:connectedReleaseAndroidTest -Pandroid.testInstrumentationRunnerArguments.class=com.compose_rs.demo.CranposeWebViewTabTest

# Build the iOS simulator app bundle.
ios-sim:
    apps/ios-demo/ios/build-app.sh aarch64-apple-ios-sim

# Build the iOS device binary.
ios-device:
    cargo build -p desktop-app --bin cranpose-ios --target aarch64-apple-ios --no-default-features --features ios

# Boot a simulator and run the iOS demo on it.
ios-run:
    apps/ios-demo/ios/run-sim.sh

# Boot a simulator and run the coroflow demo on it.
ios-run-coroflow:
    PACKAGE=coroflow-demo BIN=coroflow-ios APP_NAME=CoroflowNotes \
      INFO_PLIST=apps/coroflow-demo/ios/Info.plist BUNDLE_ID=io.cranpose.coroflow \
      apps/ios-demo/ios/run-sim.sh

robot-accessibility-ios app output suite="touch":
    python3 scripts/a11y/ios_robot.py --app {{quote(app)}} --output {{quote(output)}} --suite {{quote(suite)}}

liquid-reference-build destination="generic/platform=iOS Simulator":
    xcodebuild -project apps/liquid-reference/LiquidReference.xcodeproj -scheme LiquidReference -configuration Release -destination '{{destination}}' -derivedDataPath target/liquid-reference build

liquid-reference-test destination results suite="TabBarTests" diagnostics="on-failure":
    xcodebuild -project apps/liquid-reference/LiquidReference.xcodeproj -scheme LiquidReference -configuration Release -destination '{{destination}}' -derivedDataPath target/liquid-reference -resultBundlePath '{{results}}' -parallel-testing-enabled NO -collect-test-diagnostics '{{diagnostics}}' -only-testing:LiquidReferenceTests/{{suite}} test

liquid-reference-optical-capture device output:
    python3 apps/liquid-reference/capture-optical-probes.py '{{device}}' '{{output}}'

liquid-reference-optical-analyze capture output python="python3":
    '{{python}}' apps/liquid-reference/analyze-optical-probes.py '{{capture}}' '{{output}}'

liquid-cranpose-build target="aarch64-apple-ios-sim":
    bash apps/liquid-reference/build-cranpose.sh '{{target}}'

liquid-reference-keyframes results output traces suite="TabBarTests":
    python3 apps/liquid-reference/extract-keyframes.py '{{results}}' '{{output}}' --suite '{{suite}}' --traces '{{traces}}'

liquid-reference-compare native cranpose output:
    python3 apps/liquid-reference/compare.py '{{native}}' '{{cranpose}}' '{{output}}'

liquid-reference-controls-compare native cranpose output:
    python3 apps/liquid-reference/compare_controls.py '{{native}}' '{{cranpose}}' '{{output}}'

test-liquid-reference-fixtures:
    cargo test --profile ci -p desktop-app --bin cranpose-liquid-reference --features ios

test-liquid-motion:
    cargo test --profile ci -p cranpose-app-shell --lib liquid_lens_frame_tests
    ./run_robot_test.sh --sequential --example robot_liquid_tab_content_anchor --example robot_liquid_navbar_touch_budget --example robot_liquid_segmented_glide_budget --example robot_liquid_slider_geometry --example robot_liquid_dropdown_accordion

test-liquid-reference-tools:
    python3 -m unittest discover -s apps/liquid-reference -p 'test_*.py'

liquid-reference-pixel-audit comparison output python="python3":
    '{{python}}' apps/liquid-reference/pixel-audit.py '{{comparison}}' '{{output}}'

test-liquid filter="":
    cargo test --profile ci -p cranpose-liquid '{{filter}}'

# Validate Liquid Glass uniforms, specialization and WGSL.
test-liquid-graphics:
    cargo test --profile ci -p cranpose-ui-graphics

test-liquid-vibrancy filter="":
    cargo nextest run --cargo-profile ci -p cranpose-render-wgpu --test-threads 1 -E 'test(/^glass_vibrancy::/)' '{{filter}}'

audit-liquid-native-parity:
    cargo nextest run --cargo-profile ci -p cranpose-render-wgpu --test-threads 1 --run-ignored only --no-fail-fast -E 'test(/^glass_vibrancy::/)'

test-liquid-surface filter="":
    cargo nextest run --cargo-profile ci -p cranpose-render-wgpu --test-threads 1 -E 'test(/^glass_surface_refraction::/)' '{{filter}}'

test-render-composition:
    cargo nextest run --cargo-profile ci -p cranpose-render-wgpu --test-threads 1 -E 'test(/^effect_semantics::/) or test(/^backdrop_atlas_parity::/)'

test-render-contract:
    cargo nextest run --cargo-profile ci -p cranpose-render-wgpu --test-threads 1 --no-fail-fast -E 'kind(lib) or test(/^render_contract::/) or test(/^glass_reference_shader::/)'

test-substrates filter="":
    cargo nextest run --cargo-profile ci -p cranpose-render-wgpu --test-threads 1 -E 'test(/^substrate_reference::/)' '{{filter}}'

# --- robot end-to-end ------------------------------------------------------

# The full robot suite, as documented for local runs.
robot: _disk-guard
    ./run_robot_test.sh

# Compile every robot example without running any of them.
robot-build: _disk-guard
    ./run_robot_test.sh --build-only

# One robot example by name.
robot-one example *args:
    ./run_robot_test.sh --sequential --example {{example}} {{args}}

robot-android-surface serial output:
    python3 scripts/android_surface_robot.py --serial {{quote(serial)}} --output {{quote(output)}}

android-robot-build: _disk-guard
    cd apps/android-demo/android && ../../../scripts/ci/with_host_lock.sh --shared \
      ./gradlew --no-daemon -PcranposeRobot=true :app:assembleRelease :app:assembleReleaseAndroidTest

robot-android-accessibility serial output:
    python3 scripts/android_accessibility_robot.py --serial {{quote(serial)}} --output {{quote(output)}}

robot-android-accessibility-connected serial output:
    python3 scripts/android_accessibility_robot.py --serial {{quote(serial)}} --output {{quote(output)}} --connected-only

test-android-accessibility-contract:
    python3 scripts/android_accessibility_robot_test.py
    PYTHONPATH=scripts:scripts/a11y python3 -m unittest discover -s scripts/a11y/tests

test-reader-actions:
    cargo test --profile ci -p cranpose-app-shell --lib
    cargo test --profile ci -p cranpose --lib --features desktop,renderer-wgpu

test-presentation-policy binary output:
    scripts/ci/with_host_lock.sh --exclusive python3 scripts/perf_presentation_test.py --binary {{quote(binary)}} --output {{quote(output)}}

test-android-surface-contract:
    python3 scripts/android_surface_frames_test.py

# The four external-framebuffer captures are excluded here: a GPU swapchain
# under Xvfb never lands pixels in the X server's buffer, so they can only read
# their screenshots on software present.

# CI's GPU half of the robot suite.
robot-gpu classes="all":
    ROBOT_PRIVATE_DISPLAY_SCREEN=1280x800x24 \
      scripts/ci/with_private_display.sh 1280x800x24 ./run_robot_test.sh \
      --classes {{classes}} \
      --skip robot_underline_screenshot \
      --skip robot_text_strikeout_presented \
      --skip robot_leetcodedaily_full_layout_scroll_stability \
      --skip robot_glass_backdrop_scroll_stability

# The half of the GPU suite a pull request waits for: the examples that assert
# on pixels and structure, which run all at once. The examples that measure
# time run one at a time by definition, so they cannot fit a pull request's
# budget and run on main and nightly instead -- see `robot-gpu-measured`.
robot-gpu-fast: (robot-gpu "parallel")

# The other half: every example whose answer depends on how busy the machine
# is, one at a time on a machine the exclusive host lock has emptied.
robot-gpu-measured: (robot-gpu "serial")

# CI's software-present half: exactly the four captures excluded above.
robot-captures classes="all":
    WGPU_BACKEND=gl LIBGL_ALWAYS_SOFTWARE=1 ROBOT_PRIVATE_DISPLAY_SCREEN=1600x1200x24 \
      scripts/ci/with_private_display.sh 1600x1200x24 ./run_robot_test.sh \
      --classes {{classes}} \
      --example robot_underline_screenshot \
      --example robot_text_strikeout_presented \
      --example robot_leetcodedaily_full_layout_scroll_stability \
      --example robot_glass_backdrop_scroll_stability

# Both halves of CI's Linux robot suite, in turn, in one job.
#
# They cannot usefully run at the same time. Each takes the exclusive host
# lock for its measured examples, and each runs a parallel phase that pushes
# the load average well past the quiet guard's threshold -- so as two jobs one
# sits on the lock while the OTHER one's parallel phase keeps it from
# starting. Caught in the act on samarch-1: the GPU half 1m18s into `flock -x`
# with nothing compiling on the box, while the captures half held the lock and
# logged `load_1m=11.65 over 7.20 on 12 cpus`, waiting out load its neighbour
# had just produced.
#
# One job runs them in turn and leaves the fleet's second Linux slot -- half
# of everything the robot suite cannot run without -- free for someone else.
robot-linux classes="all": (robot-gpu classes) (robot-captures classes)

# The half of the Linux suite a pull request waits for.
robot-linux-fast: robot-gpu-fast

# The MPRIS player and the tray icon that a desktop app publishes, read and
# driven over a disposable session bus.
session-bus:
    dbus-run-session -- cargo test --profile ci -p cranpose --no-default-features --features desktop,renderer-wgpu,media,desktop-menus,embedded-default-font --lib -- --include-ignored media_controls menus::tray

# The Linux screenshot backend's PNG writer and its cut of a desktop portal
# picture.
screen-capture-linux:
    cargo test --profile ci -p cranpose --no-default-features --features desktop,renderer-wgpu,screen-capture-desktop,embedded-default-font --lib capture

# The forked wgpu's Vulkan barriers under the Khronos layer's synchronization
# validation (Linux x86_64; fetches the pinned layer once).
vulkan-sync:
    scripts/ci/vulkan_sync.sh

# The X11 cases against a disposable X server: a custom cursor shown again,
# where winit frees a cursor's server image when a window drops its copy, an
# app that draws on a server without DRI3, the window's place on the screen
# before the first pointer event, a drag from one window into another, a window
# that shows its picture again after a cover goes, frames that each reach the
# GPU in one submission, a DPI that changes under an open window, and a parsed
# Compose table that a start keeps for the next one.
x11:
    scripts/ci/with_private_display.sh 1280x1024x24 cargo test --profile ci -p cranpose --no-default-features --features desktop-x11,renderer-wgpu,embedded-default-font --lib x11_tests -- --include-ignored
    scripts/ci/with_private_display.sh 1280x1024x24 cargo test --profile ci -p cranpose --no-default-features --features desktop-menus,renderer-wgpu --test x11_cursor -- --include-ignored
    scripts/ci/with_private_display.sh 1280x1024x24 cargo test --profile ci -p cranpose --no-default-features --features desktop-shell,renderer-wgpu --test x11_cursor -- --include-ignored
    env -u WAYLAND_DISPLAY scripts/ci/with_private_display.sh 1280x1024x24 cargo test --profile ci -p cranpose --no-default-features --features desktop-wayland,renderer-wgpu --test x11_cursor -- --include-ignored
    scripts/ci/with_private_display.sh 1280x1024x24 cargo test --profile ci -p cranpose --no-default-features --features desktop-x11,renderer-wgpu,robot --test x11_software_present --test x11_startup_origin --test x11_cross_window_drag --test x11_uncovered_window --test x11_held_button --test x11_one_submission --test x11_window_scale --test x11_compose_table -- --include-ignored

# Render the liquid-glass cheatsheet montages.
cheatsheets:
    ./liquid_cheatsheets.sh

# --- performance -----------------------------------------------------------

# Criterion sanity pass: run each benchmark body once, measure nothing.
# Criterion's test mode on the `ci` profile and workspace feature set that
# `just test` already built; `cargo bench` compiled the whole graph again
# under the bench profile's fat LTO first, 73 of the tests job's seconds.
bench-smoke:
    cargo test --profile ci --workspace --bench slot_table_v2

# The slot-table Criterion suite with stable measurement settings.
bench-slot *args:
    ./perf_slot_table_v2.sh {{args}}

# Regression check against a same-tree baseline.
bench-slot-stability:
    ./perf_slot_table_v2.sh --stability-check

# Frame-rate budgets across the perf scenarios.
perf-fps *args:
    ./perf_robot_fps.sh {{args}}

# The heaviest scene the harness has -- a 400-row lazy list where every visible
# row blurs its own backdrop, under a glass card whose offset and blur radius
# animate every frame -- measured with vsync off and no budget, to read the
# ceiling the renderer can reach.

# Measure maximum achievable frame rate on the glass lazy list.
perf-max-fps duration="15":
    ./perf_robot_fps.sh --scenario glass_lazy_scroll --duration {{duration}} --report-only

# CPU profile of a perf scenario.
perf-cpu *args:
    ./perf_robot_cpu.sh {{args}}

# Heap profile of a perf scenario.
perf-heap *args:
    ./perf_robot_heap.sh {{args}}

# --- disk ------------------------------------------------------------------

# Worktree cargo target dirs are caches, and nothing used to collect them. On
# 2026-08-29 they filled a 926GB disk to 117MB free and hard-stopped a running
# agent, which could no longer create a file to capture command output. These
# recipes are how that stays fixed; `_disk-guard` runs ahead of the heavy
# recipes so exhaustion arrives as a refusal with a number rather than as
# `No space left on device (os error 28)` from inside a link step.

# The directory holding this repository's primary checkout, where the sibling
# apps and their worktrees live too: the sweep covers their build output as
# well, their primary checkouts protected like this one's.
projects_dir := `cd "$(git rev-parse --path-format=absolute --git-common-dir)/../.." && pwd -P`
gc_roots := "--root " + quote(projects_dir) + " --root \"${XDG_CACHE_HOME:-$HOME/.cache}/cranpose/benchmarks\""
worktree_roots := "--root " + quote(projects_dir) + " --root \"$HOME\""

# Scores what the code rules of AGENTS.md change in an agent's code: each case
# in scripts/rule-evals/evals runs with and without the rules as a skill, and
# LLM graders score both runs. Every case is a full agent run on your
# credential; pass `--case <name>` to run one, `--max-cost-usd N` to cap it.
rule-evals *args:
    python3 scripts/rule-evals/make_skill.py
    claude plugin eval scripts/rule-evals --trust-plugin --ablation with-without --allow-tools Bash Write Edit {{args}}

# The sweep covers cargo target dirs and Gradle build dirs of the worktrees
# here and beside this checkout. For every repository of the owner beside this
# checkout or in the home directory, it also covers linked worktrees idle for a
# day and the build output of any checkout unused for a day.
# Report what the sweep would reclaim. Removes nothing.
gc:
    python3 scripts/dev/stale_worktrees.py {{worktree_roots}}
    scripts/dev/target_gc.sh {{gc_roots}}

# It also drops the registrations of worktrees whose directories are gone.
# Idle worktrees go first, their work salvaged, then unused build output (see
# stale_worktrees.py).
# Reclaim idle worktrees, then least-recently-built build output to the free-space target.
gc-apply:
    python3 scripts/dev/stale_worktrees.py --apply {{worktree_roots}}
    scripts/dev/target_gc.sh --apply {{gc_roots}}

# Current free space and the build output behind it.
disk:
    @scripts/dev/target_gc.sh --min-free-gb 0 {{gc_roots}}

# Refuses, and says why, while anything would be lost. Takes any repository's
# worktree, relative to where it is run: `just -f <this checkout>/justfile
# worktree-done <path>`. Never remove a worktree with rm.
# Remove a finished worktree and its branch once its work is on a remote.
[no-cd]
worktree-done path="." *flags:
    {{quote(justfile_directory() / "scripts/dev/worktree_done.sh")}} {{flags}} {{quote(path)}}

# Copy the target of the closest worktree into a worktree that has none.
[no-cd]
seed path=".":
    cargo seed clone {{quote(path)}}

# Refuse to start a heavy recipe the disk cannot finish. Sweeps first.
_disk-guard:
    @scripts/dev/disk_guard.sh "this recipe"


# --- aggregates ------------------------------------------------------------

# Excludes the jobs that need a GPU, an Android SDK or an iOS toolchain.
# clippy-wasm is in here because it needs none of those -- only the wasm32
# target, which the recipe installs itself -- and CI gates every pull request
# on it. A gate a pull request is judged by must be runnable before pushing.
#
# test-ci-gate-reachability holds this line to that rule as a property: every
# recipe rust.yml invokes must appear somewhere below (or in ci-full), so a
# recipe cannot repeat what happened to clippy-wasm (#593) by drifting out of
# this list unnoticed. clippy-optional-backends, clippy-svg,
# clippy-hyphenation, test-ci-filters, test-features, test-property and
# bench-smoke are the seven it found already missing here despite CI running
# all seven on every pull request.

# What a pull request is gated on. Run this before pushing.
ci: fmt-check typos workflow-lint versions lock-files twin-matrix-check check-forks test-forks test clippy clippy-linux dylint clippy-release clippy-optional-backends clippy-svg clippy-hyphenation clippy-robot clippy-no-atomic64 clippy-wasm doc budgets complexity-gate duplication-gate source-budgets deny shear public-api-diff test-robot-discovery test-shell-helpers test-host-lock test-ci-filters test-features test-property bench-smoke test-ci-gate-reachability test-layout platform-contracts test-robot-suite-partition test-android-accessibility-contract test-ide

# Needs a Linux box with the X11 stack, an Android SDK and (on macOS) Xcode.

# Every gate, including the platform builds and the robot suite.
ci-full: ci clippy-ios clippy-android clippy-windows web-backends web-size-budget web-one-text-page wasm-feature-floor android watchos robot vulkan-sync test-emscripten check-cranos

liquid-reference-traces output bundle="io.cranpose.liquid-reference" device="booted":
    python3 apps/liquid-reference/collect-traces.py '{{output}}' --bundle '{{bundle}}' --device '{{device}}'

liquid-reference-bundle native cranpose output:
    python3 apps/liquid-reference/compare.py '{{native}}' '{{cranpose}}' '{{output}}' --app-resources apps/liquid-reference/LiquidReference/CapturedFrames

liquid-reference-device-traces device output bundle="io.cranpose.liquid-reference":
    python3 apps/liquid-reference/collect-traces.py '{{output}}' --bundle '{{bundle}}' --device '{{device}}' --physical

liquid-reference-device-build device team:
    xcodebuild -project apps/liquid-reference/LiquidReference.xcodeproj -scheme LiquidReference -configuration Release -destination 'platform=iOS,id={{device}}' -derivedDataPath target/liquid-reference-device -allowProvisioningUpdates DEVELOPMENT_TEAM='{{team}}' build-for-testing

liquid-reference-device-test device team results suite:
    xcodebuild -project apps/liquid-reference/LiquidReference.xcodeproj -scheme LiquidReference -configuration Release -destination 'platform=iOS,id={{device}}' -derivedDataPath target/liquid-reference-device -resultBundlePath '{{results}}' -parallel-testing-enabled NO -allowProvisioningUpdates DEVELOPMENT_TEAM='{{team}}' -only-testing:LiquidReferenceTests/{{suite}} test

liquid-reference-device-run device run results suite architecture="arm64":
    xcodebuild -xctestrun '{{run}}' -destination 'platform=iOS,arch={{architecture}},id={{device}}' -resultBundlePath '{{results}}' -parallel-testing-enabled NO -test-timeouts-enabled NO -only-testing:LiquidReferenceTests/{{suite}} test-without-building

# Measure both boots of each screen on a physical ESP32 board. The firmware
# counts its own frames on the board's timer, so the measure takes only the
# board's lock and runs beside builds and the other board.
perf-esp32 board output:
    . "$HOME/export-{{esp32_toolchain}}.sh" && scripts/ci/with_host_lock.sh --shared python3 scripts/esp32/nightly.py build --board {{quote(board)}} --output {{quote(output)}}
    python3 scripts/esp32/nightly.py measure --board {{quote(board)}} --output {{quote(output)}}

# Compares main with the last release on a physical ESP32 board, on every
# screen of the demo. Takes the host lock for the builds alone, as perf-esp32.
perf-esp32-release board output:
    . "$HOME/export-{{esp32_toolchain}}.sh" && scripts/ci/with_host_lock.sh --shared python3 scripts/esp32/release_ab.py build --board {{quote(board)}} --output {{quote(output)}}
    python3 scripts/esp32/release_ab.py measure --board {{quote(board)}} --output {{quote(output)}}

perf-mi-tv output apks:
    scripts/android/mi_tv.sh just perf-measure-frameworks-at {{quote(output)}} {{quote(apks)}} 3

# Compare the latest release with main on the attached Android device.
perf-nightly serial output apks="":
    python3 scripts/perf/nightly.py --serial {{quote(serial)}} --output {{quote(output)}} {{if apks == "" { "" } else { "--apks " + quote(apks) }}}

# One first start of `apk` on the Adreno tablet: red on a lost device or no frame.
perf-adreno-start serial apk:
    python3 scripts/perf/adreno_start.py --serial {{quote(serial)}} --apk {{quote(apk)}}

# Every framework's app on the phone: the builds in `apks` (APP.apk, from
# benchmarks/compose-vs-cranpose/build_apps.sh) beside Cranpose's latest
# release and main, built from this checkout.
perf-frameworks serial output apks:
    just perf-framework-apks {{quote(apks)}}
    just perf-measure-frameworks {{quote(output)}} {{quote(apks)}} {{quote(serial)}}

perf-framework-apks apks:
    python3 scripts/perf/framework_apks.py --apks {{quote(apks)}}

perf-measure-frameworks output apks serial:
    just perf-measure-frameworks-at {{quote(output)}} {{quote(apks)}} 12 {{quote(serial)}}

perf-measure-frameworks-at output apks tier serial:
    release="$(python3 scripts/perf/release_tag.py --baseline)" && python3 benchmarks/compose-vs-cranpose/frameworks.py --tier {{quote(tier)}} --serial {{quote(serial)}} --output {{quote(output)}} --install {{quote(apks)}} --main "$(git rev-parse HEAD)" ${release:+--release "$release"}

# The apps that target the browser, open in Chrome on the phone: the pages in
# `pages` (from `build_apps.sh browser`), at the browser's tiers on the phone.
perf-browser serial output pages:
    python3 benchmarks/compose-vs-cranpose/frameworks.py --serial {{serial}} --output {{output}} --browser {{pages}} --main "$(git rev-parse HEAD)"

# Every desktop app that builds on Linux, on this machine's X display, with
# MangoHud counting each app's presents from outside it beside the frames the
# app moved on to: the three screens at the Linux desktop's tiers, every app at
# the display's refresh by default (`--presents vsync`; pass `--presents
# uncapped` for no wait), each launch for 10 s from its start. Needs MangoHud
# (the distribution's `mangohud` package). A run on a GPU that drives no
# connected output is kept, marked no_scanout, and `perf-publish` refuses it.
perf-linux output *args:
    benchmarks/compose-vs-cranpose/build_apps.sh linux
    benchmarks/compose-vs-cranpose/build_apps.sh release
    just perf-linux-measure {{quote(output)}} {{args}}

# Measures the apps `build_apps.sh linux` built, as `perf-linux` does.
perf-linux-measure output *args:
    release="$(python3 scripts/perf/release_tag.py --baseline)" && python3 benchmarks/compose-vs-cranpose/linux.py --output {{quote(output)}} --scenario gauntlet:12 --scenario wall:20 --scenario patchwork:11 --run 10 --main "$(git rev-parse HEAD)" ${release:+--release "$release"} {{args}}

# Adds a comparison run to the perf-data branch the performance dashboard reads.
perf-publish run:
    python3 scripts/perf/publish.py --run {{run}}

# Comments a night's confirmed regressions on the open regression issue; opens one when none is open.
perf-report run:
    python3 scripts/perf/report.py --run {{run}}

#!/usr/bin/env bash
# Builds the gauntlet's apps on a Mac, as the nightly does on macm3:
#
#   build_apps.sh desktop        every desktop app, where desktop.py runs them,
#                                with desktop-versions.json naming their versions
#   build_apps.sh android DIR    every Android app but Cranpose's, as DIR/APP.apk,
#                                with DIR/versions.json naming their versions
#   build_apps.sh release [TAG]  Cranpose's desktop app at the release TAG (or the
#                                latest baseline release when omitted, skipping
#                                when HEAD matches it), where desktop.py and
#                                linux.py run it as `cranpose-release`
#   build_apps.sh browser DIR    every app that targets the browser, as DIR/APP/index.html
#                                with DIR/versions.json naming their versions
#   build_apps.sh cranpose-page DIR
#                                Cranpose's page alone, as DIR/index.html
#   build_apps.sh linux          on Linux, every desktop app that builds there, where
#                                linux.py runs them, with linux-versions.json naming
#                                their versions and linux-unbuilt.txt why each other
#                                did not build
#
# Cranpose's Android apps are not here: the nightly builds them on the Mac the
# phone is attached to, signed by the key its earlier builds carry.
#
# With PERF_BUMPS naming `versions.py bump`'s record, an app whose moved pin
# does not build has the pin put back and builds again.
#
# Build caches live under PERF_BUILD_CACHE, which survives the checkout's
# cleaning between jobs: each Rust app's target (linked in as its `target`),
# the Flutter SDK on its stable channel, .NET with its Android workload,
# NuGet's packages, npm's cache and Go's. Each app's last build is kept there too,
# with a stamp of what it read: an app whose files, pin and toolchains did not
# change since is not built again, so a night builds only what moved.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
default_cache=$HOME/ci-cache/gauntlet
if [ -d /media/data/ci-cache/gauntlet ]; then
    default_cache=/media/data/ci-cache/gauntlet
fi
cache=${PERF_BUILD_CACHE:-$default_cache}
mode=${1:?usage: build_apps.sh desktop | android DIR | release TAG | browser DIR | cranpose-page DIR | linux}
mkdir -p "$cache"
# The cranpose-build release that links Cranpose's Linux app.
cranpose_build=0.7.5

export PATH="$cache/flutter/bin:$HOME/flutter/bin:/opt/homebrew/bin:$HOME/.cargo/bin:$PATH"
export DOTNET_ROOT=${DOTNET_ROOT:-$cache/dotnet}
export PATH="$DOTNET_ROOT:$PATH"
export DOTNET_NOLOGO=1 DOTNET_CLI_TELEMETRY_OPTOUT=1
export NUGET_PACKAGES=$cache/nuget
export npm_config_cache=$cache/npm
export GOMODCACHE=$cache/go/mod GOCACHE=$cache/go/build
# The Android SDK the apps' platforms are installed in; the Linux and release
# desktop builds need none.
if [[ -d $HOME/Library/Android/sdk/platforms ]]; then
    export ANDROID_HOME=$HOME/Library/Android/sdk
fi
if [[ $mode != linux && $mode != release ]]; then
    export ANDROID_SDK_ROOT=${ANDROID_HOME:?}
fi

# A copy of a build in place of another: `ditto` on a Mac, which keeps a
# bundle's signature, `cp -a` elsewhere.
copy() {
    if command -v ditto >/dev/null; then
        ditto "$1" "$2"
    else
        rm -rf "$2"
        mkdir -p "$(dirname "$2")"
        cp -a "$1" "$2"
    fi
}

sha256() {
    if command -v shasum >/dev/null; then
        shasum -a 256 "$@"
    else
        sha256sum "$@"
    fi
}

step() {
    echo "== $1"
}

# Runs a build; when it fails after `versions.py bump` moved its pin, puts the
# pin back and runs it once more. `versions.py revert` reads the record and
# puts the pin back under one lock, as lanes can fail at once.
attempt() {
    local pin=$1
    shift
    if "$@"; then
        return
    fi
    if [[ -n ${PERF_BUMPS:-} ]] && python3 "$here/versions.py" revert "$pin" --record "$PERF_BUMPS"; then
        "$@"
    else
        return 1
    fi
}

# The latest stable Flutter, kept in the cache.
flutter_ready() {
    if [[ ! -d $cache/flutter ]]; then
        git clone -q --branch stable https://github.com/flutter/flutter.git "$cache/flutter"
    else
        # Flutter moves `stable` to each new release branch, which does not
        # descend from the fixes of the last one, so the cache follows the
        # branch rather than fast-forwarding it.
        git -C "$cache/flutter" fetch -q origin stable
        git -C "$cache/flutter" checkout -q -B stable FETCH_HEAD
    fi
    flutter --version
}

# The latest .NET 10 in the cache.
dotnet_sdk() {
    local installer_url="https://raw.githubusercontent.com/dotnet/install-scripts/ee83f9c42135205be4e0503bd472b6f99c9b7d51/src/dotnet-install.sh"
    local installer_sha256="082f7685e156738a1b2e2ed8381a621870d4ce8e8c59278034556f05c186eb2e"
    curl --proto '=https' --tlsv1.2 -fsSL "$installer_url" -o "$cache/dotnet-install.sh"
    echo "$installer_sha256  $cache/dotnet-install.sh" | sha256 --check --quiet
    bash "$cache/dotnet-install.sh" --channel 10.0 --install-dir "$DOTNET_ROOT"
}

# The latest .NET 10, its MAUI Android workload, and the WebAssembly tools
# that compile Avalonia's browser build ahead of time.
dotnet_ready() {
    dotnet_sdk
    if dotnet workload list | grep -q maui-android; then
        dotnet workload update
    else
        dotnet workload install maui-android
    fi
    dotnet workload list | grep -q wasm-tools || dotnet workload install wasm-tools
}

# All three builds in a nightly use the same installed SDKs on macm3.
prepare_sdks() {
    local stamp="$cache/prepared-sdks" run="${GITHUB_RUN_ID:-}/${GITHUB_RUN_ATTEMPT:-}"
    if [[ -n ${GITHUB_RUN_ID:-} && -x "$cache/flutter/bin/flutter" && -x "$DOTNET_ROOT/dotnet" &&
          -f $stamp && $(cat "$stamp") == "$run" ]]; then
        return
    fi
    flutter_ready
    dotnet_ready
    if [[ -n ${GITHUB_RUN_ID:-} ]]; then
        printf '%s\n' "$run" > "$stamp.tmp.$$"
        mv "$stamp.tmp.$$" "$stamp"
    fi
}

# Each Rust app builds into its own target in the cache; the checkout links it
# in, so the binaries sit where desktop.py and rust-android look.
rust_target() {
    mkdir -p "$cache/targets/$1"
    ln -sfn "$cache/targets/$1" "$here/$1/target"
}

cargo_app() {
    (cd "$here/$1" && env -u CARGO_TARGET_DIR cargo build --release)
}

# Cranpose's desktop app in folder $1, built into target $2. On Linux
# cranpose-build links it, as the guide builds a Linux release.
cranpose_desktop() {
    local app=$1 target=$2
    if [[ $(uname) != Linux ]]; then
        (cd "$app" && CARGO_TARGET_DIR="$target" cargo build --release)
        return
    fi
    local tool=$cache/cranpose-build-$cranpose_build
    if [[ ! -x $tool/bin/cranpose-build ]]; then
        cargo install --quiet --locked --root "$tool" \
            --git https://github.com/samoylenkodmitry/cranpose-build --tag "v$cranpose_build" cranpose-build
    fi
    rm -rf "$target/package"
    "$tool/bin/cranpose-build" build --platform linux --release --manifest-path "$app/Cargo.toml" \
        --target-dir "$target" --output-dir "$target/package"
    install -D "$target/x86_64-unknown-linux-gnu/release/perf-compare" "$target/release/perf-compare"
}

# Cranpose's app reads the whole workspace, which moves every night.
cranpose_app() {
    step cranpose
    rust_target cranpose-app
    cranpose_desktop "$here/cranpose-app" "$cache/targets/cranpose-app"
}

# Each other Rust app, unless what it reads did not change. perf-data holds
# the pictures of the patchwork's chat; Dioxus draws with the web page's CSS.
rust_app() {
    local app=$1
    rust_target "$app-app"
    local reads=("$app-app" perf-data chat-assets)
    case "$app" in
        freya) reads+=(wall-canvas fonts) ;;
        vizia|makepad) reads+=(wall-canvas native-canvas fonts) ;;
        dioxus) reads+=(web-app/www/style.css) ;;
    esac
    build "$app" "$app-app/target/release/perf-compare-$app" "${reads[@]}" -- \
        attempt "$app" cargo_app "$app-app"
}

# The Rust apps build with one codegen unit and fat LTO, so each build spends
# most of its time on one core: PERF_BUILD_LANES of them (a third of the
# cores by default) build at once, each in a target of its own. A lane's
# output follows when it ends.
lanes=${PERF_BUILD_LANES:-$(( ($(getconf _NPROCESSORS_ONLN) + 2) / 3 ))}
lane_names=()

# usage: in_lane NAME COMMAND...
in_lane() {
    local name=$1
    shift
    while (( $(jobs -rp | wc -l) >= lanes )); do
        sleep 1
    done
    mkdir -p "$cache/lanes"
    rm -f "$cache/lanes/$name.built"
    ("$@"; : > "$cache/lanes/$name.built") > "$cache/lanes/$name.out" 2>&1 &
    lane_names+=("$name")
}

# Waits for every lane, prints each one's output and fails when one failed. A
# lane that did its work leaves a file, since bash forgets the status of a job
# as soon as the system gives the job's number to another process, which the
# compilers of half an hour make likely.
lanes_done() {
    local name failed=0
    wait
    for name in ${lane_names[@]+"${lane_names[@]}"}; do
        cat "$cache/lanes/$name.out"
        if [[ ! -e $cache/lanes/$name.built ]]; then
            echo "$name: its build stopped"
            failed=1
        fi
    done
    lane_names=()
    return "$failed"
}

# An app built to WebAssembly: wasm-pack puts its module in pkg/, and the page
# that loads it goes beside that in the app's folder of browser-dist.
wasm_page() {
    local name=$1 app=$2
    shift 2
    mkdir -p "$here/browser-dist/$name"
    # wasm-pack leaves the snippets of an earlier version of a crate in pkg/.
    rm -rf "$here/$app/pkg" "$here/browser-dist/$name/pkg"
    (cd "$here/$app" && env -u CARGO_TARGET_DIR wasm-pack build --target web --release "$@")
    cp "$here/$app/index.html" "$here/browser-dist/$name/index.html"
    copy "$here/$app/pkg" "$here/browser-dist/$name/pkg"
}

# Cranpose's page, built as every Cranpose web app's release is: built once,
# opened in headless Chrome to record the pipelines its first screen draws
# with, and built again embedding them, so the page builds them as it starts
# (scripts/web/record_first_screen.mjs), with the exact GLSL of the WebGL
# stages they were built with beside its wasm (cranpose-first-screen-glsl).
# It records each viewport at the load the gauntlet opens there: tier 8 on a
# phone (frameworks.py) and 16 in a desktop window (the nightly's desktop.py
# --browser), while WebGL records tier 8 on both viewports so clip-superset
# reuse covers every gauntlet tier (1..16) with one shared GLSL set. A
# recording that fails leaves the first build, or ends the build on CI
# (scripts/web/recording_failed.sh). A second recording then finds the branches
# that its first screen does not run and moves them out of the functions that it
# runs (scripts/web/move_unrun_branches.sh). At last functions that are alike move
# next to each other (scripts/web/order_functions.sh) and the page asks for its
# module and its first screen's file while the browser reads the document
# (scripts/web/request_early.sh).
# Its app reads the whole workspace, which moves every night, so no earlier
# build stands in for it.
cranpose_page() {
    step cranpose-web
    rust_target cranpose-app
    wasm_page cranpose cranpose-app --no-default-features --features web,renderer-wgpu
    local recorded=$here/cranpose-app/target/first-screen
    local links=$here/browser-dist/cranpose/pkg/first_screen_glsl.txt
    local node
    node=$(command -v node || echo /opt/homebrew/bin/node)
    if "$node" "$here/../../scripts/web/record_first_screen.mjs" "$here/browser-dist" cranpose/index.html "$recorded" tier=8 tier=16 tier=8; then
        "$node" "$here/../../scripts/web/embed_first_screen.mjs" "$here/browser-dist/cranpose/pkg" "$recorded/first_screen_pipelines.bin"
        cargo run -q --manifest-path "$here/../../Cargo.toml" -p cranpose-shader-precompile \
            --bin cranpose-first-screen-glsl -- \
            "$recorded/first_screen_stages.txt" "$links"
        NODE="$node" "$here/../../scripts/web/move_unrun_branches.sh" "$here/../.." "$here/browser-dist" cranpose/index.html \
            "$recorded" "$here/browser-dist/cranpose/pkg/perf_compare_bg.wasm" tier=8 tier=16 tier=8
    else
        "$here/../../scripts/web/recording_failed.sh" \
            "cranpose-web: recording its first screen failed; the page builds its pipelines in its first frame"
    fi
    "$here/../../scripts/web/order_functions.sh" "$here/../.." "$here/browser-dist/cranpose/pkg/perf_compare_bg.wasm"
    "$here/../../scripts/web/request_early.sh" "$here/../.." "$here/browser-dist/cranpose/index.html" \
        "$here/browser-dist/cranpose/pkg/perf_compare_bg.wasm" "$links" "${links%/*}/first_screen_webgpu.json"
}

# Dioxus's page draws with the web page's CSS, which names Roboto beside it.
dioxus_page() {
    wasm_page dioxus dioxus-app
    cp "$here/web-app/www/style.css" "$here/browser-dist/dioxus/style.css"
    mkdir -p "$here/browser-dist/dioxus/fonts"
    cp "$here/fonts/"*.ttf "$here/browser-dist/dioxus/fonts/"
}

# What every build runs: Rust, Flutter, .NET and its workloads, Xcode, Node
# and the JDKs. A change to any of them builds every app again.
toolchains() {
    {
        # A tool the machine lacks, Xcode on Linux, stamps its error.
        set +e
        (cd "$here" && rustc -V)
        flutter --version --machine
        dotnet --version
        dotnet workload list
        xcodebuild -version
        node -v
        go version
        /usr/libexec/java_home -V
        true
    } 2>&1 | sha256 | cut -c1-16
}

# The stamp of the PATHS a build reads, as the checkout has them now (moved
# pins included), and of the toolchains.
stamp() {
    (cd "$here" && git ls-files -s -- "$@" && git diff HEAD -- "$@" && echo "$tools") | sha256 | cut -c1-16
}

# Where `linux` mode writes why each app it could not build is missing.
unbuilt_file=$here/linux-unbuilt.txt

# usage: build NAME OUTPUT PATHS... -- COMMAND...
# Runs COMMAND, which makes OUTPUT (a file or a folder, from this folder),
# unless the last build of NAME read the same PATHS and toolchains: then puts
# that build's OUTPUT back. The stamp is taken again after COMMAND, as a pin
# `attempt` put back changed what the build read. A COMMAND that fails leaves
# no OUTPUT, so no older build stands in for it: the night measures the apps
# that built, and the run page warns of the one that did not.
build() {
    local name=$1 output=$here/$2
    shift 2
    local paths=()
    while [[ $1 != -- ]]; do
        paths+=("$1")
        shift
    done
    shift
    local kept=$cache/built/$name
    if [[ -e $kept && $(cat "$kept.stamp" 2>/dev/null) == "$(stamp "${paths[@]}")" ]]; then
        echo "== $name: unchanged since its last build"
        mkdir -p "$(dirname "$output")"
        copy "$kept" "$output"
        return
    fi
    step "$name"
    mkdir -p "$cache/logs"
    if ! "$@" 2>&1 | tee "$cache/logs/$name.log"; then
        echo "::warning title=$name did not build::$name did not build, so the night measures the other apps without it"
        rm -rf "$output"
        if [[ $mode == linux ]]; then
            echo "$name: did not build: $(grep -E -i 'error' "$cache/logs/$name.log" | head -1 | cut -c1-200)" >> "$unbuilt_file"
        fi
        return
    fi
    mkdir -p "$cache/built"
    rm -rf "$kept" "$kept.stamp"
    copy "$output" "$kept"
    # A host that loses its power keeps the stamp and loses the program: every
    # later night then takes an empty file for the app's last build.
    sync
    stamp "${paths[@]}" > "$kept.stamp"
}

# usage: keep_apk APK NAME
# Hands APK over as NAME.apk. An app that did not build has none, and the
# phones measure the others.
keep_apk() {
    [[ ! -e $here/$1 ]] || cp "$here/$1" "$out/$2.apk"
}

# A bundle around a Rust app's program, in the app's build folder: the least
# Launch Services needs to start it. An app that did not build gets none.
bundled() {
    local app=$1 program=perf-compare-$1
    local bundle=$here/$app-app/build/$program.app
    rm -rf "$bundle"
    [[ -e $here/$app-app/target/release/$program ]] || return 0
    mkdir -p "$bundle/Contents/MacOS"
    cp "$here/$app-app/target/release/$program" "$bundle/Contents/MacOS/$program"
    cat > "$bundle/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleExecutable</key><string>$program</string>
    <key>CFBundleIdentifier</key><string>dev.perfcompare.$app</string>
    <key>CFBundleName</key><string>$program</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
PLIST
    if [[ $app == makepad ]]; then
        python3 "$here/$app-app/resources.py" "$bundle/Contents/Resources/makepad"
    fi
    codesign --force --sign - "$bundle"
}

case $mode in
desktop)
    prepare_sdks
    tools=$(toolchains)
    in_lane cranpose cranpose_app
    for app in egui slint iced gpui tauri dioxus xilem rune bui ferro zgui floem freya vizia makepad; do
        in_lane "$app" rust_app "$app"
    done
    lanes_done
    # Rune and BUI open no window when a process outside the login session
    # starts their programs, as the nightly's runner does: Launch Services
    # starts a bundle, so desktop.py opens each from one.
    for app in rune bui makepad; do
        bundled "$app"
    done
    build avalonia avalonia-app/bin/Release/net10.0/osx-arm64/publish avalonia-app shared-cs -- \
        attempt avalonia bash -c "cd '$here/avalonia-app' && dotnet publish -c Release -f net10.0 -p:TargetFrameworks=net10.0 -r osx-arm64"
    build fyne fyne-app/build/perf-compare-fyne fyne-app -- \
        attempt fyne "$here/fyne-app/build.sh"
    build swiftui swiftui-app/build/PerfSwiftUI.app swiftui-app shared-swift -- "$here/swiftui-app/build.sh"
    build appkit appkit-app/build/PerfAppKit.app appkit-app shared-swift -- "$here/appkit-app/build.sh"
    build flutter flutter-app/build/macos/Build/Products/Release/perf_flutter.app flutter-app -- \
        bash -c "cd '$here/flutter-app' && flutter build macos --release"
    build compose compose-desktop-app/build/compose/binaries/main/app/PerfCompose.app \
        compose-desktop-app shared-compose shared-kotlin -- \
        attempt compose-desktop bash -c "cd '$here/compose-desktop-app' && ./gradlew --no-daemon -q createDistributable"
    build electron electron-app/build/PerfElectron-darwin-arm64/PerfElectron.app electron-app -- \
        attempt electron bash -c "cd '$here/electron-app' && npm ci --ignore-scripts --no-audit --no-fund && npx --no-install electron-packager . PerfElectron --platform=darwin --arch=arm64 --out=build --overwrite --app-bundle-id=dev.perfcompare.electron"
    build web web-app/www/js web-app shared-ts -- \
        attempt web bash -c "cd '$here/web-app' && npm ci --ignore-scripts --no-audit --no-fund && npx tsc -p tsconfig.json"
    python3 "$here/versions.py" write "$here/desktop-versions.json" --platform desktop
    step framecount
    # A rebuild of the same source would only sign it again.
    framecount=$HOME/Applications/FrameCount.app
    source_hash=$(shasum -a 256 "$here/framecount/FrameCount.swift" | cut -d' ' -f1)
    if [[ $(cat "$framecount/Contents/Resources/source-sha256" 2>/dev/null) != "$source_hash" ]]; then
        "$here/framecount/build.sh"
    fi
    ;;
android)
    out=${2:?usage: build_apps.sh android DIR}
    mkdir -p "$out"
    prepare_sdks
    tools="$(toolchains)-$(git hash-object "$here/build_apps.sh")"
    build compose-android compose-app/app/build/outputs/apk/release/app-release.apk \
        compose-app shared-compose shared-kotlin -- \
        attempt compose bash -c "cd '$here/compose-app' && ./gradlew --no-daemon -q :app:assembleRelease"
    keep_apk "compose-app/app/build/outputs/apk/release/app-release.apk" compose
    build views views-app/app/build/outputs/apk/release/app-release.apk views-app shared-kotlin -- \
        attempt views bash -c "cd '$here/views-app' && ./gradlew --no-daemon -q :app:assembleRelease"
    keep_apk "views-app/app/build/outputs/apk/release/app-release.apk" views
    build flutter-android flutter-app/build/app/outputs/flutter-apk/app-release.apk flutter-app -- \
        bash -c "cd '$here/flutter-app' && flutter build apk --release --target-platform android-arm,android-arm64"
    keep_apk "flutter-app/build/app/outputs/flutter-apk/app-release.apk" flutter
    build rn rn-app/android/app/build/outputs/apk/release/app-release.apk rn-app shared-ts -- \
        attempt rn bash -c "cd '$here/rn-app' && npm ci --ignore-scripts --no-audit --no-fund && cd android && ./gradlew --no-daemon -q :app:assembleRelease"
    keep_apk "rn-app/android/app/build/outputs/apk/release/app-release.apk" rn
    # NativeScript signs its release build with a keystore it is handed: the
    # Android debug key, which Gradle signs the React Native build with.
    build nativescript nativescript-app/platforms/android/app/build/outputs/apk/release/app-release.apk \
        nativescript-app shared-ts -- \
        attempt nativescript bash -c "cd '$here/nativescript-app' && npm ci --no-audit --no-fund && npx ns build android --release --gradleArgs=-Pabis=armeabi-v7a,arm64-v8a --key-store-path '$HOME/.android/debug.keystore' --key-store-password android --key-store-alias androiddebugkey --key-store-alias-password android"
    keep_apk "nativescript-app/platforms/android/app/build/outputs/apk/release/app-release.apk" nativescript
    build lynx lynx-app/app/build/outputs/apk/release/app-release.apk lynx-app shared-ts -- \
        attempt lynx bash -c "cd '$here/lynx-app/page' && npm ci --no-audit --no-fund && npm run build && cd .. && ./gradlew --no-daemon -q :app:assembleRelease"
    keep_apk "lynx-app/app/build/outputs/apk/release/app-release.apk" lynx
    build maui maui-app/bin/Release/net10.0-android/publish/dev.perfcompare.maui-Signed.apk \
        maui-app shared-cs -- \
        bash -c "cd '$here/maui-app' && dotnet publish -c Release -f net10.0-android -p:AndroidSdkDirectory='$ANDROID_HOME'"
    keep_apk "maui-app/bin/Release/net10.0-android/publish/dev.perfcompare.maui-Signed.apk" maui
    build avalonia-android avalonia-app/bin/Release/net10.0-android/publish/dev.perfcompare.avalonia-Signed.apk \
        avalonia-app shared-cs -- \
        attempt avalonia bash -c "cd '$here/avalonia-app' && dotnet publish -c Release -f net10.0-android -p:AndroidSdkDirectory='$ANDROID_HOME'"
    keep_apk "avalonia-app/bin/Release/net10.0-android/publish/dev.perfcompare.avalonia-Signed.apk" avalonia
    for app in egui slint; do
        rust_target "$app-app"
        build "$app-android" "$app-app/build/outputs/apk/release/$app-release.apk" "$app-app" perf-data rust-android -- \
            attempt "$app" bash -c "cd '$here/rust-android' && env -u CARGO_TARGET_DIR ./gradlew --no-daemon -q :$app:assembleRelease"
        keep_apk "$app-app/build/outputs/apk/release/$app-release.apk" "$app"
    done
    # Capacitor's Android build needs JDK 21.
    jdk21=$(/usr/libexec/java_home -v 21)
    build web-android web-app/android/app/build/outputs/apk/release/app-release.apk web-app shared-ts -- \
        attempt web bash -c "cd '$here/web-app' && npm ci --ignore-scripts --no-audit --no-fund && npm run build && cd android && ./gradlew --no-daemon -q -Dorg.gradle.java.home='$jdk21' :app:assembleRelease"
    keep_apk "web-app/android/app/build/outputs/apk/release/app-release.apk" web
    python3 "$here/versions.py" write "$out/versions.json" --platform android
    ;;
browser)
    out=${2:?usage: build_apps.sh browser DIR}
    dist=$here/browser-dist
    mkdir -p "$out" "$dist"
    prepare_sdks
    tools=$(toolchains)
    cranpose_page
    # egui's shell on WebGL2, as on the phone's OpenGL ES.
    rust_target egui-app
    build egui-browser browser-dist/egui egui-app perf-data fonts -- \
        attempt egui wasm_page egui egui-app
    # Slint's FemtoVG renderer on WebGL2: Skia does not run in a browser.
    rust_target slint-app
    build slint-browser browser-dist/slint slint-app perf-data fonts -- \
        attempt slint wasm_page slint slint-app
    # iced on wgpu, which takes WebGPU where the browser has it.
    rust_target iced-app
    build iced-browser browser-dist/iced iced-app perf-data fonts -- \
        attempt iced wasm_page iced iced-app
    # Flutter's WebAssembly build, which falls back to JavaScript in a browser
    # without WasmGC, with Roboto in its assets.
    build flutter-browser browser-dist/flutter flutter-app fonts -- \
        bash -c "cd '$here/flutter-app' && cp '$here/fonts/'*.ttf assets/fonts/ && flutter build web --wasm --release --base-href /flutter/ && rm -rf '$dist/flutter' && ditto build/web '$dist/flutter'"
    # Avalonia's WebAssembly build, compiled ahead of time.
    build avalonia-browser browser-dist/avalonia avalonia-app shared-cs fonts -- \
        attempt avalonia bash -c "cd '$here/avalonia-app/Browser' && dotnet publish -c Release && rm -rf '$dist/avalonia' && ditto bin/Release/net10.0-browser/publish/wwwroot '$dist/avalonia'"
    # Compose Multiplatform for the web, compiled to WebAssembly: the
    # composables the Android app draws, with Roboto fetched beside the page.
    build compose-browser browser-dist/compose compose-browser-app shared-compose shared-kotlin fonts -- \
        attempt compose-desktop bash -c "cd '$here/compose-browser-app' && ./gradlew --no-daemon -q wasmJsBrowserDistribution && rm -rf '$dist/compose' && mkdir -p '$dist/compose/fonts' && ditto build/dist/wasmJs/productionExecutable '$dist/compose' && cp '$here/fonts/'*.ttf '$dist/compose/fonts/'"
    # Dioxus on its DOM renderer, with the web page's CSS and Roboto.
    rust_target dioxus-app
    build dioxus-browser browser-dist/dioxus dioxus-app perf-data web-app/www/style.css fonts -- \
        attempt dioxus dioxus_page
    # The page, with the Roboto files its style names.
    build web-browser browser-dist/web web-app shared-ts -- \
        attempt web bash -c "cd '$here/web-app' && npm ci --ignore-scripts --no-audit --no-fund && npx tsc -p tsconfig.json && rm -rf '$dist/web' && mkdir -p '$dist/web/fonts' && cp -R www/. '$dist/web/' && cp '$here/fonts/'*.ttf '$dist/web/fonts/'"
    copy "$dist" "$out"
    python3 "$here/versions.py" write "$out/versions.json" --platform browser
    ;;
cranpose-page)
    out=${2:?usage: build_apps.sh cranpose-page DIR}
    cranpose_page
    copy "$here/browser-dist/cranpose" "$out"
    ;;
release)
    repo_root=$(git -C "$here" rev-parse --show-toplevel)
    tag=${2:-}
    if [[ -z $tag ]]; then
        tag=$(python3 "$repo_root/scripts/perf/release_tag.py" --repo "$repo_root" --baseline)
        if [[ -z $tag ]]; then
            echo "HEAD matches latest release (or no release tag): no cranpose-release"
            rm -f "$here/cranpose-app/target-release"
            exit 0
        fi
    fi
    tree=$cache/release-tree
    # A tree whose repository record is gone (`actions/checkout` made the
    # checkout's .git again) is made again.
    if ! git -C "$tree" rev-parse --git-dir >/dev/null 2>&1; then
        rm -rf "$tree"
        git -C "$here" worktree prune
        git -C "$here" worktree add -q --force --detach "$tree" "$tag"
    fi
    # The tree belongs to the checkout of the runner that made it. Another
    # runner's checkout may not have fetched the tag yet, so the tree takes
    # the tag from this checkout.
    git -C "$tree" fetch -q "$repo_root" "+refs/tags/$tag:refs/tags/$tag"
    # Forced: the last build rewrote cranpose-app/Cargo.lock in this tree, and a
    # new release that differs in it would refuse the checkout.
    git -C "$tree" checkout -q -f --detach "$tag"
    app=$tree/benchmarks/compose-vs-cranpose/cranpose-app
    # A release before the desktop gauntlet has no `cranpose-release` to run.
    if ! grep -q 'pub fn run_desktop' "$app/src/lib.rs" 2>/dev/null; then
        echo "$tag has no desktop gauntlet: no cranpose-release"
        rm -f "$here/cranpose-app/target-release"
        exit 0
    fi
    step "cranpose $tag"
    mkdir -p "$cache/targets/cranpose-release"
    cranpose_desktop "$app" "$cache/targets/cranpose-release"
    # The desktop screens the release's app knows, which desktop.py runs it on.
    {
        echo gauntlet
        for screen in wall patchwork; do
            if grep -qF "\"$screen\"" "$app/src/lib.rs"; then
                echo "$screen"
            fi
        done
    } > "$cache/targets/cranpose-release/screens.txt"
    ln -sfn "$cache/targets/cranpose-release" "$here/cranpose-app/target-release"
    ;;
linux)
    # Avalonia's desktop build needs .NET alone, no workload.
    dotnet_sdk
    if ! command -v flutter >/dev/null; then
        flutter_ready
    fi
    tools=$(toolchains)
    : > "$unbuilt_file"
    in_lane cranpose cranpose_app
    for app in gpui egui slint iced dioxus xilem rune bui ferro zgui floem freya vizia makepad tauri; do
        in_lane "$app" rust_app "$app"
    done
    lanes_done
    # Makepad opens its resources relative to where it runs, which linux.py
    # makes its program's folder.
    if [[ -e $here/makepad-app/target/release/perf-compare-makepad ]]; then
        rm -rf "$here/makepad-app/target/release/makepad"
        python3 "$here/makepad-app/resources.py" "$here/makepad-app/target/release/makepad"
    fi
    build fyne fyne-app/build/perf-compare-fyne fyne-app -- \
        attempt fyne "$here/fyne-app/build.sh"
    # Skjár is an Odin toolkit: its build keeps Odin's compiler and Skjár's
    # checkout in the cache.
    build skjar skjar-app/build/perf-compare-skjar skjar-app perf-data chat-assets native-canvas wall-canvas -- \
        attempt skjar "$here/skjar-app/build.sh" "$cache/skjar"
    build compose compose-desktop-app/build/compose/binaries/main/app/PerfCompose \
        compose-desktop-app shared-compose shared-kotlin -- \
        attempt compose-desktop bash -c "cd '$here/compose-desktop-app' && ./gradlew --no-daemon -q createDistributable"
    build avalonia avalonia-app/bin/Release/net10.0/linux-x64/publish avalonia-app shared-cs -- \
        attempt avalonia bash -c "cd '$here/avalonia-app' && dotnet publish -c Release -f net10.0 -p:TargetFrameworks=net10.0 -r linux-x64"
    build web web-app/www/js web-app shared-ts -- \
        attempt web bash -c "cd '$here/web-app' && npm ci --no-audit --no-fund && npx tsc -p tsconfig.json"
    build electron electron-app/build/PerfElectron-linux-x64 electron-app -- \
        attempt electron bash -c "cd '$here/electron-app' && npm ci --no-audit --no-fund && npx --no-install electron-packager . PerfElectron --platform=linux --arch=x64 --out=build --overwrite"
    build flutter flutter-app/build/linux/x64/release/bundle flutter-app -- \
        bash -c "cd '$here/flutter-app' && flutter build linux --release"
    python3 "$here/versions.py" write "$here/linux-versions.json" --platform linux
    ;;
*)
    echo "usage: build_apps.sh desktop | android DIR | release TAG | browser DIR | linux" >&2
    exit 2
    ;;
esac

# Cranpose Guide

## Welcome

**Build apps with Compose in Rust.**

Cranpose uses the Jetpack Compose model. Composable functions describe the UI.
Cranpose recomposes the UI when observed state changes. Callbacks handle user actions.
Cranpose owns the platform window. It draws the UI and passes input to it.
It also provides device services.

### Map Compose APIs to Rust

| Jetpack Compose | Cranpose |
| --- | --- |
| `@Composable fun Screen()` | `#[composable] fn Screen()` |
| `remember { mutableStateOf(0) }` | `rememberMutableStateOf(\|\| 0)` |
| `count.value` | `count.get()` and `count.set(value)` |
| `Column { ... }` | `Column(modifier, spec, move \|\| { ... })` |
| `Modifier.padding(16.dp)` | `Modifier::empty().padding(16.0)` |
| `LazyColumn { items(...) }` | `LazyColumn(modifier, state, spec, move \|scope\| { ... })` |
| `LaunchedEffect(key) { ... }` | `LaunchedEffect(key, async move \|scope\| { ... })` |
| `DisposableEffect(key)` | `DisposableEffect` with `DisposableEffectResult` |
| `CompositionLocalProvider` | `CompositionLocalProvider` |
| `NavHost` | `NavHost` with `rememberNavController` |
| `collectAsStateWithLifecycle()` | `StateFlowCollect::collectAsStateWithLifecycle()` |

Rust closures replace Kotlin lambdas. Specs hold container options.
Parents pass state to children. Children send actions through callbacks.
Effects manage tasks and resources for the lifetime of a composable.

Start with **Get started** for a new app. **Compose integration** adds Rust UI
to an Android Compose app. **Native views** adds platform controls to Rust UI.
**Game engines** puts a game engine's scene in Rust UI, or Rust UI over a game.
[Services and patterns](services.md) lists what an app can do with files, video,
the camera, notifications and other services, by task.

## Get started

### Start with the project template

Install Rust with [rustup](https://rustup.rs/). Cargo creates packages and builds them with their dependencies. `Cargo.toml` serves the role of a Gradle build
file. A crate is a Rust library or executable.

The [Cranpose plugin for IntelliJ IDEA and RustRover](https://plugins.jetbrains.com/plugin/34594-cranpose)
includes the [cranpose-showcase project template](https://github.com/samoylenkodmitry/cranpose-showcase).
Install the plugin, then choose **File**, **New Project**, **Cranpose**. Select an empty
directory. The wizard creates the project, opens the source and starts a preview.

For a terminal workflow, choose **Use this template** on GitHub or clone the starter:

```sh
git clone https://github.com/samoylenkodmitry/cranpose-showcase.git my-app
cd my-app
cargo run --features desktop,renderer-wgpu
```

The starter holds the shared Rust UI and the build files of each platform: Gradle files for Android, scripts for iOS and a build script for the web. Replace the sample screens in `src/screens`. Keep data access in
`src/data` and screen models in `src/presentation`. Follow [app_architecture.md](app_architecture.md) for ViewModel/Flow layering, lints, CI, releases and `cranpose-build`.

### Preview in the IDE

Open a Rust source file, select **Split**, choose a Cargo binary or example, then
press **Run**. Save an edit to reload the preview. A changed literal updates the preview at once. Other supported edits compile and keep the app's state. Use **Restart**
after a structural or type change.

For a component preview, enable `cranpose/preview` in the desktop build and add a
parameterless fixture:

```sh
cargo add cranpose --features preview
```

```rust
use cranpose::prelude::*;

#[cranpose::preview(name = "Greeting", width = 320, height = 120)]
#[composable]
fn GreetingPreview() {
    Text(
        "Hello, Compose",
        Modifier::empty().padding(16.0),
        TextStyle::default(),
    );
}
```

The preview pane selects fixtures and display sizes. The layout inspector shows
bounds and links a selected node to source. Editor stability badges explain
parameter comparison and causes of recomposition. Hover a badge for details.
The [IDE guide](intellij.md) covers preview controls and platform builds.

### Create a package by hand

For a smaller project, create a package with a shared UI library:

```sh
cargo new my-app --lib
cd my-app
cargo add cranpose --features renderer-wgpu
cargo add anyhow
```

- `src/lib.rs` contains the UI and app logic for every platform.
- `src/main.rs` starts the desktop or iOS executable.
- `Cargo.toml` lists dependencies, features and build targets.
- `Cargo.lock` records the resolved dependencies. Commit this file with the app.

Keep the generated package and dependency entries in `Cargo.toml`. Add these sections:

```toml
[lib]
crate-type = ["rlib", "cdylib"]

[features]
default = ["desktop", "renderer-wgpu"]
renderer-wgpu = ["cranpose/renderer-wgpu"]
desktop = ["cranpose/desktop"]
android = ["cranpose/android"]
ios = ["cranpose/ios"]
```

`rlib` lets another Rust crate use the library. `cdylib` produces the shared library
Android loads and the WebAssembly module browsers load. Cargo converts the package
name `my-app` to the Rust import name `my_app` and the Android library name `my_app`.

Cargo features select optional code and dependencies. For example,
`android = ["cranpose/android"]` forwards your app's `android` feature to Cranpose.
`--no-default-features` replaces the default desktop feature set for a target build.

Replace `src/lib.rs`:

```rust preview=counter entry=Counter
use cranpose::prelude::*;

#[composable]
pub fn Counter() {
    let count = rememberMutableStateOf(|| 0_i32);
    Column(
        Modifier::empty().fill_max_size().padding(24.0),
        ColumnSpec::default().vertical_arrangement(LinearArrangement::SpacedBy(12.0)),
        move || {
            Text(
                format!("Count: {}", count.get()),
                Modifier::empty(),
                TextStyle::default(),
            );
            Button(
                Modifier::empty()
                    .height_in(48.0, f32::INFINITY)
                    .padding(12.0),
                ButtonSpec::default(),
                move || count.update(|value| *value += 1),
                || {
                    Text("Increment", Modifier::empty(), TextStyle::default());
                },
            );
        },
    );
}
```

`rememberMutableStateOf` retains the count between compositions. The state handle implements `Copy`. Each `move` closure gets a copy of the handle to the same count.
The closure syntax `move || { ... }` corresponds to a Kotlin lambda. `move` moves the captured values into the closure.

### Run on desktop

Build and run on Windows, Linux or macOS. The commands below use a native toolchain
on the target OS: Visual Studio C++ Build Tools on Windows, a C compiler and
X11/Wayland development packages on Linux, or Xcode Command Line Tools on macOS.
The app needs a GPU driver with a wgpu backend such as Vulkan, Metal or DirectX 12.
GitHub's Windows, Linux and macOS runners can build separate desktop artifacts.

For `cranpose-showcase`, run `cargo run --features desktop,renderer-wgpu`.
For the package created above, use this entry point.

Create `src/main.rs`:

```rust
use cranpose::AppLauncher;
use my_app::Counter;

fn main() -> anyhow::Result<()> {
    AppLauncher::new()
        .with_title("My app")
        .with_size(640, 480)
        .try_run(Counter)?;
    Ok(())
}
```

Run the executable from the package directory:

```sh
cargo run
```

Cargo builds the library and executable together. `?` returns a launch error to `main`. `Ok(())` reports success. Use `cargo run --release` for an optimized build.

### Run on Android

Use Windows, Linux or macOS with Android Studio and its SDK and NDK. The JDK must be one that the project's Android Gradle Plugin supports. Run the APK on a physical Android device
or an emulator. Match the ABI. ARM devices and Apple Silicon emulators take `arm64-v8a`. Intel and AMD emulators take `x86_64`. An emulator needs hardware virtualization.

The showcase starter includes the host. For an ARM device, run from the starter root:

```sh
cd android
./gradlew :app:installDebug -PshowcaseAbi=arm64-v8a
```

On Windows, use `gradlew.bat`. For a package created by hand, add the host as follows.

The Gradle host builds `src/lib.rs` as `libmy_app.so` and packages the library in
the APK. Add the Android entry point at the end of `src/lib.rs`:

```rust
cranpose::android_main! {
    launcher: cranpose::AppLauncher::new().with_title("My app"),
    content: Counter,
}
```

The macro connects the Android Activity to `Counter`. The macro expands on Android targets only. The desktop build still uses `src/main.rs`.

Install the Android SDK and NDK through Android Studio. Install the Rust targets
and Cargo's NDK build tool:

```sh
rustup target add aarch64-linux-android x86_64-linux-android
cargo install cargo-ndk
```

Copy the [showcase Android host](https://github.com/samoylenkodmitry/cranpose-showcase/tree/main/android) into `my-app/android`.
The directory contains the Gradle wrapper, settings and manifest. The settings
resolve the Cranpose Gradle plugin from your Cargo dependency.

In `android/app/build.gradle.kts`, set the package, label and ABIs:

```kotlin
plugins {
    id("com.android.application")
    id("dev.cranpose.android")
}

cranpose {
    workspaceRoot.set("../..")
    cargoPackage.set("my-app")
    label.set("My app")
    debugAbis.set(listOf("arm64-v8a", "x86_64"))
}
```

Keep the template's `android` block. Set `namespace` and `applicationId` to your
app ID, such as `com.example.myapp`. Set `sdk.dir` in `android/local.properties`
to your Android SDK directory, as in an Android Studio project.

Start an emulator or connect a device with USB debug access. From `my-app`:

```sh
cd android
./gradlew :app:installDebug
```

The plugin runs Cargo with `android,renderer-wgpu` and supplies the Cranpose Activity. It packages the `.so` of each ABI. Open **My app** from the device launcher.

### Run on iOS

An iOS build needs macOS and Xcode with the iOS SDK. A simulator runs on a Mac.
From Windows or Linux, [build on GitHub](#build-apple-apps-without-a-mac).
Use an iPhone or iPad for device tests. Device installs require an Apple development
identity and a provisioning profile.

The showcase starter provides `./ios/run-sim.sh`. For the manual package above,
the following steps create a simulator bundle.

The iOS launcher starts UIKit and renders into a Metal surface. The desktop `src/main.rs` also serves as the iOS entry point. The target and the Cargo feature select the host.

On an Apple Silicon Mac with Xcode and an iOS Simulator runtime:

```sh
rustup target add aarch64-apple-ios-sim aarch64-apple-ios
cargo build --bin my-app --target aarch64-apple-ios-sim --no-default-features --features ios,renderer-wgpu
```

For an Intel Mac, replace `aarch64-apple-ios-sim` with `x86_64-apple-ios`.

Package the executable in an app bundle. Create `ios/Info.plist`:

```xml
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleIdentifier</key><string>com.example.myapp</string>
    <key>CFBundleName</key><string>My app</string>
    <key>CFBundleExecutable</key><string>my-app</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleVersion</key><string>1</string>
    <key>CFBundleShortVersionString</key><string>1.0</string>
    <key>LSRequiresIPhoneOS</key><true/>
    <key>UILaunchScreen</key><dict/>
    <key>CADisableMinimumFrameDurationOnPhone</key><true/>
    <key>UIApplicationSupportsIndirectInputEvents</key><true/>
    <key>UIApplicationSceneManifest</key>
    <dict>
        <key>UIApplicationSupportsMultipleScenes</key><false/>
        <key>UISceneConfigurations</key>
        <dict>
            <key>UIWindowSceneSessionRoleApplication</key>
            <array><dict>
                <key>UISceneConfigurationName</key><string>Default Configuration</string>
                <key>UISceneDelegateClassName</key><string>CranposeSceneDelegate</string>
            </dict></array>
        </dict>
    </dict>
</dict>
</plist>
```

`CranposeSceneDelegate` connects the Cranpose window to the UIKit scene.
An iPhone with a ProMotion display draws the app at up to 120 Hz only with
`CADisableMinimumFrameDurationOnPhone`. The app draws at most 60 frames a
second without it.
A click of a mouse's right button on an iPad, or one with Control held, reaches
the app as a secondary click only with `UIApplicationSupportsIndirectInputEvents`.
Without it the app hears a finger.
With an Apple Silicon simulator open, run from `my-app`:

```sh
mkdir -p target/MyApp.app
cp target/aarch64-apple-ios-sim/debug/my-app target/MyApp.app/my-app
cp ios/Info.plist target/MyApp.app/Info.plist
codesign --force --sign - target/MyApp.app
xcrun simctl install booted target/MyApp.app
xcrun simctl launch booted com.example.myapp
```

For a physical device, use the `aarch64-apple-ios` target and sign the bundle with
your Apple development identity and provisioning profile. The
[iOS build scripts](../apps/ios-demo/ios/build-app.sh) show the bundle and signature steps.

### Build Apple apps without a Mac

Apple's SDK license allows the SDK only on Apple computers. The macOS and iOS code compiles on a Mac. [Cranpose Build](https://github.com/samoylenkodmitry/cranpose-build)
can use a GitHub-hosted macOS runner for that step and bring the package back to a
Windows or Linux computer. [Standard hosted runners are free for public repositories](https://docs.github.com/en/actions/reference/runners/github-hosted-runners). A private repository spends the account's Actions minutes.

Install Cranpose Build and the [GitHub CLI](https://cli.github.com). Sign in with `gh auth login`. Push the project to GitHub with `origin` as its remote. For the
manual package above, add `CranposeBuild.toml` beside `Cargo.toml` so the iOS bundle
uses the `Info.plist` from **Run on iOS**:

```toml
[app]
name = "My app"
identifier = "com.example.myapp"

[ios]
plist = "ios/Info.plist"
```

The showcase starter already has this file and the workflow. From the package
directory:

```sh
cranpose-build init-ci
git add .github/workflows/cranpose-build.yml CranposeBuild.toml
git commit -m "Build Apple packages on GitHub"
git push
cranpose-build build --platform ios --on github
```

`init-ci` writes a workflow that GitHub accepts only from the default branch.
`--on github` commits the working tree to a temporary branch without changing your
index or files, starts the workflow on that branch and downloads the package into
`dist/cranpose/<platform>/<profile>`. Ctrl+C cancels the run.

| Platform | Package | What another person needs |
| --- | --- | --- |
| `mac`, `mac-intel` | Ad-hoc signed `.app` | A Mac. They choose **Open Anyway** in **System Settings > Privacy & Security** after the first launch attempt. Notarization removes that step and needs a paid Apple Developer Program membership. |
| `ios` | Unsigned `.ipa` | An iPhone or iPad and a tool that signs the app with their Apple account: xtool, AltStore or SideStore. With a free Apple ID the app runs for 7 days, and an account can install 3 apps. |
| `ios-sim`, `ios-sim-intel` | Simulator `.app` | A Mac with the iOS Simulator. |

TestFlight and the App Store need a paid membership. The showcase's
[TestFlight guide](https://github.com/samoylenkodmitry/cranpose-showcase/blob/main/docs/testflight.md)
uploads from a workflow. That path needs no Mac either.

[xtool](https://xtool.sh) installs the `.ipa` on your own iPhone over USB from Linux,
or from Windows inside WSL. It asks for your Apple account once:

```sh
cranpose-build devices --platform ios
cranpose-build run --platform ios --on github --device <UDID>
```

xtool signs the app for that device under its own bundle ID. Open the app from the home screen. The iOS Simulator runs only on a Mac.

### Run in a browser

Build on Windows, Linux or macOS. Cranpose draws with WebGPU where the browser
offers it and with WebGL2 otherwise. Add `?backend=gl` or `?backend=webgpu` to
the URL to force one. Use `localhost` for local tests and HTTPS for a public host.
The showcase starter uses `./build-web.sh`, then serves `dist` as static files.
For the manual package above, add the web target and entry point:

Add the WebAssembly export helpers:

```sh
rustup target add wasm32-unknown-unknown
cargo install wasm-pack
cargo add wasm-bindgen --optional
cargo add wasm-bindgen-futures --optional
```

Add `web` under `[features]` in `Cargo.toml`:

```toml
web = ["cranpose/web", "dep:wasm-bindgen", "dep:wasm-bindgen-futures"]
```

Add the browser entry point and the page's global allocator at the end of
`src/lib.rs`:

```rust
#[cfg(all(feature = "web", target_arch = "wasm32"))]
#[global_allocator]
static HEAP: cranpose::web::Heap = cranpose::web::Heap::new();

#[cfg(all(feature = "web", target_arch = "wasm32"))]
#[wasm_bindgen::prelude::wasm_bindgen]
pub async fn run_app() -> Result<(), wasm_bindgen::JsValue> {
    cranpose::AppLauncher::new().run_web("app", Counter).await
}
```

`Heap` grows the WebAssembly memory ahead of need. The standard library's
allocator grows it one 64 KiB page at a time. Each growth costs the browser
tens of microseconds. A heavy page grew its memory 3,903 times while it
composed its first screen: 205 ms in Chrome on an Apple M3 Pro. The same page
grew its memory 26 times with `Heap`. A library never installs a global
allocator, so the app installs it.

Create `index.html` in `my-app`:

```html
<!doctype html>
<html lang="en">
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>My app</title>
<style>
    html, body { margin: 0; width: 100%; height: 100%; }
    canvas { display: block; width: 100%; height: 100%; }
</style>
<canvas id="app"></canvas>
<script type="module">
    import init, { run_app } from "./pkg/my_app.js";
    await init();
    await run_app();
</script>
</html>
```

Build the library and serve the package directory:

```sh
wasm-pack build --target web --out-dir pkg --no-default-features --features web,renderer-wgpu
python3 -m http.server 8000
```

Open `http://localhost:8000` in a browser. The page uses WebGPU where the
browser offers it and WebGL2 otherwise. Add `?backend=gl` or `?backend=webgpu`
to force one.
`wasm-pack` creates the WebAssembly module and JavaScript loader in `pkg`. The
canvas ID matches the first argument to `run_web`.

To show the frame rate, turn on the counter in the launcher with
`AppLauncher::new().with_fps_counter(true)`. The renderer draws it in the top right corner, outside the composition. The counter works on desktop and on the web. It shows the frames per second and the average, p95 and longest frame interval. It also shows the work time of a frame and the recompositions per second. A narrow window shows fewer fields
and keeps the frame rate and the work time.
[Cranpose Markets](https://samoylenkodmitry.github.io/cranpose-markets/)
([source](https://github.com/samoylenkodmitry/cranpose-markets)) shows it on
a screen of live market data.

Give wasm-opt a limit for functions with a single caller and the WebAssembly features of the browsers you support in `Cargo.toml`:

```toml
[package.metadata.wasm-pack.profile.release]
wasm-opt = ["-O3", "-ocimfs=100", "--mvp-features", "--enable-bulk-memory", "--enable-multivalue", "--enable-mutable-globals", "--enable-nontrapping-float-to-int", "--enable-reference-types", "--enable-sign-ext"]
```

By default wasm-opt folds every function that has one caller into that
caller. The browser compiles a function whole at its first call. A page then compiled large functions whose branches its first screen never ran. With the limit, the first frame of a heavy page on a Mate 20 X came 110-170 ms sooner. The frames after it cost the same.

The `--enable-*` features are the ones rustc emits for `wasm32-unknown-unknown`. Safari 15 and every later browser has them. wasm-bindgen removes the module's own list of features, so wasm-opt uses only the features you name. With `--all-features`, wasm-opt writes typed function references. WebKit before Safari 18 then rejects the whole module, in Safari and in every other iOS browser.

Build a release page with [cranpose-build](https://github.com/samoylenkodmitry/cranpose-build)
0.3.0 or later:

```sh
cranpose-build build --platform web --release
```

It builds the module with wasm-pack and opens the page in headless Chrome. Chrome draws the first screen at a phone's viewport. It draws it at a desktop's on a dense screen and on a plain one too. Each run is made on WebGL and on WebGPU where Chrome has it. The build records the pipelines of that first screen. It then builds the module again with those pipelines embedded. As it starts, the page builds the pipelines recorded at the size nearest its canvas. The browser compiles them while the page composes its first screen. The first frame then waits for no compile. On a Mate 20 X on WebGL, the first screen of a heavy page showed about 0.3 s sooner. On an Apple M5 on WebGPU with no shader cached, it showed about 0.15 s sooner. The build also writes `pkg/first_screen_glsl.txt`: the exact GLSL of each WebGL stage of that first screen. The program `cranpose-first-screen-glsl` of the app's own Cranpose version writes it. A page on WebGL fetches the file as it loads and compiles each first-screen program from its own GLSL. The file names the page's canvas. The page then makes the WebGL context of that canvas and links the programs of its first screen while the browser still reads the WebAssembly. A shape program compiled and linked on a Mate 20 X in 36-38 ms from its exact GLSL, against 53-56 ms from its template. Both files hold the app's own shaders too: each runtime shader and each scene material that the first whole picture draws with. The page compiles them while the browser still reads the WebAssembly. A shader that first draws in a later picture compiles then. On WebGPU a first visit does the same from `pkg/first_screen_webgpu.json`, on Android from version 12 on. The build writes the page directory to the `application` directory under `dist/cranpose/web/release`. It holds the HTML page, `pkg/` and the assets. `CHROME` names the Chrome executable when it is not in a usual place. Without Chrome, the build keeps the page it built first.

### Get the optimizations of the measured apps

Cranpose measures its speed on its benchmark and demo apps. A new project gets
the optimizations of those apps. The framework applies most of them in every
app. The [project template](https://github.com/samoylenkodmitry/cranpose-showcase)
carries the lines that an app writes itself. [Cranpose Build](https://github.com/samoylenkodmitry/cranpose-build)
runs the build steps.

The framework does this work in every app:

| Platform | Work |
| --- | --- |
| Desktop, Android and iOS | A launch keeps the driver's compiled pipelines in `pipeline-cache.bin` in the app's data directory, with the list of the pipelines it drew. The next launch builds those pipelines before its first frame. |
| Android | The app builds the pipelines of its last launches as soon as Android installs an update, before the first launch of the new version. The app asks the display for its fastest refresh rate during input and animation. It reports the work time of each frame to Android's performance hint service. The Gradle plugin supplies the activity, its manifest entries and the R8 rules of the framework's Java code. |
| ESP32 | `cranpose-platform-esp-idf` installs `SmallBlockAllocator` as the global allocator through its default `small-block-alloc` feature. |

The app carries these lines. The project template has them:

| Platform | Line | Effect |
| --- | --- | --- |
| Web | `static HEAP: cranpose::web::Heap` as the `#[global_allocator]` of `src/lib.rs`, as in [Run in a browser](#run-in-a-browser) | The first screen of a heavy page grew the WebAssembly memory 26 times in place of 3,903. |
| iOS | `CADisableMinimumFrameDurationOnPhone` set to true in `Info.plist`, as in [Run on iOS](#run-on-ios) | An iPhone with a ProMotion display draws the app at up to 120 Hz in place of 60. |
| iOS | `UIApplicationSupportsIndirectInputEvents` set to true in `Info.plist`, as in [Run on iOS](#run-on-ios) | A right click or a Control-click on an iPad opens a context menu in place of an ordinary tap. |

Cranpose Build runs these steps:

| Platform | Step |
| --- | --- |
| Web | A release build records the pipelines of the first screen in headless Chrome and embeds them. It writes the exact GLSL of the first screen's WebGL stages beside the module. |
| iOS | A package whose `Info.plist` lacks `CADisableMinimumFrameDurationOnPhone` gets the key set to true. |
| Linux x64 | `cranpose-build build --platform linux --release` links without unwind tables, keeps one copy of equal functions and packs the relocations. The benchmark app takes 15.3 MB in place of 17.6. The release profile needs `panic = "abort"` and `strip = true`. |

Build settings are the app's choice. Cranpose never sets them. The table lists
the settings of Cranpose's measured apps as recommendations:

| Setting | Cranpose's apps with it | Template |
| --- | --- | --- |
| `lto = true` and `codegen-units = 1` in `[profile.release]` | Benchmark app, desktop demo | Set |
| `panic = "abort"` and `strip = true` in `[profile.release]` | Benchmark app, desktop demo | Set |
| wasm-opt `-ocimfs=100` with the features of [Run in a browser](#run-in-a-browser) | Benchmark app, desktop demo, isolated demo | Set |
| The `release-log-info` feature of `cranpose` for Android | Benchmark app | Set |
| R8 (`isMinifyEnabled = true`) in the Android release build type | Benchmark app | Not set |
| `opt-level = 3` for `cranpose-wgpu` and `cranpose-naga` in `[profile.dev]` | Desktop demo | Not set |

Cargo skips `lto` for a library that is `cdylib` and `rlib` at once, as the
library of this guide is. Its Android library then links without `lto`.

`release-log-info` compiles the debug and trace log calls out of release
builds. The logger that Cranpose installs on Android prints Info and above, so
those calls never print there. The library of the Android benchmark got 150 KB
smaller. The Gradle plugin supplies the keep rules that R8 needs for the
framework's Java code.

## Ownership

### Capture state in callbacks

Rust gives each owned value one owner. `move` transfers captured values into a
closure. Values with `Copy`, such as integers and Cranpose state handles, copy
into each closure.

`MutableState<T>` holds a reference to composition-owned storage. Copy the handle
into child content and callbacks. Every handle reads and updates the same value.

```rust
use cranpose::prelude::*;

#[composable]
fn DraftEditor() {
    let drafts = rememberMutableStateOf(Vec::<String>::new);
    Column(Modifier::empty(), ColumnSpec::default(), move || {
        Text(
            format!("Drafts: {}", drafts.with(Vec::len)),
            Modifier::empty(),
            TextStyle::default(),
        );
        Button(
            Modifier::empty(),
            ButtonSpec::default(),
            move || drafts.update(|items| items.push(String::from("New draft"))),
            || {
                Text("Add draft", Modifier::empty(), TextStyle::default());
            },
        );
    });
}
```

The composition owns the vector. Both closures own a copy of `drafts`.
`.with(...)` borrows the vector. `.update(...)` edits the vector in place.
`.get()` returns a clone of the value. Prefer `.with(...)` for collections and large objects.

### Retain an object

Use `remember` for a value with composition lifetime. Borrow the value through
`.with(...)`. Use `rememberHandle` for an object shared by composables and callbacks.
Add the adapter with `cargo add cranpose-coroflow`.

```rust
use cranpose::prelude::*;
use cranpose_coroflow::{Handle, rememberHandle};

struct Catalog {
    names: Vec<String>,
}

#[composable]
fn CatalogCount(catalog: Handle<Catalog>) {
    let count = catalog.get().names.len();
    Text(
        format!("Books: {count}"),
        Modifier::empty(),
        TextStyle::default(),
    );
}

#[composable]
fn Library() {
    let catalog = rememberHandle(|| Catalog {
        names: vec![String::from("The Rust Book")],
    });
    CatalogCount(catalog);
}
```

`Handle<T>` implements `Copy`. `.get()` returns an `Rc<T>` and shares the object.
`Catalog` needs neither `Clone` nor `PartialEq`. A plain field change stays outside
Compose observation. Put observable fields in `MutableState` or `StateFlow`.

### Choose a lifetime

- A function owns local `String`, `Vec` and struct values until the scope ends.
- A `move` closure owns captured values until the closure drops.
- `remember` and `rememberMutableStateOf` retain values until their composition group leaves.
- A view-model store retains models until the owner leaves or its back-stack entry is removed.
- `Rc` shares ownership on one thread. `Arc` shares ownership across threads.

Callbacks retained by a component require `'static` captures. Capture owned values
or state handles. `'static` means that the closure borrows nothing from a stack frame. The callback still drops with its owner. UI state handles belong to the UI thread. Use a flow
for data shared with worker threads, as shown in **Shared app state**.

## State

### Give state an owner

Keep shared state in the closest common parent. Pass the current value and an action callback to each child:

```rust
use cranpose::prelude::*;

#[composable]
fn Stepper(value: i32, on_increment: impl Fn() + 'static) {
    Button(
        Modifier::empty(),
        ButtonSpec::default(),
        on_increment,
        move || {
            Text(
                format!("Add one: {value}"),
                Modifier::empty(),
                TextStyle::default(),
            );
        },
    );
}

#[composable]
fn StepperScreen() {
    let count = rememberMutableStateOf(|| 0);
    Stepper(count.get(), move || count.update(|value| *value += 1));
}
```

Change state in callbacks and effects.

### Borrow a state value

Use `.get()` for small values. Use `.with(...)` to borrow a collection:

```rust
use cranpose::prelude::*;

#[composable]
fn DraftCount(drafts: MutableState<Vec<String>>) {
    let count = drafts.with(Vec::len);
    Text(
        format!("Drafts: {count}"),
        Modifier::empty(),
        TextStyle::default(),
    );
}
```

- `remember(|| value)` retains an ordinary value. `.with(...)` borrows the stored value.
- `rememberMutableStateOf` retains observable state. A write schedules recomposition for readers of the state.
- `rememberKeyed` recreates a value when its key changes.
- `key` gives a group a stable identity across moves.

Cranpose discards remembered state when the composable leaves composition.
Save persistent state in a data store or preferences.

## Effects

### Load data when an input changes

`LaunchedEffect` runs a coroutine when the composable enters composition.
A key change cancels the running coroutine and starts a new request:

```rust
use cranpose::prelude::*;

#[composable]
fn RemoteText(url: String) {
    let result = rememberMutableStateOf(|| String::from("Please wait"));
    let client = local_http_client().current();
    LaunchedEffect(url.clone(), async move |_| {
        result.set(String::from("Please wait"));
        result.set(match client.get_text(&url).await {
            Ok(text) => text,
            Err(error) => format!("Request error: {error}"),
        });
    });
    Text(result.get(), Modifier::empty(), TextStyle::default());
}
```

Add an HTTP backend from your package directory. Cargo's target dependency sections select the backend. Desktop and mobile take the native backend. WebAssembly takes the browser backend:

```sh
cargo add cranpose-services --no-default-features --features http-native --target 'cfg(not(target_arch = "wasm32"))'
cargo add cranpose-services --no-default-features --features web-http --target 'cfg(target_arch = "wasm32")'
```

These commands write `[target.'cfg(...)'.dependencies]` sections in `Cargo.toml`.
`http-native` supplies the native HTTP client. `web-http` uses browser requests.
The target condition follows the compiled app. A web build on macOS selects `web-http`.
The launcher provides the selected backend through `local_http_client()`.

For Android, add this permission directly inside `<manifest>` in
`android/app/src/main/AndroidManifest.xml`:

```xml
<uses-permission android:name="android.permission.INTERNET" />
```

Use HTTPS URLs. For browser requests to another origin, configure the server's
`Access-Control-Allow-Origin` response header for your app's origin.

The URL is the key and the request's input. Each holds its own copy.
The coroutine runs on the UI runtime and yields while I/O completes.
A key change or composition exit cancels it. The coroutine stops at the
`.await` it waits on. No line after that `.await` runs. The body needs no check of its own. `scope.launch` starts a child coroutine. The effect's
cancellation also cancels the child.

### Move computation to a worker

`launch_background` computes on a native worker. Its result callback runs on the UI thread:

```rust
use cranpose::prelude::*;

#[composable]
fn WordCount(text: std::sync::Arc<str>) {
    let words = rememberMutableStateOf(|| 0_usize);
    LaunchedEffect(std::sync::Arc::clone(&text), async move |scope| {
        scope.launch_background(
            move |_| async move { text.split_whitespace().count() },
            move |count| words.set(count),
        );
    });
    Text(
        format!("Words: {}", words.get()),
        Modifier::empty(),
        TextStyle::default(),
    );
}
```

`Arc<str>` shares the input with the key and worker.
On web, this API runs on the browser event loop. Use a Web Worker for large computations.

### Write an effect as a Kotlin coroutine

An effect's block is an async closure. It runs as a coroutine on the UI
thread, as the block of Compose's `LaunchedEffect` does. The coroutine calls
map one to one:

| Kotlin | Rust |
| --- | --- |
| `LaunchedEffect(key) { ... }` | `LaunchedEffect(key, async move \|scope\| { ... })` |
| `LaunchedEffect(a, b) { ... }` | `LaunchedEffect((a, b), async move \|scope\| { ... })` |
| `delay(1.seconds)` | `delay(Duration::from_secs(1)).await` |
| `withFrameNanos { now -> ... }` | `scope.with_frame_nanos(\|now\| ...).await` |
| `launch { ... }` | `scope.launch(async move { ... })` |
| `withContext(Dispatchers.Default) { ... }` | `withBlocking(move \|\| ...).await` |
| `awaitCancellation()` | `std::future::pending::<()>().await` |
| `try { ... } finally { cleanup() }` | a value whose `Drop` runs the cleanup |
| `isActive` | `scope.is_active()` |
| `produceState(initial, key) { value = ... }` | `produceState(initial, key, async move \|scope\| { scope.set(...) })` |

Cancellation stops both at the same place. Kotlin throws a
`CancellationException` at the suspension point where the coroutine waits.
Rust drops the future at the `.await` where it waits. In both, no line after
that point runs. A loop needs no `isActive` check.

#### Repeat with a delay

```kotlin
var seconds by remember { mutableIntStateOf(0) }
LaunchedEffect(Unit) {
    while (true) {
        delay(1.seconds)
        seconds++
    }
}
```

```rust
let seconds = rememberMutableStateOf(|| 0_u32);
LaunchedEffect((), async move |_| loop {
    delay(Duration::from_secs(1)).await;
    seconds.update(|seconds| *seconds += 1);
});
```

The loop ends when its call site leaves the composition. The timer that would
have woken it then wakes nothing.

#### Run once per frame

```kotlin
var angle by remember { mutableFloatStateOf(0f) }
LaunchedEffect(Unit) {
    val start = withFrameNanos { it }
    while (true) {
        withFrameNanos { now -> angle = (now - start) / 1e9f * 90f }
    }
}
```

```rust
let angle = rememberMutableStateOf(|| 0.0_f32);
LaunchedEffect((), async move |scope| {
    let start = scope.with_frame_nanos(|now| now).await;
    loop {
        scope
            .with_frame_nanos(|now| angle.set(now.saturating_sub(start) as f32 / 1e9 * 90.0))
            .await;
    }
});
```

A waiting `with_frame_nanos` asks the window for a frame. A cancelled loop
asks for none. A state that changes every frame recomposes its readers every
frame. Read it in a draw closure to redraw without recomposition.

#### Fetch over the network

```kotlin
var text by remember { mutableStateOf("Loading") }
LaunchedEffect(url) {
    text = client.get(url).bodyAsText()
}
```

```rust
let text = rememberMutableStateOf(|| String::from("Loading"));
let client = local_http_client().current();
LaunchedEffect(url.clone(), async move |_| {
    text.set(match client.get_text(&url).await {
        Ok(body) => body,
        Err(error) => error.to_string(),
    });
});
```

The native client runs each transfer on a thread of its own. In a browser,
`fetch` runs the transfer. The UI thread stays free while the request waits.

#### Compute off the UI thread

```kotlin
var report by remember { mutableStateOf<Report?>(null) }
LaunchedEffect(json) {
    report = withContext(Dispatchers.Default) { parseReport(json) }
}
```

```rust
let report = rememberMutableStateOf(|| None::<Report>);
LaunchedEffect(Arc::clone(&json), async move |_| {
    report.set(withBlocking(move || parse_report(&json)).await.ok());
});
```

`withBlocking` runs the closure on a bounded pool of worker threads. The effect
resumes with its result. The closure and the result must be `Send`. An
`Arc<str>` crosses to the worker. An `Rc` does not. A cancelled effect drops
its wait. A closure that has already started still runs to its end on the
worker. Its result goes nowhere. A browser page has one thread. There
`withBlocking` returns `BlockingError::Unsupported` without running the
closure.

A worker job runs off the UI thread on every platform, the browser included.
Mark a function `#[worker_job]` and pass its call to the same `withBlocking`:

```rust
#[worker_job]
fn parse_report(json: String) -> Vec<u8> {
    Report::parse(&json).to_bytes()
}

LaunchedEffect(json.clone(), async move |_| {
    let bytes = withBlocking(parse_report.with(json)).await.ok();
    report.set(bytes.map(Report::from_bytes));
});
```

The job runs on the same pool of worker threads. In a browser it runs in a Web
Worker, which loads the page's wasm module again and has a memory of its own.
So the job takes one input and returns one output, and both cross as bytes:
their types implement `WorkerData`, as `Vec<u8>`, `String` and the number types
do. The function captures nothing. Its name is the job's name, one of a kind in
the app. A page starts a worker with its first job, runs at most four, and
closes one that sat idle for 30 seconds.

#### Start child tasks

```kotlin
LaunchedEffect(Unit) {
    launch { pollPrices() }
    launch { pollNews() }
}
```

```rust
LaunchedEffect((), async move |scope| {
    scope.launch(poll_prices(prices));
    scope.launch(poll_news(news));
});
```

The children run side by side. The effect's cancellation cancels them too.

#### Read the newest argument in a long effect

```kotlin
@Composable
fun Reminder(message: String) {
    val latest by rememberUpdatedState(message)
    LaunchedEffect(Unit) {
        delay(3.seconds)
        show(latest)
    }
}
```

```rust
#[composable]
fn Reminder(message: String) {
    let latest = rememberUpdatedState(message);
    LaunchedEffect((), async move |_| {
        delay(Duration::from_secs(3)).await;
        show(&latest.get());
    });
}
```

The key `()` keeps one effect running across recompositions. `latest` holds the
newest `message` when the delay ends.

#### Clean up when the effect stops

```kotlin
LaunchedEffect(Unit) {
    val session = openCamera()
    try {
        awaitCancellation()
    } finally {
        session.close()
    }
}
```

```rust
LaunchedEffect((), async move |_| {
    let _session = open_camera();
    std::future::pending::<()>().await;
});
```

Rust has no `finally` for a cancelled future. The future drops instead, with
every value it holds. `_session` closes the camera in its `Drop`. For cleanup
with no waiting, use `DisposableEffect`, as **Release a resource when its
screen closes** shows.

#### Produce state from a coroutine

```kotlin
val text by produceState(initialValue = "Loading", url) {
    value = client.get(url).bodyAsText()
}
```

```rust
let text = produceState(String::from("Loading"), url.clone(), async move |scope| {
    scope.set(client.get_text(&url).await.unwrap_or_else(|error| error.to_string()));
});
```

`text` is a `State<String>`. A change of `url` cancels the producer and starts a
new one.

### Start a task from a button

`rememberCoroutineScope` ties button tasks to the screen's lifetime:

```rust
use cranpose::prelude::*;
use std::time::Duration;

#[composable]
fn DelayedMessage() {
    let message = rememberMutableStateOf(|| "Ready");
    let scope = rememberCoroutineScope();
    Button(
        Modifier::empty(),
        ButtonSpec::default(),
        move || {
            message.set("Please wait");
            scope.launch(async move {
                delay(Duration::from_secs(1)).await;
                message.set("Done");
            });
        },
        move || {
            Text(message.get(), Modifier::empty(), TextStyle::default());
        },
    );
}
```

### Release a resource when its screen closes

`DisposableEffect` acquires a resource. Its result supplies cleanup:

```rust
use cranpose::prelude::*;

#[composable]
fn CameraSession() {
    let error = rememberMutableStateOf(|| None::<String>);
    DisposableEffect((), move |_| {
        if let Err(failure) = start_camera() {
            error.set(Some(failure.to_string()));
        }
        DisposableEffectResult::new(stop_camera)
    });
    if let Some(message) = error.get() {
        Text(message, Modifier::empty(), TextStyle::default());
    }
}
```

Mount this composable while the screen needs the camera. Its removal stops the camera.
Use `rememberUpdatedState` to pass fresh values into an effect with a stable key.
Use `SideEffect` to publish values after composition commits.

## Flows

### Expose observable data

`coroflow` supplies Kotlin-style `Flow`, `StateFlow`, `MutableStateFlow`,
`SharedFlow`, coroutine scopes and operators. `cranpose-coroflow` connects flows
to Compose state.

```sh
cargo add coroflow cranpose-coroflow
```

Keep a mutable flow inside the data owner. Expose a read-only `StateFlow` to the UI:

```rust
use coroflow::{MutableStateFlow, StateFlow};

struct CounterStore {
    count: MutableStateFlow<u32>,
}

impl CounterStore {
    fn new() -> Self {
        Self {
            count: MutableStateFlow::new(0),
        }
    }

    fn count(&self) -> StateFlow<u32> {
        self.count.as_state_flow()
    }

    fn increment(&self) {
        self.count.update(|value| value + 1);
    }
}
```

`StateFlow` holds a current value. An update emits when the value differs from the previous value.
`.update(...)` applies an atomic change. A concurrent writer can make the update closure run again. Keep side effects outside the closure.

### Collect in a composable

```rust
use coroflow::StateFlow;
use cranpose::prelude::*;
use cranpose_coroflow::{Handle, StateFlowCollect};

#[composable]
fn DownloadStatus(progress: Handle<StateFlow<u32>>) {
    let percent = progress.get().collectAsStateWithLifecycle();
    Text(
        format!("Download: {}%", percent.get()),
        Modifier::empty(),
        TextStyle::default(),
    );
}
```

Create the stable handle in the parent with
`rememberHandle(|| repository.progress())`. The repository returns a `StateFlow<u32>`.
`collectAsStateWithLifecycle` collects while the host is at least `Started`.
`Stopped` pauses collection. A return to `Started` reads the latest value.
`collectAsState` collects for the composition's lifetime.

### Map Kotlin flow concepts

- `MutableStateFlow<T>` stores shared current state. Consumers use `StateFlow<T>`.
- `Flow<T>` emits a sequence. `FlowCollect::collectAsState(initial)` supplies the initial UI value.
- `SharedFlow<T>` broadcasts events. Choose replay and buffer policy for the event stream.
- `map`, `combine`, `distinct_until_changed` and `state_in` derive state from upstream flows.

Use a state flow for a persistent condition, such as download progress or a selected
account. Use an event stream for a one-time action, such as a toast request.
The [showcase view model](https://github.com/samoylenkodmitry/cranpose-showcase/blob/main/src/presentation/body_card_view_model.rs)
combines repository flows and exposes UI state with `state_in`.

## View models

### Give screen logic a scope

`viewModel(key, factory)` corresponds to Android's `viewModel(key) { ... }`.
The factory receives a `MainScope`, the equivalent of `viewModelScope`.
Retain the scope in the model to own async tasks.

```rust
use coroflow::{MainScope, MutableStateFlow, StateFlow};
use cranpose::prelude::*;
use cranpose_coroflow::{StateFlowCollect, ViewModelStoreOwner, viewModel};

struct CounterModel {
    count: MutableStateFlow<u32>,
    scope: MainScope,
}

impl CounterModel {
    fn new(scope: MainScope) -> Self {
        Self {
            count: MutableStateFlow::new(0),
            scope,
        }
    }

    fn count(&self) -> StateFlow<u32> {
        self.count.as_state_flow()
    }

    fn increment(&self) {
        self.count.update(|value| value + 1);
    }

    fn increment_later(&self) {
        let count = self.count.clone();
        self.scope.launch(async move {
            cranpose::prelude::delay(std::time::Duration::from_secs(1)).await;
            count.update(|value| value + 1);
        });
    }
}

#[composable]
fn CounterRoute() {
    let model = viewModel((), CounterModel::new);
    let count = model.get().count().collectAsStateWithLifecycle();
    Column(Modifier::empty(), ColumnSpec::default(), move || {
        Text(
            format!("Count: {}", count.get()),
            Modifier::empty(),
            TextStyle::default(),
        );
        Button(
            Modifier::empty(),
            ButtonSpec::default(),
            move || model.get().increment(),
            || {
                Text("Add now", Modifier::empty(), TextStyle::default());
            },
        );
        Button(
            Modifier::empty(),
            ButtonSpec::default(),
            move || model.get().increment_later(),
            || {
                Text(
                    "Add after one second",
                    Modifier::empty(),
                    TextStyle::default(),
                );
            },
        );
    });
}

#[composable]
fn StandaloneScreen() {
    ViewModelStoreOwner(CounterRoute);
}
```

The async task owns a cloned flow handle. Both handles share the same counter.
UI callbacks copy the model's `Handle`.

### Choose the model owner

`NavHost` provides a store for each back-stack entry. The model survives while the
entry remains in the stack, including time behind another destination.
`ViewModelStoreOwner` provides a store for a dialog, screen or other subtree.
The removal of the owner releases the model. The model's scope cancels its tasks.

Use `viewModel(item_id, factory)` for one model per list item. A row can leave the
viewport and return to the same model. `ProvideViewModelStore` accepts a store
with test models. `SavedStateHandle` stores small values to restore. A database or a file holds persistent documents. `SavedStateHandle::current()` in a model's
factory gives the back-stack entry's handle: its values come back with a restored
back stack and go when the entry is popped.

The showcase separates [presentation models](https://github.com/samoylenkodmitry/cranpose-showcase/tree/main/src/presentation)
from [screens](https://github.com/samoylenkodmitry/cranpose-showcase/tree/main/src/screens).
Screens collect state and send user actions to model methods.

## Shared app state

### Share a custom struct with a worker

Use a `MutableStateFlow` inside a custom store. Wrap the store in `Arc` when UI
and worker threads both own the store. Use `Handle` to pass the store between
composables. Rust declares fields in a `struct` and methods in an `impl` block.
The state below contains a completed-work count and a user-editable goal.

```rust
use coroflow::{MutableStateFlow, StateFlow};
use cranpose::prelude::*;
use cranpose_coroflow::{Handle, StateFlowCollect, rememberHandle};
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq)]
struct WorkState {
    completed: u32,
    goal: u32,
}

struct WorkStore {
    state: MutableStateFlow<WorkState>,
}

impl WorkStore {
    fn new() -> Self {
        Self {
            state: MutableStateFlow::new(WorkState {
                completed: 0,
                goal: 100,
            }),
        }
    }

    fn state(&self) -> StateFlow<WorkState> {
        self.state.as_state_flow()
    }

    fn complete_one(&self) {
        self.state.update(|value| WorkState {
            completed: value.completed + 1,
            ..*value
        });
    }

    fn extend_goal(&self) {
        self.state.update(|value| WorkState {
            goal: value.goal + 10,
            ..*value
        });
    }
}

#[composable]
fn WorkSummary(store: Handle<Arc<WorkStore>>) {
    let state = store.get().state().collectAsStateWithLifecycle();
    let value = state.get();
    Text(
        format!("Completed: {} / {}", value.completed, value.goal),
        Modifier::empty(),
        TextStyle::default(),
    );
}

#[composable]
fn GoalButton(store: Handle<Arc<WorkStore>>) {
    Button(
        Modifier::empty(),
        ButtonSpec::default(),
        move || store.get().extend_goal(),
        || {
            Text("Add 10 to goal", Modifier::empty(), TextStyle::default());
        },
    );
}

#[composable]
fn WorkScreen() {
    let store = rememberHandle(|| Arc::new(WorkStore::new()));
    LaunchedEffect((), move |scope| {
        let worker = Arc::clone(store.get().as_ref());
        scope.launch_background(
            move |token| async move {
                for _ in 0..100 {
                    if token.is_cancelled() {
                        break;
                    }
                    worker.complete_one();
                }
            },
            |_| {},
        );
    });
    Column(Modifier::empty(), ColumnSpec::default(), move || {
        WorkSummary(store);
        GoalButton(store);
    });
}
```

The UI updates `goal`. The worker updates `completed`. Each atomic update preserves
the other field across concurrent changes. The flow owns the current `WorkState`.

`Arc::clone` creates one worker owner. Composable calls copy `Handle`.
The UI releases its owner when `WorkScreen` leaves composition. The worker releases
its owner when the job ends. The cancellation token lets long jobs stop early.
On WebAssembly, `launch_background` uses the browser event loop. A Web Worker needs
a message boundary for CPU-heavy work.

## Composition locals

Add the provider types with `cargo add cranpose-core`.

### Read platform values

Composition locals correspond to Compose's `LocalDensity`, `LocalLayoutDirection`
and service providers. `.current()` reads the nearest provider and subscribes the
composable to changes. The launcher supplies platform values. A subtree can override them for a preview or a test.

```rust
use cranpose::prelude::*;

#[composable]
fn SafeContent() {
    let safe = local_safe_area_insets().current();
    let keyboard = local_ime_insets().current();
    Column(
        Modifier::empty().padding_each(
            safe.left,
            safe.top,
            safe.right,
            safe.bottom.max(keyboard.bottom),
        ),
        ColumnSpec::default(),
        || {
            Text(
                "Content above the keyboard",
                Modifier::empty(),
                TextStyle::default(),
            );
        },
    );
}
```

### Override density and direction

`local_density()` supplies pixel density and font scale.
`local_layout_direction()` supplies left-to-right or right-to-left layout.

```rust
use cranpose::prelude::*;
use cranpose_core::CompositionLocalProvider;

#[composable]
fn ArabicPreview() {
    CompositionLocalProvider([local_density().provides(Density::new(1.0, 1.3))], || {
        ProvideLayoutDirection(LayoutDirection::Rtl, || {
            Text("مرحبا", Modifier::empty(), TextStyle::default());
        });
    });
}
```

### Override theme and accessibility

`local_system_theme()` exposes `SystemTheme::Light` or `SystemTheme::Dark`.
`local_accessibility_options()` exposes font scale, motion, transparency and contrast
preferences. `local_accessibility_state()` exposes active assistive services.

```rust
use cranpose::prelude::*;

#[composable]
fn LargeTextPreview() {
    ProvideSystemTheme(SystemTheme::Dark, || {
        ProvideAccessibilityOptions(
            AccessibilityOptions {
                font_scale: 1.5,
                reduce_motion: true,
                ..Default::default()
            },
            || {
                Text("Account settings", Modifier::empty(), TextStyle::default());
            },
        );
    });
}
```

### Read services and screen context

- `local_http_client()` supplies HTTP requests.
- `local_uri_handler()` and `local_share_sheet()` open links and share content.
- `local_file_picker()` and `local_image_picker()` select documents and images.
- `local_audio()`, `local_haptics()` and `local_notifier()` access device services.
- `local_launch_args()` supplies launch arguments and deep-link values.
- `local_lifecycle_state()` supplies the host lifecycle.
- `local_focus_manager()` moves or clears keyboard focus.
- `local_announcer()` announces a status change to assistive technology.
- `LocalWindowState::current()` reads the nearest `.window(...)` state.

Service providers use names such as `ProvideUriHandler`, `ProvideFilePicker`,
`ProvideAudio`, `ProvideHaptics` and `ProvideNotifier`. Supply a service implementation
to replace the platform service within a subtree. **Platform services** contains
complete call examples. Layout and text components also provide locals for lazy-item
keys, modal depth, focus reveal and text-surface contrast.

### Supply a test HTTP service

Provide a stub to exercise the same request code in a preview or a test:

```rust
use cranpose::prelude::*;
use cranpose_core::CompositionLocalProvider;
use std::sync::Arc;

#[composable]
fn RequestPreview() {
    let client = remember(|| {
        let client: HttpClientRef = Arc::new(StubHttpClient::with_body(b"Sample response"));
        client
    });
    client.with(|client| {
        CompositionLocalProvider([local_http_client().provides(Arc::clone(client))], || {
            let response = rememberMutableStateOf(String::new);
            let client = local_http_client().current();
            LaunchedEffect((), async move |_| {
                let result = client.get_text("https://example.test/message").await;
                response.set(result.unwrap_or_else(|error| error.to_string()));
            });
            Text(response.get(), Modifier::empty(), TextStyle::default());
        });
    });
}
```

The request returns the stub body. Other subtrees keep their own HTTP provider.

### Provide app values

A composition local supplies a value to descendants:

```rust
use cranpose::prelude::*;
use cranpose_core::{CompositionLocal, CompositionLocalProvider, compositionLocalOf};

thread_local! {
    static LOCAL_USER: CompositionLocal<&'static str> = compositionLocalOf(|| "Guest");
}

#[composable]
fn UserLabel() {
    let user = LOCAL_USER.with(CompositionLocal::current);
    Text(user, Modifier::empty(), TextStyle::default());
}

#[composable]
fn AccountScreen() {
    LOCAL_USER.with(|user| {
        CompositionLocalProvider([user.provides("Ada")], UserLabel);
    });
}
```

Outside this provider, `UserLabel` reads the default: `Guest`.

## App lifecycle

### Match the host lifecycle

`Created`, `Started`, `Resumed`, `Paused`, `Stopped` and `Destroyed` describe the host.
`Paused` remains at least `Started`: the UI remains visible while another surface
has focus. A stopped host pauses lifecycle-aware collectors.

- **Android:** Activity start, resume, pause, stop and destroy callbacks drive the states.
- **iOS:** an active app is resumed. An inactive app is paused: a system sheet such as Face ID, Control Center or the app switcher covers it. An app in the background is stopped. Shutdown destroys the host.
- **Desktop:** a visible app with a focused window is resumed. A visible app with focus elsewhere is paused. An occluded or minimized main window stops the host.
- **Web:** a visible, focused page is resumed. A visible page with focus elsewhere is paused. A hidden tab or minimized browser stops the host.

Read the lifecycle as Compose state:

```rust
use cranpose::prelude::*;

#[composable]
fn HostStatus() {
    let lifecycle = rememberLifecycleState();
    Text(
        format!("Host: {:?}", lifecycle.get()),
        Modifier::empty(),
        TextStyle::default(),
    );
}
```

A screen can read `local_lifecycle_state().current()` instead, as a Compose screen reads `LocalLifecycleOwner`.
It composes again on each transition. A screen that does not read the local stays as it is.
No shell installs a provider. The default of the local follows the host. An app that never reads the local pays nothing.

### Pair resource use with visibility

Add `cranpose-coroflow` for `LifecycleStartEffect` and `LifecycleResumeEffect`.
This camera session starts while the host has focus and stops on pause or
composition exit:

```rust
use cranpose::prelude::*;
use cranpose_coroflow::LifecycleResumeEffect;

#[composable]
fn FocusedCamera() {
    let error = rememberMutableStateOf(|| None::<String>);
    LifecycleResumeEffect((), move |scope| {
        error.set(start_camera().err().map(|failure| failure.to_string()));
        scope.on_pause_or_dispose(stop_camera)
    });
    if let Some(message) = error.get() {
        Text(message, Modifier::empty(), TextStyle::default());
    }
}
```

Declare `Use::camera("...")` in the build script, as described in **Platform services**.
Use `LifecycleStartEffect` with `on_stop_or_dispose` for work allowed while the UI
remains visible.

### Separate screen lifetime from app lifetime

`DisposableEffect` ends when its keys change or its composition group leaves.
`LaunchedEffect` cancels composition-owned tasks at the same boundary.
App focus and visibility can change while the screen remains composed. Use a
lifecycle effect for focus-sensitive resources and `collectAsStateWithLifecycle`
for screen data. Save user edits when they occur. The end of the process can skip a final lifecycle callback.

## Navigation

### Define destinations

Add the navigation crate:

```sh
cargo add cranpose-navigation
```

Use an enum for routes and their arguments:

```rust
use cranpose::prelude::*;
use cranpose_navigation::{NavHost, rememberNavController};

#[derive(Clone, Copy, PartialEq)]
enum Route {
    Home,
    Article(u64),
}

#[composable]
fn App() {
    let nav = rememberNavController(Route::Home);
    NavHost(nav, move |route| match route {
        Route::Home => {
            Button(
                Modifier::empty(),
                ButtonSpec::default(),
                move || nav.navigate(Route::Article(42)),
                || {
                    Text("Read article", Modifier::empty(), TextStyle::default());
                },
            );
        }
        Route::Article(id) => {
            Button(
                Modifier::empty(),
                ButtonSpec::default(),
                move || {
                    nav.navigate_up();
                },
                move || {
                    Text(
                        format!("Article {id}: go back"),
                        Modifier::empty(),
                        TextStyle::default(),
                    );
                },
            );
        }
    });
}
```

`NavHost` handles back navigation and owns a view-model store per entry.
Use `navigate_with` and `NavOptions` to replace part of the stack.
Use `NavHostWith` to set the transition, or `NavHostWithTransitions` for one transition each for a new screen and for a pop. `NavTransitions::slide` moves screens side by side. `SwipeBackArea` around the host goes back from a sideways drag over any part of a screen.

For a destination that shows as a dialog, like Compose's `dialog(route)`, use `NavHostWithDialogs(nav, transition, |route| matches!(route, Route::Confirm).then(DialogSpec::default), content)`. The dialog shows over the screen beneath it. The back gesture or a tap outside pops it.

For a tab bar, switch tabs with `navigate_with(tab, NavOptions::new().pop_up_to(start, false).save_state().launch_single_top().restore_state())`. The tab you leave keeps its entries with their view models and saved state. The tab you return to comes back as you left it.

A screen leaves the composition while another covers it. Its scroll state leaves with it. Give a scroller a saved state so it comes back where the user left it:
`rememberSaveableLazyListState("inbox")` serves a `LazyColumn` or a `LazyRow`. The other scrollers have `rememberSaveableLazyGridState`, `rememberSaveableLazyStaggeredGridState`, `rememberSaveablePagerState` and `rememberSaveableScrollState`. Each saves under its key in the entry's saveable scope, also across
a restart. A grid comes back to its first visible item with another column
count.

## Animation and graphics

### Animate a value

Add the animation crate:

```sh
cargo add cranpose-animation
```

This tween changes opacity over 180 milliseconds:

```rust
use cranpose::prelude::*;
use cranpose_animation::{Easing, animateFloatAsState, tween};

#[composable]
fn FadingLabel(visible: bool) {
    let alpha = animateFloatAsState(
        if visible { 1.0 } else { 0.0 },
        tween(180, Easing::EaseOut),
        "label-opacity",
    );
    Text(
        "Saved",
        Modifier::empty().graphics_layer(move || GraphicsLayer {
            alpha: alpha.get(),
            ..Default::default()
        }),
        TextStyle::default(),
    );
}
```

The layer reads `alpha` each frame. The label keeps its layout space.
Use `AnimatedVisibility` for content entry and exit. Use `AnimatedContent` to switch content with a transition. Use `Crossfade` to fade between contents.
Use `spring(...)` for spring motion.

### Draw custom content

`Canvas` uses local coordinates:

```rust
use cranpose::prelude::*;

#[composable]
fn StatusDot() {
    Canvas(Modifier::empty().size_points(24.0, 24.0), |draw| {
        draw.draw_circle(
            Brush::solid(Color::from_rgb_u8(40, 160, 100)),
            Point { x: 12.0, y: 12.0 },
            8.0,
        );
    });
}
```

Use `draw_behind` for a widget background. Use `Image` and `ImageBitmap` for pixels.
Retain decoded images and static geometry between frames. Add semantics to custom canvas controls.

### Graphics composables

Import `cranpose::prelude::*` and `cranpose::widgets::*` at module scope.
Each example below goes inside a `#[composable]` function.

#### Canvas

Draw in local coordinates. Give the canvas an explicit size.

```rust preview=canvas
Canvas(Modifier::empty().size_points(48.0, 48.0), |draw| {
    draw.draw_circle(Brush::solid(Color::BLUE), Point::new(24.0, 24.0), 16.0);
});
```

#### Image

Draw a decoded bitmap. Keep the bitmap in app state or a cache and pass the handle to the composable.

```rust
#[composable]
fn Photo(bitmap: ImageBitmap) {
    Image(
        BitmapPainter(bitmap),
        Some("Mountain lake".into()),
        Modifier::empty().size_points(240.0, 160.0),
        Alignment::CENTER,
        ContentScale::Crop,
        1.0,
        None,
    );
}
```

Choose `BitmapRegionPainter` for a sprite, `TiledPainter` for a repeated texture,
or `NinePatchPainter` for a resizable frame. Each painter fits the first `Image` argument.

#### Icon

Draw an SVG path from a 24-point view box. Supply a description for a meaningful image.

```rust
Icon(
    cranpose::liquid::icons::CHECK,
    Some("Saved".into()),
    24.0,
    Color::BLUE,
);
```

`IconWith` accepts an explicit modifier and `IconSpec`.

#### AnimatedVisibility

Animate content entry and exit. The content leaves composition after the exit transition.

```rust
#[composable]
fn SavedMessage(visible: bool) {
    AnimatedVisibility(visible, fade_in(), fade_out(), || {
        Text("Saved", Modifier::empty(), TextStyle::default());
    });
}
```

`expand_vertically()` and `shrink_vertically()` change the size of the content. The parent measures the content at each frame of the transition, so the siblings after it move with it. `expand_horizontally()`, `expand_in()` and the `shrink` forms work the same way. Their `_with` forms take the alignment and a function from the full size to the start or end size. Combine them with `+`.

```rust
#[composable]
fn Details(open: bool) {
    AnimatedVisibility(
        open,
        expand_vertically() + fade_in(),
        shrink_vertically() + fade_out(),
        || {
            Text("Details", Modifier::empty(), TextStyle::default());
        },
    );
}
```

`Modifier::animate_content_size()` animates the size of a box when its content changes size.

```rust
#[composable]
fn Note(expanded: bool) {
    Column(Modifier::empty().animate_content_size(), ColumnSpec::default(), move || {
        Text("Title", Modifier::empty(), TextStyle::default());
        if expanded {
            Text("More text", Modifier::empty(), TextStyle::default());
        }
    });
}
```

#### Crossfade

Blend between two states. Add `cranpose-animation` for the animation spec.

```rust
use cranpose_animation::{Easing, tween};
#[composable]
fn SaveStatus(saved: bool) {
    Crossfade(saved, tween(180, Easing::EaseOut), |value| {
        Text(
            if value { "Saved" } else { "Draft" },
            Modifier::empty(),
            TextStyle::default(),
        );
    });
}
```

#### AnimatedContent

Switch content with enter and exit transitions. `transition_spec` receives the
state that goes and the state that comes. `.using(SizeTransform::default())`
animates the container's size between them. A running transition moves layers only. Nothing recomposes while it runs.

```rust
#[composable]
fn Step(page: u32) {
    AnimatedContent(
        page,
        |from, to| {
            let forward = to > from;
            let side = if forward { 1.0 } else { -1.0 };
            (slide_in_horizontally(side) + fade_in())
                .together_with(slide_out_horizontally(-side) + fade_out())
                .using(SizeTransform::default())
        },
        |page| {
            Text(format!("Step {page}"), Modifier::empty(), TextStyle::default());
        },
    );
}
```

`SeekableAnimatedContent` takes a `ContentSeek` that a gesture holds part of
the way toward another state, as predictive back does.

#### SharedTransitionLayout

Move an element that two contents of an `AnimatedContent` both show, as
Compose's `SharedTransitionLayout` and `Modifier.sharedElement` do. While the change runs, the element moves and resizes from its box in the going content to its box in the coming content. It draws above both. A seek holds it where the gesture is.

```rust
#[composable]
fn Gallery(open: bool) {
    SharedTransitionLayout(Modifier::empty().fill_max_size(), move || {
        AnimatedContent(
            open,
            |_, _| fade_in().together_with(fade_out()),
            |open| {
                let size = if open { Size::new(320.0, 240.0) } else { Size::new(64.0, 48.0) };
                SharedElement("photo", Modifier::empty().size(size), || {
                    Text("Photo", Modifier::empty(), TextStyle::default());
                });
            },
        );
    });
}
```

The copy in flight is the coming content's element composed once more. The state it remembers starts afresh during the flight.

### Draw composables on 3D meshes

`Modifier::scene3d` makes a node a 3D scene. A `Camera` looks at the scene
through the middle of the node's bounds. Each child with
`Modifier::mesh_surface` draws its content on a `Mesh` in that scene. The
content point `(x, y)` shows where the mesh's texture coordinate is
`(x / width, y / height)`. Each of the two modifiers covers what the modifiers
after it lay out, as a Compose graphics layer does. A padding before `scene3d`
or `mesh_surface` insets the scene or the content. A `size` that the parent
cannot hold still gives the mesh all of its content. The content stays live.
It recomposes and takes pointer input where it shows on the mesh. Nearer
surfaces hide farther ones. Both closures run when the scene is drawn. A camera
or a surface that follows a state read in them moves without recomposition.

```rust
use std::sync::Arc;

use cranpose::space::{
    Camera, Light, Mat4, Material, Mesh, MeshSurface, Multisample, Scene3d, Vec3,
};

#[composable]
fn Globe(spin: MutableState<f32>) {
    let sphere = remember(|| Arc::new(Mesh::sphere(48, 24))).with(Arc::clone);
    Box(
        Modifier::empty().fill_max_size().scene3d(|| Scene3d {
            camera: Camera::look_at(
                Vec3::new(0.0, 0.0, -900.0),
                Vec3::ZERO,
                Vec3::new(0.0, 1.0, 0.0),
                700.0,
            ),
            light: Some(Light {
                direction: Vec3::new(-0.4, 1.0, 0.5),
                ambient: 0.3,
                shadows: true,
                size: 0.05,
            }),
            eye: None,
            multisample: Multisample::X4,
        }),
        BoxSpec::default(),
        move || {
            let sphere = Arc::clone(&sphere);
            Box(
                Modifier::empty()
                    .size(Size::new(1024.0, 512.0))
                    .mesh_surface(move || MeshSurface {
                        mesh: Arc::clone(&sphere),
                        transform: Mat4::scaling(Vec3::new(200.0, 200.0, 200.0))
                            .then(&Mat4::rotation_y(spin.get())),
                        material: Material::Lit,
                        casts_shadow: true,
                        solid: false,
                    }),
                BoxSpec::default(),
                || {
                    Text("Hello, sphere", Modifier::empty(), TextStyle::default());
                },
            );
        },
    );
}
```

A light with `shadows` set casts the shadows of the surfaces with
`casts_shadow` on every surface of the scene. A light's `size` is the angle it
spans. A light with a size casts soft shadows. Such a shadow is sharp where an
object meets a surface. It grows wider farther from the object. A 3D object in
front of flat UI drops its shadow on the UI.

A scene's `multisample` sets how many samples its pass takes in each pixel.
With `Multisample::Off`, the edge of a sphere or a tube steps from pixel to
pixel. `Multisample::X4` tests four points in each pixel and averages them, so
the edges of meshes show smooth. Such a scene draws into targets of its own,
four samples deep, which costs GPU memory and time. A scene with
`Multisample::Off` makes none of them. The CPU renderer draws every scene with
one sample.

A surface's `material` sets how its content meets the light:

- `Material::Lit` is shaded by the angle the light falls at.
- `Material::Unlit` shows its content as it is, as a screen does. Where a
  shadow falls on it, it drops to the light's `ambient` brightness.
- `Material::Emissive` shows its content at full colour. Light and shadow do
  not change it. A lamp is such a surface.
- `Material::Glow` adds its content's colour to what lies behind it. It hides
  nothing. A halo is such a surface.
- `Material::Glass(Glass::clear(thickness))` shows the scene behind it. Its
  curve bends that scene. The light's highlight and the content lie over it.
  Glass shows the surfaces behind it that are not glass. Each frame, it copies
  the pixels around it once. A scene without glass makes no copy.
- `Material::Volume(Volume::new(shader, params))` draws what the app's WGSL
  `volume` function finds inside the mesh. The function follows each ray from
  the camera. The surface shows what the function finds at the depth where it
  finds it. A ray-marched control that stands out of a wall is such a volume.
  The mesh only bounds the volume. A volume casts no shadow. Each shader
  compiles once in the background, the first time a frame draws it.

```wgsl
// A ball of radius 0.4 in the unit cube, in the content's colour.
fn volume(eye: vec3<f32>, direction: vec3<f32>, entry: f32, exit: f32, footprint: f32) -> VolumeHit {
    var hit: VolumeHit;
    hit.color = vec4<f32>(0.0);
    hit.at = eye;
    let b = dot(eye, direction);
    let h = b * b - dot(eye, eye) + 0.16;
    let t = -b - sqrt(max(h, 0.0));
    if (h >= 0.0 && t >= entry && t <= exit) {
        hit.at = eye + direction * t;
        hit.color = vec4<f32>(volume_content(vec2<f32>(0.5)).rgb, 1.0);
    }
    return hit;
}
```

The renderer puts the framework's prelude before the shader. The shader works
in the mesh's own coordinates:

- `entry` is where the ray enters the mesh's bounds. `exit` is where it leaves
  the mesh.
- `footprint` is the width of a pixel in radians.
- `volume_param(i)` reads `params[i]`.
- `volume_content(uv)` reads the surface's content.

A shader that does not build logs a warning. Its volumes are left out.

`Material::Shaded(Shaded::new(shader, params))` colours each point of the
surface with the app's WGSL `shade` function. The function takes the content at
that point, the light and the eye. A shader can add a reflection or a normal of
its own. The surface casts and takes shadows as a lit one does. It draws as
`Material::Lit` until its shader builds. It stays lit if the shader never
builds.

```wgsl
// The content, lit by the angle the light falls at, with a white sheen
// where the light mirrors toward the eye.
fn shade(surface: ShadedSurface) -> vec4<f32> {
    let facing = max(dot(surface.normal, surface.to_light), 0.0);
    let light = surface.ambient + (1.0 - surface.ambient) * facing * surface.lit;
    let mirrored = reflect(-surface.to_light, surface.normal);
    let sheen = pow(max(dot(mirrored, surface.to_eye), 0.0), 40.0) * surface.lit;
    return vec4<f32>(surface.color.rgb * light + vec3<f32>(sheen * surface.color.a), surface.color.a);
}
```

`ShadedSurface` holds these fields, in the mesh's own coordinates:

- `color` is the content at the point, premultiplied.
- `position` is the point.
- `eye` is where the eye stands.
- `normal` points to the side the eye sees.
- `to_eye` and `to_light` have a length of one. `to_light` is zero without a
  light.
- `lit` runs from 0 in full shadow to 1.
- `ambient` is the light's ambient brightness.

`shaded_param(i)` reads `params[i]`. The controls in the desktop demo's Room
tab use a shaded material to mirror the studio lights of the controls tab.

`Material::ShadedGlow(Shaded::new(shader, params))` colours each point with the
app's `shade` function as `Material::Shaded` does. It adds that colour to what
lies behind it as `Material::Glow` does. The alpha that `shade` returns is not
used. The surface hides nothing and writes no depth, so such surfaces need no
order among themselves. Surfaces in front of it still hide it. It casts no
shadow. It draws nothing until its shader builds, and nothing if the shader
never builds. The objects of a `SpatialHologram` in Cranpose XR draw with one
such shader.

Scene space uses logical pixels. x points right, y points down and z points
away from the viewer. `Mesh::plane`, `Mesh::cuboid` and `Mesh::sphere` build
common shapes. `Mesh::from_obj` reads a Wavefront OBJ file. `Mesh::new` takes
positions, texture coordinates and triangles. `Mesh::from_sdf` builds the
surface of a signed distance field sampled on a grid. It wraps the texture
around that surface as around a sphere. For a shape that changes, build the
mesh again with each new field. The renderer writes the new shape into the GPU
buffers of the mesh it replaced. OBJ files point y up. Flip them with a
transform that scales y by -1.

A camera one focal length in front of a plane the size of the scene shows that
plane as a flat screen shows it. Put the 2D UI on such a plane. Put the 3D
objects in front of it. The desktop demo's Room tab shows a globe in front of
such a screen. It then walks into a room that holds the globe and an imported
torus.

#### Place nodes in 3D

Inside a scene, layout places nodes in 3D as it places them on screen. A
node's frame is its layout place on the plane z = 0 of its parent's frame. A
mesh surface's `transform` places its mesh in its node's frame. Surfaces laid
out in a `Row` then stand side by side. `Modifier::transform3d(|| Mat4)` moves,
turns or scales a node and its subtree in 3D. Its closure reads state when the
scene is drawn, as the scene's other closures do.

A mesh surface inside the content of another mesh surface has its frame in
that content (`MeshSurface::content_to_scene`). x and y run in the content's
pixels. z points into the surface. A unit is as long as a content pixel. A
control on a wall can stand out of the wall. Nearer surfaces hide it. It takes
pointer input where it shows. One map from these frames to the window
(`RenderScene::surface_windows`) serves drawing and pointer input. Robot tests
find the bounds of controls through it too. Accessibility reads a node's flat
layout place.

#### Look through doorways

A `scene3d` inside a scene's space is a doorway. The rect it covers in its
frame opens into its own space. The doorway cuts a hole in the surface whose
content holds it. Its camera stands in the doorway's middle and looks in
(`Camera::doorway`). A unit of its space is a pixel of the rect. A doorway seen
straight on shows what that camera sees. From other places, it shows the space
behind it with depth. The renderer cuts what lies behind that camera. The
space's own light lights its surfaces.

The eye sees through a doorway as far as the doorway shows on screen. Each
doorway opens on the screen rect it covers within the openings before it. A
doorway off screen shows nothing and costs nothing. The same holds for a
doorway that faces away from the eye or opens on less than a quarter of a
pixel. Doorways inside doorways show as deep as they open on screen, up to 255
deep. The WGPU renderer counts them in an 8-bit stencil. Presses through a
doorway reach the surfaces behind it. Glass and glow show behind doorways too.
Shadows fall only in the space the eye stands in. The desktop demo's Room tab
shows doorways. The whole demo hangs on the wall to the right of the screen.
Its own Room tab opens a doorway there into a second room.

#### Walk the eye

An `Eye` walks a window's scene among its spaces. `rememberEye(|| pose,
radius)` keeps one, made at an `EyePose` such as `EyePose::standing(position,
yaw, pitch)`. Read `eye.scene(focal_length, light)` in the `scene3d` closure.
The camera then follows the eye without recomposition:

```rust
let eye = rememberEye(|| EyePose::standing(Vec3::new(0.0, 0.0, -600.0), 0.0, 0.0), 60.0);
let sees = eye.clone();
Box(
    Modifier::empty()
        .fill_max_size()
        .scene3d(move || sees.scene(700.0, None)),
    BoxSpec::default(),
    move || {
        CompositionLocalProvider(vec![local_eye().provides(Some(eye.clone()))], || Rooms());
    },
);
```

`eye.turn(yaw, pitch)` turns the eye. It turns up or down no farther than
`PITCH_LIMIT`. `EyePose::walking_axes` gives the level directions ahead and to
the right. `eye.walk(step)` moves the eye by `step` in the coordinates of the
space it stands in. A step through a doorway's rect takes the eye into the
space behind it, in that space's coordinates. A step back takes it out again.
The eye is a ball of `radius`, in the units of the space it stands in. A
surface with `solid` set stops that ball. The eye then slides along the
surface. The holes that doorways cut let the eye through.
Each time the renderer places the scene, it gives the eye the solid surfaces
and the doorways near it. A wall that the app moves stops the eye where the
wall is drawn. `eye.place(pose)` puts the eye at `pose` without a walk. The
pose's `doorways` are the scene nodes of the doorways walked through. They name
the space the eye stands in. `EyePose::standing` gives no doorways. Its eye
stands in the scene's own space.

The scene draws from the space the eye stands in. It draws the surfaces around
the eye. It also draws the spaces the eye came from through their doorways, cut
at each doorway's plane. Presses start there too. Each space keeps its own
light. Provide the eye with `local_eye()` around the scene's content, as above.
A scene composed behind a doorway reads it. That scene then knows that the
window's eye walks into it. It leaves its own camera standing in the doorway.
In the demo's room, open the Room tab on the right wall. Turn to it with E and
walk in with W. The Step into the room button of the second room opens its
walls. Its right wall holds the demo again.

The desktop demo's Backrooms tab walks through a maze of rooms with no end.
Each room is a composable. It composes a doorway at each of its doors with the
next room behind it, two doorways deep. When the eye walks through a doorway,
the tab makes the room behind it the room of the window's scene. `eye.place`
then puts the eye at the same pose with no doorways. The room's coordinates
stay the same. The tab keys the scene by its room. The eye walks on only after
the renderer has placed the new scene. One `Shaded` shader colours every wall,
floor and ceiling of every room. It reads the eye from `ShadedSurface`. A
surface's closure then does not follow the eye. Live content shows on some
surfaces: the writing on the walls and the objects in the rooms. Some walls
print the tab's own source files in a `LazyColumn`, which lays out only the
lines on the wall. The tab fetches each file the first time a wall shows it.

The tab provides the window's eye through `local_eye()`. It provides what all
rooms share through a `staticCompositionLocalOf`: the meshes, the state of the
walk, the film frame and the fetched files. A room behind a doorway takes only
its place as an argument. `rememberInfiniteTransition` drives the motion of the
film frame and of the floating objects. Draw closures read these values. The
motion draws each frame and composes nothing. The film's value changes every
display frame. `derivedStateOf` turns it into a frame count that changes 24
times a second. Timed events run in `LaunchedEffect`s with `delay`. The
television's typing is such an event.

#### Point with a ray

A controller or a gaze points along a ray that does not start at the eye.
`AppShell::ray_pointer((pointer, scene), ray, kind)` sends a press, a move or a
release along `ray` into the scene of the node `scene`. `ray` is given in the
coordinates of the space the eye stands in. The nearest surface that the ray
meets takes the event at the content point where the ray meets it. Surfaces
behind doorways count too. `PointerEvent::ray` carries the ray to the content's
handlers. A drag then goes on along the ray. Each `pointer` number is a pointer
of its own. A clickable follows the first pointer that pressed it. A second
controller that presses and lets go over it does not click it.

#### Point with several pointers on a flat window

A flat window has one primary pointer, the mouse or the first finger, and a pointer that
joins its gesture, a second finger. A pointer that acts on its own, such as a controller's ray
in a headset's panels, has a place, a hover, held buttons and a gesture of its own.
`AppShell::independent_pointer_moved(pointer, x, y)` moves it, `independent_pointer_pressed(pointer,
button)` and `independent_pointer_released(pointer, button)` press and release one of its buttons,
`independent_pointer_scrolled(pointer, dx, dy)` scrolls under it, and
`independent_pointer_exited(pointer)` takes it away. A press hit-tests at the pointer's place and
keeps the nodes that it reached as that pointer's gesture. The pointer's moves and its release reach
them wherever it is. Without a press the pointer hovers. Every event carries the pointer's id, and a
button other than the primary one arrives as `PointerEventKind::ButtonDown`. Two such pointers press
and drag two nodes at once. Nodes that hold a gesture, such as scrolling lists, sliders, clickables
and the press and hover interaction sources, serve the pointer that went down first. The id
`PointerId::PRIMARY` stays with the window's own mouse or finger, and these calls refuse it.
`cranpose_testing::PointerLog` records the events that reach a node, for a test.

#### Renderers

The WGPU renderer draws scenes in full. The pixels renderer draws the surfaces
of the space the eye stands in, far ones first. It draws a flat mesh's surface
in its place. It draws a curved mesh's surface on the plane that touches the
mesh at the content's middle. It has no depth buffer and no shadows. It draws a
scene behind a doorway flat on the surface that holds it.

## Accessibility

### Name controls and expose state

Text buttons carry their label. Give icon buttons a name. Custom controls need a
role, current state and action. This custom toggle exposes all three:

```rust
use cranpose::prelude::*;

#[composable]
fn FavoriteToggle() {
    let selected = rememberMutableStateOf(|| false);
    let checked = selected.get();
    Box(
        Modifier::empty()
            .size_points(48.0, 48.0)
            .clickable(move |_| selected.update(|value| *value = !*value))
            .semantics(move |config| {
                config.content_description = Some(String::from("Favorite"));
                config.role = Some(SemanticsWidgetRole::Checkbox);
                config.toggled = Some(checked);
            }),
        BoxSpec::default().content_alignment(Alignment::CENTER),
        move || {
            Text(
                if checked { "★" } else { "☆" },
                Modifier::empty(),
                TextStyle::default(),
            );
        },
    );
}
```

Use `heading()` for section titles and `pane_title("Library")` for a screen region.
Pass `None` as an image description for decoration. Give charts a text summary or
`canvas_children` with separate accessible bounds and actions.

### Respect text size and motion preferences

Use `TextUnit::Sp` for font sizes. The host applies the user's font scale:

Import `cranpose::prelude::*` and place this example inside a composable.

```rust preview=scaled_text
use cranpose::text::TextUnit;
Text(
    "Your library",
    Modifier::empty(),
    TextStyle {
        span_style: SpanStyle {
            font_size: TextUnit::Sp(24.0),
            ..Default::default()
        },
        ..Default::default()
    },
);
```

Allow the label to wrap and the parent to grow vertically. Use
`ProvideAccessibilityOptions` from **Composition locals** to preview larger text.
Cranpose animations and Liquid surfaces read motion, transparency and contrast
preferences. Custom drawing can read `local_accessibility_options().current()`
and choose a static or higher-contrast presentation.

### Support keyboard and screen readers

Buttons and fields participate in focus traversal. Tab and Shift+Tab move focus. Enter and Space activate the focused control. Use the focus manager for an explicit
action such as dismissal of the keyboard:

```rust
use cranpose::prelude::*;

#[composable]
fn DoneButton() {
    let focus = local_focus_manager().current();
    Button(
        Modifier::empty(),
        ButtonSpec::default(),
        move || {
            focus.clear_focus();
        },
        || {
            Text("Done", Modifier::empty(), TextStyle::default());
        },
    );
}
```

`Modifier::on_long_press(label, action)` calls `action` when a press rests on a control for 400 ms without moving. It offers a screen reader the same action under `label`. The press then belongs to the long press. The control does not click when it ends. `FocusWithin(on_change, content)` tells `on_change` whether keyboard focus is on a control composed in `content`. Tab does not stop on the `FocusWithin` itself.

```rust
use cranpose::prelude::*;

#[composable]
fn PhotoTile(selected: MutableState<bool>, on_open: impl Fn() + 'static) {
    Box(
        Modifier::empty()
            .size(Size::new(96.0, 96.0))
            .clickable(move |_| on_open())
            .on_long_press("Select photo", move || selected.set(true)),
        BoxSpec::default(),
        || {},
    );
}
```

Check custom controls with TalkBack on Android and VoiceOver on Apple platforms. On a desktop or in a browser, check them with the screen reader of that target. The [accessibility guide](accessibility.md)
covers focus groups, canvas controls, announcements and validation tools.

## Testing

### Add a test dependency

Run tests on Windows, Linux or macOS with the app's Rust toolchain and desktop
build dependencies. The composition and headless input tests below use the CPU.

From the `my-app` package in **Get started**:

```sh
cargo add cranpose-testing --dev
```

Cargo runs functions marked `#[test]` in `tests/*.rs`. These files import the app
library as `my_app`. Keep reusable composables in `src/lib.rs` or in library modules. Keep the platform entry point in `src/main.rs`.

| Test scope | API | Example check |
| --- | --- | --- |
| Composition and layout | `ComposeTestRule` | A button has a label and a 48-point touch target |
| Input and state | `create_headless_robot_test` | A click changes the counter text |
| Desktop window and renderer | `AppLauncher::with_test_driver` | The app accepts input and produces a screenshot |

### Check layout and semantics

Create `tests/composition.rs`. Reuse `Counter` from **Get started**:

```rust
use cranpose::prelude::*;
use cranpose_testing::ComposeTestRule;
use my_app::Counter;

#[test]
fn increment_button_has_a_label_and_touch_target() {
    let mut rule = ComposeTestRule::new();
    rule.set_content(Counter).expect("Counter composes");

    let screen = rule
        .placed_semantics(Size::new(360.0, 240.0))
        .expect("Counter lays out")
        .expect("Counter has content");
    let button = screen
        .controls()
        .into_iter()
        .find(|node| node.label.as_deref() == Some("Increment"))
        .expect("Increment has an accessible label");

    assert!(button.target_bounds().height >= 48.0);
}
```

`placed_semantics` runs the pending composition work at the viewport size. It returns the accessible labels and bounds. `target_bounds()` includes the control's
hit area. Run the test by file name:

```sh
cargo test --test composition
```

### Find a node by a test tag

Text changes with copy edits and translations. `Modifier::test_tag` gives a node a name for tests, as Compose's `testTag` does. Screen readers never receive it.

```rust
Text("Pay now", Modifier::empty().test_tag("checkout"), TextStyle::default());
```

`PlacedSemanticsNode::find_by_tag("checkout")` finds the node in `placed_semantics`. The headless robot's `find_by_tag("checkout")` clicks or measures it. The desktop robot's `click_by_tag("checkout")` taps it.

### Check a state update

Add this test to `tests/composition.rs`. `with_runtime` binds the state handle to
the test composition. The assertion checks the text after a state change:

```rust
#[test]
fn state_change_updates_the_label() {
    let mut rule = ComposeTestRule::new();
    let count = MutableState::with_runtime(0, rule.runtime_handle());
    rule.set_content(move || {
        Text(
            format!("Count: {}", count.get()),
            Modifier::empty(),
            TextStyle::default(),
        );
    })
    .expect("Label composes");

    count.set(3);
    let screen = rule
        .placed_semantics(Size::new(360.0, 240.0))
        .expect("Label lays out")
        .expect("Label has content");

    assert!(screen
        .flatten()
        .iter()
        .any(|node| node.label.as_deref() == Some("Count: 3")));
}
```

### Audit accessibility

Add a screen title around the counter and audit the whole screen:

```rust
#[test]
fn counter_passes_the_accessibility_audit() {
    let mut rule = ComposeTestRule::new();
    rule.set_content(|| {
        Box(
            Modifier::empty().fill_max_size().pane_title("Counter"),
            BoxSpec::default(),
            Counter,
        );
    })
    .expect("Screen composes");

    rule.assert_accessible(Size::new(360.0, 240.0))
        .expect("Screen lays out");
}
```

The audit reports unnamed controls, duplicate control names, small targets and
other semantics issues. Pair the audit with the platform screen-reader checks in
**Accessibility**.

## Robot tests

### Click a control in a headless test

Create `tests/counter.rs`. The headless robot runs the app shell, layout and input
code with an in-memory renderer:

```rust
use cranpose_testing::create_headless_robot_test;
use my_app::Counter;

#[test]
fn increment_changes_the_counter() {
    let mut robot = create_headless_robot_test(360, 240, Counter);

    robot.find_by_text("Count: 0").assert_exists();
    assert!(robot.find_by_text("Increment").click());
    assert!(robot.get_all_text().iter().any(|text| text == "Count: 1"));
}

#[test]
fn increment_stays_inside_each_viewport() {
    let mut robot = create_headless_robot_test(360, 640, Counter);

    for (width, height) in [(360, 640), (800, 600)] {
        robot.set_viewport(width, height);
        let bounds = robot
            .find_by_text("Increment")
            .bounds()
            .expect("Increment is visible");
        assert!(bounds.x >= 0.0);
        assert!(bounds.x + bounds.width <= width as f32);
        assert!(bounds.y + bounds.height <= height as f32);
    }
}
```

`find_by_text` matches text fragments. `get_all_text` supports exact comparisons.
The finder settles pending frames before a query. `click` sends pointer input to
the label's center. The final text assertion checks the button's effect.

```sh
cargo test --test counter
cargo test --test composition --test counter
```

### Run a desktop robot

A desktop robot uses the app's window backend and wgpu renderer. Use the desktop
build tools and GPU driver from **Get started**. Headless desktop mode creates a hidden OS window. Linux still needs an X11 or Wayland display server.

Add `robot` to the app's existing `[features]` table in `Cargo.toml`. Add the test
target as a separate table:

```toml
[features]
robot = ["cranpose/robot"]

[[test]]
name = "counter_robot"
path = "tests/robots/counter.rs"
harness = false
required-features = ["desktop", "renderer-wgpu", "robot"]
```

`harness = false` lets Cargo run `main` directly. The desktop event loop then runs on the main thread. Create `tests/robots/counter.rs`:

```rust
use cranpose::{AppLauncher, Robot};
use my_app::Counter;
use std::sync::mpsc;

fn check_counter(robot: &Robot) -> Result<(), String> {
    robot.wait_for_idle()?;
    let (x, y, width, height) = robot
        .find_button_bounds_exact("Increment")?
        .ok_or("Increment button is missing")?;
    robot.click(x + width / 2.0, y + height / 2.0)?;
    robot.wait_for_idle()?;

    if robot.find_text_bounds_exact("Count: 1")?.is_none() {
        return Err("Counter displays the wrong value after a click".into());
    }
    Ok(())
}

fn main() -> anyhow::Result<()> {
    let (sender, receiver) = mpsc::sync_channel(1);
    AppLauncher::new()
        .with_title("Counter test")
        .with_size(360, 240)
        .with_headless(true)
        .with_test_driver(move |robot| {
            let result = check_counter(&robot);
            let _ = sender.send(result.and(robot.exit()));
        })
        .try_run(Counter)?;
    receiver.recv()?.map_err(anyhow::Error::msg)?;
    Ok(())
}
```

The driver runs on a separate thread. `wait_for_idle` waits for pending app work.
The driver closes the app after either result. It sends failures to `main`. Cargo then reports a nonzero exit code for a failed check.

```sh
cargo test --test counter_robot --features desktop,renderer-wgpu,robot
```

Set `.with_headless(false)` to watch the test in a desktop window.
For an Ubuntu or Debian CI machine, install Xvfb and a software Vulkan driver
alongside the app's desktop build dependencies:

```sh
sudo apt-get update
sudo apt-get install -y xvfb mesa-vulkan-drivers libvulkan1
xvfb-run -a cargo test --test counter_robot --features desktop,renderer-wgpu,robot
```

### Save a render capture

Add a PNG encoder as a development dependency:

```sh
cargo add image --dev --no-default-features --features png
```

Add this function to `tests/robots/counter.rs`. Call `save_capture(robot)?` in
`check_counter` before `Ok(())`:

```rust
fn save_capture(robot: &Robot) -> Result<(), String> {
    let capture = robot.screenshot()?;
    image::save_buffer(
        "counter.png",
        &capture.pixels,
        capture.width,
        capture.height,
        image::ColorType::Rgba8,
    )
    .map_err(|error| error.to_string())
}
```

`screenshot` captures Cranpose's render target. Keep the viewport, font, scale and
renderer fixed for image comparisons. For a continuous animation, advance a
bounded frame count before a capture:

```rust
robot.pump_frames(3)?;
save_capture(robot)?;
```

Test native controls and OS dialogs with the platform's tools. Android has UI Automator and Espresso. Apple has XCTest. Keep pointer, layout and state checks in the Rust suite.

## App windows

### Put a composable subtree in a window

`.window(...)` moves a subtree to a separate OS window on desktop. The subtree
keeps its composition identity, state and effects. Android, iOS and web hosts keep
the same content inline.

```rust
use cranpose::prelude::*;

#[composable]
fn Inspector() {
    let detached = rememberMutableStateOf(|| false);
    let window = rememberWindowState(320.0, 220.0);
    let modifier = if detached.get() {
        Modifier::empty().window(
            WindowConfig::new_for_state("Inspector", window)
                .with_min_size(240.0, 160.0)
                .on_close_requested(move || detached.set(false)),
        )
    } else {
        Modifier::empty().width(320.0)
    };
    Column(modifier.padding(16.0), ColumnSpec::default(), move || {
        let count = rememberMutableStateOf(|| 0_u32);
        Button(
            Modifier::empty(),
            ButtonSpec::default(),
            move || count.update(|n| *n += 1),
            move || {
                Text(
                    format!("Count: {}", count.get()),
                    Modifier::empty(),
                    TextStyle::default(),
                );
            },
        );
        Button(
            Modifier::empty(),
            ButtonSpec::default(),
            move || detached.update(|value| *value = !*value),
            move || {
                Text(
                    if detached.get() { "Dock" } else { "Detach" },
                    Modifier::empty(),
                    TextStyle::default(),
                );
            },
        );
    });
}
```

Keep the content call at the same composition position and change the modifier.
The counter survives each dock and detach action. The close callback returns the
inspector to the main window.

### Read window geometry

`rememberWindowStateAt(x, y, width, height)` adds an initial position.
`window.size()` reads the content size. `window.position()` reads the outer position.
The units are logical pixels. A nested composable can read the nearest window:

```rust
use cranpose::LocalWindowState;
use cranpose::prelude::*;

#[composable]
fn WindowSizeLabel() {
    if let Some(window) = LocalWindowState::current() {
        let size = window.size();
        Text(
            format!("{} × {}", size.width, size.height),
            Modifier::empty(),
            TextStyle::default(),
        );
    }
}
```

`WindowConfig::borderless_for_state` removes system decoration.
Use `.window_drag_area(on_start, on_end)` for a custom title bar and
`.window_resize_area(direction)` for an edge. `with_visible`, `with_resizable`,
`with_always_on_top` and `with_transparent` configure the host window.

### Show a tray icon and a menu bar

With the `desktop-menus` feature of `cranpose`, `Tray` and `MenuBar` describe
a tray icon and a menu bar from the composition, as Compose Desktop's `Tray`
and `MenuBar` do. An item's callback runs as an event handler runs. It may write state.

```rust
use cranpose::prelude::*;

#[composable]
fn Menus(icon: ImageBitmap) {
    let dark = remember(|| mutableStateOf(false)).with(|state| *state);
    let refresh = || log::info!("refresh");
    let command = Modifiers { ctrl: true, ..Modifiers::NONE };
    MenuBar(vec![
        Menu::new("View")
            .item(MenuItem::new("Refresh", refresh).shortcut(KeyShortcut::new(Key::R, command)))
            .separator()
            .check(CheckItem::new("Dark", dark.get(), move |checked| dark.set(checked))),
    ]);
    Tray(
        TraySpec::new(icon, "My app")
            .menu(vec![MenuEntry::Item(MenuItem::new("Refresh", refresh))]),
    );
}
```

- The tray icon shows on macOS, Windows and Linux. On Linux it is a StatusNotifierItem over D-Bus. GNOME shows it with the AppIndicator extension. `TraySpec::on_action` runs on a left click. The menu then opens on a right click.
- On macOS, the menu bar is the system menu bar. Its menus follow the application menu with About, Hide and Quit. On Windows, it is the window's own menu bar. Linux has no menu bar outside GTK windows. There the shell draws it at the top of the window, as Compose Desktop does. `WindowMenuBar(menus, content)` draws the same bar above `content` on any desktop. The open menu takes the keyboard focus: the arrow keys, Return and Escape. A submenu opens where the pointer rests. An item's shortcut runs the item for a key that the content does not take.
- `KeyShortcut`'s `ctrl` is Command on macOS. A check item's mark shows the
  state the app keeps, whatever a click asked for.
- A robot test chooses an item with `robot.choose_menu_item(&["View", "Refresh"])`
  or `robot.choose_tray_menu_item(&["Refresh"])`.

For anything else on the shell's main thread, `AppLauncher::with_desktop_integration`
runs a `DesktopIntegration` there:

- `window_opened` gets each window's raw handles (`HasWindowHandle`,
  `HasDisplayHandle` from `cranpose::raw_window_handle`), the primary window first.
- `about_to_wait` runs before the event loop waits. Take the events of the
  integration's own sources there.
- `context.update(|| ...)` writes state as an event handler does. The app then draws the frame that the change asks for. `context.waker()` wakes the event loop
  from another thread, for a source that does not wake it.

## Platform services

### Open a link

The launcher installs platform services. Read the URI handler during composition and open a URL from a button callback:

```rust
use cranpose::prelude::*;

#[composable]
fn HelpButton() {
    let uri = local_uri_handler().current();
    let error = rememberMutableStateOf(|| None::<String>);
    Column(Modifier::empty(), ColumnSpec::default(), move || {
        let uri = uri.clone();
        Button(
            Modifier::empty(),
            ButtonSpec::default(),
            move || {
                error.set(
                    uri.open_uri("https://example.com/help")
                        .err()
                        .map(|failure| failure.to_string()),
                );
            },
            || {
                Text("Help", Modifier::empty(), TextStyle::default());
            },
        );
        if let Some(message) = error.get() {
            Text(message, Modifier::empty(), TextStyle::default());
        }
    });
}
```

See the showcase's [source link](https://github.com/samoylenkodmitry/cranpose-showcase/blob/main/src/widgets/source_link.rs).

### Choose a file

Give each launcher a unique request key. Android uses the key to restore results after activity recreation:

```rust
use cranpose::prelude::*;

#[composable]
fn ImportFile() {
    let status = rememberMutableStateOf(|| String::from("Choose a document"));
    let picker = rememberOpenFileLauncher("library.import", move |result| {
        status.set(match result {
            Ok(Some(content)) => format!("Selected {}", content.metadata().name),
            Ok(None) => String::from("Choose a document"),
            Err(error) => format!("File error: {error}"),
        });
    });
    Column(Modifier::empty(), ColumnSpec::default(), move || {
        let picker = picker.clone();
        Button(
            Modifier::empty(),
            ButtonSpec::default(),
            move || picker.launch(FilePickerOptions::default().with_title("Import")),
            || {
                Text("Choose file", Modifier::empty(), TextStyle::default());
            },
        );
        Text(status.get(), Modifier::empty(), TextStyle::default());
    });
}
```

`ContentHandle` supports files, Android document providers and browser selections.
For a small UTF-8 document:

```rust
use cranpose::prelude::*;

async fn read_document(content: ContentHandle) -> anyhow::Result<String> {
    let bytes = content.read_all().await?;
    Ok(String::from_utf8(bytes)?)
}
```

For large files, call `open()` and read chunks with `read_chunk()`.
The framework's readers and sinks read and write on a thread of their own. A copy of a large file leaves the UI thread free.
`copy_content(&*content, &sink, |bytes| ...)` copies one into the other and reports the bytes copied so far.
Use `rememberSaveDocumentLauncher` for output documents and `rememberOpenFilesLauncher` for multiple files.
Use `rememberExportFileLauncher` to save a copy of a file the app already has, such as a recording. On iOS the chooser takes the file itself, with no staging copy.
[Cranamp's import code](https://github.com/samoylenkodmitry/cranamp/blob/main/src/audio.rs) loads audio through these content APIs.

### Play media

Add the media backend for desktop and Android:

```sh
cargo add cranpose --features media
```

iOS and web use platform players. Open a media item and start playback:

```rust
use cranpose::prelude::*;

fn play_track(uri: String) -> Result<(), MediaError> {
    let item = MediaItem::new(uri).with_metadata(MediaMetadata::titled("Evening walk"));
    open_media(item)?;
    play_media()
}
```

Call this from a user action. Use `pause_media`, `seek_media_fraction` and `set_media_volume` for controls.
An app that plays only WAV files of PCM samples, such as its own recordings, enables `media-wav` in place of `media` and leaves out the other codecs.
For game sounds, enable `audio`. On desktop, enable `audio-desktop`.
In a browser `audio` plays through Web Audio, and the sound starts at the user's first press or key.
An app that makes its own samples hands a `Renderer` to `cranpose_audio::backend::open`. The desktop demo's Music tab plays a piece this way: each note of the score is a composable in a lazy column that holds its note in the synth while it is composed. A runtime shader draws the note as a drop of rain on a window, as a backdrop effect with a batched source. The piece scrolls the column. A hand that scrolls it plays the notes that cross its lower edge.
The `AudioSink` that `open` returns reports the device's timing. `output_latency` is the time from a render call to the sound. `frames_per_burst` is the frames of one render call. `underrun_count` is the times that the device had no frame to play. An app that sizes a jitter buffer or lines the sound up with a picture reads them. Each is `None` where the platform has no value. None of them waits for the audio thread.
See [Cranamp](https://github.com/samoylenkodmitry/cranamp) for a player app.

### Show an image from the network

Enable image loading. Network images also need an HTTP backend:

```sh
cargo add cranpose --features image-loading
cargo add cranpose-services --features http-native --target 'cfg(not(target_arch = "wasm32"))'
cargo add cranpose-services --features web-http --target 'cfg(target_arch = "wasm32")'
```

`AsyncImage` loads an image while it stays on screen. It shows `placeholder` until the image is decoded. It shows `error` when the load fails. It decodes the image no larger than its box in device pixels. A large photo in a thumbnail then holds only a thumbnail's memory.

```rust
use cranpose::prelude::*;

#[composable]
fn Avatar(url: String) {
    AsyncImage(
        ImageRequest::new(url),
        Some("Profile photo".into()),
        Modifier::empty().size(Size::new(48.0, 48.0)),
        ContentScale::Crop,
        || {
            let gray = Modifier::empty()
                .fill_max_size()
                .background(Color::from_rgb_u8(230, 230, 230));
            Box(gray, BoxSpec::default(), || {});
        },
        |_| {
            Text("No photo", Modifier::empty(), TextStyle::default());
        },
    );
}
```

`rememberAsyncImage(request)` returns the load state itself, for a screen that
draws the image another way. `ImageRequest::max_size` sets the decode size.

The image decodes on a worker thread. All images share one memory cache. The bytes of decoded pixels bound it. They also share a disk cache with a size limit in the application's cache folder. `ImageLoader::new` makes a loader with other limits. The requests of one image share one download. A request stops its download when all its composables have left. `ImageRequest::new` also takes `file://` URLs and file paths. `ImageRequest::bytes` decodes bytes that the app holds, such as a picked file.

### Play or scrub a video

`VideoPlayer` plays a file or a stream with its controls. A `Player` with a `PlayerSurface` shows the picture alone, for a preview or a time line of the app's own. Both need the `video` feature of `cranpose`:

```rust
use cranpose::prelude::*;

#[composable]
fn Film(path: std::path::PathBuf) {
    let player = rememberPlayer();
    let film = player.clone();
    LaunchedEffect(path.clone(), async move |_| {
        film.set_media_item(MediaItem::new(uri_for_path(&path)));
        film.prepare();
        film.play();
    });
    VideoPlayer(
        player,
        Modifier::empty().fill_max_size(),
        VideoPlayerSpec::default(),
        || {},
        || {},
    );
}
```

The first closure draws the shutter that covers the player until the first picture. The second one adds buttons.
`Player::seek_to` moves the picture, also while the player is paused.
[Preview a video or scrub a timeline](services.md#preview-a-video-or-scrub-a-timeline) shows a silent preview that follows the finger.

### Show a video stream

`VideoDecoder` is for an app that receives encoded pictures itself, such as a remote desktop or a video call.
It decodes H.264 and HEVC on the platform's hardware: through VideoToolbox on macOS and iOS, `MediaCodec` on
Android, Media Foundation on Windows, VA-API on Linux and WebCodecs in a browser. The app feeds it access units
from one thread. `PlayerSurface` draws the pictures in the layout, scaled by a `ContentScale`. It needs the
`video` feature of `cranpose`, which `cranpose-xr` turns on for its apps.

```rust
use cranpose::prelude::*;

#[composable]
fn Stream(frames: DecodedFrames) {
    PlayerSurface(
        frames,
        Modifier::empty().size_points(480.0, 270.0),
        ContentScale::Fit,
    );
}

fn start_decoder(width: u32, height: u32) -> Result<(VideoDecoder, DecodedFrames), DecoderError> {
    let decoder = VideoDecoder::new(DecoderConfig::new(
        VideoCodec::Hevc,
        width,
        height,
        DecoderOutput::Frames { depth: 6 },
    ))?;
    let frames = decoder.frames();
    Ok((decoder, frames))
}
```

Feed the decoder with `submit(AccessUnit { data, timestamp, metadata })`. `data` is one picture in Annex-B
form, which may start with the parameter sets. `split_access_units` cuts a stream that the app reads from a
file. The decoder holds no picture back for reordering, so the stream needs no B-frames. A decoder on Apple
answers `DecoderError::NeedsKeyframe` until a keyframe arrives, after a start in the middle of a stream and
after the system ends its session. Ask the sender for a keyframe then. `depth` is the number of pictures
that the decoder, the surface and the GPU hold. Use 6 or more for a stream of 60 pictures a second.

`submit` waits up to `DecoderConfig::input_wait`, 30 milliseconds by default, for the decoder to take a unit,
and answers `DecoderError::Full` after that. The wait blocks the calling thread, so feed the decoder from a
thread of its own and never from the frame loop. `DecoderStats::refused` counts the refusals. A unit that the
decoder never saw breaks the pictures after it until the next keyframe, so send the unit again or ask the
sender for a keyframe.

`PlayerSurface` draws on macOS and iOS through Metal, on Android and Linux through Vulkan, on Windows through
Direct3D 12 and in a browser. Android needs a Vulkan device with the hardware buffer import extensions. With the `video` feature, the app's own device
has them on Android 8 and later where the driver offers them. Without it, the device opens with no import
work. It draws nothing where Android renders with OpenGL ES, on a watch and on CranOS. `video_surface_supported()`
tells whether a build can draw a video.

### Use the camera

Android and iOS supply camera backends. macOS needs `cranpose/camera-desktop` and a signed app bundle.
Declare `Use::camera("...")` in the build script and hand the generated `CAPABILITIES` to the
launcher, as [Cranpose Capabilities](../crates/cranpose-capabilities/README.md) describes. The
declaration writes the permission or the usage description. An app on Android, iOS or macOS
carries the camera backend only with it.
Check `camera_supported()`. Handle errors from `start_camera()`.

- `DisposableEffect` starts and stops the camera with the screen.
- `rememberCameraState()` exposes camera status.
- `CollectEvents(rememberCameraFrames(), key, callback)` receives preview frames.
- `capture_camera_still().await` returns a photo.

Capture a JPEG from a button and retain the bytes in state:

```rust
use cranpose::prelude::*;

#[composable]
fn CapturePhoto() {
    let photo = rememberMutableStateOf(|| None::<CameraStill>);
    let error = rememberMutableStateOf(|| None::<String>);
    DisposableEffect((), move |_| {
        if let Err(failure) = start_camera() {
            error.set(Some(failure.to_string()));
        }
        DisposableEffectResult::new(stop_camera)
    });
    Column(Modifier::empty(), ColumnSpec::default(), move || {
        let scope = rememberCoroutineScope();
        Button(
            Modifier::empty(),
            ButtonSpec::default(),
            move || {
                scope.launch(async move {
                    match capture_camera_still().await {
                        Ok(still) => {
                            photo.set(Some(still));
                            error.set(None);
                        }
                        Err(failure) => error.set(Some(failure.to_string())),
                    }
                });
            },
            || {
                Text("Take photo", Modifier::empty(), TextStyle::default());
            },
        );
        if let Some(bytes) = photo.with(|value| value.as_ref().map(|still| still.jpeg.len())) {
            Text(
                format!("JPEG: {bytes} bytes"),
                Modifier::empty(),
                TextStyle::default(),
            );
        }
        if let Some(message) = error.get() {
            Text(message, Modifier::empty(), TextStyle::default());
        }
    });
}
```

`CameraStill::jpeg` contains the encoded photo. Decode the JPEG with EXIF orientation support.
Use `launch_background` for image processing on native targets.

### Add haptic feedback

Call haptics from a user action:

```rust
use cranpose::prelude::*;

fn confirm_selection() {
    default_haptics().vibrate(18, 120);
}
```

The arguments are milliseconds and amplitude, from `0` to `255`.
Retain a `HapticPattern` for repeated actions. Each duration has a corresponding amplitude:

```rust
use cranpose::prelude::*;

#[composable]
fn ConfirmButton() {
    let pattern = remember(|| HapticPattern::new(&[20, 40, 20], &[120, 0, 180]));
    Button(
        Modifier::empty(),
        ButtonSpec::default(),
        move || {
            pattern.with(|result| match result {
                Ok(pattern) => default_haptics().play_pattern(pattern),
                Err(error) => eprintln!("Haptic pattern error: {error}"),
            });
        },
        || {
            Text("Confirm", Modifier::empty(), TextStyle::default());
        },
    );
}
```

This pattern plays two pulses with a 40-millisecond pause.

### Find a service

[Services and patterns](services.md) lists every task with its search terms, its Cargo feature, the calls to start with and the line for the build script:

- [Files and content](services.md#files-and-content): pick, save and share files, take what another app shares, keep settings.
- [Pictures, sound and video](services.md#pictures-sound-and-video): play and [scrub a video](services.md#preview-a-video-or-scrub-a-timeline), play and record sound, use the camera, load images.
- [Device and system](services.md#device-and-system): links, notifications, location, contacts, passkeys, power.
- [Network and accounts](services.md#network-and-accounts): HTTP, sockets, purchases, app updates.
- [Desktop](services.md#desktop): tray icons, menus, global shortcuts, web views.

Look the task up there before you add a dependency or write platform code. Handle support results and operation errors.

## Layout and lists

### Arrange controls

`Column` stacks children vertically. `Row` places them side by side. `Box` places children in layers:

```rust
use cranpose::prelude::*;

#[composable]
fn AccountRow() {
    Row(
        Modifier::empty().fill_max_width().padding(16.0),
        RowSpec::default()
            .vertical_alignment(VerticalAlignment::CenterVertically)
            .horizontal_arrangement(LinearArrangement::SpacedBy(12.0)),
        || {
            Text("Ada", Modifier::empty().weight(1.0), TextStyle::default());
            Text("Online", Modifier::empty(), TextStyle::default());
        },
    );
}
```

`weight(1.0)` gives the name the spare width. The status keeps its content width.
Sizes use logical points. The host applies display density.
### Order modifiers

Each modifier wraps the next:

```rust
use cranpose::prelude::*;

fn card_modifiers() -> (Modifier, Modifier) {
    let blue = Color::from_rgb_u8(40, 90, 180);
    let outer_space = Modifier::empty().padding(16.0).background(blue);
    let inner_space = Modifier::empty().background(blue).padding(16.0);
    (outer_space, inner_space)
}
```

`outer_space` leaves space outside the background. `inner_space` includes the space in the background.

Use `width_in` and `height_in` for size limits. Use `align` for a child in a `Box`.
Siblings that overlap draw in composition order, the last on top. `z_index`
changes that order: the sibling with the larger value draws on top and takes
the tap, as Compose's `Modifier.zIndex` does.
See the [modifier reference](MODIFIERS.md).

### Show a long collection

`LazyColumn` composes rows for its viewport:

```rust
use cranpose::prelude::*;

#[composable]
fn Messages() {
    let scroll = rememberLazyListState();
    LazyColumn(
        Modifier::empty().fill_max_size(),
        scroll,
        LazyColumnSpec::default().vertical_arrangement(LinearArrangement::SpacedBy(8.0)),
        |scope| {
            scope.items(1_000, |index| {
                Text(
                    format!("Message {index}"),
                    Modifier::empty().fill_max_width().padding(12.0),
                    TextStyle::default(),
                );
            });
        },
    );
}
```

This fixed list uses positions as identities. Use data IDs when rows move:

```rust
use cranpose::prelude::*;

#[composable]
fn SavedArticles() {
    let scroll = rememberLazyListState();
    let articles = [(42_u64, "State"), (87_u64, "Layout")];
    LazyColumn(
        Modifier::empty().fill_max_size(),
        scroll,
        LazyColumnSpec::default(),
        move |scope| {
            for (id, title) in articles {
                scope.item_keyed(Some(id), None, move || {
                    Text(title, Modifier::empty(), TextStyle::default());
                });
            }
        },
    );
}
```

For large lists, use `LazyItems::new(count).key(...)`. Use `content_type(...)` to group rows with the same structure.
Give lists a bounded height. Share large datasets with retained row callbacks.
See the [lazy-list guide](lazy_list_doc.md).

### Show a grid or pages

`LazyVerticalGrid` lays items out in lines of cells. `GridCells::Adaptive` fits as many columns as its minimum width allows. `GridCells::FixedSize` fits as many as fit at exactly its width. A span gives an item more columns. A section title takes a span of the whole line:

```rust
use cranpose::prelude::*;

#[composable]
fn Photos() {
    let grid = rememberLazyGridState();
    LazyVerticalGrid(
        Modifier::empty().fill_max_size(),
        grid,
        LazyVerticalGridSpec::new(GridCells::Adaptive(120.0)).spacing(8.0),
        |scope| {
            scope.items(LazyItems::new(1).span(|line, _| line.max_line_span), |_| {
                Text("Recent", Modifier::empty().padding(8.0), TextStyle::default());
            });
            scope.items(200, |index| {
                Text(
                    format!("Photo {index}"),
                    Modifier::empty().height(120.0),
                    TextStyle::default(),
                );
            });
        },
    );
}
```

`LazyVerticalStaggeredGrid` takes the same content for items of their own heights: each goes into the lane that ends first.
`HorizontalPager` shows one page at a time. A swipe comes to rest on a page:

```rust
use cranpose::prelude::*;

#[composable]
fn Onboarding() {
    let pager = rememberPagerState(0);
    HorizontalPager(
        Modifier::empty().fill_max_size(),
        pager,
        PagerSpec::default(),
        3,
        |page| {
            Text(
                format!("Step {}", page + 1),
                Modifier::empty().padding(24.0),
                TextStyle::default(),
            );
        },
    );
}
```

`pager.animate_scroll_to_page(page)` turns the pages with a spring. `PageSize::Fixed` shows the next page beside the current one.
`pager.settled_page()` is the page the pager rests on. It changes when a swipe or an animation comes to rest. A page indicator that reads it recomposes only then. `target_page()` is the page the pager is on its way to, for a page indicator that moves ahead of the swipe. `is_scroll_in_progress()` says whether a drag, a fling or an animation moves the pager. `lazy_list_state().is_dragged()` says whether a finger drags it. Lazy lists, grids and `ScrollState` have both too. `PagerSpec::content_padding` shows the neighbouring pages in the padding at both ends. `beyond_viewport_page_count` sets how many pages outside the view stay composed.

### Adapt to screen size

`report_size_state` reports the container size. Choose the layout from its width.
Keep shared state in the parent of both layouts.

Use safe-area insets to clear system bars:

```rust
use cranpose::prelude::*;

#[composable]
fn ScreenContent() {
    let insets = local_safe_area_insets().current();
    Column(
        Modifier::empty().fill_max_size().padding_each(
            insets.left,
            insets.top,
            insets.right,
            insets.bottom,
        ),
        ColumnSpec::default(),
        || {
            Text("Library", Modifier::empty(), TextStyle::default());
        },
    );
}
```

The showcase's [RootShell and SplitShell](https://github.com/samoylenkodmitry/cranpose-showcase/blob/main/src/app.rs)
show one pane on phones and two panes in wide windows.

### Layout composables

Import `cranpose::prelude::*` and `cranpose::widgets::*` at module scope.
Each example below goes inside a `#[composable]` function.

#### Column

Place children from top to bottom. Set the gap through `ColumnSpec`.

```rust preview=column
Column(
    Modifier::empty().padding(16.0),
    ColumnSpec::default().vertical_arrangement(LinearArrangement::SpacedBy(8.0)),
    || {
        Text("Name", Modifier::empty(), TextStyle::default());
        Text("Ada", Modifier::empty(), TextStyle::default());
    },
);
```

#### Row

Place children from start to end. `weight` divides the available width.

```rust preview=row
use cranpose::widgets::*;

Row(
    Modifier::empty().fill_max_width(),
    RowSpec::default(),
    || {
        Text(
            "Subtotal",
            Modifier::empty().weight(1.0),
            TextStyle::default(),
        );
        Text("24.00", Modifier::empty(), TextStyle::default());
    },
);
```

#### Box

Place children in layers. Later children appear above earlier children.

```rust preview=layers
use cranpose::widgets::*;

Box(
    Modifier::empty().size_points(120.0, 80.0),
    BoxSpec::default(),
    || {
        Spacer(Modifier::empty().fill_max_size().background(Color::BLUE));
        Text(
            "Photo",
            Modifier::empty().align(Alignment::CENTER),
            TextStyle::default(),
        );
    },
);
```

#### Spacer

Reserve space between controls. A weighted spacer absorbs spare space in a row or column.

```rust preview=spacer
use cranpose::widgets::*;

Row(
    Modifier::empty().fill_max_width(),
    RowSpec::default(),
    || {
        Text("Title", Modifier::empty(), TextStyle::default());
        Spacer(Modifier::empty().weight(1.0));
        Text("Details", Modifier::empty(), TextStyle::default());
    },
);
```

#### FlowRow

Wrap children to the next row when the available width fills. `FlowColumn`
takes the same `FlowSpec` and wraps children down into the next column.

```rust preview=flow_row
use cranpose::widgets::*;

FlowRow(
    Modifier::empty().fill_max_width(),
    FlowSpec::default(),
    || {
        for label in ["Rust", "Android", "Desktop", "Web"] {
            Text(label, Modifier::empty().padding(8.0), TextStyle::default());
        }
    },
);
```

#### ForEach

`ForEach` wraps a keyed `for` loop. Both forms compose every item and retain child
state by the hash of each item. Use `LazyColumn` for a collection larger than the viewport.

```rust
ForEach(&["Mercury", "Venus", "Earth"], |planet| {
    Text(*planet, Modifier::empty(), TextStyle::default());
});
```

The explicit loop has the same per-item key behavior:

```rust
for planet in ["Mercury", "Venus", "Earth"] {
    cranpose_core::with_key(&planet, || {
        Text(planet, Modifier::empty(), TextStyle::default());
    });
}
```

Choose an explicit ID key when an item's label changes or labels repeat:

```rust
for (id, title) in [(1_u64, "Inbox"), (2, "Inbox")] {
    cranpose_core::with_key(&id, || {
        Text(title, Modifier::empty(), TextStyle::default());
    });
}
```

#### LazyColumn

Compose visible items in a vertical viewport. Retain the scroll state in composition.

```rust preview=lazy_column
use cranpose::widgets::*;

let state = rememberLazyListState();
LazyColumn(
    Modifier::empty().height(240.0),
    state,
    LazyColumnSpec::default(),
    |list| {
        list.items(LazyItems::new(100).key(|index| index as u64), |index| {
            Text(
                format!("Item {index}"),
                Modifier::empty().padding(12.0),
                TextStyle::default(),
            );
        });
    },
);
```

`LazyRow` uses `LazyRowSpec` for a horizontal list with the same item API.

#### BoxWithConstraints

Choose content from the available width during layout.

```rust preview=constraints
use cranpose::widgets::*;

BoxWithConstraints(Modifier::empty().fill_max_width(), |scope| {
    let title = if scope.max_width() >= Dp(600.0) {
        "Library and details"
    } else {
        "Library"
    };
    Text(title, Modifier::empty(), TextStyle::default());
});
```

#### Scaffold

Reserve space for top and bottom bars. Apply the supplied insets to the content.

```rust preview=scaffold
use cranpose::widgets::*;

Scaffold(
    Modifier::empty().fill_max_size(),
    || {
        Text(
            "Library",
            Modifier::empty().padding(16.0),
            TextStyle::default(),
        );
    },
    || {
        Text(
            "3 books",
            Modifier::empty().padding(16.0),
            TextStyle::default(),
        );
    },
    |insets| {
        Text(
            "Your books",
            insets.apply_to(Modifier::empty()),
            TextStyle::default(),
        );
    },
);
```

`ScaffoldWith` adds `ScaffoldSpec` for surfaces and inset policy, plus a floating-action slot.

#### VerticalScrollbar

Share one `ScrollState` between the content and scrollbar.

```rust
let state = remember(|| ScrollState::new(0.0)).with(|state| *state);
Box(
    Modifier::empty().size_points(240.0, 200.0),
    BoxSpec::default(),
    move || {
        Text(
            "A long document",
            Modifier::empty()
                .vertical_scroll(state, false)
                .size_points(600.0, 600.0),
            TextStyle::default(),
        );
        VerticalScrollbar(
            Modifier::empty().align(Alignment::TOP_END).height(200.0),
            state,
        );
    },
);
```

Use `HorizontalScrollbar` for a horizontal track. `Scrollbar` accepts an explicit orientation.

#### Layout

Supply a measure policy for a custom container. This example reuses the box policy.
Implement `cranpose_ui_layout::MeasurePolicy` for custom child sizes and positions.
The policy gets its children as `Measurables`, Compose's `List<Measurable>`: index it or iterate it for each child.

```rust preview=layout
use cranpose::widgets::*;

use cranpose::layout::policies::BoxMeasurePolicy;

Layout(
    Modifier::empty().size_points(200.0, 100.0),
    BoxMeasurePolicy::new(Alignment::CENTER, false),
    || {
        Text("Custom container", Modifier::empty(), TextStyle::default());
    },
);
```

#### SubcomposeLayout

Compose children during measurement when content depends on constraints.
Each slot needs a stable `SlotId`. Measure each child, then return the container size and placements.

```rust
use cranpose::{SubcomposeLayoutScope, SubcomposeMeasureScope};
use cranpose_core::SlotId;

SubcomposeLayout(Modifier::empty(), |scope, constraints| {
    let children = scope.subcompose(SlotId::new(0), constraints, || {
        Text("Measured content", Modifier::empty(), TextStyle::default());
    });
    let mut size = Size::new(constraints.min_width, constraints.min_height);
    let mut placements = Vec::with_capacity(children.len());
    for child in children {
        let measured = scope.measure(child, constraints);
        size.width = size.width.max(measured.width());
        size.height = size.height.max(measured.height());
        measured.place(0.0, 0.0);
        placements.push(Placement::new(measured.node_id(), 0.0, 0.0, 0));
    }
    scope.layout(size.width, size.height, placements)
});
```

For a custom measure policy, add the layout types with `cargo add cranpose-ui-layout`.

## Text and input

### Style a label

`SpanStyle` sets character style. `ParagraphStyle` sets paragraph layout:

```rust
use cranpose::prelude::*;
use cranpose::text::{FontWeight, TextUnit};

#[composable]
fn PageTitle() {
    Text(
        "Your library",
        Modifier::empty().heading(),
        TextStyle {
            span_style: SpanStyle {
                font_size: TextUnit::Sp(24.0),
                font_weight: Some(FontWeight::BOLD),
                color: Some(Color::from_rgb_u8(30, 40, 55)),
                ..Default::default()
            },
            ..Default::default()
        },
    );
}
```

Use `AnnotatedString` for mixed styles. `LinkedText` sends link actions to a callback.
Use `AppFonts` for fonts in your app. Include fonts for each script your app displays.

### Edit text

`TextFieldState` owns text, selection and IME composition:

```rust
use cranpose::prelude::*;

#[composable]
fn NameForm() {
    let name = remember(|| TextFieldState::new("Ada")).with(|state| *state);
    Column(
        Modifier::empty().padding(16.0),
        ColumnSpec::default().vertical_arrangement(LinearArrangement::SpacedBy(12.0)),
        move || {
            BasicTextField(
                name,
                Modifier::empty()
                    .fill_max_width()
                    .content_description("Name"),
                TextStyle::default(),
            );
            Text(
                format!("Hello, {}", name.text()),
                Modifier::empty(),
                TextStyle::default(),
            );
        },
    );
}
```

`BasicTextFieldWithOptions` sets line limits, cursor color and keyboard visibility on focus.
`BasicTextFieldDecorated` adds your label and border.
Cranpose draws the same edit menu on every platform: over text that a finger
selected, at a right click, and for the Menu key or Shift+F10. The arrow keys,
Tab, Enter and Escape work in a menu that the mouse or the keyboard opened.
Three dots at the end of the menu open the system's menu for the same text. It
holds what the system adds, such as Translate on Android and AutoFill on iOS.
Linux and the web have no system menu, so the dots do not show there. Android
and iOS offer theirs for a field and not for a `SelectionContainer`.
On macOS an app without a `MenuBar` also gets an Edit menu in the menu bar,
which appears after the first frame. On Linux a middle click pastes the text
that was selected last.
An input method opens its list of candidates at the caret. A password field
tells it to keep and suggest nothing.
Test the form with the platform keyboard, IME, selection and clipboard.

### Text composables

Import `cranpose::prelude::*` and `cranpose::widgets::*` at module scope.
Each example below goes inside a `#[composable]` function.

#### Text

Show plain text or an `AnnotatedString` with a `TextStyle`.

```rust preview=text
use cranpose::widgets::*;

Text("Your library", Modifier::empty(), TextStyle::default());
```

`TextWithOptions` adds line limits, ellipsis and layout callbacks through `TextOptions`. `BasicText` and `BasicTextWithOptions` expose the lower-level text primitive.

#### ClickableText

Receive the character offset at a text tap.

```rust
use cranpose::text::AnnotatedString;
let offset = rememberMutableStateOf(|| 0_usize);
ClickableText(
    AnnotatedString::from("Select a character"),
    Modifier::empty(),
    TextStyle::default(),
    move |position| offset.set(position),
);
Text(
    format!("Offset: {}", offset.get()),
    Modifier::empty(),
    TextStyle::default(),
);
```

#### LinkedText

Attach a URL to a text range and open the URL through the platform handler.

```rust
use cranpose::text::{AnnotatedString, LinkAnnotation};
let uri = local_uri_handler().current();
let error = rememberMutableStateOf(|| None::<String>);
let text = AnnotatedString::builder()
    .with_link(
        LinkAnnotation::Url("https://example.com/help".into()),
        |builder| builder.append("Help"),
    )
    .to_annotated_string();
LinkedText(text, Modifier::empty(), TextStyle::default(), move |url| {
    error.set(uri.open_uri(url).err().map(|failure| failure.to_string()));
});
if let Some(message) = error.get() {
    Text(message, Modifier::empty(), TextStyle::default());
}
```

#### BasicTextField

Keep editable text in a remembered `TextFieldState`.

```rust preview=text_field
use cranpose::widgets::*;

let name = remember(|| TextFieldState::new("Ada")).with(|state| *state);
BasicTextField(
    name,
    Modifier::empty().fill_max_width().content_description("Name"),
    TextStyle::default(),
);
```

`BasicTextFieldWithOptions` adds edit and layout options. `BasicTextFieldDecorated` adds a decoration slot around the editor.

#### SelectionContainer

Allow selection across several text children.

```rust preview=selection
use cranpose::widgets::*;

SelectionContainer(Modifier::empty(), || {
    Column(Modifier::empty(), ColumnSpec::default(), || {
        Text("First paragraph.", Modifier::empty(), TextStyle::default());
        Text("Second paragraph.", Modifier::empty(), TextStyle::default());
    });
});
```

#### DisableSelection

Exclude a child from selection in the parent container.

```rust
SelectionContainer(Modifier::empty(), || {
    Column(Modifier::empty(), ColumnSpec::default(), || {
        Text(
            "Select this paragraph.",
            Modifier::empty(),
            TextStyle::default(),
        );
        DisableSelection(|| {
            Text("Page 1", Modifier::empty(), TextStyle::default());
        });
    });
});
```

## Controls

### Action composables

Import `cranpose::prelude::*` and `cranpose::widgets::*` at module scope.
Each example below goes inside a `#[composable]` function.

#### Button

Connect an action to a text or custom content slot.

```rust
let saved = rememberMutableStateOf(|| false);
Button(
    Modifier::empty(),
    ButtonSpec::default(),
    move || saved.set(true),
    || {
        Text("Save", Modifier::empty(), TextStyle::default());
    },
);
Text(
    if saved.get() { "Saved" } else { "Draft" },
    Modifier::empty(),
    TextStyle::default(),
);
```

#### IconButton

Give an icon action an accessible name. The child icon can use `None` for its description.

```rust
let saved = rememberMutableStateOf(|| false);
IconButton(
    Modifier::empty(),
    "Save",
    move || saved.set(true),
    || {
        Icon(cranpose::liquid::icons::CHECK, None, 24.0, Color::BLACK);
    },
);
```

`IconButtonWith` accepts an explicit modifier and icon-button spec.

#### Slider

Use a value from `0.0` to `1.0`. Supply the track and thumb in the content slot.

```rust preview=slider
use cranpose::widgets::*;

let volume = rememberMutableStateOf(|| 0.5_f32);
Slider(
    Modifier::empty()
        .fill_max_width()
        .height(32.0)
        .content_description("Volume"),
    volume.get(),
    move |value| volume.set(value),
    || {},
    SliderSpec::default().thumb_extent(20.0),
    |scope| {
        Spacer(
            Modifier::empty()
                .fill_max_width()
                .height(4.0)
                .align(Alignment::CENTER)
                .background(Color::from_rgb_u8(160, 160, 160)),
        );
        Spacer(
            Modifier::empty()
                .offset(scope.thumb_offset(), 6.0)
                .size_points(20.0, 20.0)
                .background(Color::BLUE),
        );
    },
);
```

#### SwipeToDismiss

Remove a row after the dismiss gesture completes. `SwipeToDismissSpec` controls the gesture.

```rust preview=dismiss
use cranpose::widgets::*;

let visible = rememberMutableStateOf(|| true);
if visible.get() {
    SwipeToDismiss(
        Modifier::empty().fill_max_width(),
        SwipeToDismissSpec::default(),
        move || visible.set(false),
        || {
            Text(
                "Swipe to remove",
                Modifier::empty().padding(16.0),
                TextStyle::default(),
            );
        },
    );
}
```

`SwipeToDismissBox` supplies an edge-swipe preset for screen navigation and preserves content size after dismissal.

### Popup and dialog composables

Import `cranpose::prelude::*` and `cranpose::widgets::*` at module scope.
Each example below goes inside a `#[composable]` function.

#### PopupHost

Place one host above the screen content. Popups and dialogs use this host for their overlay layer.

```rust
PopupHost(|| {
    Text("Screen content", Modifier::empty(), TextStyle::default());
});
```

#### Popup

Position content from an anchor rectangle in window coordinates.

```rust
PopupHost(|| {
    Popup(
        Rect {
            x: 20.0,
            y: 20.0,
            width: 80.0,
            height: 32.0,
        },
        Point::new(0.0, 4.0),
        || {
            Text(
                "Help text",
                Modifier::empty().background(Color::WHITE).padding(8.0),
                TextStyle::default(),
            );
        },
    );
});
```

`PopupAnchored` follows an anchor rectangle. `PopupDismissable` closes on a click outside and on back. `PopupDismissableWhen` also takes a visibility state.

#### Dialog

Show centered content above a scrim and handle dismissal.

```rust
let open = rememberMutableStateOf(|| true);
PopupHost(move || {
    if open.get() {
        Dialog(
            DialogSpec::default(),
            move |_| open.set(false),
            move || {
                Button(
                    Modifier::empty(),
                    ButtonSpec::default(),
                    move || open.set(false),
                    || {
                        Text("Close dialog", Modifier::empty(), TextStyle::default());
                    },
                );
            },
        );
    }
});
```

`DialogWithScrim` takes a scrim color. `DialogWithFadingScrim` fades the scrim by a value read while the scrim draws. `DialogSpec::with_alignment` places the dialog's surface, at the bottom edge for a sheet. A tap on the dialog's own surface keeps it open. Put dialog state in the parent and clear the state in the dismissal callback.

### Progress composables

Import `cranpose::prelude::*` and `cranpose::widgets::*`. Place these examples inside a composable.

#### CircularProgressIndicator

Show indeterminate progress in a bounded circle.

```rust preview=circular_progress
use cranpose::widgets::*;

CircularProgressIndicator(
    Modifier::empty()
        .size_points(32.0, 32.0)
        .content_description("Request in progress"),
    Color::BLUE,
    3.0,
);
```

#### LinearProgressIndicator

Show indeterminate progress across a horizontal track.

```rust preview=linear_progress
use cranpose::widgets::*;

LinearProgressIndicator(
    Modifier::empty()
        .fill_max_width()
        .height(4.0)
        .content_description("Request in progress"),
    Color::BLUE,
);
```

### Custom text selection composables

Import `cranpose::prelude::*` and `cranpose::widgets::*` at module scope.
Each example below goes inside a `#[composable]` function.

`BasicTextField` and `SelectionContainer` supply their own selection controls.
Use these components for a custom editor. Positions use window coordinates. The editor supplies the hit tests, the selection ranges and the clipboard actions.

#### SelectionLoupe

Show a magnifier above the active text line. Pass `None` after the drag ends.
The magnifier stays inside its `PopupHost` window. It slides along a side edge. It sits below the line when the window has more room there than above. It shrinks when the window is smaller than the magnifier.

```rust
SelectionLoupe(Some(LoupeTarget {
    focus_x: 120.0,
    line_mid_y: 80.0,
}));
```

#### SelectionHandle

Receive drag positions for a cursor or selection endpoint.

```rust
use cranpose::text_selection::HandleKind;
let tip = rememberMutableStateOf(|| Point::new(120.0, 80.0));
SelectionHandle(
    HandleKind::Cursor,
    tip.get(),
    20.0,
    6.0,
    Color::BLUE,
    move |point| tip.set(point),
    || {},
    || {},
    || {},
);
```

#### LiquidTextMenu

Define editor-specific menu actions above the text line.

```rust
let marked = rememberMutableStateOf(|| false);
LiquidTextMenu(
    MenuAnchor {
        center_x: 120.0,
        line_top: 80.0,
        line_bottom: 100.0,
    },
    true,
    vec![TextMenuItem::new("Mark", move || marked.set(true))],
);
```

## Liquid components

Liquid provides a theme and controls for glass interfaces in the style of Apple's.
Use the Liquid components together. They share the theme's colors and glass.

### Apply a theme

`cranpose::liquid` supplies colors, typography and glass controls:

```rust
use cranpose::liquid::prelude::*;
use cranpose::prelude::*;

#[composable]
fn ThemedScreen() {
    LiquidTheme(LiquidThemeSpec::default(), || {
        Text(
            "Your library",
            Modifier::empty(),
            liquid_typography().title3,
        );
    });
}
```

Use `GlassSurface` for containers. Use `GlassButton` for actions and `LiquidTabBar` for tabs.
Specs set their appearance. The [showcase widgets](https://github.com/samoylenkodmitry/cranpose-showcase/tree/main/src/widgets) combine these controls into app components.

### Liquid composables

Import `cranpose::prelude::*` and `cranpose::widgets::*` at module scope.
Each example below goes inside a `#[composable]` function.
Also import `cranpose::liquid::prelude::*` and place the controls under `LiquidTheme`.

#### LiquidTheme

Provide colors and typography to descendant controls.

```rust
LiquidTheme(LiquidThemeSpec::default(), || {
    Text("Library", Modifier::empty(), liquid_typography().title3);
});
```

#### GlassButton

Use a glass or prominent button. Use the same button style for the label.

```rust preview=glass_button
use cranpose::liquid::prelude::*;

let saved = rememberMutableStateOf(|| false);
GlassButton(
    Modifier::empty(),
    GlassButtonSpec::prominent(),
    move || saved.set(true),
    move || {
        GlassButtonLabel(
            if saved.get() { "Saved".into() } else { "Save".into() },
            GlassButtonSpec::prominent(),
        );
    },
);
```

`GlassButtonLabel` supplies a label with the current glass-button style.

#### GlassIconButton

Create a circular action from an icon path.

```rust preview=glass_icon
use cranpose::liquid::prelude::*;

let saved = rememberMutableStateOf(|| false);
GlassIconButton(
    Modifier::empty().content_description("Save"),
    GlassButtonSpec::glass(),
    44.0,
    move || saved.set(true),
    icons::CHECK,
);
```

#### GlassIconButtonGroup

Group adjacent circular actions in a shared glass surface.

```rust preview=glass_group
use cranpose::liquid::prelude::*;

let action = rememberMutableStateOf(|| "Ready");
GlassIconButtonGroup(
    Modifier::empty(),
    GlassIconButtonGroupSpec::new(44.0),
    move |group| {
        group.action(icons::CHECK, "Save", move || action.set("Saved"));
        group.action(icons::SEARCH, "Search", move || action.set("Search"));
    },
);
```

#### Surface

Use the theme’s background surface.

```rust preview=surface
use cranpose::liquid::prelude::*;

Surface(Modifier::empty().padding(16.0), || {
    Text("Account", Modifier::empty(), liquid_typography().body);
});
```

#### Card

Group content in a rounded card.

```rust preview=card
use cranpose::liquid::prelude::*;

Card(Modifier::empty().padding(16.0), || {
    Text("Account", Modifier::empty(), liquid_typography().body);
});
```

`LiquidCard` is the implementation behind `Card`. `GlassSurface` accepts an explicit `Glass` material: `Glass::regular()` is the glass of an iOS button, `Glass::clear()` blurs less, and `Glass::frosted()` bends nothing at its edge.

#### LiquidListSection

Group related rows under a section title, on a flat card of the surface color. Place it on a background of another color.

```rust preview=list_section
use cranpose::liquid::prelude::*;

LiquidListSection(Modifier::empty(), "Account", || {
    LiquidListRow(
        Modifier::empty(),
        LiquidListRowSpec::default().with_separator(false),
        || {},
        || {
            Text("Ada", Modifier::empty(), liquid_typography().body);
        },
    );
});
```

#### LiquidListRow

Add an action row with a Liquid row spec.

```rust preview=list_row
use cranpose::liquid::prelude::*;

let selected = rememberMutableStateOf(|| false);
LiquidListRow(
    Modifier::empty(),
    LiquidListRowSpec::default(),
    move || selected.set(true),
    || {
        Text("Profile", Modifier::empty(), liquid_typography().body);
    },
);
```

#### LiquidChip

Show a selectable filter.

```rust preview=chip
use cranpose::liquid::prelude::*;

let selected = rememberMutableStateOf(|| false);
LiquidChip(
    Modifier::empty(),
    selected.get(),
    move || selected.update(|value| *value = !*value),
    "Favorites".into(),
);
```

#### LiquidActionChip

Show a compact action. The second argument selects the prominent style.

```rust preview=action_chip
use cranpose::liquid::prelude::*;

let count = rememberMutableStateOf(|| 0);
LiquidActionChip(
    Modifier::empty(),
    true,
    move || count.update(|value| *value += 1),
    "Add".into(),
);
```

#### LiquidToggle

Show a switch with caller-owned checked state.

```rust preview=toggle
use cranpose::liquid::prelude::*;

let enabled = rememberMutableStateOf(|| true);
LiquidToggle(
    Modifier::empty().content_description("Notifications"),
    enabled.get(),
    move |value| enabled.set(value),
);
```

#### LiquidPullToRefreshBox

Refresh a list by pulling it down from its top. A release past the threshold calls `on_refresh`. The app sets `refreshing` while it loads. Screen readers cannot pull. The box offers them an action named by the app.

```rust preview=pull_to_refresh
use cranpose::liquid::prelude::*;

let refreshing = rememberMutableStateOf(|| false);
let scroll = rememberScrollState!(0.0);
LiquidPullToRefreshBox(
    Modifier::empty().fill_max_width().height(240.0),
    refreshing.get(),
    "Refresh",
    move || refreshing.set(true),
    move || {
        Column(
            Modifier::empty()
                .fill_max_size()
                .vertical_scroll(scroll, false),
            ColumnSpec::default(),
            || {
                for row in 0..20 {
                    Text(format!("Message {row}"), Modifier::empty(), TextStyle::default());
                }
            },
        );
    },
);
```

The box builds on `NestedScroll`. A container gives the scrollers inside it a `NestedScrollConnection`. The connection can take part of each scroll before the scroller moves. It gets what the scroller leaves after it moved. It gets the release velocity before the scroller flings. `vertical_scroll`, `horizontal_scroll`, `scrollable` and the
lazy lists take part.

#### LiquidModalBottomSheet

Show a sheet over the screen from its bottom edge, as Compose's
`ModalBottomSheet` does. Compose it while the app's flag is set and clear the
flag in `on_dismiss`. A sheet taller than half the window opens to half the window, as a glass card that floats over the bottom edge. A drag opens it fully. The card then grows to the window's sides and becomes opaque. `rememberLiquidSheetState(true)` skips the half and hides the grabber. A drag down, a tap on the scrim, the back gesture and `state.hide()`
slide the sheet out first. A list in the sheet scrolls first and hands the
sheet the drag it leaves at its top.

```rust preview=bottom_sheet
use cranpose::liquid::prelude::*;

let open = rememberMutableStateOf(|| false);
let sheet = rememberLiquidSheetState(false);
LiquidActionChip(Modifier::empty(), true, move || open.set(true), "Share".into());
if open.get() {
    let done = sheet.clone();
    LiquidModalBottomSheet(sheet, move || open.set(false), move || {
        Text("Share to", Modifier::empty().padding(16.0), TextStyle::default());
        let done = done.clone();
        LiquidActionChip(Modifier::empty().padding(16.0), false, move || done.hide(), "Done".into());
    });
}
```

#### LiquidTooltipBox

Show a short label above a control while the pointer rests on it or while the control has keyboard focus. The label also shows for a moment after a long press. A screen
reader asks for it with the long press action the app names.

```rust preview=tooltip
use cranpose::liquid::prelude::*;

let count = rememberMutableStateOf(|| 0);
LiquidTooltipBox("Add an item", "Show tooltip", Modifier::empty(), move || {
    LiquidActionChip(Modifier::empty(), true, move || count.update(|value| *value += 1), "Add".into());
});
```

#### LiquidCheckbox

Show a check box with caller-owned checked state. A tap, Space or Enter and a
screen reader's activation toggle it.

```rust preview=checkbox
use cranpose::liquid::prelude::*;

let accepted = rememberMutableStateOf(|| false);
LiquidCheckbox(
    Modifier::empty().content_description("Accept the terms"),
    accepted.get(),
    move |value| accepted.set(value),
);
```

`LiquidTriStateCheckbox` adds a partly checked state. It suits a box over a list whose items are partly checked. Screen readers hear "mixed":

```rust preview=tri_state_checkbox
use cranpose::liquid::prelude::*;

let all = rememberMutableStateOf(|| ToggleableState::Indeterminate);
LiquidTriStateCheckbox(
    Modifier::empty().content_description("Select all"),
    all.get(),
    move || all.set(match all.get() {
        ToggleableState::On => ToggleableState::Off,
        _ => ToggleableState::On,
    }),
);
```

#### LiquidRadioButton

Show one option of a group. Put the group in a `selectable_group` container. A screen reader then says the place of each option and the count of options.

```rust preview=radio_button
use cranpose::liquid::prelude::*;

let speed = rememberMutableStateOf(|| 0usize);
Column(
    Modifier::empty().selectable_group(),
    ColumnSpec::default(),
    move || {
        for (index, name) in ["Standard", "Express"].into_iter().enumerate() {
            LiquidRadioButton(
                Modifier::empty().content_description(name),
                speed.get() == index,
                move || speed.set(index),
            );
        }
    },
);
```

#### LiquidSnackbarHost

Show brief messages at the bottom of the screen, one at a time from a queue.
`show` resolves with how the snackbar ended. A snackbar times out after its duration. While a screen reader is on, a snackbar with an action stays until the action is used. Screen readers read the message as it appears.

```rust preview=snackbar
use cranpose::liquid::prelude::*;

let snackbars = rememberLiquidSnackbarHostState();
let scope = rememberCoroutineScope();
let shows = snackbars.clone();
GlassButton(
    Modifier::empty(),
    GlassButtonSpec::default(),
    move || {
        let shows = shows.clone();
        scope.launch(async move {
            let ended = shows
                .show(SnackbarVisuals::new("Message deleted").action("Undo"))
                .await;
            if ended == SnackbarResult::ActionPerformed {
                // Restore the message.
            }
        });
    },
    || GlassButtonLabel("Delete".into(), GlassButtonSpec::default()),
);
LiquidSnackbarHost(snackbars, Modifier::empty().fill_max_width());
```

#### LiquidDatePicker

Pick a day in a month calendar, as Compose's `DatePicker`. The buttons beside the month turn it. A tap on the month opens wheels of the months and years. The picked day is filled. The number of `today` has the accent color. The app
passes today from its clock in its time zone, for example through
`CalendarDate::from_unix_days`. The week starts on the first day of the person's calendar, which the platform names. An app with a setting of its own provides `local_first_day_of_week()`. With the `localization-formatting` feature of
`cranpose-liquid`, the month, the weekdays and what a
screen reader hears for each day follow the app's language.

```rust preview=date_picker
use cranpose::liquid::prelude::*;

let today = CalendarDate { year: 2026, month: 10, day: 14 };
let picker = rememberLiquidDatePickerState(None, today);
LiquidDatePicker(picker, today, Modifier::empty().width(320.0));
```

#### LiquidTimePicker

Pick a time of day on wheels: hours, minutes and, on a 12-hour clock, the half
of the day. A wheel rests on whole rows after a drag or a fling. A screen reader adjusts each wheel by name. `rememberLiquidTimePickerState(hour, minute, None)` takes the clock of the app's language with the `localization-formatting` feature. `Some(true)` asks for 24 hours.

```rust preview=time_picker
use cranpose::liquid::prelude::*;

let picker = rememberLiquidTimePickerState(9, 41, None);
LiquidTimePicker(picker, Modifier::empty());
```

#### LiquidSlider

Show a styled slider with a value in `0.0..=1.0`.

```rust preview=liquid_slider
use cranpose::liquid::prelude::*;

let volume = rememberMutableStateOf(|| 0.5_f32);
LiquidSlider(
    Modifier::empty().fill_max_width().content_description("Volume"),
    volume.get(),
    move |value| volume.set(value),
);
```

#### LiquidSegmentedControl

Select one segment by index.

```rust preview=segments
use cranpose::liquid::prelude::*;

let selected = rememberMutableStateOf(|| 0_usize);
LiquidSegmentedControl(
    Modifier::empty().fill_max_width(),
    selected.get(),
    move |index| selected.set(index),
    |segments| {
        segments.segment("All");
        segments.segment("Favorites");
    },
);
```

Give the segmented controls of a subtree another look with `ProvideLiquidSegmentedStyle`. `LiquidSegmentedStyle` sets the track, the indicator, both label colors, the label text and the height. While a person holds the lens, the indicator clears to glass and the chosen label takes the color of the others.

```rust preview=segments_styled
use cranpose::liquid::prelude::*;

let colors = liquid_colors();
let style = LiquidSegmentedStyle {
    indicator: colors.accent,
    selected_label: colors.on_accent,
    height: 40.0,
    ..LiquidSegmentedStyle::system(&colors, &liquid_typography())
};
let selected = rememberMutableStateOf(|| 0_usize);
ProvideLiquidSegmentedStyle(style, move || {
    LiquidSegmentedControl(
        Modifier::empty().fill_max_width(),
        selected.get(),
        move |index| selected.set(index),
        |segments| {
            segments.segment("Day");
            segments.segment("Night");
        },
    );
});
```

#### SearchField

Edit a query in a themed search field.

```rust preview=search
use cranpose::liquid::prelude::*;

let query = remember(|| TextFieldState::new("")).with(|state| *state);
SearchField(Modifier::empty().fill_max_width(), query, "Search books");
```

`SearchBar` is another name for the same field. `LiquidSearchField` accepts `LiquidSearchFieldSpec`.

#### LiquidNavBar

Collapse the title as the content scrolls. Share the `ScrollState` with the content.
Place the bar after the content in a `Box`: the content that scrolls under it blurs and fades into the `background` color of the theme.
A bar at the top of the window takes the insets of the system bars: `LiquidNavBarSpec::new("Library").with_window_insets(local_safe_area_insets().current())`. The fade then covers the status bar too.
`with_edge_style(LiquidScrollEdgeEffectStyle::Bar)` draws the frost of `UINavigationBar` with a hairline under it.
`LiquidScrollEdgeEffect` draws the same styles under a bar of your own.

```rust preview=nav_bar
use cranpose::liquid::prelude::*;

let scroll = remember(|| ScrollState::new(0.0)).with(|state| *state);
Box(
    Modifier::empty().fill_max_size(),
    BoxSpec::default(),
    move || {
        Column(
            Modifier::empty()
                .fill_max_size()
                .vertical_scroll(scroll, false)
                .padding_each(0.0, liquid_nav_bar_expanded_height(), 0.0, 0.0),
            ColumnSpec::default(),
            || {
                for index in 0..30 {
                    Text(
                        format!("Book {index}"),
                        Modifier::empty().padding(12.0),
                        liquid_typography().body,
                    );
                }
            },
        );
        LiquidNavBar(
            Modifier::empty().fill_max_width(),
            LiquidNavBarSpec::new("Library"),
            scroll,
            || {},
            || {},
        );
    },
);
```

#### LiquidTabBar

Select a destination by index. Render the selected screen from the same state.

```rust preview=tab_bar
use cranpose::liquid::prelude::*;

let selected = rememberMutableStateOf(|| 0_usize);
LiquidTabBar(
    Modifier::empty(),
    LiquidTabBarSpec::default(),
    selected.get(),
    move |index| selected.set(index),
    |tabs| {
        tabs.tab(icons::SEARCH, "Explore");
        tabs.tab(icons::CHECK, "Saved");
    },
);
```

`LiquidTabBarWithAccessory` adds an accessory slot. `LiquidTabBarSearchAccessory` supplies a search accessory.

#### LiquidDropdownMenu

Anchor a menu to a composable. Place the menu under `PopupHost`.

```rust preview=dropdown
use cranpose::liquid::prelude::*;
use cranpose::widgets::PopupHost;

let expanded = rememberMutableStateOf(|| false);
let saved = rememberMutableStateOf(|| false);
PopupHost(move || {
    LiquidDropdownMenu(
        Modifier::empty(),
        expanded.get(),
        LiquidDropdownMenuSpec::default(),
        move || expanded.set(false),
        move || {
            GlassButton(
                Modifier::empty(),
                GlassButtonSpec::glass(),
                move || expanded.set(true),
                || {
                    GlassButtonLabel("Actions".into(), GlassButtonSpec::glass());
                },
            );
        },
        move |menu| {
            menu.item(LiquidMenuItem::new("Save"), move || saved.set(true));
        },
    );
});
```

#### LiquidMenu

Position a menu from a measured window rectangle. The gesture handle connects press-and-drag input from the trigger.

```rust
let expanded = rememberMutableStateOf(|| true);
let saved = rememberMutableStateOf(|| false);
PopupHost(move || {
    let gesture = rememberLiquidMenuGesture();
    LiquidMenu(
        expanded.get(),
        Rect {
            x: 20.0,
            y: 20.0,
            width: 44.0,
            height: 44.0,
        },
        LiquidMenuSpec::new(220.0),
        Vec::new(),
        gesture,
        move || expanded.set(false),
        move |menu| {
            menu.item(LiquidMenuItem::new("Save").icon(icons::CHECK), move || {
                saved.set(true)
            });
        },
    );
});
```

#### LiquidMenuIconButton

Use a trigger with menu drag input. Pass the same gesture handle to `LiquidMenu`.

```rust
let expanded = rememberMutableStateOf(|| false);
let gesture = rememberLiquidMenuGesture();
LiquidMenuIconButton(
    Modifier::empty().content_description("Actions"),
    GlassButtonSpec::glass(),
    44.0,
    expanded.get(),
    gesture,
    move || expanded.set(true),
    icons::CHECK,
);
```

`LiquidMenuAbsorbedIconButton` uses the absorbed-button treatment. `cranpose::liquid::icons::Icon` draws a themed Liquid icon.

## Wear components

Wear provides controls for round watch screens and Wear OS layouts. Its lists scale and fade their rows near the round screen's edge. Its scroll indicator curves along that edge.

### Wear composables

Import `cranpose::prelude::*` and `cranpose::widgets::*` at module scope.
Each example below goes inside a `#[composable]` function.
Also import `cranpose::widgets::wear::*` and `cranpose::round_scaling_list::CentreAnchor`.

#### ScreenScaffold

Provide a watch screen with a curved scroll indicator. Share the list state with the scaffold.

```rust preview=watch_screen
use cranpose::widgets::wear::*;
use cranpose::round_scaling_list::CentreAnchor;

let state = rememberWearScalingListState(CentreAnchor::default());
ScreenScaffold(
    Modifier::empty().fill_max_size(),
    state,
    ScreenScaffoldSpec::default(),
    move || {
        WearScalingLazyColumn(
            Modifier::empty().fill_max_size(),
            state,
            WearScalingLazyColumnSpec::default(),
            |list| {
                list.items(20, |index| {
                    ListHeader(
                        Modifier::empty(),
                        ListHeaderSpec::default(),
                        format!("Item {index}"),
                    );
                });
            },
        );
    },
);
```

#### WearScalingLazyColumn

Scale and fade rows near a round screen’s edge. Use stable keys for rows with state.

```rust preview=watch_list
use cranpose::widgets::wear::*;
use cranpose::round_scaling_list::CentreAnchor;

let state = rememberWearScalingListState(CentreAnchor::default());
WearScalingLazyColumn(
    Modifier::empty().fill_max_size(),
    state,
    WearScalingLazyColumnSpec::default(),
    |list| {
        list.items(LazyItems::new(20).key(|index| index as u64), |index| {
            Text(
                format!("Track {index}"),
                Modifier::empty().height(52.0),
                TextStyle::default(),
            );
        });
    },
);
```

`WearScalingLazyColumnNode` accepts `WearScalingListContent` and returns the layout node ID.

#### WearScalingItem

Apply an explicit scale and alpha to a custom watch row. `WearScalingLazyColumn` applies this transform to rows automatically.

```rust
let transform = remember(WearItemTransform::new).with(Clone::clone);
WearScalingItem(
    Modifier::empty(),
    transform,
    CompositingStrategy::Auto,
    || {
        Text("Track title", Modifier::empty(), TextStyle::default());
    },
);
```

#### ScrollIndicator

Place the curved indicator over a custom watch layout. Pass the same state as the visible list.

```rust
#[composable]
fn WatchIndicator(state: WearScalingListState) {
    ScrollIndicator(
        Modifier::empty().fill_max_size(),
        state,
        ScrollIndicatorSpec::default(),
    );
}
```

#### ListHeader

Add a section label with watch typography and spacing.

```rust preview=watch_header
use cranpose::widgets::wear::*;

ListHeader(
    Modifier::empty().fill_max_width(),
    ListHeaderSpec::default(),
    "Playback",
);
```

#### WearButton

Show a capsule button with primary and secondary labels.

```rust preview=watch_button
use cranpose::widgets::wear::*;

let plays = rememberMutableStateOf(|| 0);
WearButton(
    Modifier::empty().fill_max_width(),
    WearButtonSpec::default(),
    "Play".into(),
    Some("Selected album".into()),
    move || plays.update(|n| *n += 1),
);
```

#### SwitchButton

Show a labeled toggle. Store the new checked value in the callback.

```rust preview=watch_switch
use cranpose::widgets::wear::*;

let enabled = rememberMutableStateOf(|| true);
let spec = SwitchButtonSpec::default().progress(if enabled.get() { 1.0 } else { 0.0 });
SwitchButton(
    Modifier::empty().fill_max_width(),
    spec,
    enabled.get(),
    "Shuffle".into(),
    None,
    move |checked| enabled.set(checked),
);
```

`SwitchButtonNode` returns the layout node ID. `SwitchGraphic` draws the switch graphic inside a custom control.

## Compose integration

### Put a Rust screen inside an Android Compose screen

Use Windows, Linux or macOS with the Android SDK, NDK and the project’s JDK.
Test on an Android device or emulator, as described in **Get started**.

`AndroidView` hosts `CranposeView` inside Compose. Keep the Activity, navigation and data layer in Kotlin.
Exchange values and actions with Rust through events.

Keep the Rust library beside the Android app module. The native host source lives
in `platforms/android` in the Cranpose repository. From your Android project root:

```sh
git clone https://github.com/samoylenkodmitry/Cranpose.git vendor/Cranpose
cargo new counter-ui --lib
cd counter-ui
cargo add cranpose --path ../vendor/Cranpose/crates/cranpose --features renderer-wgpu
cargo add cranpose-native --path ../vendor/Cranpose/crates/cranpose-native
cargo add uniffi --no-default-features
```

The path dependencies keep the Rust runtime and Kotlin host in the same checkout.
UniFFI generates Kotlin and Swift APIs from the exported Rust types and functions.
Keep Cargo's generated dependency entries. Add these sections to `counter-ui/Cargo.toml`:

```toml
[lib]
crate-type = ["cdylib", "staticlib", "rlib"]

[features]
bindings = ["uniffi/cli"]

[[bin]]
name = "counter-bindgen"
path = "src/bin/bindgen.rs"
required-features = ["bindings"]
```

`cdylib` supplies the Android `.so`. `staticlib` supplies the iOS `.a`.
The `bindings` feature enables the code generator for host builds.
Replace `counter-ui/src/lib.rs` with a session factory:

```rust
use cranpose::prelude::*;
use cranpose_native::{NativeContent, NativeSession, SendToHost};
use std::{cell::Cell, rc::Rc, sync::Arc};

uniffi::setup_scaffolding!();

#[uniffi::export]
pub fn create_counter() -> Arc<NativeSession> {
    NativeSession::new(|| {
        let commands = Rc::new(Cell::new(None::<MutableState<i32>>));
        let content_commands = Rc::clone(&commands);
        NativeContent::new(move || {
            let count = rememberMutableStateOf(|| 0_i32);
            content_commands.set(Some(count));
            Column(
                Modifier::empty().padding(16.0),
                ColumnSpec::default(),
                move || {
                    Text(
                        format!("Rust count: {}", count.get()),
                        Modifier::empty(),
                        TextStyle::default(),
                    );
                    Button(
                        Modifier::empty(),
                        ButtonSpec::default(),
                        move || count.update(|value| *value += 1),
                        || {
                            Text("Increment in Rust", Modifier::empty(), TextStyle::default());
                        },
                    );
                    SendToHost("count", count.get().to_string());
                },
            );
        })
        .on_event(move |event| {
            if event.name == "increment" {
                if let Some(count) = commands.get() {
                    count.update(|value| *value += 1);
                }
            }
        })
    })
}
```

The content closure creates state during composition.
The shared cell gives the command handler access on the same worker.
`SendToHost` emits an event after composition commits.

Create `counter-ui/src/bin/bindgen.rs`:

```rust
fn main() {
    uniffi::uniffi_bindgen_main();
}
```

Create `counter-ui/uniffi.toml`. The shared-library name applies to the application
and runtime bindings:

```toml
[defaults.bindings.kotlin]
cdylib_name = "counter_ui"
```

From `counter-ui`, build the host library and generate Kotlin code. On macOS:

```sh
cargo build --features bindings --lib --bin counter-bindgen
target/debug/counter-bindgen generate target/debug/libcounter_ui.dylib --language kotlin --config uniffi.toml --out-dir generated/kotlin
```

On Linux, pass `target/debug/libcounter_ui.so` to the same generator.
The output contains `uniffi/counter_ui` for your factory and `uniffi/cranpose_native`
for `NativeSession` and events.

Build the Android library with the NDK and `cargo-ndk` from **Get started**:

```sh
cargo ndk --platform 24 -t arm64-v8a -t x86_64 -o generated/jniLibs build --lib
```

Add the host module to your Android `settings.gradle.kts`:

```kotlin
include(":cranpose")
project(":cranpose").projectDir = file("vendor/Cranpose/platforms/android")
```

Declare `com.android.library` in your root plugin configuration with the same AGP
version as `com.android.application`. Add the runtime source path to `gradle.properties`:

```properties
cranposeBindingsDir=counter-ui/generated/kotlin/uniffi/cranpose_native
```

Add the application bindings, native libraries and dependencies to `app/build.gradle.kts`:

```kotlin
android {
    sourceSets["main"].kotlin.srcDir("../counter-ui/generated/kotlin/uniffi/counter_ui")
    sourceSets["main"].jniLibs.srcDir("../counter-ui/generated/jniLibs")
}

dependencies {
    implementation(project(":cranpose"))
    implementation("net.java.dev.jna:jna:5.19.1@aar")
}
```

Build the Android app through Gradle after each Rust library build.
The [native demo build script](../scripts/native_demo.sh) combines these steps and
also generates Swift code.

For a library named `counter_ui`, the factory is `uniffi.counter_ui.createCounter`:

```kotlin
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.material3.Button
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import dev.cranpose.CranposeView
import uniffi.counter_ui.createCounter

@Composable
fun CounterScreen() {
    var count by remember { mutableIntStateOf(0) }
    var error by remember { mutableStateOf<String?>(null) }
    var component by remember { mutableStateOf<CranposeView?>(null) }
    Column {
        Text("Kotlin count: $count")
        Button(onClick = { component?.sendEvent("increment") }) {
            Text("Increment in Kotlin")
        }
        AndroidView(
            modifier = Modifier.fillMaxWidth().height(200.dp),
            factory = { context ->
                CranposeView(context, createCounter()).also { view -> component = view }
            },
            update = { view ->
                view.onEvent = { event ->
                    if (event.name == "count") {
                        event.value.toIntOrNull()?.let { value -> count = value }
                    }
                }
                view.onError = { message -> error = message }
            },
            onRelease = { view ->
                if (component === view) component = null
                view.close()
            },
        )
        error?.let { message -> Text(message) }
    }
}
```

Rust owns the count. Both buttons send actions to Rust. Kotlin displays the result.
For Kotlin-owned state, send values to Rust and actions back to Kotlin.

- `factory` creates the view.
- `update` sets its callbacks and inputs.
- `onRelease` closes the session. Temporary detachment preserves state.

See Android's [View-in-Compose lifecycle](https://developer.android.com/develop/ui/compose/migrate/interoperability-apis/views-in-compose).

### Choose the host boundary

Each language owns its composition. Exchange data and events across the boundary.
For example, Rust sends `open-details`. Kotlin then changes the navigation destination.

`CranposeView` passes every finger to the embedded composition. Pinch and the other multi-touch gestures work there. Use native host controls for text input and
accessibility in embedded components.
Standalone Cranpose apps use the platform input and accessibility bridges.

### Host the component in UIKit

Build on macOS with Xcode and the iOS SDK. Use an Apple device or iOS Simulator
for tests. A developer on Windows or Linux can build on a GitHub macOS runner. **Get started** contains the workflow.

Generate Swift bindings for the same library. Follow the [iOS native demo](../apps/native-demo/ios/App.swift).
Add these imports at file scope. Create the view inside your view controller:

```swift
import UIKit
import Cranpose
import CranposeBindings

let counter = CranposeView(session: createCounter())
counter.onEvent = { event in
    if event.name == "count" {
        print("Rust count: \(event.value)")
    }
}
counter.onError = { message in print(message) }
view.addSubview(counter)
counter.translatesAutoresizingMaskIntoConstraints = false
NSLayoutConstraint.activate([
    counter.leadingAnchor.constraint(equalTo: view.leadingAnchor),
    counter.trailingAnchor.constraint(equalTo: view.trailingAnchor),
    counter.topAnchor.constraint(equalTo: view.safeAreaLayoutGuide.topAnchor),
    counter.heightAnchor.constraint(equalToConstant: 200),
])
counter.sendEvent("increment")
```

Keep the component in a controller property. Call `close()` when the controller releases the component.
For SwiftUI, use `UIViewRepresentable` and call `close()` from `dismantleUIView`.

## Native views

**Place a platform control in your Cranpose layout.**

Cranpose sets the child's bounds. The native view draws itself and handles input.

### Show a website

Add the native web view backend to a standalone app:

```sh
cargo add cranpose --features webview
```

Pass the URL, layout size and load-event callback to `WebView`:

```rust
use cranpose::prelude::*;

#[composable]
fn HelpPage() {
    let error = rememberMutableStateOf(|| None::<String>);
    Column(Modifier::empty(), ColumnSpec::default(), move || {
        WebView(
            "https://example.com",
            Modifier::empty().fill_max_width().height(320.0),
            move |event| match event {
                WebViewEvent::Loaded(_) => error.set(None),
                WebViewEvent::Failed(message) => error.set(Some(message)),
            },
        );
        if let Some(message) = error.get() {
            Text(message, Modifier::empty(), TextStyle::default());
        }
    });
}
```

For a `NativeSession`, register `WebViewFactory` with the host.
Android uses WebView. iOS uses WKWebView:

```kotlin
val component = CranposeView(
    context,
    createHelpComponent(),
    mapOf("web" to WebViewFactory()),
)
```

Use the `createCounter` factory pattern with `HelpPage` as its content.
Import `CranposeView` and `WebViewFactory` from `dev.cranpose`.
Add Android's `INTERNET` permission.

### Wrap an Android control

Call `NativeView` inside a `NativeSession`. Pass a factory name, configuration and callback:

```rust
use cranpose::prelude::*;
use cranpose_native::NativeView;

#[composable]
fn NativeVolume(volume: MutableState<u32>, modifier: Modifier) {
    NativeView(
        "volume",
        &volume.get().to_string(),
        modifier,
        move |event| {
            if let Ok(value) = event.parse::<u32>() {
                volume.set(value.min(100));
            }
        },
    );
}

#[composable]
fn VolumeScreen() {
    let volume = rememberMutableStateOf(|| 50_u32);
    NativeVolume(volume, Modifier::empty().fill_max_width().height(56.0));
}
```

Add a factory to the Rust library from **Compose integration**. Reuse the imports
for `Arc`, `NativeSession` and `NativeContent`:

```rust
#[uniffi::export]
pub fn create_volume() -> Arc<NativeSession> {
    NativeSession::new(|| NativeContent::new(VolumeScreen))
}
```

Generate the bindings after the Rust build. Kotlin and Swift expose the factory
as `createVolume`.

Register `volume` as a native `SeekBar` factory:

```kotlin
import android.content.Context
import android.widget.SeekBar
import dev.cranpose.NativeViewChild
import dev.cranpose.NativeViewFactory

class VolumeFactory : NativeViewFactory {
    override fun create(context: Context, emit: (String) -> Unit): NativeViewChild {
        val slider = SeekBar(context).apply {
            max = 100
            contentDescription = "Volume"
        }
        slider.setOnSeekBarChangeListener(object : SeekBar.OnSeekBarChangeListener {
            override fun onProgressChanged(bar: SeekBar, value: Int, fromUser: Boolean) {
                if (fromUser) emit(value.toString())
            }
            override fun onStartTrackingTouch(bar: SeekBar) {}
            override fun onStopTrackingTouch(bar: SeekBar) {}
        })
        return object : NativeViewChild {
            override val view = slider
            override fun update(value: String) {
                val next = value.toIntOrNull()?.coerceIn(0, 100) ?: return
                if (slider.progress != next) slider.progress = next
            }
            override fun dispose() {
                slider.setOnSeekBarChangeListener(null)
            }
        }
    }
}
```

Create the Android component with the generated factory:

```kotlin
import dev.cranpose.CranposeView
import uniffi.counter_ui.createVolume

val component = CranposeView(
    context,
    createVolume(),
    mapOf("volume" to VolumeFactory()),
)
```

- Configuration changes call `update` on the same child.
- Slot removal calls `dispose`.
- A factory-name change replaces the child.
- Events reach the child's own slot.

### Wrap an iOS control

Use the same `VolumeScreen` and `create_volume` Rust factory. Add `VolumeFactory.swift`
to the UIKit host from **Compose integration**:

```swift
import UIKit
import Cranpose

@MainActor
struct VolumeFactory: NativeViewFactory {
    func create(emit: @escaping (String) -> Void) -> any NativeViewChild {
        VolumeChild(emit: emit)
    }
}

@MainActor
final class VolumeChild: NSObject, NativeViewChild {
    private let slider = UISlider()
    private var emit: ((String) -> Void)?
    var view: UIView { slider }

    init(emit: @escaping (String) -> Void) {
        self.emit = emit
        super.init()
        slider.minimumValue = 0
        slider.maximumValue = 100
        slider.accessibilityLabel = "Volume"
        slider.addTarget(self, action: #selector(changed), for: .valueChanged)
    }

    @objc private func changed() {
        emit?(String(Int(slider.value.rounded())))
    }

    func update(_ value: String) {
        guard let number = Float(value) else { return }
        slider.setValue(min(100, max(0, number)), animated: false)
    }

    func dispose() {
        slider.removeTarget(self, action: #selector(changed), for: .valueChanged)
        emit = nil
    }
}
```

Create the component inside the view controller. Use the constraints from
**Host the component in UIKit** to size the container:

```swift
import CranposeBindings

let component = CranposeView(
    session: createVolume(),
    factories: ["volume": VolumeFactory()]
)
component.onError = { message in print(message) }
view.addSubview(component)
```

The host owns each child. `update` receives the Rust value. Slider events return
to the matching `NativeView` callback. Slot removal calls `dispose`.

### Size and position native children

Use layout modifiers for the slot bounds. The host clips native children to the
component's bounds. Apply rotation, rounded clips and graphics effects inside
the platform control.

Replace `VolumeScreen` with this layout. The slider fills the padded column and
occupies a 56-point row. The Rust state survives the dialog. The native child leaves the composition while the dialog covers the screen:

```rust
use cranpose::widgets::{Dialog, DialogSpec, PopupHost};

#[composable]
fn VolumeScreen() {
    let volume = rememberMutableStateOf(|| 50_u32);
    let show_help = rememberMutableStateOf(|| false);

    PopupHost(move || {
        Column(
            Modifier::empty().fill_max_size().padding(24.0),
            ColumnSpec::default()
                .vertical_arrangement(LinearArrangement::SpacedBy(12.0)),
            move || {
                Text(
                    format!("Volume: {}", volume.get()),
                    Modifier::empty(),
                    TextStyle::default(),
                );
                if show_help.get() {
                    Spacer(Modifier::empty().height(56.0));
                } else {
                    NativeVolume(
                        volume,
                        Modifier::empty().fill_max_width().height(56.0),
                    );
                }
                Button(
                    Modifier::empty(),
                    ButtonSpec::default(),
                    move || show_help.set(true),
                    || {
                        Text("Volume help", Modifier::empty(), TextStyle::default());
                    },
                );
            },
        );
        if show_help.get() {
            Dialog(
                DialogSpec::default(),
                move |_| show_help.set(false),
                || {
                    Text(
                        "Move the slider to choose a volume from 0 to 100.",
                        Modifier::empty().padding(24.0),
                        TextStyle::default(),
                    );
                },
            );
        }
    });
}
```

Native children draw above Cranpose content. The conditional slot keeps the native
slider clear of the Cranpose dialog. Dismiss the dialog through the scrim or the back action. The factory then creates a slider with the saved Rust value.

## Game engines

**Show a game engine's scene in your layout, or draw your interface over a game.**

Cranpose and the engine render with one GPU device. Frames pass between them as textures. No pixels go through the CPU. The [cranpose-engines](https://github.com/samoylenkodmitry/cranpose-engines) repository has the Bevy and Godot crates. It also has examples to run and templates for a new project.

### Show a Bevy scene in a Cranpose app

Ask the window's device for Bevy's features. Start Bevy with your scene. Show it like any other composable:

```rust
use cranpose::{prelude::*, *};
use cranpose_bevy::{BevyScene, rememberBevyView};

fn main() -> Result<(), LaunchError> {
    AppLauncher::new()
        .with_gpu_requirements(cranpose_bevy::gpu_requirements())
        .try_run(Root)
}

#[composable]
fn Root() {
    let bevy = rememberBevyView(scene::build);
    if let Some(bevy) = bevy {
        BevyScene(Modifier::empty().fill_max_size(), bevy);
    }
}
```

`scene::build(app, target)` adds your systems to Bevy's app and gives its
camera the `target` Cranpose shows. Bevy runs on a thread of its own. The interface keeps its frame rate when Bevy's frames take longer. In a browser, Bevy runs inside Cranpose's frame. `bevy.send(|world| ...)` changes Bevy's world
from the interface.

### Draw a HUD over a Bevy game

Add the plugin. Mark the camera that the HUD draws over:

```rust
use bevy::prelude::*;
use cranpose_bevy::hud::{CranposeHudPlugin, HudCamera};

fn main() -> AppExit {
    App::new()
        .add_plugins(DefaultPlugins)
        .add_plugins(CranposeHudPlugin::new(|_world| Box::new(|| hud::Panel())))
        .add_systems(Startup, |mut commands: Commands| {
            commands.spawn((Camera3d::default(), HudCamera));
        })
        .run()
}
```

The closure gets Bevy's world once to share state with the game's systems. It returns the HUD's root. `HudInput` tells the game whether the HUD took the
pointer or the keys.

### Draw a HUD over a Godot game

`cranpose_godot::Surface` draws a composition on a `CanvasLayer`, on Godot's
own Metal device. Declare the extension with
`cranpose_godot::godot_extension!(Extension)`, give a node a `Surface`, call
`draw` every frame and pass input events to `input` first. It runs on macOS
with Godot's Metal driver for now.

### Render into Cranpose from your own engine

These are the APIs the engine crates build on:

- `gpu_context()` returns the device, queue, adapter and instance a
  composition draws with. `AppLauncher::with_gpu_requirements` asks that
  device for the features and limits your renderer needs.
- `ExternalTexture` shows a texture your renderer drew on that device through
  `ImageBitmap`. Call `frame(number)` with a new number for each new content.
- `ExternalFrames` takes frames from a renderer on another thread.
  `writer.begin()` gives a texture to draw into. `writer.publish(number)` hands it over once the work is submitted. `next_frame()` gives the
  composition the newest frame. Neither side waits for the other.
- `GuestView` draws a composition into a texture on someone else's device,
  for a HUD over your renderer's frame.

A guest view also builds for `wasm32-unknown-emscripten`, the target of an
engine's web export such as Godot's. There Cranpose uses no wasm-bindgen and
draws with wgpu's GL backend on the WebGL2 context the engine made current.
The target needs a nightly toolchain with `rust-src`. `just check-emscripten` type-checks it. `just test-emscripten` runs its own paths in Node.

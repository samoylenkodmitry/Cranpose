# Android host and Gradle plugin

The `dev.cranpose.android` plugin builds a Rust `cdylib`, copies the library into
the APK and adds Cranpose's activity, Java services and manifest entries.
The plugin ships inside the `cranpose` Cargo package. Gradle resolves the plugin
from the package directory selected by Cargo.

Use the Android SDK, NDK, JDK and `cargo-ndk` on the build host. The
[project template](https://github.com/samoylenkodmitry/cranpose-showcase/tree/main/android)
provides a complete Android host. The steps below add the plugin to a custom host.

## Resolve the plugin

Add the `cranpose` dependency to the Rust app first. In `settings.gradle.kts`,
read the resolved Cargo package directory and include the Gradle plugin:

```kotlin
pluginManagement {
    val cranposePackage = (groovy.json.JsonSlurper().parseText(
        providers.exec { commandLine("cargo", "metadata", "--format-version=1") }
            .standardOutput.asText.get()
    ) as Map<*, *>)["packages"].let { it as List<*> }
        .map { it as Map<*, *> }
        .firstOrNull { it["name"] == "cranpose" }
        ?: error("Add the cranpose Cargo dependency first")
    val cranposeDir = java.io.File(cranposePackage["manifest_path"] as String).parentFile
    includeBuild(cranposeDir.resolve("android/cranpose-gradle-plugin"))

    repositories {
        google()
        mavenCentral()
        gradlePluginPortal()
    }
}
```

This setup supports workspace paths, Git dependencies and registry packages.
The Cargo package selects the plugin version.

## Configure the app module

The Rust package needs a `cdylib` target, Android features and an
[`android_main!`](https://docs.rs/cranpose/latest/cranpose/macro.android_main.html)
entry point. The Gradle module selects the package:

```kotlin
plugins {
    id("com.android.application")
    id("dev.cranpose.android")
}

cranpose {
    cargoPackage.set("my-app-platform")
    services.add("notifications")
}

android {
    namespace = "com.example.myapp"
    compileSdk = 37
    defaultConfig {
        applicationId = "com.example.myapp"
        minSdk = 24
        targetSdk = 36
        versionCode = 1
        versionName = "1.0"
    }
}
```

Choose Android SDK values for the app's distribution requirements. The plugin
adds `CranposeActivity`, library metadata, ProGuard rules and service components.
The app's `AndroidManifest.xml` holds app-specific entries.

## Declare services and permissions

Use [`cranpose-capabilities`](https://docs.rs/cranpose-capabilities/latest/cranpose_capabilities/)
in `build.rs` to declare services, permission descriptions and required hardware.
`Declaration::emit` writes platform metadata and a Rust constant. The app reads
the constant through `cranpose::app_capabilities!()` and passes `CAPABILITIES`
to `AppLauncher::with_capabilities`.

The Gradle `services` set also supports manually maintained app manifests:

| Service | Platform component | Permission |
| --- | --- | --- |
| `billing` | Play Billing client | `com.android.vending.BILLING` |
| `camera` | Camera backend | `CAMERA` |
| `haptics` | Vibrator backend | `VIBRATE` |
| `meta-entitlement` | The entitlement check of the Meta Horizon Store (`cranpose_xr::EntitlementCheck`, which needs the `meta-entitlement` feature of `cranpose-xr`). It adds the Meta Platform SDK from Maven Central, which is under the [Meta Platform Technologies SDK License Agreement](https://developers.meta.com/vr/licenses/oculussdk/). Downloading or using the SDK is acceptance of that agreement by whoever does it. `cranposeMetaAppId` (or `cranpose { metaAppId }`) sets the app's id from the Meta Horizon developer dashboard. The build fails without it. The manifest carries the id as `com.meta.horizon.platform.ovr.OCULUS_APP_ID` | none |
| `microphone-standby` | Foreground service of type microphone that keeps recording possible from the background (`cranpose_services::hold_microphone_standby`) | `FOREGROUND_SERVICE`, `FOREGROUND_SERVICE_MICROPHONE`, `RECORD_AUDIO` |
| `network` | HTTP and connectivity state | `INTERNET`, `ACCESS_NETWORK_STATE` |
| `notifications` | Notification backend | `POST_NOTIFICATIONS` |
| `overlay` | Surface above other apps | `SYSTEM_ALERT_WINDOW` |
| `television` | A Leanback launcher entry on `CranposeActivity`; `android.software.leanback` and `android.hardware.touchscreen` optional. The app supplies its 320 by 180 banner as `@drawable/tv_banner` | none |
| `wear-ongoing` | Wear OS Ongoing Activity attachment for `microphone-standby` notifications (`androidx.wear:wear-ongoing`) | none |
| `wearable` | Messages and streams to the app on the paired phone or watch (Wear OS Data Layer, `cranpose_services::wearable`) | none |
| `xr` | An immersive app for headsets (`cranpose_xr::android_main!`): Meta Quest, Pico 4, HTC Vive Focus 3 and XR Elite, Android XR and Steam Frame. The manifest carries the launcher categories and entries of each runtime on `CranposeActivity`, the Android XR start mode and runtime library, `android.hardware.vr.headtracking` and `android.software.xr.api.openxr`, and the Khronos OpenXR loader, which brings its own permissions. `cranposeXrStore` (`meta`, `android-xr` or `open`) sets the features the stores read, as the table below shows | `org.khronos.openxr.permission.OPENXR` |

The `xr` manifest has two features and one activity attribute that the stores
read differently. The Gradle property `cranposeXrStore` (or `cranpose { xrStore }`)
picks the values:

| Store | `android.hardware.vr.headtracking` | `android.software.xr.api.openxr` | `excludeFromRecents` |
| --- | --- | --- | --- |
| `meta` (default): Meta Horizon Store | required | optional | `true` |
| `android-xr`: Google Play for Android XR | optional | required | `false` |
| `open`: Pico, HTC, Steam Frame, sideloading | optional | optional | `false` |

`adb install` reads no feature. The comments of `manifests/xr.xml` cite the
source of each entry.

`Use::device_motion()` selects `CranposeDeviceMotion`, which reads the rotation
sensors on a thread of its own, and the normal `HIGH_SAMPLING_RATE_SENSORS`
permission that lifts the 200 Hz cap of Android 12 and newer.

`Use::hand_tracking()`, `Use::body_tracking()`, `Use::face_tracking()` and `Use::eye_tracking()`
select `CranposePermissions`, which `cranpose::android_permission` and
`cranpose::request_android_permissions` call for the permissions that differ between headsets, and
write the permissions of each headset into the manifest: `com.oculus.permission.*` and
`horizonos.permission.*` for a Meta Quest and `android.permission.*` for Android XR, each ignored
by the other. `Use::face_tracking()` adds
`RECORD_AUDIO`, which a Quest 3 needs to estimate the face from speech. Each also names an optional
Oculus feature (`oculus.software.handtracking`, `com.oculus.software.body_tracking`,
`oculus.software.face_tracking` and `oculus.software.eye_tracking`) as not required. They are the
declarations `cranpose-xr` reads to enable the OpenXR extension of the same name.

`Use::anchors()` and `Use::plane_tracking()` also select `CranposePermissions`. They write
`com.oculus.permission.USE_ANCHOR_API` and `horizonos.permission.USE_ANCHOR_API` into the manifest, which a
Meta Quest needs to list its spatial entity extensions to the app, and `android.permission.SCENE_UNDERSTANDING_COARSE`
for Android XR's anchor storage and planes. `Use::plane_tracking()` adds `USE_SCENE` of both Quest
names, which the user allows with the system's prompt. `cranpose-xr` reads the declaration to enable the
extensions.

`Use::controller_models()` writes `com.oculus.permission.RENDER_MODEL` and the optional feature
`com.oculus.feature.RENDER_MODEL`, which make the Horizon OS runtime list `XR_FB_render_model` to the
app. `cranpose-xr` reads the declaration to enable the extension and draws the runtime's model of
each controller. The system grants the permission at install and asks nobody. An app that declares
nothing still shows `cranpose-xr`'s plain controller model.

`Use::update()` also selects the package installer, its receiver and
`REQUEST_INSTALL_PACKAGES`. The launcher registers the updater when the declared
capabilities include updates.

`Use::background()` and `Use::media()` come only from `build.rs`: the build adds
their foreground services (`dataSync` for background work, `mediaPlayback` for
playback) and writes `FOREGROUND_SERVICE` with the matching
`FOREGROUND_SERVICE_*` permission.

Hardware features implied by permissions remain optional in the manifest.

### Permission prompt dismissal

Android can return a negative result for Back. The host records a refusal when
Android offers a rationale. A later grant clears that history. A first result
without a rationale leaves the action available for an explicit retry unless
device policy blocks it. Old refusal flags include dismissals, so the host
ignores them. A previously blocked permission can therefore need a manual
visit to Settings after an upgrade.

A device regression uses an app that declares microphone access. Open its
microphone action before any grant or denial. Dismiss the prompt with Back.
The action should stop waiting. Reopen the screen. The next tap should show
the prompt again. The [Android permission flags](https://developer.android.com/about/versions/11/privacy/permissions#dialog-visibility)
should still omit `USER_SET` and `USER_FIXED`. A separate test installation
can check two explicit denials on Android 11 or later. The same action should
then open Settings. A grant must restore the action without relaunching the app.
Declare mandatory hardware through `Demand`, or add an Android feature name to
`requiredFeatures`. The plugin checks the final manifest against these choices.

## Select builds and ABIs

| Option | Default or behavior |
| --- | --- |
| `workspaceRoot` | `../../../..` relative to the Gradle project |
| `features` | `android`, `renderer-wgpu` |
| `defaultFeatures` | `false` |
| `debugProfile` / `releaseProfile` | `dev` / `release` |
| `debugAbis` | `x86_64` |
| `releaseAbis` | `arm64-v8a`; `cranposeReleaseAbis` can override the set |
| `debugAbiFeatures` / `releaseAbiFeatures` | Extra Cargo features per ABI |
| `libraryName` | Cargo package name with dashes replaced by underscores |
| `androidApiLevel` | Lowest effective `minSdk` among enabled app variants |
| `environment` | Extra Cargo environment variables |

Use profiles declared by the app. Release builds strip native debug symbols
when the selected profile is `release`; custom profiles retain symbols.
The Android `debug` and `release` build types select their own
profiles, ABIs and features. Other build types use the debuggable flag.

Each variant owns a `cranposeBuildNative<Variant>` task and generated output under
`build/generated/cranpose/<variant>`. Native tasks run one at a time within a
Gradle build and share Cargo's cache. ABI splits use the selected native ABIs.
Each split receives the variant's combined service and permission declarations.
The plugin owns `CRANPOSE_CAPABILITIES_DIR`.

## Ship pipelines for fresh installs

A launch compiles the GPU pipelines its screens draw with and keeps them in a
cache file, so later launches skip the compiles. A fresh install has no such
file; on a slow GPU, its first launch shows placeholders while it compiles.

`cranposeRecordPipelines<Variant>` installs the variant and runs it for ten
seconds on every connected device. It then pulls each device's cache file
into `src/main/assets/cranpose_gpu/`:

```bash
./gradlew :app:cranposeRecordPipelinesRelease
```

The next build ships those files. A fresh install on a device with the same
GPU and driver starts from that device's compiled pipelines and launches like
a relaunch. Any other device takes the list of pipelines the app draws from
one of the files and compiles those ahead of its first screen. Record again
after changing what the first screen draws or the Cranpose version.

## The first frame of an activity

Cranpose composes the first frame as soon as the activity resumes, as Compose
does. The window and the GPU open during this composition. The composition gets
the size that the window will have. The insets are zero until the window reports
them. A window of another size and its insets lead to one more layout before the
first frame shows. A `gpu_context()` call in this composition waits for the
device.

The activity delays the surface and the input queue until the composition ends.
A subclass that overrides `surfaceCreated` or `onInputQueueCreated` still gets
these calls at once.

## Host windows and web views

`rememberAndroidHostWindowState` requests a window size in logical pixels.
Android surface events supply the actual size. Fullscreen hosts keep system
bounds; freeform and desktop modes can accept app size requests. Split-screen
bounds follow system policy.

`AppLauncher::with_android_overlay_window` selects an overlay surface on Android
8/API 26 or later. Declare the `overlay` service and request the overlay
permission before launch. Permission refusal selects the activity surface.

The `webview` Cargo feature adds `WebView`. Declare network access for remote
pages. Native browser views occupy axis-aligned bounds above Cranpose content
and own their input and accessibility. Dismiss a browser view before a Cranpose
popup needs the same screen region.

The [plugin source](https://github.com/samoylenkodmitry/Cranpose/tree/main/crates/cranpose/android/cranpose-gradle-plugin)
defines all settings. The
[native demo](https://github.com/samoylenkodmitry/Cranpose/tree/main/apps/native-demo)
shows Cranpose content inside an Android Compose app.

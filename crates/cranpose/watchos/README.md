# Experimental watchOS host

The watchOS host runs an existing Rust composable through `cranpose::watchos::Application`. Cranpose supplies the SwiftUI and SpriteKit presenter, Objective-C++ bridge and generated Rust runner. The app supplies its Rust UI, manifest and bundle identity.

watchOS gives an app no Metal of its own, so the GPU is reached through SpriteKit. Each frame the runtime hands the presenter the scene as sprites (`cranpose_render_pixels::sprites`): filled and stroked rounded rects, arcs and lines with a solid colour or a two-colour gradient travel as numbers to one shared `SKShader`, which works out the same coverage as the software renderer. Text, shadows, images and the shapes the shader does not cover are rasterized once on the CPU into textures that stay while the item stays; moving an item by whole pixels moves its sprite and keeps its texture. SpriteKit's frame loop drives the frames. A node changes only when its sprite does. After each tick `Application::next_tick` says when the next one is due; until then the host pauses SpriteKit, which resumes at that time, on input, or when the composition's waker runs. A still screen costs the watch no frames. `Application::pixels` rasterizes the same scene on the CPU for snapshots and tests.

## Build

The packager requires Python 3.11 or newer, Rust, Xcode and the watchOS SDK on macOS. Add the app entry point and bundle metadata to `Cargo.toml`:

```toml
[package.metadata.cranpose.watchos]
entry = "ui::OrbitApp"
bundle-id = "com.example.cranorbit.watch"
name = "Cranorbit"
```

The runner calls `entry` itself, so fonts given to an app launcher do not
reach the watch. `fonts` (or `--fonts`) names them as a public
`&[&'static [u8]]` of the app crate, for example `fonts = "ui::FONTS"`.
Without it text draws in the default font.

A watch app that an iPhone app carries names that app's bundle id as
`companion` (or `--companion`); the watch bundle id must start with it and a
dot. Without it the watch app stands alone. Put the built `CranposeWatch.app`
in the iPhone app's `Watch` folder. With the `cranpose/wearable` feature on
both apps, `cranpose_services::wearable` links them through WatchConnectivity.
An `info-plist` table adds Info.plist entries of the app's own, for example
`info-plist = { UIBackgroundModes = ["audio"] }` to go on recording with the
screen off once recording started on screen. `icon` (or `--icon`) names a
square PNG of 1024 pixels, relative to the
manifest, which the watch shows in a circle. The reasons the app gives in its
build script with
`cranpose_capabilities::declare`, such as the microphone's, go into the watch
app's `Info.plist`. Such an app calls `cranpose::app_capabilities!()` at the root
of its crate. The host starts the declared services from its `CAPABILITIES`.

Run `build.py` from the resolved `cranpose` crate directory. Cargo metadata identifies this directory for a published dependency. Metadata supplies `--entry`, `--bundle-id` and `--name`, so a simulator build can use:

```sh
python3 watchos/build.py \
  --manifest /path/to/app/Cargo.toml \
  --output /path/to/watch-build
```

The default target is the watchOS simulator, with a watchOS 10 deployment
target. Use `--target device` for arm64 watches; the device target defaults
to watchOS 27, the first version for which the App Store takes a watch app
built for arm64 alone (earlier versions also need arm64_32). A watchOS 26
target still installs on a watch and warns. Supply `--sign IDENTITY` to sign
the bundle. Give each target
its own output directory. `--prepare-only` creates the generated runner
before Apple compilation.

For framework development, `--framework-source /path/to/Cranpose` points the
generated workspace at a checkout. Published app manifests use the resolved
published dependency. The generated runner starts with app features disabled;
pass `--features` to select app features.

## Lifecycle

The host passes the SwiftUI scene phase to the composition as a lifecycle
state. An active scene is `LifecycleState::Resumed`. An inactive scene is
`Paused`: the app is out of the foreground and may still be on the screen.
With the wrist down the app stays in front, dimmed in Always On or with the
screen off, until the watch returns to the clock. That takes two minutes by
default and at most an hour, as the wearer sets under Return to Clock. While
paused, frames stop and touches go nowhere, so the screen keeps the last
picture. A scene in the background is `Stopped`: the wearer pressed the
Digital Crown, opened another app or the watch returned to the clock. Coming
back, the app passes through `Started` to `Resumed`. watchOS suspends an app
in the background unless the app runs a background session, such as a
workout.

## Crown

The crown reaches the app through SwiftUI's `digitalCrownRotation`, at medium
sensitivity and without a stride: with a stride, SwiftUI steps the value and
settles it on a step after the hand stops. After a quick turn SwiftUI also
keeps moving the value for a second or more, slowing it each frame, while the
event's velocity, which follows the hand, is already zero. The host passes
the changes while the hand turns the crown and drops that fling, so the app's
crown stops when the crown does. While the crown turns, SwiftUI's value also
trails the hand by a few frames; the host leads it by 0.25 units per unit of
the event's velocity, a lead that goes back to nothing as the turn stops. In a watchOS 27 simulator, turned by
`XCUIDevice.rotateDigitalCrown`, one full turn at one turn per second gives
about 9.4 units, and a turn in a third of a second gives 11.7 units in 0.37
seconds where SwiftUI's value goes on for 1.4 seconds more. With the lead, a
quarter turn in an eighth of a second reaches the app about 10 ms before the
turn's end instead of 55 to 75 ms after it.

WatchKit's crown sequencer, which a SwiftUI app reaches through its root
interface controller, takes the focus but delivers nothing, on a watch and in
the simulator.

## Sound and haptics

With the `cranpose/audio` feature, `cranpose_audio` plays through an
`AVAudioEngine` whose source node runs the mixer. The audio session is in the
ambient category: the sound mixes with other apps' audio and stays quiet while
the watch is silenced. The engine starts on the first sound and pauses after
the mixer goes idle, and a new one opens after the system stops it, for
instance when headphones connect.

`HapticFeedback` events map to WatchKit's taps. Vibrations and waveforms play
the click, the one tap that WatchKit plays without a tone: one click for a
vibration, and one where each buzz of a waveform starts. The click has a
single strength, so amplitudes have no effect on a watch.

## Heart rate

With the `cranpose/heart-rate` feature and `Use::heart_rate` in the build
script, `cranpose_services::heart_rate` reads the wearer's pulse through
HealthKit. A watch measures the pulse every few seconds only during a workout,
so reading starts a workout session, and stopping ends it and discards its
workout: nothing is saved to Health. The declaration writes its sentence under
`NSHealthShareUsageDescription` and `NSHealthUpdateUsageDescription`, because
a session needs permission to save workouts, and adds the `workout-processing`
background mode. The App ID needs the HealthKit capability, so that the
signing profile carries the HealthKit entitlements.

## Validation

`python3 smoke.py BUNDLE EVIDENCE_DIRECTORY` installs and launches a built
simulator app, captures evidence and removes the simulator created for the
check. When CoreSimulator dies under the check (simctl reports Mach error -308,
a device that is not booted or a bad session), the check runs once more in a
new device set and `launch.txt` records the repeat. Every other failure ends
the check. `just test-watchos` runs the portable renderer, runtime and
packager checks. `just watchos` runs the Apple build and simulator check.

Simulator checks cover startup and presentation, and the simulator draws the
SpriteKit sprites on the Mac's GPU. Measure performance and battery use, and
test native gestures, on a physical watch.

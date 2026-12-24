# Accessibility robot validation

The shared `accessibility_robot` screen runs in the production demo on every
platform. The robots inspect the operating system or browser accessibility tree,
perform native actions, and verify the resulting application state. They exit
nonzero on failures and retain a `report.json` plus diagnostic artifacts in a new
output directory. Do not reuse an output directory.

Evidence reviewed on 2026-10-02 against `59ac28c6b`. AccessKit comes from
crates.io, with no accessibility workspace patches or forks. The lockfile now
contains `accesskit_atspi_common 0.21.0`; the earlier 0.20.0 disabled-state
limitation is superseded by the strict Linux disabled-state checks recorded in
[identity validation](accessibility_identity_validation.md).

Later [physical-iPhone VoiceOver runs](accessibility_voiceover_validation.md)
and [text-editing flows](accessibility_screen_identity_validation.md) extend
the September 21 simulator evidence. These are dated, named interactions;
they do not establish every reader/browser combination.

Applications can provide a localized state description alongside a button's name:

```rust
Modifier::empty().semantics(move |config| {
    config.enabled = enabled;
    config.state_description = (!enabled).then(|| "Disabled".to_owned());
})
```

Use the application's translated text in place of `"Disabled"`. Desktop readers
receive this as the accessible description; their settings determine when it is
spoken. The robot verifies the description reaches Linux AT-SPI. This text
is an additional accessible description, not a substitute for native state.

## Coverage

Debug builds show a floating **Inspector** control. Click it to open the panel;
drag the control or the panel's title bar to move it out of the way. Positions
stay within the window when it resizes. No opening shortcut is registered.
**Normal**, **Overlay**, and **A11y only** switch
between app rendering, numbered accessible bounds, and the accessible representation.
**Pick element** temporarily hides the panel so any element can be selected without
activation. The reading-order list and property panel show the shared platform
projection, including names, roles, values, focus, state, bounds, and actions.
Password values remain protected and hidden elements remain excluded.

The panel and overlays use a separate render graph and input route; they never
become application layout or semantic nodes. Platform readers still activate the
application while inspection is open. Blue outlines mark accessible bounds, green
marks app focus, purple marks selection, and amber marks unnamed actionable elements.
Arrows select elements, 1/2/3 switch views, P picks, Page Up/Down scroll properties,
and Escape closes the panel. Click the app to return keyboard input to it.
Closed inspectors collect no tree snapshots. Release builds default to disabled;
Robot drivers default to disabled to preserve application pictures and input.
`AppLauncher::with_developer_inspector(bool)` overrides these defaults in either
builder order.

The [runtime matrix](../.github/workflows/runtime-matrix.yml) runs
`just test-windows-accessibility` on a hosted Windows desktop every night, checks
native UI Automation actions, and exercises the floating inspector through the robot.
The `runtime-windows` artifact retains native reports and inspector pictures.

Run the inspector end-to-end robot with:

```sh
CRANPOSE_INSPECTOR_ARTIFACTS=/tmp/inspector-pictures ./run_robot_test.sh --example robot_developer_inspector --sequential
```

On Linux without an X11 or Wayland session, prefix the command with
`scripts/ci/with_private_display.sh 1280x1024x24` (put the environment assignment before that prefix). The runner acquires its
own host lock; do not wrap it in another host lock.

The robot checks distinct rendered modes, exact picture restoration, tree isolation,
privacy, picking without activation, keyboard navigation, and live app-state updates.
The optional artifact directory receives screenshots of each mode and selection.
This is the application's common accessibility projection; native platform tools
and the robots below validate the final OS/browser representation.

| Behavior | macOS AX | Linux AT-SPI | Windows UIA | Android | iOS XCTest | Browser AX/DOM |
| --- | --- | --- | --- | --- | --- | --- |
| Repeated words and independent nested controls | Yes | Yes | Yes | Yes | Yes | Yes |
| Hidden content and password privacy | Yes | Yes | Yes | Yes | Yes | Yes |
| Disabled state and rejected activation | Yes | Description and action; state-bit limitation | Yes | Yes | State | Yes |
| Native activation changes application state | Yes | Yes | Yes | Yes | Yes | Yes |
| Activation identifies overlapping controls independently | Yes | Yes | Yes | Yes | — | Yes |
| Passive progress and adjustable ranges | Yes | Yes | Yes | Yes | Values | Yes |
| Editable text reaches application state | Yes | Yes | Yes | Yes | Native keyboard | Native input/keyboard |
| Selection survives editing | — | — | — | Yes | — | Yes |
| Accessibility reconnect and navigation | — | — | — | Yes | — | Navigation |
| Nested modal isolation and restoration | Yes | Yes | Yes | Yes | Yes | Yes |
| Radio state and collection position | — | — | — | Yes | Yes | Yes |

Coverage describes implemented assertions, not a claim that every platform has
been run on every change. Record the actual platform, artifact hash, test counts,
and reports for a validation run. Windows cross-compilation does not prove UIA
behavior; an interactive Windows runner must execute its robot. iOS simulator
tests do not substitute for VoiceOver and hardware checks on an iPhone.

## Desktop

Build the same desktop app with `just build-accessibility-desktop`, then run:

```sh
just robot-accessibility-macos target/ci/desktop-app /tmp/a11y-macos
just robot-accessibility-linux target/ci/desktop-app /tmp/a11y-linux
just robot-accessibility-windows target/ci/desktop-app.exe a11y-windows
```

Each command runs seven assertion groups and saves the native tree, application
log, and executable SHA-256. macOS requires Accessibility permission for the
terminal or runner; the recipe installs its pinned PyObjC dependency in a local
virtual environment. Linux requires Python GObject introspection, the AT-SPI 2
typelib, `busctl`, `dbus-run-session`, and `Xvfb`. It enables accessibility on
a private session bus, starts an AT-SPI bus and registry of its own there
([`linux_a11y_bus.sh`](../scripts/a11y/linux_a11y_bus.sh): at-spi's own launcher
needs a systemd user manager when the system uses dbus-broker), and takes the
host lock. Windows requires Python,
PowerShell, and an interactive desktop. The runner scopes UIA to the process it
launched and uses Invoke, Value, and RangeValue patterns.

`just clippy-windows` checks the Windows build from a non-Windows host using
`cargo-xwin`; install that tool before running the recipe. Native builds use the
normal Windows Rust toolchain.

The AccessKit family is upgraded together using published packages. Every
desktop platform checks disabled state strictly: a disabled control must report
disabled natively, stay discoverable and reject activation. Native editable-text
checks remain required.

## Web

### Browser and screen reader targets

Support is assessed for an operating system, browser and screen reader together.
The browser's accessibility tree and native input tests are prerequisites; a
passing browser robot does not establish spoken output or reader navigation.

| Platform | Required reader and browser checks |
| --- | --- |
| Windows | NVDA with Chrome and Firefox; JAWS with Chrome and Edge |
| macOS | VoiceOver with Safari |
| iPhone/iPad | VoiceOver with Safari on physical hardware |
| Android | TalkBack with Chrome on physical hardware |

Also check NVDA with Edge, Narrator with Edge, and Orca with Firefox when the
relevant platform or reader integration changes. Keep standard HTML semantics
working across these combinations; do not select behavior by detecting a reader.

These priorities reflect [WebAIM's 2024 survey](https://webaim.org/projects/screenreadersurvey10/):
Chrome, Edge and Firefox led desktop browser use, JAWS and NVDA led desktop
reader use, and Safari and Chrome led mobile browser use. The sample was
self-selected and is not a population estimate. As checked on 2026-09-21,
[survey 11](https://webaim.org/projects/screenreadersurvey11/) is closed but its
results are not yet published.

For each required combination, run the packaged release with the reader enabled:

1. Navigate headings, links, landmarks and controls using the reader's browsing
   commands. Confirm names, roles, state and reading order, including items
   reached by scrolling a lazy list.
2. Enter and leave text editing with the reader's normal focus/forms commands.
   Type, select and replace Unicode text; edit multiline and password fields;
   confirm selection, focus and native password protection survive rendering.
3. Operate radio groups, menus, tabs and sliders without a pointer. Open nested
   dialogs, confirm background content is excluded, then close each dialog and
   confirm focus returns to its opener.
4. Trigger validation, loading and application announcements. Confirm the reader
   reports each meaningful update without losing its reading position or
   repeatedly announcing the whole screen.
5. On phones, use touch exploration, sequential swipes, activation and text
   navigation through the reader's rotor or reading controls with the software
   keyboard present.

Record OS, browser and reader versions, release artifact hash, steps and outcomes.
Retain speech-viewer output or recordings when available. Track blocked and
untested combinations separately from passes, and include blind users in
usability validation before making a general support claim.

The 2026-09-21 IME checks cover Chromium browser-native composition, Safari and
Firefox WebDriver editing, and physical Android keyboard input plus platform
password protection. They do not establish NVDA, JAWS, VoiceOver or TalkBack
interaction. Windows reader/browser testing and physical iPhone browser testing
remain gaps in that verification. See the [web input runners](../scripts/a11y/README.md).

### Automated browser checks

```sh
bash scripts/a11y/build_platform.sh web /tmp/a11y-web-build
just robot-accessibility-web /tmp/a11y-web-build/site /tmp/a11y-web
```

The build runs the shipped wasm feature lint, release build, and packaging.
The robot serves only the packaged site on a private localhost port and runs
headless Chrome. Set `CHROME` to select an executable. It first checks that a
fresh page builds no mirror, offers the "Enable accessibility" button, takes
typing and IME composition through the hidden editor, and hands a focused
field to the mirror when the button is pressed; every later check presses the
button after it loads a page. Its checks cover native names and roles, overlapping controls, disabled activation, adjustable values, retained DOM
identity and focus, forward/backward Tab, single keyboard activation, list
ownership, dictated Unicode input, selection, keyboard editing, radio-group
navigation, modal focus containment, and nested dialog dismissal. Artifacts
include the browser log, native tree, screenshot, and report.

## Android

```sh
just android-robot-build
just robot-android-accessibility emulator-5554 /tmp/a11y-android
```

For an x86_64 emulator, build with
`ORG_GRADLE_PROJECT_cranposeReleaseAbis=x86_64 just android-robot-build`.
The APK must contain the emulator's native ABI; see
[build troubleshooting](development_troubleshooting.md#builds-and-ci).

The twelve instrumentation tests include Google's Accessibility Test Framework,
tree parsing, live navigation, reconnect, and actions on the shared screen.
They target the release robot APK and Android's real `UiAutomation` node tree.
The runner locks and wakes the selected device, records both APK hashes, and
retains instrumentation output. Use an explicitly selected, dedicated emulator
for reconnect: another accessibility service keeps the application connected.

On a shared physical device whose accessibility service must remain active,
run `just robot-android-accessibility-connected SERIAL OUTPUT`. This runs eleven
tests and explicitly records reconnect as not requested. Both modes reject
skipped tests, runner failures, missing results, and unexpected test counts.

## iOS

```sh
just ios-sim
just robot-accessibility-ios target/aarch64-apple-ios-sim/debug/CranposeDemo.app /tmp/a11y-ios
```

The runner creates an iPhone 17 Pro simulator on the newest iOS runtime, in a
device set of its own under `/Users/Shared`, and deletes it at the end. Seven
XCTest tests inspect names, traits and numeric values, activate native elements,
tap and type through the native keyboard, move the app to the background and
back, and check its recovery after a loss of the GPU device. All seven must
execute and pass with zero skips or expected failures. A
run whose every failure is a launch left unserviced by the simulator repeats
once, with a warning on the job and the failures in `earlier_failures`. Any other
failure fails the robot. Each run's result bundle (`results-N.xcresult`) includes
native hierarchy and screenshot attachments; `xcodebuild-N.log` and the
executable hash accompany the report. `just clippy-ios` checks the shipped
simulator feature set;
`just ios-device` checks the physical-device binary build.

## Regression and harness checks

The [2026-09-21 identity validation](accessibility_identity_validation.md) records
the shared identity regressions, native runs, artifact fingerprints, and limits.

Run `just test-android-accessibility-contract` to verify that the Android,
desktop, and iOS result guards accept valid runs and reject their intended
failures. Shared Rust regressions run under `just test`, including pointer focus
publication and clearing, semantic names and boundaries, disabled actions,
password privacy, and progress roles.

`just test-reader-actions` runs the shared shell and platform projection tests.
The shell regressions cover identity-based activation, keyboard-only operation,
canvas movement, disabled and removed nodes, modal isolation, and inspector input.
Projection regressions cover colliding canvas keys, reordered and removed nodes,
retired IDs, duplicate identities, ID exhaustion, named native dialogs, long
multiline fields, and text selections that attempt to address another field or
leave their named run.
`bash scripts/a11y/check_reader_actions.sh OUTPUT` also builds the production
desktop demo and runs the Linux native robot, retaining a log and native report.
`bash scripts/a11y/check_platform.sh PLATFORM OUTPUT` records the shipped platform
checks; supported targets are `web`, `web-build`, `android`, `android-build`, `ios`,
`ios-build`, `macos`, `windows`, and `quality`. Set `ANDROID_HOME` for Android.
`web-build` packages a site for a browser robot on another host; `windows` checks
the Windows build and requires `cargo-xwin`. Both runners require a new
output directory and use the same `just` recipes as CI.

The robots validate native contracts, not spoken output, speech timing, every
screen reader's navigation model, or all application screens. Complete a release
review with the required web reader/browser combinations above, and with
VoiceOver, TalkBack, Orca, and NVDA or Narrator for native apps on the relevant
hardware. Keep runtime results separate from build checks and manual review.

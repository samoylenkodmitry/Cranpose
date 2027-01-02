# Performance benchmark methodology

The desktop and Android benchmarks use external frame counters. Each ESP32
firmware records frames on the board.

## External measurement

### macOS desktop and Chrome browser

The M3 Pro runs Gauntlet at tier 16 and Still Wall at tier 20 in native apps and Chrome. Native apps also run Patchwork at tier 17.

[`desktop.py`](../benchmarks/compose-vs-cranpose/desktop.py) runs each app alone
in a 1280 x 820 window on an idle Mac.

- **Frames and intervals:** [`FrameCount.app`](../benchmarks/compose-vs-cranpose/framecount/FrameCount.swift)
  captures the window from a separate process through `ScreenCaptureKit`. It
  hashes the captured pixels at 1/8 scale and counts only frames whose pixels
  changed from the previous frame. This filters out duplicate `WindowServer`
  composites caused by anything else on the display. Cross-checking against a
  Metal layer drawable hook matched the count within 1 fps.
- **Display validation:** Before the first leg and after the last leg,
  `FrameCount.app` checks `CVDisplayLink` ticks and measures an unchanged blank
  window. A run fails and publishes nothing when the display is asleep, locked,
  not 60 Hz, not 2x scale, or disturbed by ambient motion.
- **CPU:** `ps` and `libproc` (`proc_pid_rusage`) sum the CPU time of the app,
  every child process, launchd WebKit services for WKWebView apps, and
  `WindowServer`. Other processes are tracked separately; a disturbed leg is
  retried and kept out of medians.
- **Memory and clocks:** macOS `footprint` reports total physical footprint and
  GPU memory (`IOAccelerator` and `IOSurface`). `macmon` reads performance-core
  and GPU clocks from hardware counters.

### Android native and Chrome browser

Chrome on the Mate 20 X runs Gauntlet at tiers 8 and 10.

[`measure.py`](../benchmarks/compose-vs-cranpose/measure.py),
[`frameworks.py`](../benchmarks/compose-vs-cranpose/frameworks.py), and
[`perf_window.sh`](../benchmarks/compose-vs-cranpose/perf_window.sh) measure
each app on a physical Android device without adb round trips inside the timed
window.

- **Frames and intervals:** `perf_window.sh` polls
  `dumpsys SurfaceFlinger --latency <layer>` on the device. Frame counts,
  `first_frame_s`, and intervals come from SurfaceFlinger presentation
  timestamps. Which present is the first frame comes from
  [starts of their own](#content).
- **Clock:** The start command is stamped with `/proc/uptime`, which counts the
  time since the boot. SurfaceFlinger's clock stops while the phone sleeps. The
  header of `dumpsys gfxinfo` holds both clocks, read by one process at one
  moment. The window reads it before the start command and after the run. Each
  leg publishes the offset (`clock_offset_s`) and the distance between the two
  reads (`clock_offset_spread_s`, at most 1 ms on the measured devices). The
  protocol's `present_clock` is 2 for these runs. Runs before 2026-12-23 took
  the offset from the least gap between a latency poll's stamp and its newest
  present. `dumpsys` lists presents later than that stamp, so every frame of
  such a run counts too early: by 30 to 130 ms on the Mi TV Stick, 30 to 45 ms
  on the Galaxy Tab S7+ and 10 to 25 ms on the Mate 20 X. The error differed
  from launch to launch. The published files of those runs do not hold the
  polls, so nobody can correct them.
- **Pending writes:** Before each start the device writes to its flash what it
  still holds in memory (`sync`), for every app and page alike. An app's start
  creates files. Android's file system holds that up while it writes a large
  checkpoint for another process. On the Mi TV Stick 3 of 12 first starts
  waited for 0.5 to 1 s, none of 8 after a `sync`. The protocol's
  `written_back` is true for these runs, from 2026-12-26 on.
- **Cold starts:** `am start -W` names the launch state. A leg whose app ran
  before the start fails with that state as its reason.
- **Order:** Main and the release run one after the other and change places
  every day.
- **CPU, memory, clocks, and thermals:** `/proc/<pid>/stat` and
  `/proc/<pid>/task/*/stat` provide CPU ticks. `dumpsys meminfo` provides PSS
  and GPU memory (`GL mtrack` and `EGL mtrack`), while `/proc/<pid>/statm`
  samples RSS during the run. Sysfs `devfreq` and `cpufreq` nodes report clocks
  and thermal caps. `dumpsys thermalservice` reports live HAL temperatures.

## What lives inside each app

Framework source links on the Performance tab open the app source file directly.
Two patterns appear in every app and are not measurement logic:

1. **Deterministic workload stepper (`frame += 1`):** Each app advances an
   integer frame index through its own framework's frame callback
   (`next_frame()`, `withFrameNanos`, `request_repaint`, `window::frames`,
   `request_animation_frame`, `CADisplayLink`, `createTicker`,
   `requestAnimationFrame`, or equivalent). Every animation, scroll offset, and
   text value derives from that integer index rather than wall time. Every
   framework therefore performs the same work per frame.
2. **One-shot lifecycle markers:**
   - `PERF first_frame` logs once, while the app builds its first frame. On
     native desktop, `first_frame_s` comes from `FrameCount.app`
     (`showsContent`) or from the X server on Linux (`presentwatch`: the app's
     first present that shows more than one color, or its first such change
     when its windows had no present).
   - <a id="content"></a>On Android, `first_frame_s` is an app's first present
     with content, by the same rule of colors. SurfaceFlinger dates every
     present and says nothing of its picture. Cranpose first presents a cleared
     image, React Native an empty view. So after the measured starts each app
     starts at least twice more, while
     [`ScreenWatch`](../benchmarks/compose-vs-cranpose/screenwatch/ScreenWatch.java)
     copies the screen at a twentieth of its size. These starts tell how many
     presents come before the content and how long that takes. Their own times
     count nowhere, because the copy costs the phone work.
     [`first_content.py`](../benchmarks/compose-vs-cranpose/first_content.py)
     takes the measured start's present at that place as its first frame and
     writes the time before it as `blank_s`. A present under Android's starting
     window is no first frame either: the present on the screen when the window
     goes counts. A third start decides when two disagree. The result stays with
     the hash of the app's package, so a build is watched once. The protocol's
     `first_frame_reader` is 5 for runs with this rule. Runs up to 2026-12-25
     counted the first present of any kind. So does a run on a phone whose
     screen no shell command can copy. Such a run has no `first_frame_reader`.
   - A page of the harness has its first frame at its first picture of the app,
     by one rule in the script that the harness adds to every page
     (`PERF_SCRIPT` in
     [`browser.py`](../benchmarks/compose-vs-cranpose/browser.py)). On a page
     with a GPU canvas it is the first task, from the app's line on, that leaves
     a draw on a canvas that covers its box: a WebGL draw or copy to the
     canvas's own framebuffer, a WebGPU submit whose passes drew into the
     canvas's texture, or a worker's bitmap. A clear after the draw, or a copy
     of a cleared image, takes it away. On a page of elements and 2D canvases it is
     the browser's first paint after the line that has content. Loading texts,
     clears and draws to other targets do not count. The script does not see a
     canvas moved to a worker with `transferControlToOffscreen`: such a page
     would have no first frame. No subject has one. `first_frame_s` is the
     first present from there on. Chrome says when it presented a frame of
     50 ms or more. The phone takes that time, as it counts every present. The
     protocol's `first_frame_reader` is 4 for runs with this rule. With 3 a
     frame counted although a clear covered its draws. Cranpose clears such a
     frame while a pipeline is missing, so its own first frames are too early
     in those runs. No other app does this. Runs before 3 counted from the
     app's line, on the phone up to 1.2 s before the app
     showed. Phone runs before 2026-12-21 counted from Chrome's first present
     of any kind.
   - The harness serves every page's files itself. It sends scripts, WebAssembly,
     fonts and texts compressed with gzip to a browser that takes it, as a web
     host does. The rule is the same for every framework. The server compresses
     the files before the first start and never during a run. The content type
     stays, so a browser compiles WebAssembly while it arrives. Runs with
     `page_files` in their protocol follow this rule. Earlier runs sent the
     files without compression, which delays the first start of a large page the
     most. Do not compare a page's first start across that change. `app_bytes`
     counts the files on the disk, as before.
   - On Linux the harness reads each app's files into the page cache before every
     first start, where an install leaves them. Linux runs before 2027-01-03 left
     the files where the work before the run had put them. An app whose program
     lay on the disk read it within its first start, which cost Cranpose about
     30 ms. A repeat of a disturbed first start found the program in memory. Do
     not compare first starts on Linux across that change.
   - On the phone a page's leg is measured once more when the page was hidden or
     when Chrome stopped its frames for good. A frame request then waited for
     more than 2 s at the leg's end, on a shown page whose timers ran. The first
     leg stays in the data, out of the medians. The card shows 2 attempts. A
     page that stalls again counts as it drew. A frame that comes late is a
     result of the page and changes nothing.
   - `PERF frozen frame=N` fires only when `PERF_FREEZE > 0` during `--parity`
     screenshot comparisons. Nightly performance runs set `freeze = 0`.

### ESP32 boards

The ES3C35P and E32R35T draw the animated demo in Cranpose and LVGL. The ES3C35P
also draws the dashboard in Slint and both other frameworks. LVGL and Slint draw
the dashboard on the E32R35T. The firmware counts completed draws in each of
the first five seconds on the ESP timer clock. It writes the counts to the
serial port after the fifth second. The report keeps the first boot after
flashing and the next reset as separate starts. The browser page shows captures of both layouts and runs their firmware on a
320 by 480 virtual panel. [ESP32 benchmark layouts](https://samoylenkodmitry.github.io/cranpose-esp32/benchmarks/)

### Mi TV Stick

The Mi TV Stick and Mate 20 X install the same signed framework APKs. Native
apps carry both ARM ABIs. The stick loads the 32-bit libraries. The phone
measures Gauntlet at tier 12. The stick measures the same layout at tier 3.
The two devices capture independently for ten seconds per start. Each report
records the SHA-256 of each APK. An installation failure appears beside the
affected framework. The Mac reaches the stick at the repository variable
`MI_TV_ENDPOINT` (host and port). The job uses the ADB server on `samarch-1`
through a temporary SSH tunnel.

## App size

Each scenario records bytes by framework in `app_bytes`. The Performance tab
shows MiB (1,048,576 bytes). Android counts the supplied benchmark APK or
sums the installed base and split APKs for an existing installation.
The desktop runner counts the app bundle, publish directory or executable plus
the shared benchmark fonts and chat assets. Its web and Tauri entries include
the served page. Browser runs count the files in each app's distribution.
The ESP32 figure counts the flashable application image. The bootloader and
partition table have separate images.

## Protocol and reading the numbers

- **Full launch span:** Every leg runs for the same fixed span from its launch
  command (10 s by default). Startup time and first-frame delay count toward
  headline `fps`.
- **First start vs second start:** First start clears app caches (and re-signs
  a fresh bundle copy on macOS or runs `pm clear` on Android). Second start runs
  immediately after with warm caches.
- **60 Hz display cap:** Displays run at 60 Hz. When multiple frameworks hold
  60 fps in steady state, headline `fps` reflects startup speed while
  `CPU ms per frame` distinguishes steady-state cost.
- **Scenarios:**
  - `gauntlet`: scrolling card grid, ticker strip, deep nested clusters,
    translucent rotating layers, and per-frame width changes.
  - `wall`: thousands of static tiles with only a clock text and a cursor
    outline changing each frame.
  - `patchwork`: nine independent patches with targeted mutations beside a
    streaming chat pane.

## Source references

- Full benchmark specification: [`benchmarks/compose-vs-cranpose/README.md`](../benchmarks/compose-vs-cranpose/README.md)
- macOS harness: [`benchmarks/compose-vs-cranpose/desktop.py`](../benchmarks/compose-vs-cranpose/desktop.py)
- macOS external frame counter: [`benchmarks/compose-vs-cranpose/framecount/FrameCount.swift`](../benchmarks/compose-vs-cranpose/framecount/FrameCount.swift)
- Android harness: [`benchmarks/compose-vs-cranpose/measure.py`](../benchmarks/compose-vs-cranpose/measure.py)
- On-device Android sampler: [`benchmarks/compose-vs-cranpose/perf_window.sh`](../benchmarks/compose-vs-cranpose/perf_window.sh)
- Nightly workflow: [`.github/workflows/perf-nightly.yml`](../.github/workflows/perf-nightly.yml)

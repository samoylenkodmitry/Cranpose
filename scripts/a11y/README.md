# Web text input checks

The [browser and screen reader targets](../../docs/accessibility_validation.md#browser-and-screen-reader-targets)
define the reader interaction checks required in addition to these browser robots.

Build and package the release demo with `just web` and `apps/desktop-demo/package-web.sh <site>`.

A page builds no accessibility mirror until a screen reader presses its "Enable accessibility" button, so every runner presses it after it loads a page (`ENABLE_MIRROR` in `cdp.mjs` and `web_ime_robot.py`). `tests/editor-without-mirror.mjs` checks the page before the press: typing and IME composition through the hidden editor, then the hand-over to the mirror with a field focused.

- `just robot-accessibility-web <site> <output>` runs Chromium focus, accessibility and native composition checks. The selection regression defers the selection notification across rendering to verify that an unchanged application caret does not overwrite a newer browser selection.
- `just web-webgpu-smoke <site> <output>` opens the default page, every tab and every shader section with `?backend=webgpu` and fails on a GPU validation error, a panic or a page that drew one flat color. It refuses to run without a WebGPU adapter: Metal on macOS, the GPU through Vulkan or SwiftShader on Linux. `report.json` keeps each page's console and `page-NN.png` its screenshot.
- `just web-services-check <output>` builds a page that notifies, vibrates, shares, plays a sound and reads the motion sensor without a setup call. It fails when a service does not reach the browser or comes back after the page cleared it.
- `just web-boot-check <site> <output>` opens the page with WebAssembly removed, as Safari's Lockdown Mode leaves it, and then with scripts off. It fails unless the page names the cause under one heading. Then it opens the demo's GPU module from a document that asks early for the module and for the WebGL programs of its first screen. Browsers with a WebGPU adapter, without one and without WebGPU open it. The check fails where a browser asks for a file or an adapter that it should not ask for, or where the app does not start after a failed request.
- `just test-web-ime <firefox|safari> <site> <output>` starts geckodriver or safaridriver and a local server on free ports, then runs the shared keyboard checks. On a Linux host without a display, run the recipe under `scripts/ci/with_private_display.sh 1280x1024x24`. Safari needs **Allow remote automation** (`safaridriver --enable`).
- `just test-web-ime-webdriver <endpoint> safari <url> <output>` connects to a running `safaridriver --port <port>`.
- Add `--ios-device <UDID>` to the WebDriver recipe for a USB-connected, trusted and unlocked iPhone. Enable both **Web Inspector** and **Remote Automation** under Settings → Apps → Safari → Advanced. The URL must be reachable from the phone. iOS WebDriver suppresses the software keyboard, so this verifies native editing through WebDriver, not the phone's software IME.

For physical Android, forward a port to `localabstract:chrome_devtools_remote`, open the test URL in Chrome, and run:

```sh
just test-web-ime-android <serial> <cdp-endpoint> <url> <output> <keyboard-layout.json>
```

The test temporarily selects the installed Gboard input method and restores the original input method in cleanup. `A11Y_ANDROID_IME` selects another installed input method. Run the recipe with `inspect` in place of the layout file to save a screenshot for calibration. Supply physical screen coordinates for the English keyboard:

```json
{"c":[431,1999],"a":[113,1840],"t":[488,1693],"Space":[591,2148],"swipe":[488,1693,916,1693,600]}
```

These coordinates are an example for one device, not defaults. The swipe is `[startX,startY,endX,endY,durationMs]` and must glide from **t** to **o**. The test verifies touch typing and glide against application state, then separately runs browser-native composition through CDP. It records the event source and does not treat direct keyboard commits as proof of OS composition.

Each runner writes a JSON report and screenshot. Preserve failed reports alongside successful runs when verifying a regression.

The password check compares Cranpose with a plain native password input. Chromium's internal Android accessibility tree contains unmasked password values; its Android accessibility adapter applies masking according to the platform policy. The Android runner additionally checks the actual platform tree for the protected flag and masked text with password speech disabled. See [Chromium's Android password adapter](https://github.com/chromium/chromium/blob/main/content/browser/accessibility/browser_accessibility_android.cc).

#!/usr/bin/env node
// Opens the packaged web demo across non-GPU, fallback, and boot-failure paths:
// 1. Safari's Lockdown Mode removes WebAssembly from the page.
// 2. Scripts disabled shows the noscript notice with no spinner text.
// 3. A browser with no GPU (`--disable-gpu --disable-software-rasterizer --disable-webgl`)
//    starts automatically on the CPU 2D-canvas renderer, draws visible pixels, and shows a
//    compact dismissible notice with folded probe details.
// 4. A browser where `navigator.gpu.requestAdapter() === null` and no WebGL2 context exists
//    falls back to CPU, draws visible pixels, and handles pointer clicks (Counter Increment).
// 5. A rejected WebGPU probe and throwing WebGL2 probe still start on CPU and preserve the
//    browser's exact probe errors inside the folded notice details.
// 6. Explicit `?backend=cpu` starts on the CPU renderer and shows the CPU notice.
// 7. When neither GPU nor a 2D canvas context is available, the framework shows the plain
//    startup error overlay cleanly.
// 8. Forced `?backend=gl` and `?backend=webgpu` overrides that fail while the other GPU
//    backend works still show the Part A error overlay naming the working backend.
// 9. Frame-hash parity: `?tab=accessibility_robot` at 800x600@1.0 on the browser CPU 2D
//    canvas matches the native `PixelsRenderer` RGBA SHA-256 byte-for-byte.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { ENABLE_MIRROR } from "../cdp.mjs";
import { GPU_FLAGS, launchChrome } from "../chrome.mjs";
import {
    FIRST_FRAME_COMMIT_PROBE,
    validateFirstFrameCommitStats,
    waitForFirstFrameCommitStats,
} from "../first-frame-commit.mjs";

const url = process.argv[2];
const output = process.argv[3];
assert.ok(url && output, "pass the URL of the packaged web demo and an output directory");

const REPO_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "../../..");
const EXPECTED_CPU_SHA256 = readFileSync(
    resolve(REPO_ROOT, "apps/desktop-demo/tests/accessibility_robot_pixels_sha256.txt"),
    "utf8",
).trim();
const NO_GPU_FLAGS = ["--disable-gpu", "--disable-software-rasterizer", "--disable-webgl"];
// Gives all frames one timestamp, as Chrome does with two frames now and then.
const FRAMES_OF_ONE_TIME = `{
    const ask = window.requestAnimationFrame.bind(window);
    window.requestAnimationFrame = run => ask(() => run(0));
}
`;
const SHOWN_LINES = `document.body.innerText.split("\\n").map(line => line.trim()).filter(Boolean)`;
const pause = ms => new Promise(resolve => setTimeout(resolve, ms));

async function readOverlay(cdp) {
    await cdp.until("window.__cranposeAppState?.phase === 'error'", 30_000);
    return cdp.evaluate(`(() => {
        const overlay = document.querySelector("[data-cranpose-startup-error]");
        const details = overlay ? overlay.querySelector("details") : null;
        const closedText = document.body.innerText;
        const detailsWasClosed = details ? !details.open : false;
        if (details) details.open = true;
        const expandedDetails = details ? details.innerText : "";
        return {
            hasOverlay: !!overlay,
            alertCount: [...document.querySelectorAll('[role="alert"]')].filter(el => {
                const style = getComputedStyle(el);
                const rect = el.getBoundingClientRect();
                return style.display !== "none" && style.visibility !== "hidden"
                    && rect.width > 0 && rect.height > 0;
            }).length,
            heading: overlay?.querySelector("h1")?.textContent?.trim() ?? "",
            closedText,
            detailsWasClosed,
            expandedDetails,
            hasReload: !!overlay?.querySelector("button"),
        };
    })()`);
}

function assertCommonOverlay(view, label) {
    assert.equal(view.hasOverlay, true, `${label}: framework renders the startup error overlay`);
    assert.equal(view.alertCount, 1, `${label}: page shows exactly one visible alert`);
    assert.equal(view.heading, "Cranpose couldn\u2019t start", `${label}: heading matches`);
    assert.doesNotMatch(view.closedText, /CreateSurfaceError|canvas already in use/, `${label}: hides raw wgpu surface error`);
    assert.doesNotMatch(view.closedText, /graphics acceleration turned off/i, `${label}: does not claim a cause the probe did not observe`);
    assert.equal(view.detailsWasClosed, true, `${label}: technical details start folded`);
    assert.equal(view.hasReload, true, `${label}: offers a reload button`);
}

function assertBrowserHelpCopy(text, label) {
    assert.match(text, /Use graphics acceleration when available/, `${label}: names Chrome/Edge setting`);
    assert.match(text, /chrome:\/\/gpu/, `${label}: mentions chrome://gpu`);
    assert.match(text, /Use recommended performance settings/, `${label}: names Firefox prerequisite checkbox`);
    assert.match(text, /Use hardware acceleration when available/, `${label}: names Firefox acceleration checkbox`);
    assert.match(text, /restart Firefox/i, `${label}: notes Firefox restart`);
    assert.match(text, /Settings for this Website/, `${label}: names Safari per-site settings`);
    assert.match(text, /Enable Lockdown Mode/, `${label}: names Safari Lockdown Mode toggle`);
    assert.doesNotMatch(text, /enable WebGL in Safari/i, `${label}: omits nonexistent Safari WebGL setting`);
}

async function waitForCpuRunning(cdp) {
    await cdp.until("window.__cranposeAppState?.phase === 'running'", 30_000);
    await cdp.until(`(() => {
        const canvas = document.getElementById("cranpose-canvas");
        if (!canvas || canvas.getAttribute("data-cranpose-backend") !== "cpu") return false;
        if (canvas.width <= 0 || canvas.height <= 0) return false;
        const ctx = canvas.getContext("2d");
        if (!ctx) return false;
        const data = ctx.getImageData(0, 0, canvas.width, canvas.height).data;
        const colors = new Set();
        for (let i = 0; i < data.length; i += 16) {
            colors.add((data[i] << 24) | (data[i + 1] << 16) | (data[i + 2] << 8) | data[i + 3]);
            if (colors.size >= 8) return true;
        }
        return false;
    })()`, 15_000);
}

async function readCpuNotice(cdp) {
    return cdp.evaluate(`(() => {
        const notice = document.querySelector("[data-cranpose-cpu-notice]");
        const details = notice ? notice.querySelector("details") : null;
        const detailsWasClosed = details ? !details.open : null;
        const label = notice?.querySelector(".label")?.textContent?.trim() ?? "";
        const role = notice?.getAttribute("role") ?? "";
        if (details) details.open = true;
        const expandedDetails = details ? details.innerText : "";
        if (details && detailsWasClosed) details.open = false;
        const hasDismiss = !!notice?.querySelector(".dismiss");
        return {
            hasNotice: !!notice,
            hasStartupError: !!document.querySelector("[data-cranpose-startup-error]"),
            backend: document.getElementById("cranpose-canvas")?.getAttribute("data-cranpose-backend") ?? "",
            role,
            label,
            detailsWasClosed,
            expandedDetails,
            hasDismiss,
        };
    })()`);
}

async function runCase(label, flags, body) {
    const { cdp, close } = await launchChrome(flags, output);
    try {
        await body(cdp, label);
        console.log(`ok   ${label}`);
    } catch (error) {
        console.log("FAIL " + label + ": " + error.message);
        for (const line of cdp.logs.slice(-40)) console.log("     " + line);
        throw error;
    } finally {
        await close();
    }
}

let failure;
try {
    await runCase("a page without WebAssembly names Lockdown Mode and noscript asks for JavaScript", [], async (cdp) => {
        await cdp.send("Page.addScriptToEvaluateOnNewDocument", { source: "delete globalThis.WebAssembly;" });
        await cdp.send("Page.navigate", { url });
        await cdp.until("window.__cranposeAppState?.phase === 'error'");
        const [heading, reason, ...rest] = await cdp.evaluate(SHOWN_LINES);
        assert.equal(heading, "Cranpose couldn\u2019t start", "the page shows one heading");
        assert.match(reason, /WebAssembly.*Lockdown Mode/, "the page names the cause and Safari's Lockdown Mode");
        assert.deepEqual(rest, ["Reload"], "the page offers a reload and nothing else");

        await cdp.send("Emulation.setScriptExecutionDisabled", { value: true });
        await cdp.send("Page.navigate", { url });
        await cdp.until("document.readyState === 'complete'");
        assert.deepEqual(await cdp.evaluate(SHOWN_LINES), [
            "Cranpose",
            "The demo needs JavaScript. Turn JavaScript on in the browser\u2019s settings, then reload the page.",
        ], "a page without scripts asks for them and shows no spinner text");
    });

    await runCase("a browser launched with GPU disabled runs on CPU 2D canvas with a dismissible notice", NO_GPU_FLAGS, async (cdp, label) => {
        await cdp.send("Page.navigate", { url });
        await waitForCpuRunning(cdp);
        const view = await readCpuNotice(cdp);
        assert.equal(view.backend, "cpu", `${label}: canvas reports cpu backend`);
        assert.equal(view.hasStartupError, false, `${label}: no startup error overlay`);
        assert.equal(view.hasNotice, true, `${label}: shows compact CPU notice`);
        assert.equal(view.role, "status", `${label}: notice has status role`);
        assert.equal(view.label, "Drawing without a GPU", `${label}: notice text matches`);
        assert.equal(view.detailsWasClosed, true, `${label}: probe details start folded`);
        assert.match(view.expandedDetails, /WebGPU: unavailable/, `${label}: details record WebGPU probe`);
        assert.match(view.expandedDetails, /WebGL2: unavailable/, `${label}: details record WebGL2 probe`);
        assertBrowserHelpCopy(view.expandedDetails, label);
        assert.equal(view.hasDismiss, true, `${label}: notice can be dismissed`);
        await cdp.evaluate(`document.querySelector("[data-cranpose-cpu-notice] .dismiss").click()`);
        assert.equal(await cdp.evaluate(`!!document.querySelector("[data-cranpose-cpu-notice]")`), false, `${label}: dismiss removes notice`);
    });

    await runCase("a browser with requestAdapter() === null and no WebGL2 falls back to CPU with a single probe and handles clicks", ["--window-size=1280,900"], async (cdp, label) => {
        await cdp.send("Page.addScriptToEvaluateOnNewDocument", {
            source: `
                window.__probeCounts = { webgpu: 0, webgl2: 0 };
                Object.defineProperty(navigator, "gpu", {
                    configurable: true,
                    value: {
                        requestAdapter: () => {
                            window.__probeCounts.webgpu += 1;
                            return Promise.resolve(null);
                        },
                    },
                });
                const origGetContext = HTMLCanvasElement.prototype.getContext;
                HTMLCanvasElement.prototype.getContext = function(type, ...args) {
                    if (type === "webgl2" || type === "webgl") {
                        window.__probeCounts.webgl2 += 1;
                        return null;
                    }
                    return origGetContext.call(this, type, ...args);
                };
            `,
        });
        const counterUrl = new URL(url);
        counterUrl.searchParams.set("tab", "counter");
        await cdp.send("Page.navigate", { url: counterUrl.href });
        await waitForCpuRunning(cdp);
        const view = await readCpuNotice(cdp);
        assert.equal(view.label, "Drawing without a GPU", `${label}: shows fallback notice`);
        assert.match(view.expandedDetails, /requestAdapter\(\) returned null/, `${label}: records null adapter`);
        const probeCounts = await cdp.evaluate("window.__probeCounts");
        assert.equal(probeCounts.webgpu, 1, `${label}: loader and runtime probe WebGPU once total`);
        assert.equal(probeCounts.webgl2, 1, `${label}: loader and runtime probe WebGL2 once total`);

        await cdp.until(ENABLE_MIRROR, 10_000);
        const increment = `document.querySelector('[data-cranpose-node][aria-label="Increment"]')`;
        const count = `Number(document.querySelector('[data-cranpose-accessibility]').textContent.match(/Counter: (-?\\d+)/)[1])`;
        await cdp.until(`!!${increment}`, 10_000);
        const [x, y, before] = await cdp.evaluate(`(() => {
            const rect = ${increment}.getBoundingClientRect();
            return [rect.left + rect.width / 2, rect.top + rect.height / 2, ${count}];
        })()`);
        for (const type of ["mouseMoved", "mousePressed", "mouseReleased"]) {
            await cdp.send("Input.dispatchMouseEvent", { type, x, y, button: "left", clickCount: 1 });
        }
        await cdp.until(`${count} === ${before + 1}`, 10_000);
    });

    await runCase("rejected WebGPU and throwing WebGL2 probes fall back to CPU and record their errors", [], async (cdp, label) => {
        await cdp.send("Page.addScriptToEvaluateOnNewDocument", {
            source: `
                Object.defineProperty(navigator, "gpu", {
                    configurable: true,
                    value: {
                        requestAdapter: () => Promise.reject(new DOMException("GPU adapter blocked by policy", "SecurityError")),
                    },
                });
                const origGetContext = HTMLCanvasElement.prototype.getContext;
                HTMLCanvasElement.prototype.getContext = function(type, ...args) {
                    if (type === "webgl2" || type === "webgl") {
                        throw new Error("WebGL2 context creation blocked");
                    }
                    return origGetContext.call(this, type, ...args);
                };
            `,
        });
        await cdp.send("Page.navigate", { url });
        await waitForCpuRunning(cdp);
        const view = await readCpuNotice(cdp);
        assert.equal(view.label, "Drawing without a GPU", `${label}: shows fallback notice`);
        assert.match(view.expandedDetails, /WebGPU: error \(SecurityError: GPU adapter blocked by policy\)/, `${label}: records WebGPU rejection`);
        assert.match(view.expandedDetails, /WebGL2: error \(Error: WebGL2 context creation blocked\)/, `${label}: records WebGL2 throw`);
        assertBrowserHelpCopy(view.expandedDetails, label);
    });

    await runCase("explicit ?backend=cpu starts on CPU 2D canvas", [], async (cdp, label) => {
        const cpuUrl = new URL(url);
        cpuUrl.searchParams.set("backend", "cpu");
        cpuUrl.searchParams.set("tab", "counter");
        await cdp.send("Page.navigate", { url: cpuUrl.href });
        await waitForCpuRunning(cdp);
        const view = await readCpuNotice(cdp);
        assert.equal(view.backend, "cpu", `${label}: uses CPU backend`);
        assert.equal(view.label, "Drawing on CPU (?backend=cpu)", `${label}: names explicit override`);
        assert.equal(view.hasDismiss, true, `${label}: dismissible`);
    });

    await runCase("a browser with no GPU and no 2D canvas shows the plain startup error overlay", [], async (cdp, label) => {
        await cdp.send("Page.addScriptToEvaluateOnNewDocument", {
            source: `
                Object.defineProperty(navigator, "gpu", {
                    configurable: true,
                    value: { requestAdapter: () => Promise.resolve(null) },
                });
                const origGetContext = HTMLCanvasElement.prototype.getContext;
                HTMLCanvasElement.prototype.getContext = function(type, ...args) {
                    if (type === "webgl2" || type === "webgl" || type === "2d") return null;
                    return origGetContext.call(this, type, ...args);
                };
            `,
        });
        await cdp.send("Page.navigate", { url });
        const view = await readOverlay(cdp);
        assertCommonOverlay(view, label);
        assertBrowserHelpCopy(view.closedText, label);
        assert.match(view.expandedDetails, /WebGPU: unavailable/, `${label}: records WebGPU probe`);
        assert.match(view.expandedDetails, /WebGL2: unavailable/, `${label}: records WebGL2 probe`);
    });

    await runCase("a forced ?backend=gl override that fails while WebGPU works names WebGPU as available", [], async (cdp, label) => {
        await cdp.send("Page.addScriptToEvaluateOnNewDocument", {
            source: `
                Object.defineProperty(navigator, "gpu", {
                    configurable: true,
                    value: { requestAdapter: () => Promise.resolve({ features: new Set() }) },
                });
                const origGetContext = HTMLCanvasElement.prototype.getContext;
                HTMLCanvasElement.prototype.getContext = function(type, ...args) {
                    if (type === "webgl2" || type === "webgl") return null;
                    return origGetContext.call(this, type, ...args);
                };
            `,
        });
        const forcedGl = new URL(url);
        forcedGl.searchParams.set("backend", "gl");
        await cdp.send("Page.navigate", { url: forcedGl.href });
        const view = await readOverlay(cdp);
        assertCommonOverlay(view, label);
        assert.match(view.closedText, /WebGL2 is unavailable.*though WebGPU is available/i, `${label}: explains WebGPU works`);
        assert.match(view.closedText, /Reload without \?backend=gl/, `${label}: tells reader how to drop override`);
        assert.match(view.expandedDetails, /backend preference: gl/, `${label}: records gl preference`);
        assert.match(view.expandedDetails, /WebGPU: available \(skipped by \?backend=gl\)/, `${label}: reports WebGPU available`);
        assert.doesNotMatch(view.expandedDetails, /requestAdapter\(\) returned null/, `${label}: never reports a false null adapter`);
        assert.match(view.expandedDetails, /WebGL2: unavailable/, `${label}: reports WebGL2 unavailable`);
    });

    await runCase("a forced ?backend=webgpu override that fails while WebGL2 works names WebGL2 as available", [], async (cdp, label) => {
        await cdp.send("Page.addScriptToEvaluateOnNewDocument", {
            source: `
                Object.defineProperty(navigator, "gpu", {
                    configurable: true,
                    value: { requestAdapter: () => Promise.reject(new Error("WebGPU disabled by test")) },
                });
                const origGetContext = HTMLCanvasElement.prototype.getContext;
                HTMLCanvasElement.prototype.getContext = function(type, ...args) {
                    if (type === "webgl2") return { getExtension: () => null };
                    return origGetContext.call(this, type, ...args);
                };
            `,
        });
        const forcedWebGpu = new URL(url);
        forcedWebGpu.searchParams.set("backend", "webgpu");
        await cdp.send("Page.navigate", { url: forcedWebGpu.href });
        const view = await readOverlay(cdp);
        assertCommonOverlay(view, label);
        assert.match(view.closedText, /WebGPU is unavailable.*WebGPU disabled by test.*though WebGL2 is available/i, `${label}: reports WebGPU error and WebGL2 availability`);
        assert.match(view.closedText, /Reload without \?backend=webgpu/, `${label}: tells reader how to drop override`);
        assert.match(view.expandedDetails, /backend preference: webgpu/, `${label}: records webgpu preference`);
        assert.match(view.expandedDetails, /WebGPU: error \(Error: WebGPU disabled by test\)/, `${label}: details record WebGPU error`);
        assert.match(view.expandedDetails, /WebGL2: available \(skipped by \?backend=webgpu\)/, `${label}: details record WebGL2 available`);
    });

    await runCase("CPU 2D canvas frame hash matches native PixelsRenderer byte-for-byte", ["--window-size=800,600", ...NO_GPU_FLAGS], async (cdp, label) => {
        await cdp.send("Emulation.setDeviceMetricsOverride", {
            width: 800,
            height: 600,
            deviceScaleFactor: 1,
            mobile: false,
        });
        const parityUrl = new URL(url);
        parityUrl.searchParams.set("tab", "accessibility_robot");
        await cdp.send("Page.navigate", { url: parityUrl.href });
        await waitForCpuRunning(cdp);
        await cdp.until(`(() => {
            const c = document.getElementById("cranpose-canvas");
            return c && c.width === 800 && c.height === 600;
        })()`, 10_000);
        await pause(500);
        const b64 = await cdp.evaluate(`(() => {
            const canvas = document.getElementById("cranpose-canvas");
            const data = canvas.getContext("2d").getImageData(0, 0, 800, 600).data;
            let binary = "";
            const chunk = 0x8000;
            for (let i = 0; i < data.length; i += chunk) {
                binary += String.fromCharCode.apply(null, data.subarray(i, i + chunk));
            }
            return btoa(binary);
        })()`);
        const rgba = Buffer.from(b64, "base64");
        assert.equal(rgba.length, 800 * 600 * 4, `${label}: RGBA frame size is 800x600x4`);
        const sha256 = createHash("sha256").update(rgba).digest("hex");
        assert.equal(
            sha256,
            EXPECTED_CPU_SHA256,
            `${label}: browser 2D canvas SHA-256 must match native PixelsRenderer (apps/desktop-demo/tests/accessibility_robot_pixels_sha256.txt)`,
        );
    });

    await runCase("automatic WebGPU start probes once and never repeats the probe in runtime", ["--window-size=1280,900", ...GPU_FLAGS], async (cdp, label) => {
        await cdp.send("Page.addScriptToEvaluateOnNewDocument", {
            source: `
                window.__gpuAutoCounts = { webgpu: 0, webgl2: 0 };
                if (navigator.gpu && typeof navigator.gpu.requestAdapter === "function") {
                    const origRequest = navigator.gpu.requestAdapter.bind(navigator.gpu);
                    navigator.gpu.requestAdapter = (...args) => {
                        window.__gpuAutoCounts.webgpu += 1;
                        return origRequest(...args);
                    };
                }
                const origGetContext = HTMLCanvasElement.prototype.getContext;
                HTMLCanvasElement.prototype.getContext = function(type, ...args) {
                    if (type === "webgl2" || type === "webgl") {
                        window.__gpuAutoCounts.webgl2 += 1;
                    }
                    return origGetContext.call(this, type, ...args);
                };
            `,
        });
        const counterUrl = new URL(url);
        counterUrl.searchParams.set("tab", "counter");
        await cdp.send("Page.navigate", { url: counterUrl.href });
        await cdp.until("window.__cranposeAppState?.phase === 'running'", 30_000);
        const info = await cdp.evaluate(`({
            backend: document.getElementById("cranpose-canvas")?.getAttribute("data-cranpose-backend") ?? "",
            probe: window.__cranposeGpuProbe ?? null,
            counts: window.__gpuAutoCounts,
        })`);
        if (info.backend === "webgpu") {
            assert.equal(info.probe?.webgpu, "ok", `${label}: loader cached ok WebGPU probe`);
            assert.equal(info.counts.webgl2, 0, `${label}: WebGL2 is never probed on a WebGPU start`);
            assert.equal(
                info.counts.webgpu,
                2,
                `${label}: exactly one probe plus wgpu's device adapter request (never a second runtime probe)`,
            );
        } else if (info.backend === "gl") {
            assert.equal(info.counts.webgpu <= 1, true, `${label}: WebGPU probed at most once`);
            assert.equal(info.counts.webgl2 <= 2, true, `${label}: WebGL2 probed once before wgpu canvas context`);
        }
    });

    await runCase("WebGPU null probe cache skips startup probe and self-heals after first present", ["--window-size=1280,900", ...GPU_FLAGS], async (cdp, label) => {
        const counterUrl = new URL(url);
        counterUrl.searchParams.set("tab", "counter");
        const disableBootProbe = `
            Object.defineProperty(window, "__cranposeGpuProbe", { get() { return undefined; }, set() {}, configurable: true });
            Object.defineProperty(window, "__cranposeGpuProbePromise", { get() { return undefined; }, set() {}, configurable: true });
        `;
        // Launch 1: simulate a device where navigator.gpu exists but requestAdapter() returns null.
        const { identifier: id1 } = await cdp.send("Page.addScriptToEvaluateOnNewDocument", {
            source: disableBootProbe + `
                if (navigator.gpu) {
                    navigator.gpu.requestAdapter = () => Promise.resolve(null);
                }
            `,
        });
        await cdp.send("Page.navigate", { url: counterUrl.href });
        await cdp.until("window.__cranposeAppState?.phase === 'running'", 30_000);
        const launch1 = await cdp.evaluate(`({
            hasGpu: Boolean(navigator.gpu),
            backend: document.getElementById("cranpose-canvas")?.getAttribute("data-cranpose-backend") ?? "",
            cached: localStorage.getItem("cranpose_webgpu_probe_v1"),
            ua: navigator.userAgent,
        })`);
        await cdp.send("Page.removeScriptToEvaluateOnNewDocument", { identifier: id1 });
        if (!launch1.hasGpu) {
            return;
        }
        assert.equal(launch1.backend, "gl", `${label}: launch 1 falls back to WebGL2 when requestAdapter returns null`);
        assert.equal(
            launch1.cached,
            launch1.ua + "\nnull",
            `${label}: launch 1 caches the null WebGPU verdict keyed by userAgent`,
        );

        // Launch 2: restore real navigator.gpu.requestAdapter (simulating a driver/browser update
        // that turns WebGPU on). Startup uses the cached null verdict without blocking, and
        // post-first-present background refresh overwrites the stale null verdict.
        const { identifier: id2 } = await cdp.send("Page.addScriptToEvaluateOnNewDocument", {
            source: disableBootProbe,
        });
        await cdp.send("Page.navigate", { url: counterUrl.href });
        await cdp.until("window.__cranposeAppState?.phase === 'running'", 30_000);
        const launch2Backend = await cdp.evaluate(
            `document.getElementById("cranpose-canvas")?.getAttribute("data-cranpose-backend") ?? ""`
        );
        assert.equal(launch2Backend, "gl", `${label}: launch 2 starts on WebGL2 via cached null verdict`);
        await cdp.until(
            `localStorage.getItem("cranpose_webgpu_probe_v1") === navigator.userAgent + "\\nok"`,
            10_000,
        );

        // Launch 3: now that background refresh healed the cache, the next load picks WebGPU.
        await cdp.send("Page.navigate", { url: counterUrl.href });
        await cdp.until("window.__cranposeAppState?.phase === 'running'", 30_000);
        const launch3Backend = await cdp.evaluate(
            `document.getElementById("cranpose-canvas")?.getAttribute("data-cranpose-backend") ?? ""`
        );
        await cdp.send("Page.removeScriptToEvaluateOnNewDocument", { identifier: id2 });
        assert.equal(launch3Backend, "webgpu", `${label}: launch 3 recovers WebGPU after background refresh`);
    });

    await runCase("CPU presenter reuses one ImageData and recovers damage after failed putImageData uploads", ["--window-size=900,700", ...NO_GPU_FLAGS], async (cdp, label) => {
        await cdp.send("Emulation.setDeviceMetricsOverride", {
            width: 900,
            height: 700,
            deviceScaleFactor: 1,
            mobile: false,
        });
        await cdp.send("Page.addScriptToEvaluateOnNewDocument", {
            source: `
                window.__putStats = {
                    failRemaining: 0,
                    failed: 0,
                    succeeded: 0,
                    lastPutAt: 0,
                    calls: [],
                    images: new Set(),
                };
                const origPut = CanvasRenderingContext2D.prototype.putImageData;
                CanvasRenderingContext2D.prototype.putImageData = function(imageData, dx, dy, ...dirty) {
                    window.__putStats.lastPutAt = performance.now();
                    window.__putStats.images.add(imageData);
                    window.__putStats.calls.push({
                        dx, dy,
                        dirty,
                        imgW: imageData.width,
                        imgH: imageData.height,
                        canvasW: this.canvas.width,
                        canvasH: this.canvas.height,
                    });
                    if (window.__putStats.failRemaining > 0) {
                        window.__putStats.failRemaining -= 1;
                        window.__putStats.failed += 1;
                        throw new Error("simulated putImageData failure");
                    }
                    const out = origPut.call(this, imageData, dx, dy, ...dirty);
                    window.__putStats.succeeded += 1;
                    window.__putStats.lastPutAt = performance.now();
                    return out;
                };
            `,
        });
        const counterUrl = new URL(url);
        counterUrl.searchParams.set("backend", "cpu");
        counterUrl.searchParams.set("tab", "counter");
        await cdp.send("Page.navigate", { url: counterUrl.href });
        await waitForCpuRunning(cdp);
        await cdp.until(ENABLE_MIRROR, 10_000);
        const increment = `document.querySelector('[data-cranpose-node][aria-label="Increment"]')`;
        const decrement = `document.querySelector('[data-cranpose-node][aria-label="Decrement"]')`;
        const count = `Number(document.querySelector('[data-cranpose-accessibility]').textContent.match(/Counter: (-?\\d+)/)[1])`;
        const waitForSettled = async (sinceSucceeded) => {
            // Counter App animates its wave gradient with a 300ms tween on every
            // pointer move/press, so wait until uploads go quiet instead of a fixed sleep.
            await cdp.until(
                `window.__putStats.failRemaining === 0 && window.__putStats.succeeded > ${sinceSucceeded} && (performance.now() - window.__putStats.lastPutAt) >= 300`,
                10_000,
            );
        };
        await cdp.until(`!!${increment} && !!${decrement}`, 10_000);
        await waitForSettled(0);

        const hashCanvas = async () => {
            const b64 = await cdp.evaluate(`(() => {
                const canvas = document.getElementById("cranpose-canvas");
                const data = canvas.getContext("2d").getImageData(0, 0, canvas.width, canvas.height).data;
                let binary = "";
                const chunk = 0x8000;
                for (let i = 0; i < data.length; i += chunk) {
                    binary += String.fromCharCode.apply(null, data.subarray(i, i + chunk));
                }
                return btoa(binary);
            })()`);
            return createHash("sha256").update(Buffer.from(b64, "base64")).digest("hex");
        };
        const clickControl = async (selector) => {
            const [x, y] = await cdp.evaluate(`(() => {
                const rect = ${selector}.getBoundingClientRect();
                return [rect.left + rect.width / 2, rect.top + rect.height / 2];
            })()`);
            for (const type of ["mouseMoved", "mousePressed", "mouseReleased"]) {
                await cdp.send("Input.dispatchMouseEvent", { type, x, y, button: "left", clickCount: 1 });
            }
        };

        const hash0 = await hashCanvas();
        const baselineSucceeded = await cdp.evaluate("window.__putStats.succeeded");

        // Force two consecutive putImageData failures on the next visual update,
        // then let the presenter retry automatically without another click.
        await cdp.evaluate("window.__putStats.failRemaining = 2;");
        await clickControl(increment);
        await cdp.until(`${count} === 1`, 10_000);
        await cdp.until(`window.__putStats.failed === 2 && window.__putStats.succeeded > ${baselineSucceeded}`, 10_000);
        await waitForSettled(baselineSucceeded);
        const hash1Recovered = await hashCanvas();
        assert.notEqual(
            hash1Recovered,
            hash0,
            `${label}: canvas must recover and draw Counter: 1 after failed putImageData attempts`,
        );

        // Decrement back to 0 and cleanly Increment to 1 without failure, then verify
        // the recovered pixels match the clean render byte-for-byte.
        const afterFirst = await cdp.evaluate("window.__putStats.succeeded");
        await clickControl(decrement);
        await cdp.until(`${count} === 0`, 10_000);
        await waitForSettled(afterFirst);
        const afterDecrement = await cdp.evaluate("window.__putStats.succeeded");
        await clickControl(increment);
        await cdp.until(`${count} === 1`, 10_000);
        await waitForSettled(afterDecrement);
        const hash1Clean = await hashCanvas();
        assert.equal(
            hash1Recovered,
            hash1Clean,
            `${label}: recovered canvas after failed uploads must match a clean render byte-for-byte`,
        );

        const stats = await cdp.evaluate(`(() => ({
            imageCount: window.__putStats.images.size,
            failed: window.__putStats.failed,
            calls: window.__putStats.calls,
        }))()`);
        assert.equal(stats.failed, 2, `${label}: injected two failed uploads`);
        assert.equal(stats.imageCount, 1, `${label}: reuses one ImageData across all frames without resize`);
        assert.ok(stats.calls.length >= 4, `${label}: recorded multiple putImageData calls`);
        for (const call of stats.calls) {
            assert.equal(call.dx, 0, `${label}: putImageData draws at origin dx=0`);
            assert.equal(call.dy, 0, `${label}: putImageData draws at origin dy=0`);
            assert.equal(call.dirty.length, 4, `${label}: putImageData uses 7-arg dirty rect form`);
            assert.equal(call.imgW, call.canvasW, `${label}: ImageData spans full canvas width`);
            assert.equal(call.imgH, call.canvasH, `${label}: ImageData spans full canvas height`);
        }
        const hasPartialDirty = stats.calls.some(
            c => c.dirty[2] < c.canvasW || c.dirty[3] < c.canvasH,
        );
        assert.equal(hasPartialDirty, true, `${label}: incremental updates upload partial dirty rects`);
    });

    await runCase("CPU 2D canvas commits Frame 0 before Frame 1 runs", ["--window-size=900,700", ...NO_GPU_FLAGS], async (cdp, label) => {
        await cdp.send("Emulation.setDeviceMetricsOverride", {
            width: 900,
            height: 700,
            deviceScaleFactor: 1,
            mobile: false,
        });
        await cdp.send("Page.addScriptToEvaluateOnNewDocument", { source: FRAMES_OF_ONE_TIME + FIRST_FRAME_COMMIT_PROBE });
        const animUrl = new URL(url);
        animUrl.searchParams.set("tab", "gauntlet");
        animUrl.searchParams.set("backend", "cpu");
        await cdp.send("Page.navigate", { url: animUrl.href });
        const stats = await waitForFirstFrameCommitStats(cdp);
        const errors = validateFirstFrameCommitStats(stats, label);
        assert.deepEqual(errors, [], errors.join("; "));
    });
} catch (error) {
    failure = error;
}

if (failure) process.exit(1);

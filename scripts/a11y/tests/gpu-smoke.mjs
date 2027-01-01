#!/usr/bin/env node
// Opens the packaged web demo on one GPU backend, visits every page it can
// start on and fails on any GPU error, panic or blank frame.
// - webgpu: Chrome's WGSL compiler (Tint) rejects shaders that naga accepts,
//   and only a real WebGPU device catches those. A release opens its device
//   and compiles its first screen ahead of its wasm, and the app draws on
//   them, or on a device of its own where the page's one failed.
// - gl: WebGL2, which phones without WebGPU use. The GL backend reads a
//   program's link at its first draw, so a program that fails to link shows
//   only there. A release draws its first screen with the exact GLSL beside
//   its wasm, and a page that cannot take that file says so. Its frames go
//   straight into the canvas, upside down, and CSS flips the canvas: the
//   default page must look as it does on WebGPU, where Chrome offers that.
// On both, a press where the page shows a button must reach that button.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { ENABLE_MIRROR } from "../cdp.mjs";
import { GPU_FLAGS, launchChrome } from "../chrome.mjs";
import {
    FIRST_FRAME_COMMIT_PROBE,
    validateFirstFrameCommitStats,
    waitForFirstFrameCommitStats,
} from "../first-frame-commit.mjs";
import { FIRST_SCREEN_LINKS_PROBE, firstScreenLinkErrors, firstScreenLinks } from "../first-screen-links.mjs";
import {
    DEVICE_REFUSAL, FIRST_SCREEN_RECORDS_PROBE, FIRST_STARTS, NO_DEVICE,
    firstScreenObjectErrors, firstScreenObjects, firstScreenObjectsProbe,
} from "../first-screen-objects.mjs";
import { GPU_GARBAGE_PROBE, gpuGarbage } from "../gpu-garbage.mjs";

const url = process.argv[2];
const output = process.argv[3];
const backend = process.argv[4] ?? "webgpu";
assert.ok(url && output, "pass the URL of the packaged web demo and an output directory");

// What each backend selects, how the renderer names it and what fails it.
// Chrome reports WebGPU validation as console warnings ("Error while parsing
// WGSL", "[Invalid RenderPipeline ...]"); the renderer logs the same errors
// and a lost device under [gpu-device].
const BACKENDS = {
    webgpu: { name: "WebGPU", selected: "BrowserWebGpu", failure: /WGSL|\[Invalid \w+|WebGPU|\[first-screen-webgpu\]/ },
    gl: { name: "WebGL2", selected: "Gl", failure: /did not link|GL_INVALID|WebGL: |\[first-screen-glsl\]|\[runtime-shader-fallback\]/ },
};
const BACKEND = BACKENDS[backend];
assert.ok(BACKEND, `the backend is one of ${Object.keys(BACKENDS).join(", ")}`);
const FAILURE = new RegExp(
    `\\[gpu-device\\]|panicked|exception:|Failed to initialize app|${BACKEND.failure.source}`);
const WIDTH = 1280;
const HEIGHT = 1600;
// A page that failed to draw shows one flat color.
const MIN_COLORS = 8;
// How long a page that has not drawn yet may still take: a first frame waits
// for its pipelines, and on a loaded runner a cold glass compile can outlast
// a short wait (the guide page on an Intel gen-12lp runner).
const FIRST_DRAW_WAIT_MS = 8000;
// Cap for WebGL2 parallel shader links so an unpolled program never stalls.
const LINK_SETTLE_CAP_MS = 2500;
// Brief window after the last async pipeline lands to let a triggered redraw
// submit without stalling when a background pipeline is unused on this page.
const POST_PIPELINE_DRAW_CAP_MS = 250;
// Cap for flushing an active WebGPU queue before tearing down a page.
const LEAVE_FLUSH_CAP_MS = 1000;
// A page answers no command while its driver compiles. The first page after a
// shader change finds nothing in the driver's cache, and on a loaded runner its
// compiles outlast the default limit.
const COLD_COMPILE_TIMEOUT_MS = 45000;

const pause = ms => new Promise(resolve => setTimeout(resolve, ms));
const startedAt = Date.now();
const elapsed = () => `${((Date.now() - startedAt) / 1000).toFixed(1)}s`;
const logStep = label => console.log(`[+${elapsed()}] start ${label}`);
const { cdp, close } = await launchChrome([`--window-size=${WIDTH},${HEIGHT}`, ...GPU_FLAGS], output);
cdp.commandTimeoutMs = COLD_COMPILE_TIMEOUT_MS;
const results = [];

// Observes real pipeline compilation, frame submission/draws and WebGL2 context
// restores on every navigated page so readiness waits on observable GPU state
// instead of fixed sleeps.
const SMOKE_PROBE = `(() => {
    const state = {
        pendingPipelines: 0,
        completedPipelines: 0,
        pipelineEpoch: 0,
        drawnSubmitsAtLastPipeline: 0,
        submits: 0,
        drawnSubmits: 0,
        drawnSubmitsOnQueue: 0,
        drawsAtLastSubmit: 0,
        queue: null,
        queuesSeen: 0,
        draws: 0,
        pendingLinks: new Set(),
        completedLinks: 0,
        glRestored: false,
        glRestoredDrawsAt: 0,
    };
    window.__smokeProbe = state;
    if (typeof GPURenderPassEncoder !== "undefined") {
        for (const name of ["draw", "drawIndexed", "drawIndirect", "drawIndexedIndirect"]) {
            if (typeof GPURenderPassEncoder.prototype[name] === "function") {
                const orig = GPURenderPassEncoder.prototype[name];
                GPURenderPassEncoder.prototype[name] = function(...args) {
                    state.draws++;
                    return orig.apply(this, args);
                };
            }
        }
    }
    if (typeof GPUDevice !== "undefined" && GPUDevice.prototype.createRenderPipelineAsync) {
        const origAsync = GPUDevice.prototype.createRenderPipelineAsync;
        GPUDevice.prototype.createRenderPipelineAsync = function(desc) {
            state.pendingPipelines++;
            const pending = origAsync.call(this, desc);
            const done = () => {
                state.pendingPipelines = Math.max(0, state.pendingPipelines - 1);
                state.completedPipelines++;
                state.pipelineEpoch++;
                state.drawnSubmitsAtLastPipeline = state.drawnSubmits;
            };
            pending.then(done, done);
            return pending;
        };
    }
    if (typeof GPUQueue !== "undefined" && GPUQueue.prototype.submit) {
        const origSubmit = GPUQueue.prototype.submit;
        GPUQueue.prototype.submit = function(commandBuffers) {
            if (this !== state.queue) {
                state.queue = this;
                state.queuesSeen++;
                state.drawnSubmitsOnQueue = 0;
            }
            state.submits++;
            if (state.draws > state.drawsAtLastSubmit) {
                state.drawsAtLastSubmit = state.draws;
                state.drawnSubmits++;
                state.drawnSubmitsOnQueue++;
            }
            return origSubmit.call(this, commandBuffers);
        };
    }
    const origGetContext = HTMLCanvasElement.prototype.getContext;
    HTMLCanvasElement.prototype.getContext = function(type, opts) {
        const ctx = origGetContext.call(this, type, opts);
        if (ctx && type === "webgl2" && !ctx.__smokeHooked) {
            ctx.__smokeHooked = true;
            const markDraw = () => { state.draws++; };
            for (const name of ["drawArrays", "drawElements", "drawElementsInstanced", "drawArraysInstanced"]) {
                if (typeof ctx[name] === "function") {
                    const orig = ctx[name].bind(ctx);
                    ctx[name] = function(...args) { markDraw(); return orig(...args); };
                }
            }
            const COMPLETION_STATUS_KHR = 0x91B1;
            const LINK_STATUS = 0x8B82;
            const origLink = ctx.linkProgram.bind(ctx);
            ctx.linkProgram = function(program) {
                if (program) state.pendingLinks.add(program);
                return origLink(program);
            };
            const origGetPP = ctx.getProgramParameter.bind(ctx);
            ctx.getProgramParameter = function(program, pname) {
                const value = origGetPP(program, pname);
                if (program && state.pendingLinks.has(program)
                    && (pname === LINK_STATUS || (pname === COMPLETION_STATUS_KHR && value))) {
                    state.pendingLinks.delete(program);
                    state.completedLinks++;
                }
                return value;
            };
            if (ctx.canvas && typeof ctx.canvas.addEventListener === "function") {
                ctx.canvas.addEventListener("webglcontextrestored", () => {
                    state.glRestored = true;
                    state.glRestoredDrawsAt = state.draws;
                });
            }
        }
        return ctx;
    };
})();`;
await cdp.send("Page.addScriptToEvaluateOnNewDocument", { source: SMOKE_PROBE });

// Waits for the current page to submit/draw a frame with async pipelines settled
// and (on WebGPU) flush submitted work so uncaptured validation errors arrive
// before capture or navigation. Bounded by FIRST_DRAW_WAIT_MS.
async function waitForSettledFrame(
    pageBackend,
    { afterDrawnSubmits = 0, afterDraws = 0, minQueues = 0, requireRestoredDraw = false } = {},
) {
    await cdp.evaluate(`(async () => {
        if (window.__cranposeAppState?.phase !== "running") return;
        const probe = window.__smokeProbe;
        if (!probe) return;
        const isWebGpu = ${JSON.stringify(pageBackend)} === "webgpu";
        let timedOut = false;
        let linksTimedOut = false;
        const timer = setTimeout(() => { timedOut = true; }, ${FIRST_DRAW_WAIT_MS});
        const linkTimer = setTimeout(() => { linksTimedOut = true; }, ${LINK_SETTLE_CAP_MS});
        let graceEpoch = -1;
        let graceExpired = false;
        let graceTimer = null;
        const raf = () => new Promise(resolve => requestAnimationFrame(resolve));
        const waitMs = ms => new Promise(resolve => setTimeout(resolve, ms));
        const bootHidden = () => {
            const boot = document.getElementById("boot-surface");
            if (!boot) return true;
            const style = getComputedStyle(boot);
            return style.visibility === "hidden" || Number(style.opacity) === 0;
        };
        const readyNow = () => {
            if (!bootHidden()) return false;
            if (isWebGpu) {
                if (probe.drawnSubmits <= ${afterDrawnSubmits}) return false;
                if (${minQueues} > 0 && (probe.queuesSeen < ${minQueues} || probe.drawnSubmitsOnQueue < 1)) {
                    return false;
                }
                if (probe.pendingPipelines > 0) return false;
                if (probe.completedPipelines > 0 && probe.drawnSubmits <= probe.drawnSubmitsAtLastPipeline) {
                    if (graceEpoch !== probe.pipelineEpoch) {
                        graceEpoch = probe.pipelineEpoch;
                        graceExpired = false;
                        if (graceTimer) clearTimeout(graceTimer);
                        graceTimer = setTimeout(() => { graceExpired = true; }, ${POST_PIPELINE_DRAW_CAP_MS});
                    }
                    if (!graceExpired) return false;
                }
                return true;
            }
            if (probe.draws <= ${afterDraws}) return false;
            if (${requireRestoredDraw} && probe.glRestored && probe.draws <= probe.glRestoredDrawsAt) return false;
            if (probe.pendingLinks.size > 0 && !linksTimedOut) return false;
            return true;
        };
        try {
            while (!timedOut) {
                while (!readyNow() && !timedOut) {
                    await raf();
                }
                // Two presented frames with no newly started async compiles let
                // freshly landed pipelines redraw and flush warnings.
                await raf();
                await raf();
                if (readyNow()) break;
            }
            if (isWebGpu && probe.queue && typeof probe.queue.onSubmittedWorkDone === "function") {
                await Promise.race([
                    probe.queue.onSubmittedWorkDone().catch(() => {}),
                    waitMs(${FIRST_DRAW_WAIT_MS}),
                ]);
                await raf();
            }
        } finally {
            clearTimeout(timer);
            clearTimeout(linkTimer);
            if (graceTimer) clearTimeout(graceTimer);
        }
    })()`);
}

async function waitForColors(file, running = true) {
    let colors = await distinctColors(file);
    const drawDeadline = Date.now() + FIRST_DRAW_WAIT_MS;
    while (running && colors < MIN_COLORS && Date.now() < drawDeadline) {
        await pause(100);
        colors = await distinctColors(file);
    }
    return colors;
}

const distinctColors = file => measureScreenshot(file, "colors => new Set(colors).size");

// What `measure`, the source of a function of the page's pixels, returns for a
// screenshot of the page, which it saves as `file`.
async function measureScreenshot(file, measure) {
    const { data } = await cdp.send("Page.captureScreenshot", {
        format: "png",
        clip: { x: 0, y: 0, width: WIDTH, height: HEIGHT, scale: 0.25 },
    });
    writeFileSync(join(output, file), Buffer.from(data, "base64"));
    return cdp.evaluate(`(async () => {
        const image = new Image();
        image.src = 'data:image/png;base64,${data}';
        await image.decode();
        const context = new OffscreenCanvas(image.width, image.height).getContext('2d');
        context.drawImage(image, 0, 0);
        const pixels = context.getImageData(0, 0, image.width, image.height).data;
        return (${measure})(new Uint32Array(pixels.buffer));
    })()`);
}

// Opens one page, runs `whileOpen` on it and returns what that returns.
async function visit(query, index, whileOpen = async () => undefined) {
    const label = query || "(default)";
    logStep(`page ${index} ${label}`);
    const page = new URL(url);
    page.search = query;
    page.searchParams.set("backend", backend);
    const start = cdp.logs.length;
    try {
        await cdp.send("Page.navigate", { url: page.href });
        await cdp.until(`location.href === ${JSON.stringify(page.href)}
            && ['running', 'error'].includes(window.__cranposeAppState?.phase)`);
        const phase = await cdp.evaluate("window.__cranposeAppState.phase");
        if (phase === "running") await waitForSettledFrame(backend);
        const shot = `page-${String(index).padStart(2, "0")}.png`;
        const colors = await waitForColors(shot, phase === "running");
        const found = phase === "running" ? await whileOpen() : undefined;
        await leave(backend);
        const lines = cdp.logs.slice(start);
        const errors = lines.filter(line => FAILURE.test(line));
        if (phase !== "running") errors.push(`the page stopped in phase ${phase}`);
        if (!lines.some(line => line.includes(`selected backend=${BACKEND.selected},`))) {
            errors.push(`the page did not select ${BACKEND.name}: ` + (lines.find(line => line.includes("selected backend=")) ?? "no backend line"));
        }
        for (const [param, override] of [["tab", "tab"], ["shader_section", "shader section"]]) {
            if (page.searchParams.has(param) && !lines.some(line => line.includes(`Applying startup ${override} override`))) {
                errors.push(`the page did not open its ${override}`);
            }
        }
        if (colors < MIN_COLORS) errors.push(`the page drew ${colors} distinct colors`);
        results.push({ page: label, colors, errors, console: lines });
        console.log(`[+${elapsed()}] ${errors.length ? "FAIL" : "ok  "} ${label} colors=${colors}`);
        for (const error of new Set(errors.map(error => error.split("\n")[0]))) console.log("     " + error);
        return found;
    } catch (error) {
        const lines = cdp.logs.slice(start);
        const message = error instanceof Error ? error.message : String(error);
        results.push({ page: label, colors: 0, errors: [message], console: lines });
        console.log(`[+${elapsed()}] FAIL ${label} ${message}`);
        for (const line of lines.slice(-20)) console.log("     " + line);
        throw error;
    }
}

// The page's device lost on purpose (`cranpose_lose_gpu_device`): the page
// opens another and draws on. The renderer's own [gpu-device] lines about the
// loss and its recovery are expected here, and so is WebGL's note that an
// object freed after the restore belonged to the lost context, which WebGL
// then ignores; any other failure line is not.
const EXPECTED_LOSS = /\[gpu-device\] (losing the device|device lost|the WebGL context (was lost|is back)|opened a new device)|WebGL: INVALID_OPERATION: \w+: object does not belong to this context/;
const RECOVERED = "[gpu-device] opened a new device after the last one was lost";
// The drill loses the device at the first frame two seconds after start.
const LOSS_WAIT_MS = 20000;

const EXPECTED_PIPELINE_FALLBACK = /WebGPU (render pipeline creation failed|core pipeline failed) \(Shape Pipeline\)|WebGPU failed in this browser \(Shape Pipeline failed\)/;

// How a page's storage behaves while its WebGPU fails: it keeps the page's
// choice of another backend, it is full, or the page's own script drops the
// history entry's state on top of that.
const STORAGE = {
    works: "",
    full: `Storage.prototype.setItem = () => { throw new DOMException("full", "QuotaExceededError"); };`,
    lost: `Storage.prototype.setItem = () => { throw new DOMException("full", "QuotaExceededError"); };
        history.replaceState(null, "");`,
};

// A page whose WebGPU cannot build the pipeline of every shape starts again
// on WebGL2. One that cannot keep this choice says why it draws nothing.
async function corePipelineFailureFallsBackToWebGl(storage) {
    const label = `(pipeline failure fallback, storage ${storage})`;
    const landedAs = storage === "lost"
        ? found => found.alert.includes("Shape Pipeline failed") && found.alert.includes("?backend=gl")
        : found => found.phase === "running" && found.backend === "gl";
    logStep(label);
    const start = cdp.logs.length;
    const errors = [];
    const { identifier } = await cdp.send("Page.addScriptToEvaluateOnNewDocument", {
        source: `(() => {
            if (window.name !== "cranpose-pipeline-fallback-test") {
                window.name = "cranpose-pipeline-fallback-test";
                try { sessionStorage.removeItem("cranpose_webgpu_pipeline_fallback"); } catch (_) {}
            }
            ${STORAGE[storage]}
            if (typeof GPUDevice !== "undefined" && GPUDevice.prototype.createRenderPipelineAsync) {
                const origAsync = GPUDevice.prototype.createRenderPipelineAsync;
                GPUDevice.prototype.createRenderPipelineAsync = function(desc) {
                    if (desc?.label === "Shape Pipeline") {
                        return Promise.reject(new Error("injected Shape Pipeline failure"));
                    }
                    return origAsync.call(this, desc);
                };
            }
        })()`,
    });
    let colors = 0;
    try {
        const autoUrl = new URL(url);
        autoUrl.search = "";
        await cdp.send("Page.navigate", { url: autoUrl.href });
        const deadline = Date.now() + LOSS_WAIT_MS;
        let landed = null;
        while (Date.now() < deadline) {
            try {
                landed = await cdp.evaluate(`({
                    phase: window.__cranposeAppState?.phase ?? "",
                    backend: document.getElementById("cranpose-canvas")?.getAttribute("data-cranpose-backend") ?? "",
                    alert: document.querySelector("[data-cranpose-startup-error]")?.textContent ?? "",
                })`);
                if (landedAs(landed)) break;
            } catch (_) {
                // Reload replacing the WebGPU document briefly discards the JS context.
            }
            await pause(50);
        }
        if (!landed || !landedAs(landed)) {
            errors.push(`the page did not leave WebGPU after the Shape Pipeline failure: ${JSON.stringify(landed)}`);
        } else {
            if (landed.backend === "gl") await waitForSettledFrame("gl");
            colors = await waitForColors(`pipeline-fallback-${storage}.png`);
            if (colors < MIN_COLORS) {
                errors.push(`after the failure the page drew ${colors} distinct colors`);
            }
        }
    } finally {
        await cdp.send("Page.removeScriptToEvaluateOnNewDocument", { identifier });
        try {
            await cdp.evaluate(`(() => {
                window.name = "";
                sessionStorage.removeItem("cranpose_webgpu_pipeline_fallback");
            })()`);
        } catch (_) {}
        await leave("gl");
    }
    const lines = cdp.logs.slice(start);
    errors.push(...lines.filter(line => FAILURE.test(line) && !EXPECTED_PIPELINE_FALLBACK.test(line)));
    results.push({ page: label, colors, errors, console: lines });
    console.log(`[+${elapsed()}] ${errors.length ? "FAIL" : "ok  "} ${label} colors=${colors}`);
    for (const error of new Set(errors.map(error => error.split("\n")[0]))) console.log("     " + error);
}

// What holds a page's start between its first read of the system theme and
// the listener of its changes, until `__openGate` is called.
const START_GATES = {
    "the device opens": `
        const ask = GPUAdapter.prototype.requestDevice;
        GPUAdapter.prototype.requestDevice = async function(...args) {
            await held();
            return ask.apply(this, args);
        };`,
    "the listeners come": `
        const later = window.setTimeout;
        window.setTimeout = (callback, delay, ...args) => {
            if (delay !== 0 || !document.querySelector("[data-cranpose-backend]")) {
                return later.call(window, callback, delay, ...args);
            }
            held().then(() => callback(...args));
            return 0;
        };`,
};

// A person switches the system to dark colors while the page starts, right
// before `moment`: the page shows its dark colors.
async function themeChangesWhileThePageStarts(moment) {
    const label = `(the theme changes before ${moment})`;
    logStep(label);
    const start = cdp.logs.length;
    const errors = [];
    const setTheme = value => cdp.send("Emulation.setEmulatedMedia", {
        features: [{ name: "prefers-color-scheme", value }],
    });
    const { identifier } = await cdp.send("Page.addScriptToEvaluateOnNewDocument", {
        source: `(() => {
            const gate = new Promise(resolve => { window.__openGate = resolve; });
            const held = () => { window.__startHeld = true; return gate; };
            ${START_GATES[moment]}
        })()`,
    });
    let brightness = 0;
    try {
        await setTheme("light");
        const page = new URL(url);
        page.search = "tab=recomposition-lab";
        page.searchParams.set("backend", "webgpu");
        await cdp.send("Page.navigate", { url: page.href });
        await cdp.until(`location.href === ${JSON.stringify(page.href)} && window.__startHeld === true`);
        await setTheme("dark");
        // The browser reports the change with its next frame.
        await cdp.evaluate("new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)))");
        await cdp.evaluate("window.__openGate()");
        await cdp.until("window.__cranposeAppState?.phase === 'running'");
        await waitForSettledFrame("webgpu");
        // The brightness of the page's most common color, its background.
        brightness = await measureScreenshot(`theme-${moment.replaceAll(" ", "-")}.png`, `colors => {
            const counts = new Map();
            for (const color of colors) counts.set(color, (counts.get(color) ?? 0) + 1);
            const [[color]] = [...counts].sort((a, b) => b[1] - a[1]);
            return Math.max(color & 255, (color >> 8) & 255, (color >> 16) & 255);
        }`);
        if (brightness > 128) errors.push(`the page kept its light background, brightness ${brightness}`);
    } finally {
        await cdp.send("Page.removeScriptToEvaluateOnNewDocument", { identifier });
        await cdp.send("Emulation.setEmulatedMedia", { features: [] });
        await leave("webgpu");
    }
    const lines = cdp.logs.slice(start);
    errors.push(...lines.filter(line => FAILURE.test(line)));
    results.push({ page: label, colors: brightness, errors, console: lines });
    console.log(`[+${elapsed()}] ${errors.length ? "FAIL" : "ok  "} ${label} brightness=${brightness}`);
    for (const error of new Set(errors.map(error => error.split("\n")[0]))) console.log("     " + error);
}

async function deviceLoss() {
    logStep("(device loss)");
    const page = new URL(url);
    page.searchParams.set("backend", backend);
    page.searchParams.set("cranpose_lose_gpu_device", "1");
    const start = cdp.logs.length;
    await cdp.send("Page.navigate", { url: page.href });
    await cdp.until(`location.href === ${JSON.stringify(page.href)}
        && ['running', 'error'].includes(window.__cranposeAppState?.phase)`);
    const errors = [];
    const deadline = Date.now() + LOSS_WAIT_MS;
    // Pointer moves over the canvas keep frames coming for the drill.
    for (let step = 0; Date.now() < deadline; step++) {
        if (cdp.logs.slice(start).some(line => line.includes(RECOVERED))) break;
        await cdp.send("Input.dispatchMouseEvent", {
            type: "mouseMoved", x: 200 + (step % 40) * 10, y: 300 + (step % 7) * 20,
        });
        await pause(100);
    }
    if (!cdp.logs.slice(start).some(line => line.includes(RECOVERED))) {
        errors.push("the page did not open a new device after losing its device");
    }
    const phase = await cdp.evaluate("window.__cranposeAppState.phase");
    if (phase !== "running") errors.push(`the page stopped in phase ${phase}`);
    if (phase === "running") {
        await waitForSettledFrame(backend, {
            minQueues: backend === "webgpu" ? 2 : 0,
            requireRestoredDraw: backend === "gl",
        });
    }
    const colors = await waitForColors("device-loss.png", phase === "running");
    if (colors < MIN_COLORS) errors.push(`after the recovery the page drew ${colors} distinct colors`);
    await leave(backend);
    const lines = cdp.logs.slice(start);
    errors.push(...lines.filter(line => FAILURE.test(line) && !EXPECTED_LOSS.test(line)));
    results.push({ page: "(device loss)", colors, errors, console: lines });
    console.log(`[+${elapsed()}] ${errors.length ? "FAIL" : "ok  "} (device loss) colors=${colors}`);
    for (const error of new Set(errors.map(error => error.split("\n")[0]))) console.log("     " + error);
}

// Opens `query` on `pageBackend` and waits until it runs and drew.
async function open(query, pageBackend) {
    const page = new URL(url);
    page.search = query;
    page.searchParams.set("backend", pageBackend);
    await cdp.send("Page.navigate", { url: page.href });
    await cdp.until(`location.href === ${JSON.stringify(page.href)}
        && window.__cranposeAppState?.phase === 'running'`);
    await waitForSettledFrame(pageBackend);
}

async function leave(pageBackend = backend) {
    if (pageBackend === "webgpu") {
        try {
            await cdp.evaluate(`(async () => {
                const q = window.__smokeProbe?.queue;
                if (!q || typeof q.onSubmittedWorkDone !== "function") return;
                await Promise.race([
                    q.onSubmittedWorkDone().catch(() => {}),
                    new Promise(resolve => setTimeout(resolve, ${LEAVE_FLUSH_CAP_MS})),
                ]);
            })()`);
        } catch (_) {}
    }
    await cdp.send("Page.navigate", { url: "about:blank" });
    await cdp.until("location.href === 'about:blank' && document.readyState === 'complete'");
    // Two animation frames on about:blank let Chrome tear down the previous
    // document and deliver any trailing GPU console messages over CDP.
    await cdp.evaluate("new Promise(r => requestAnimationFrame(() => requestAnimationFrame(r)))");
}

// The page's screenshot as the mean color of each cell of a coarse grid.
async function cells() {
    const { data } = await cdp.send("Page.captureScreenshot", {
        format: "png",
        clip: { x: 0, y: 0, width: WIDTH, height: HEIGHT, scale: 0.25 },
    });
    return cdp.evaluate(`(async () => {
        const image = new Image();
        image.src = 'data:image/png;base64,${data}';
        await image.decode();
        const context = new OffscreenCanvas(16, 20).getContext('2d');
        context.drawImage(image, 0, 0, 16, 20);
        return [...context.getImageData(0, 0, 16, 20).data];
    })()`);
}

// The default page drawn on WebGL against the same page on WebGPU: the mean
// difference of their coarse pictures, and of the WebGL one turned upside
// down. A frame left upside down is far from WebGPU's and close to it turned.
async function sameAsWebGpu() {
    logStep("(orientation)");
    const start = cdp.logs.length;
    const errors = [];
    await open("", "gl");
    const gl = await cells();
    const adapter = await cdp.evaluate("navigator.gpu?.requestAdapter().then(adapter => !!adapter) ?? false");
    await leave("gl");
    if (!adapter) {
        console.log(`[+${elapsed()}] skip (orientation) Chrome offers no WebGPU adapter to compare with`);
        return;
    }
    await open("", "webgpu");
    const webgpu = await cells();
    await leave("webgpu");
    const rowBytes = 16 * 4;
    const turned = gl.map((_, index) => gl[(19 - Math.floor(index / rowBytes)) * rowBytes + (index % rowBytes)]);
    const difference = picture => picture.reduce((sum, value, index) => sum + Math.abs(value - webgpu[index]), 0) / picture.length;
    const [upright, upsideDown] = [difference(gl), difference(turned)];
    if (!(upright < 8 && upright * 2 < upsideDown)) {
        errors.push(`WebGL's default page differs from WebGPU's by ${upright.toFixed(1)} a channel, and by ${upsideDown.toFixed(1)} turned upside down`);
    }
    results.push({ page: "(orientation)", errors, console: cdp.logs.slice(start) });
    console.log(`[+${elapsed()}] ${errors.length ? "FAIL" : "ok  "} (orientation) difference ${upright.toFixed(1)}, upside down ${upsideDown.toFixed(1)}`);
    for (const error of errors) console.log("     " + error);
}

// A press at the middle of the counter page's Increment button, where the
// page shows it, counts once.
// An animated page's synchronous Frame 0 must commit on the first
// BeginMainFrame before Frame 1 draws and overwrites the canvas.
async function firstFrameCommitsBeforeFrameOne() {
    logStep("(first-frame-commit)");
    const start = cdp.logs.length;
    const errors = [];
    const { identifier } = await cdp.send("Page.addScriptToEvaluateOnNewDocument", {
        source: FIRST_FRAME_COMMIT_PROBE,
    });
    let summary = "";
    try {
        const tab = backend === "webgpu" ? "animations" : "gauntlet";
        await open(`tab=${tab}`, backend);
        const stats = await waitForFirstFrameCommitStats(cdp);
        errors.push(...validateFirstFrameCommitStats(stats, `(${backend} first-frame-commit)`));
        summary = `f0=${stats.frame0PresentsOutsideRaf} commitRaf=${stats.presentsInCommitRaf} after=${stats.presentsAfterCommitRaf}`;
        await leave();
    } catch (error) {
        errors.push(String(error));
    } finally {
        await cdp.send("Page.removeScriptToEvaluateOnNewDocument", { identifier });
    }
    errors.push(...cdp.logs.slice(start).filter(line => FAILURE.test(line)));
    results.push({ page: "(first-frame-commit)", errors, console: cdp.logs.slice(start) });
    console.log(`[+${elapsed()}] ${errors.length ? "FAIL" : "ok  "} (first-frame-commit) ${summary}`);
    for (const error of new Set(errors.map(error => error.split("\n")[0]))) console.log("     " + error);
}

// Opens the page with `probe` in it and checks what `read` finds there. The
// console may hold what `expected` matches.
async function firstScreenAheadOfTheApp(page, probe, read, { expected = /^$/, pageBackend = backend, query = "" } = {}) {
    logStep(page);
    const start = cdp.logs.length;
    const errors = [];
    const { identifier } = await cdp.send("Page.addScriptToEvaluateOnNewDocument", { source: probe });
    let found = {};
    try {
        await open(query, pageBackend);
        found = await read(errors);
        await leave();
    } finally {
        await cdp.send("Page.removeScriptToEvaluateOnNewDocument", { identifier });
    }
    errors.push(...cdp.logs.slice(start).filter(line => FAILURE.test(line) && !expected.test(line)));
    results.push({ page, errors, console: cdp.logs.slice(start) });
    const summary = Object.entries(found).map(([name, value]) => `${name}=${Array.isArray(value) ? value.length : value}`).join(" ");
    console.log(`[+${elapsed()}] ${errors.length ? "FAIL" : "ok  "} ${page} ${summary}`);
    for (const error of new Set(errors.map(error => error.split("\n")[0]))) console.log("     " + error);
}

async function firstScreenLinksAheadOfTheApp() {
    await firstScreenAheadOfTheApp("(first-screen-links)", FIRST_SCREEN_LINKS_PROBE, async errors => {
        const links = await firstScreenLinks(cdp);
        errors.push(...firstScreenLinkErrors(links));
        return links;
    });
}

// Leaves the records of a first screen that is not the recorded one.
async function leaveRecordsOfAnotherScreen() {
    const { identifier } = await cdp.send("Page.addScriptToEvaluateOnNewDocument", { source: FIRST_SCREEN_RECORDS_PROBE });
    await open("tab=counter", backend);
    await cdp.until("window.__firstScreenRecorded");
    await leave();
    await cdp.send("Page.removeScriptToEvaluateOnNewDocument", { identifier });
}

async function firstScreenObjectsAheadOfTheApp(firstStart) {
    if (firstStart === "updated") await leaveRecordsOfAnotherScreen();
    const start = cdp.logs.length;
    const late = firstStart === "lost-late";
    await firstScreenAheadOfTheApp(`(first-screen-objects${firstStart && `-${firstStart}`})`, firstScreenObjectsProbe(firstStart), async errors => {
        if (late) {
            await cdp.until("window.__firstScreenObjects.devices === 2");
            await waitForSettledFrame(backend, { minQueues: 2 });
            if (!cdp.logs.slice(start).some(line => line.includes(RECOVERED))) errors.push("the page does not tell of its lost device");
        }
        const objects = await firstScreenObjects(cdp);
        errors.push(...firstScreenObjectErrors(objects, firstStart));
        return objects;
    }, { expected: late ? EXPECTED_LOSS : new RegExp(DEVICE_REFUSAL) });
}

// An app that draws on WebGL, as no WebGPU device opens, leaves the browser's
// functions as they were.
async function firstScreenObjectsWithoutADevice() {
    await firstScreenAheadOfTheApp(`(first-screen-objects-${NO_DEVICE})`, firstScreenObjectsProbe(NO_DEVICE), async errors => {
        const objects = await firstScreenObjects(cdp);
        errors.push(...objects.answered.map(name => `the page still answers ${name}`));
        return objects;
    }, { expected: new RegExp(DEVICE_REFUSAL), pageBackend: "auto" });
    await cdp.send("Storage.clearDataForOrigin", { origin: new URL(url).origin, storageTypes: "local_storage" });
}

// The first frames outgrow their upload buffers and drop targets. Each size of a
// scene's page needs a depth of its own.
const DROPS = [
    { page: "(gpu-garbage)" },
    { page: "(gpu-garbage-resized)", query: "tab=room", sizes: [[900, 700], [1100, 760], [1000, 640]] },
];

async function droppedGpuMemoryIsFreed({ page, query, sizes = [] }) {
    await firstScreenAheadOfTheApp(page, GPU_GARBAGE_PROBE, async errors => {
        for (const [width, height] of sizes) {
            const afterDrawnSubmits = await cdp.evaluate("window.__smokeProbe.drawnSubmits");
            await cdp.send("Emulation.setDeviceMetricsOverride", { width, height, deviceScaleFactor: 1, mobile: false });
            await waitForSettledFrame(backend, { afterDrawnSubmits });
        }
        const garbage = await gpuGarbage(cdp);
        errors.push(...garbage.map(name => `the page dropped ${name} and did not destroy it`));
        return { garbage };
    }, { query });
    if (sizes.length) await cdp.send("Emulation.clearDeviceMetricsOverride");
}

async function pressCounts() {
    logStep("(press)");
    const start = cdp.logs.length;
    const errors = [];
    await open("tab=counter", backend);
    await cdp.until(ENABLE_MIRROR);
    const increment = `document.querySelector('[data-cranpose-node][aria-label="Increment"]')`;
    const count = `Number(document.querySelector('[data-cranpose-accessibility]').textContent.match(/Counter: (-?\\d+)/)[1])`;
    await cdp.until(`!!${increment}`);
    const [x, y, before] = await cdp.evaluate(`(() => {
        const rect = ${increment}.getBoundingClientRect();
        return [rect.left + rect.width / 2, rect.top + rect.height / 2, ${count}];
    })()`);
    for (const type of ["mouseMoved", "mousePressed", "mouseReleased"]) {
        await cdp.send("Input.dispatchMouseEvent", { type, x, y, button: "left", clickCount: 1 });
    }
    try {
        await cdp.until(`${count} === ${before + 1}`);
    } catch {
        errors.push(`a press on Increment at ${Math.round(x)}, ${Math.round(y)} left the count at ${await cdp.evaluate(count)}, from ${before}`);
    }
    await leave();
    errors.push(...cdp.logs.slice(start).filter(line => FAILURE.test(line)));
    results.push({ page: "(press)", errors, console: cdp.logs.slice(start) });
    console.log(`[+${elapsed()}] ${errors.length ? "FAIL" : "ok  "} (press)`);
    for (const error of new Set(errors.map(error => error.split("\n")[0]))) console.log("     " + error);
}

// On WebGPU, opening Liquid UI while its shaders compile in the background must
// draw placeholders without spinning redraws, then replace them once compiled.
// The compiles end when this check says so: a page that spins never comes to rest
// before that, however slow the machine is.
async function liquidPlaceholdersWhileCompiling() {
    logStep("(liquid-placeholders)");
    const start = cdp.logs.length;
    const errors = [];
    await open("", "webgpu");
    await cdp.until(ENABLE_MIRROR);
    const liquidTab = `[...document.querySelectorAll('[data-cranpose-node]')].find(n => (n.getAttribute('aria-label') || n.textContent || '').trim() === 'Liquid UI')`;
    await cdp.until(`!!(${liquidTab})`);
    await cdp.evaluate(`(() => {
        window.__heldPipelines = 0;
        window.__resolvedPipelines = 0;
        window.__submitsDuringCompile = 0;
        window.__compiling = false;
        window.__lastSubmitAt = performance.now();
        const release = new Promise(resolve => { window.__endCompiles = resolve; });
        const origAsync = GPUDevice.prototype.createRenderPipelineAsync;
        GPUDevice.prototype.createRenderPipelineAsync = function(desc) {
            const pending = origAsync.call(this, desc);
            const label = desc?.label || '';
            if (label.includes('RuntimeShader') || label.includes('Blur') || label.includes('Mean')) {
                window.__heldPipelines++;
                window.__compiling = true;
                return Promise.all([pending, release]).then(([pipe]) => {
                    window.__resolvedPipelines++;
                    if (window.__resolvedPipelines >= window.__heldPipelines) {
                        window.__compiling = false;
                        window.__drawnSubmitsAtResolve = window.__smokeProbe?.drawnSubmits ?? 0;
                    }
                    return pipe;
                });
            }
            return pending;
        };
        const origSubmit = GPUQueue.prototype.submit;
        GPUQueue.prototype.submit = function(commandBuffers) {
            if (window.__compiling) window.__submitsDuringCompile++;
            window.__lastSubmitAt = performance.now();
            return origSubmit.call(this, commandBuffers);
        };
    })()`);
    const [x, y] = await cdp.evaluate(`(() => {
        const rect = (${liquidTab}).getBoundingClientRect();
        return [rect.left + rect.width / 2, rect.top + rect.height / 2];
    })()`);
    for (const type of ["mouseMoved", "mousePressed", "mouseReleased"]) {
        await cdp.send("Input.dispatchMouseEvent", { type, x, y, button: "left", clickCount: 1 });
        // A hand rests on a tab before it presses it. A press that comes while the
        // hover still owes a frame hides a second frame of the opened tab.
        if (type === "mouseMoved") await pause(100);
    }
    await cdp.until("window.__heldPipelines > 0", 10000);
    try {
        await cdp.until("performance.now() - window.__lastSubmitAt > 500", 10000);
    } catch {
        errors.push("Liquid UI never came to rest while its shaders compiled");
    }
    const stubPng = (await cdp.send("Page.captureScreenshot", { format: "png" })).data;
    const during = await cdp.evaluate(`({
        held: window.__heldPipelines,
        resolved: window.__resolvedPipelines,
        submits: window.__submitsDuringCompile,
    })`);
    if (during.resolved > 0) errors.push(`${during.resolved} compiles ended before the check let them`);
    await cdp.evaluate("window.__endCompiles()");
    await cdp.until("window.__resolvedPipelines >= window.__heldPipelines", 10000);
    const afterDrawnSubmits = await cdp.evaluate("window.__drawnSubmitsAtResolve ?? 0");
    await waitForSettledFrame("webgpu", { afterDrawnSubmits });
    const finalPng = (await cdp.send("Page.captureScreenshot", { format: "png" })).data;
    const after = await cdp.evaluate(`({
        held: window.__heldPipelines,
        resolved: window.__resolvedPipelines,
        submits: window.__submitsDuringCompile,
    })`);
    await leave();
    if (stubPng === finalPng) errors.push("Liquid UI did not replace its placeholder frame after shaders compiled");
    errors.push(...cdp.logs.slice(start).filter(line => FAILURE.test(line)));
    results.push({ page: "(liquid-placeholders)", errors, console: cdp.logs.slice(start) });
    console.log(`[+${elapsed()}] ${errors.length ? "FAIL" : "ok  "} (liquid-placeholders) held=${during.held} submits=${during.submits} resolved=${after.resolved}`);
    for (const error of new Set(errors.map(error => error.split("\n")[0]))) console.log("     " + error);
}

// Scrolls every 3D Explainer section by 1 px with a frozen virtual clock and
// checks that y and y + 1 match pixel-for-pixel after the 1 px shift.
async function explainerScrollInvariant() {
    logStep("(explainer-scroll)");
    const start = cdp.logs.length;
    const errors = [];
    const scrollW = 700;
    const scrollH = 800;
    const clockHook = `(() => {
        window.__vTime = 1000.0;
        window.__clockFrozen = false;
        window.__appFrames = 0;
        window.__pendingPipelines = 0;
        const origRaf = window.requestAnimationFrame.bind(window);
        window.__origRaf = origRaf;
        Performance.prototype.now = function() { return window.__vTime; };
        try { Object.defineProperty(performance, "now", { value: () => window.__vTime, configurable: true }); } catch {}
        Date.now = () => Math.round(1764900000000 + window.__vTime);
        window.requestAnimationFrame = (cb) => origRaf(() => {
            if (!window.__clockFrozen) window.__vTime += 16.0;
            const out = cb(window.__vTime);
            window.__appFrames++;
            return out;
        });
        if (typeof GPUDevice !== "undefined" && GPUDevice.prototype.createRenderPipelineAsync) {
            const origAsync = GPUDevice.prototype.createRenderPipelineAsync;
            GPUDevice.prototype.createRenderPipelineAsync = function(desc) {
                window.__pendingPipelines++;
                return origAsync.call(this, desc).finally(() => { window.__pendingPipelines--; });
            };
        }
    })();`;
    const { identifier } = await cdp.send("Page.addScriptToEvaluateOnNewDocument", { source: clockHook });
    await cdp.send("Emulation.setDeviceMetricsOverride", {
        width: scrollW,
        height: scrollH,
        deviceScaleFactor: 1,
        mobile: false,
    });
    const waitPresent = () => cdp.evaluate("new Promise(r => window.__origRaf(() => window.__origRaf(r)))");
    const capture = async () => {
        const { data } = await cdp.send("Page.captureScreenshot", {
            format: "png",
            clip: { x: 0, y: 0, width: scrollW, height: scrollH, scale: 1 },
        });
        const png = Buffer.from(data, "base64");
        const b64 = await cdp.evaluate(`(async () => {
            const img = new Image();
            img.src = 'data:image/png;base64,${data}';
            await img.decode();
            const ctx = new OffscreenCanvas(${scrollW}, ${scrollH}).getContext('2d');
            ctx.drawImage(img, 0, 0);
            const bytes = ctx.getImageData(0, 0, ${scrollW}, ${scrollH}).data;
            let bin = "";
            for (let i = 0; i < bytes.length; i += 0x8000) bin += String.fromCharCode.apply(null, bytes.subarray(i, i + 0x8000));
            return btoa(bin);
        })()`);
        return { png, pixels: Buffer.from(b64, "base64") };
    };
    const cropStats = (buf, y0, ch) => {
        const colors = new Set();
        let nonFlat = 0;
        for (let y = y0; y < y0 + ch; y++) {
            for (let x = 0; x < scrollW; x++) {
                const i = (y * scrollW + x) * 4;
                if (colors.size < MIN_COLORS) {
                    colors.add((buf[i] << 16) | (buf[i + 1] << 8) | buf[i + 2]);
                }
                if (y > y0) {
                    const up = ((y - 1) * scrollW + x) * 4;
                    const dy = Math.max(
                        Math.abs(buf[i] - buf[up]),
                        Math.abs(buf[i + 1] - buf[up + 1]),
                        Math.abs(buf[i + 2] - buf[up + 2]),
                    );
                    if (dy > 8) nonFlat++;
                }
            }
        }
        return { colors: colors.size, nonFlat };
    };
    const diffShift = (a, b, y0, ch) => {
        let diff = 0, maxD = 0;
        const samples = [];
        for (let y = y0; y < y0 + ch; y++) {
            const yb = y - 1;
            for (let x = 0; x < scrollW; x++) {
                const ia = (y * scrollW + x) * 4;
                const ib = (yb * scrollW + x) * 4;
                const d = Math.max(
                    Math.abs(a[ia] - b[ib]),
                    Math.abs(a[ia + 1] - b[ib + 1]),
                    Math.abs(a[ia + 2] - b[ib + 2]),
                );
                if (d > 0) {
                    diff++;
                    if (d > maxD) maxD = d;
                    if (samples.length < 4) {
                        samples.push(`(${x},${y})[${a[ia]},${a[ia + 1]},${a[ia + 2]}->${b[ib]},${b[ib + 1]},${b[ib + 2]}]`);
                    }
                }
            }
        }
        return { diff, maxD, samples };
    };
    try {
        await open("tab=explainer", backend);
        await cdp.until("window.__appFrames >= 3", FIRST_DRAW_WAIT_MS);
        // The GPU paints the first section's oil in bands between the frames, and
        // the page asks for frames until the picture is whole. A frozen clock
        // would stop the bands.
        await cdp.evaluate(`(async () => {
            let seen = -1;
            for (let still = 0, turn = 0; still < 3 && turn < ${FIRST_DRAW_WAIT_MS / 100}; turn++) {
                still = seen === window.__appFrames ? still + 1 : 0;
                seen = window.__appFrames;
                await new Promise(resolve => setTimeout(resolve, 100));
            }
        })()`);
        await cdp.evaluate("window.__clockFrozen = true;");
        await waitPresent();
        const { pixels: init } = await capture();
        let headerH = -1;
        for (let y = 45; y < 140; y++) {
            const i = (y * scrollW + 8) * 4;
            if (init[i] + init[i + 1] + init[i + 2] > 180) {
                headerH = y;
                break;
            }
        }
        if (headerH < 0) {
            errors.push("explainer header was not rendered before scroll checks");
            headerH = 95;
        }
        const stageH = scrollH - headerH;
        let curY = 0;
        const scrollTo = async target => {
            let rem = Math.round(target) - curY;
            let before = await cdp.evaluate("window.__appFrames");
            while (rem !== 0) {
                const step = Math.sign(rem) * Math.min(Math.abs(rem), 120);
                if (Math.abs(rem) === Math.abs(step)) {
                    before = await cdp.evaluate("window.__appFrames");
                }
                await cdp.send("Input.dispatchMouseEvent", {
                    type: "mouseWheel",
                    x: 4,
                    y: 400,
                    deltaX: 0,
                    deltaY: step,
                });
                rem -= step;
                if (rem !== 0) await pause(12);
            }
            curY = Math.round(target);
            await cdp.until(`window.__appFrames > ${before}`, FIRST_DRAW_WAIT_MS);
            await waitPresent();
        };
        const cases = [
            { name: "stamps", y: Math.round(1.0 * stageH) + 20, y0: headerH + 4, ch: stageH - 96 },
            { name: "silk", y: Math.round(3.6 * stageH) + 20, y0: headerH + 4, ch: stageH - 96 },
            { name: "how", y: Math.round(6.2 * stageH) + 20, y0: headerH + 4, ch: stageH - 96 },
            { name: "melt", y: Math.round(8.7 * stageH) + 20, y0: headerH + 4, ch: stageH - 96 },
            { name: "lamp", y: Math.round(10.6 * stageH) + 20, y0: headerH + 4, ch: stageH - 96 },
            { name: "pool", y: Math.round(11.6 * stageH) + 20, y0: headerH + 4, ch: stageH - 96 },
            { name: "page", y: Math.round(12.6 * stageH) - 21, y0: headerH + 26, ch: stageH - 102 },
        ];
        for (const section of cases) {
            logStep(`(explainer-scroll:${section.name})`);
            await cdp.evaluate("window.__clockFrozen = false;");
            await scrollTo(section.y);
            await pause(400);
            if (backend === "webgpu") {
                await cdp.until("window.__pendingPipelines === 0", FIRST_DRAW_WAIT_MS);
            }
            await cdp.evaluate("window.__clockFrozen = true;");
            await waitPresent();
            const before = await capture();
            const stats = cropStats(before.pixels, section.y0, section.ch);
            if (stats.colors < MIN_COLORS || stats.nonFlat < 500) {
                errors.push(`${section.name} did not render visible content (colors=${stats.colors}, nonFlat=${stats.nonFlat})`);
                continue;
            }
            await scrollTo(section.y + 1);
            const after = await capture();
            const { diff, maxD, samples } = diffShift(before.pixels, after.pixels, section.y0, section.ch);
            if (diff > 0) {
                // Whether a second look at the same frame agrees with the first
                // tells a picture that settles late from one that depends on
                // the scroll.
                const { pixels: later } = await capture();
                const settled = diffShift(before.pixels, later, section.y0, section.ch).diff;
                const clock = await cdp.evaluate("window.__vTime");
                writeFileSync(join(output, `scroll-${section.name}-before.png`), before.png);
                writeFileSync(join(output, `scroll-${section.name}-after.png`), after.png);
                errors.push(`${section.name} crawled on 1 px scroll at ${clock} ms: ${diff} px differ, ${settled} on a second look (max ${maxD}; ${samples.join(" ")})`);
            }
        }
        await leave();
    } finally {
        await cdp.send("Page.removeScriptToEvaluateOnNewDocument", { identifier });
        await cdp.send("Emulation.clearDeviceMetricsOverride");
    }
    errors.push(...cdp.logs.slice(start).filter(line => FAILURE.test(line)));
    results.push({ page: "(explainer-scroll)", errors, console: cdp.logs.slice(start) });
    console.log(`[+${elapsed()}] ${errors.length ? "FAIL" : "ok  "} (explainer-scroll)`);
    for (const error of new Set(errors.map(error => error.split("\n")[0]))) console.log("     " + error);
}

// Verifies that cached layers waiting on a parallel WebGL2 link redraw once
// Queue::submit or render_pipeline_is_ready finishes that link before
// Device::read_program_links runs.
async function backroomsParallelLinkLanding() {
    logStep("(backrooms-parallel-links)");
    const start = cdp.logs.length;
    const errors = [];
    const hasParallel = await cdp.evaluate(`(() => {
        const gl = new OffscreenCanvas(1, 1).getContext("webgl2");
        return Boolean(gl && gl.getExtension("KHR_parallel_shader_compile"));
    })()`);
    if (!hasParallel) {
        console.log("skip (backrooms-parallel-links) no KHR_parallel_shader_compile");
        return;
    }
    const viewW = 1280;
    const viewH = 800;
    const linkHook = `(() => {
        const COMPLETION_STATUS_KHR = 0x91B1;
        const LINK_STATUS = 0x8B82;
        window.__deferredLinks = 0;
        const origGetContext = HTMLCanvasElement.prototype.getContext;
        HTMLCanvasElement.prototype.getContext = function(type, opts) {
            const ctx = origGetContext.call(this, type, opts);
            if (ctx && type === "webgl2" && !ctx.__parallelLinkHooked) {
                ctx.__parallelLinkHooked = true;
                ctx.getExtension("KHR_parallel_shader_compile");
                const linkedAt = new WeakMap();
                let gpuSyncedAt = 0;
                const origLink = ctx.linkProgram.bind(ctx);
                ctx.linkProgram = function(program) {
                    linkedAt.set(program, performance.now());
                    return origLink(program);
                };
                const origGetPP = ctx.getProgramParameter.bind(ctx);
                ctx.getProgramParameter = function(program, pname) {
                    if (pname === LINK_STATUS) {
                        gpuSyncedAt = performance.now();
                        return origGetPP(program, pname);
                    }
                    if (pname === COMPLETION_STATUS_KHR) {
                        const t0 = linkedAt.get(program) ?? 0;
                        if (gpuSyncedAt >= t0 || performance.now() - t0 >= 150) {
                            return origGetPP(program, pname);
                        }
                        window.__deferredLinks++;
                        return false;
                    }
                    return origGetPP(program, pname);
                };
            }
            return ctx;
        };
    })();`;
    const { identifier } = await cdp.send("Page.addScriptToEvaluateOnNewDocument", { source: linkHook });
    await cdp.send("Emulation.setDeviceMetricsOverride", {
        width: viewW,
        height: viewH,
        deviceScaleFactor: 1,
        mobile: false,
    });
    let redPixels = 0;
    let deferredLinks = 0;
    try {
        await open("tab=backrooms", backend);
        try {
            await cdp.until("window.__deferredLinks > 0 && window.__smokeProbe.pendingLinks.size === 0", 4000);
        } catch (_) {}
        await cdp.evaluate("new Promise(r => requestAnimationFrame(() => requestAnimationFrame(r)))");
        deferredLinks = await cdp.evaluate("window.__deferredLinks || 0");
        const { data } = await cdp.send("Page.captureScreenshot", {
            format: "png",
            clip: { x: 0, y: 0, width: viewW, height: viewH, scale: 1 },
        });
        redPixels = await cdp.evaluate(`(async () => {
            const img = new Image();
            img.src = 'data:image/png;base64,${data}';
            await img.decode();
            const ctx = new OffscreenCanvas(${viewW}, ${viewH}).getContext('2d');
            ctx.drawImage(img, 0, 0);
            const bytes = ctx.getImageData(0, 360, 120, 220).data;
            let count = 0;
            for (let i = 0; i < bytes.length; i += 4) {
                if (bytes[i] - bytes[i + 1] > 25) count++;
            }
            return count;
        })()`);
        if (deferredLinks === 0) {
            errors.push("parallel link hook intercepted no COMPLETION_STATUS_KHR checks");
        }
        if (redPixels < 1000) {
            errors.push(`Backrooms Room 1 left-wall text stayed missing after parallel link (${redPixels} red px, expected >= 1000)`);
        }
        await leave();
    } finally {
        await cdp.send("Page.removeScriptToEvaluateOnNewDocument", { identifier });
        await cdp.send("Emulation.clearDeviceMetricsOverride");
    }
    errors.push(...cdp.logs.slice(start).filter(line => FAILURE.test(line)));
    results.push({ page: "(backrooms-parallel-links)", errors, console: cdp.logs.slice(start) });
    console.log(`[+${elapsed()}] ${errors.length ? "FAIL" : "ok  "} (backrooms-parallel-links) deferred=${deferredLinks} redPx=${redPixels}`);
    for (const error of new Set(errors.map(error => error.split("\n")[0]))) console.log("     " + error);
}

// On WebGPU, verifies the async submit-validation lifecycle through public
// browser entry points: (1) partial-repaint reuse (`loadOp === "load"`)
// survives a deferred commit, (2) pending validation is bounded and settles
// cleanly while idle without spurious redraws, and (3) a real submit validation
// failure while idle triggers an automatic recovery redraw without user input.
async function deferredSubmitLifecycle() {
    logStep("(deferred-submit)");
    const start = cdp.logs.length;
    const errors = [];
    const perfSubjects = [
        ["cranpose", "Cranpose", 180],
        ["egui", "egui", 120],
        ["web", "Web", 60],
        ["slint", "Slint", 36],
    ];
    const perfSummary = Object.fromEntries(
        perfSubjects.map(([n, , fps]) => [n, { fps, cpu_ms_per_frame: Number((600 / fps).toFixed(1)) }])
    );
    const perfLegs = perfSubjects.flatMap(([n, , fps]) => {
        const frameMs = [];
        for (let t = 400; t < 4000; t += 1000 / fps) frameMs.push(Number(t.toFixed(1)));
        return [
            { subject: n, start: "second", frame_ms: frameMs },
            { subject: n, start: "first", frame_ms: frameMs },
        ];
    });
    const perfFiles = {};
    const perfRuns = ["Apple M3 Pro", "Linux UHD", "Mate 20 X", "TV Stick", "iPhone 17", "Galaxy Tab"].map((device, i) => {
        const file = `runs/f-${i}.json`;
        perfFiles[file] = JSON.stringify({
            scenarios: [{ scenario: "gauntlet", extras: `--ei tier ${11 + i}`, legs: perfLegs }],
        });
        return {
            file,
            kind: "frameworks",
            started_at: `2026-12-0${i + 1}T00:00:00+00:00`,
            device,
            main: `aaaaaaa${i}`,
            protocol: { run_s: 4, starts: ["first", "second"] },
            subjects: perfSubjects.map(([name, label]) => ({ name, label })),
            scenarios: { gauntlet: { legs: 2, starts: { first: { summary: perfSummary }, second: { summary: perfSummary } } } },
        };
    });
    perfFiles["index.json"] = JSON.stringify({ runs: perfRuns });

    const hook = `(() => {
        const prefix = "https://raw.githubusercontent.com/samoylenkodmitry/Cranpose/perf-data/";
        const files = ${JSON.stringify(perfFiles)};
        const origFetch = window.fetch.bind(window);
        window.fetch = (input, init) => {
            const href = typeof input === "string" ? input : input?.url ?? "";
            if (href.startsWith(prefix)) {
                const key = href.slice(prefix.length);
                return Promise.resolve(
                    Object.prototype.hasOwnProperty.call(files, key)
                        ? new Response(files[key], { status: 200, headers: { "Content-Type": "application/json" } })
                        : new Response("", { status: 404 })
                );
            }
            return origFetch(input, init);
        };
        if (typeof GPUCanvasContext === "undefined") return;
        const state = {
            canvasW: 0,
            canvasH: 0,
            lastCanvasTex: null,
            scopeDepth: 0,
            pushScopes: 0,
            popScopes: 0,
            popScopesResolved: 0,
            capturedErrors: 0,
            submits: 0,
            getCurrentCount: 0,
            submitsWhileFull: 0,
            getCurrentWhileFull: 0,
            offscreenPasses: 0,
            holdPops: false,
            heldReleases: [],
            trackSeq: false,
            seq: [],
            destroyNextScopedOutput: false,
            destroyedCount: 0,
            submitAtDestroy: 0,
        };
        window.__deferred = state;
        window.__releaseDeferredPops = () => {
            state.holdPops = false;
            const list = state.heldReleases.splice(0);
            for (const release of list) release();
        };
        const viewSize = new WeakMap();
        const origGetCurrent = GPUCanvasContext.prototype.getCurrentTexture;
        GPUCanvasContext.prototype.getCurrentTexture = function() {
            state.getCurrentCount++;
            if (state.heldReleases.length >= 12) state.getCurrentWhileFull++;
            const tex = origGetCurrent.call(this);
            if (tex) {
                state.lastCanvasTex = tex;
                state.canvasW = tex.width;
                state.canvasH = tex.height;
            }
            return tex;
        };
        const origCreateView = GPUTexture.prototype.createView;
        GPUTexture.prototype.createView = function(desc) {
            const view = origCreateView.call(this, desc);
            viewSize.set(view, [this.width, this.height]);
            return view;
        };
        const origBeginPass = GPUCommandEncoder.prototype.beginRenderPass;
        GPUCommandEncoder.prototype.beginRenderPass = function(desc) {
            const att = desc?.colorAttachments?.[0];
            const size = att?.view ? viewSize.get(att.view) : null;
            if (size && state.canvasW > 0) {
                const isCanvas = size[0] === state.canvasW && size[1] === state.canvasH;
                if (isCanvas) {
                    if (state.trackSeq) state.seq.push(att.loadOp);
                } else {
                    state.offscreenPasses++;
                }
            }
            return origBeginPass.call(this, desc);
        };
        const origPush = GPUDevice.prototype.pushErrorScope;
        GPUDevice.prototype.pushErrorScope = function(filter) {
            state.scopeDepth++;
            state.pushScopes++;
            return origPush.call(this, filter);
        };
        const origPop = GPUDevice.prototype.popErrorScope;
        GPUDevice.prototype.popErrorScope = function() {
            state.scopeDepth = Math.max(0, state.scopeDepth - 1);
            state.popScopes++;
            if (state.trackSeq) state.seq.push("pop");
            const raw = origPop.call(this);
            const gated = state.holdPops
                ? new Promise(resolve => {
                    state.heldReleases.push(() => raw.then(resolve));
                })
                : raw;
            return gated.then(err => {
                state.popScopesResolved++;
                if (err) state.capturedErrors++;
                return err;
            });
        };
        const origSubmit = GPUQueue.prototype.submit;
        GPUQueue.prototype.submit = function(commandBuffers) {
            state.submits++;
            if (state.heldReleases.length >= 12) state.submitsWhileFull++;
            if (state.destroyNextScopedOutput && state.scopeDepth > 0 && state.lastCanvasTex) {
                state.destroyNextScopedOutput = false;
                state.destroyedCount++;
                state.submitAtDestroy = state.submits;
                state.lastCanvasTex.destroy();
            }
            return origSubmit.call(this, commandBuffers);
        };
    })();`;
    const { identifier } = await cdp.send("Page.addScriptToEvaluateOnNewDocument", { source: hook });
    const EXPECTED_SUBMIT_FAILURE =
        /\[gpu-device\] submitted wgpu error #1:|\[Texture.*\] used in submit while destroyed/;
    const waitIdle = async () => {
        let last = await cdp.evaluate("window.__deferred.submits");
        const deadline = Date.now() + 4000;
        while (Date.now() < deadline) {
            await pause(250);
            const now = await cdp.evaluate("window.__deferred.submits");
            if (now === last) return now;
            last = now;
        }
        return last;
    };
    const screenshotHash = async () => {
        const shot = await cdp.send("Page.captureScreenshot", { format: "png" });
        return createHash("sha256").update(Buffer.from(shot.data, "base64")).digest("hex");
    };
    let summary = "";
    try {
        // 1) Partial-repaint reuse + idle cache reuse on Performance tab hover:
        //    Hold popErrorScope while hovering so a staged cache write stays
        //    uncommitted: a second hover pass while still held must miss and
        //    re-stage (`stillHeld.popsDelta > 0`), releasing while idle must
        //    settle with zero extra submits, and repeating the same hover
        //    afterward must draw (`submitsDelta > 0`) with zero offscreen
        //    re-builds and zero new scoped cache writes, plus `load` partial
        //    repaint reuse.
        await cdp.send("Emulation.setDeviceMetricsOverride", {
            width: 390,
            height: 844,
            deviceScaleFactor: 2,
            mobile: true,
        });
        await open("tab=performance", "webgpu");
        await waitIdle();
        const hitA = { x: 4, y: 200 };
        await cdp.send("Input.dispatchMouseEvent", { type: "mouseMoved", x: hitA.x, y: hitA.y });
        await waitIdle();
        await cdp.evaluate("window.__deferred.holdPops = true; window.__deferred.offscreenPasses = 0;");
        const popsBeforeIdleCache = await cdp.evaluate("window.__deferred.popScopes");
        let hoverPoint = null;
        for (const y of [280, 300, 318, 336, 354, 372, 396]) {
            const beforeSubmits = await cdp.evaluate("window.__deferred.submits");
            await cdp.send("Input.dispatchMouseEvent", { type: "mouseMoved", x: 90, y });
            await waitIdle();
            const afterSubmits = await cdp.evaluate("window.__deferred.submits");
            if (afterSubmits > beforeSubmits) {
                hoverPoint = { x: 90, y };
                break;
            }
        }
        let hitB = null;
        let lastTarget = hoverPoint;
        if (hoverPoint) {
            for (let attempt = 0; attempt < 12; attempt++) {
                const staged = await cdp.evaluate(
                    `window.__deferred.popScopes > ${popsBeforeIdleCache} && window.__deferred.offscreenPasses > 0`
                );
                if (staged) {
                    hitB = hoverPoint;
                    break;
                }
                const target = attempt % 2 === 0 ? hitA : hoverPoint;
                lastTarget = target;
                await cdp.send("Input.dispatchMouseEvent", { type: "mouseMoved", x: target.x, y: target.y });
                await waitIdle();
            }
        }
        let idleReuse = { offscreenPasses: -1 };
        if (!hitB) {
            errors.push("initial mobile performance hover triggered no deferred offscreen pop");
            await cdp.evaluate("window.__releaseDeferredPops();");
            await pause(300);
        } else {
            // Start from the endpoint the cursor is not already on so neither
            // transition is coalesced into a no-op mouseMoved event.
            const first = lastTarget === hitA ? hitB : hitA;
            const second = lastTarget;
            await cdp.evaluate("window.__deferred.offscreenPasses = 0;");
            const beforeStillHeld = await cdp.evaluate("({ pops: window.__deferred.popScopes, submits: window.__deferred.submits })");
            await cdp.send("Input.dispatchMouseEvent", { type: "mouseMoved", x: first.x, y: first.y });
            await pause(100);
            await cdp.send("Input.dispatchMouseEvent", { type: "mouseMoved", x: second.x, y: second.y });
            await waitIdle();
            const stillHeld = await cdp.evaluate(`({
                submitsDelta: window.__deferred.submits - ${beforeStillHeld.submits},
                popsDelta: window.__deferred.popScopes - ${beforeStillHeld.pops},
                offscreenPasses: window.__deferred.offscreenPasses,
                held: window.__deferred.heldReleases.length,
                submitsBeforeRelease: window.__deferred.submits,
            })`);
            if (stillHeld.popsDelta === 0 || stillHeld.offscreenPasses === 0) {
                errors.push(
                    `held hover did not re-stage uncommitted cache entries before release (pops=${stillHeld.popsDelta}, offscreen=${stillHeld.offscreenPasses}, held=${stillHeld.held}, hit=${hitB.x},${hitB.y})`
                );
            }
            await cdp.evaluate("window.__releaseDeferredPops();");
            await pause(300);
            const afterIdleSettle = await cdp.evaluate("({ submits: window.__deferred.submits })");
            if (afterIdleSettle.submits !== stillHeld.submitsBeforeRelease) {
                errors.push(
                    `successful idle settlement spun ${afterIdleSettle.submits - stillHeld.submitsBeforeRelease} extra submit(s)`
                );
            }
            await cdp.evaluate("window.__deferred.offscreenPasses = 0;");
            const beforeReuse = await cdp.evaluate("({ pops: window.__deferred.popScopes, submits: window.__deferred.submits })");
            await cdp.send("Input.dispatchMouseEvent", { type: "mouseMoved", x: first.x, y: first.y });
            await pause(100);
            await cdp.send("Input.dispatchMouseEvent", { type: "mouseMoved", x: second.x, y: second.y });
            await waitIdle();
            idleReuse = await cdp.evaluate(`({
                submitsDelta: window.__deferred.submits - ${beforeReuse.submits},
                popsDelta: window.__deferred.popScopes - ${beforeReuse.pops},
                offscreenPasses: window.__deferred.offscreenPasses,
            })`);
            if (idleReuse.submitsDelta === 0) {
                errors.push(`idle-cache-reuse hover triggered no repaint frame (hit=${hitB.x},${hitB.y})`);
            }
            if (idleReuse.popsDelta > 0 || idleReuse.offscreenPasses > 0) {
                errors.push(
                    `idle-settled cache was not reused on follow-up hover (submits=${idleReuse.submitsDelta}, pops=${idleReuse.popsDelta}, offscreenPasses=${idleReuse.offscreenPasses})`
                );
            }
        }
        // Partial-repaint reuse survives a deferred commit across further hover motion.
        await cdp.evaluate("window.__deferred.seq = []; window.__deferred.trackSeq = true;");
        for (let step = 0; step < 18; step++) {
            await cdp.send("Input.dispatchMouseEvent", {
                type: "mouseMoved",
                x: 80 + (step % 6) * 45,
                y: 260 + Math.floor(step / 6) * 80,
            });
            await pause(45);
        }
        await pause(150);
        const seq = await cdp.evaluate("(() => { window.__deferred.trackSeq = false; return window.__deferred.seq; })()");
        const lastPop = seq.lastIndexOf("pop");
        const nextAfterPop = lastPop >= 0
            ? seq.slice(lastPop + 1).find(entry => entry === "load" || entry === "clear")
            : seq.find(entry => entry === "load");
        if (nextAfterPop !== "load") {
            errors.push(`partial-repaint reuse was lost after deferred commit (next pass was ${nextAfterPop ?? "none"}, seq=${seq.join(",")})`);
        }
        await leave();

        // 2) Queue overflow deferral + automatic idle recovery on Guide tab:
        //    Fill all 4 pending validation slots (12 scopes), then send more wheel
        //    scrolls strictly while full. Zero unvalidated submits and zero surface
        //    acquires may occur while full; releasing pops while idle must draw the
        //    deferred newest frame and visibly update the canvas pixels.
        const viewW = 1280;
        const viewH = 800;
        await cdp.send("Emulation.setDeviceMetricsOverride", {
            width: viewW,
            height: viewH,
            deviceScaleFactor: 1,
            mobile: false,
        });
        await open("tab=guide", "webgpu");
        await waitIdle();
        await cdp.evaluate("window.__deferred.holdPops = true;");
        const popsBeforeOverflow = await cdp.evaluate("window.__deferred.popScopes");
        for (let i = 0; i < 16; i++) {
            const heldLen = await cdp.evaluate("window.__deferred.heldReleases.length");
            if (heldLen >= 12) break;
            await cdp.send("Input.dispatchMouseEvent", {
                type: "mouseWheel",
                x: Math.round(viewW / 2),
                y: Math.round(viewH / 2),
                deltaX: 0,
                deltaY: 240,
            });
            await pause(55);
        }
        await waitIdle();
        const atFull = await cdp.evaluate(`(() => {
            window.__deferred.submitsWhileFull = 0;
            window.__deferred.getCurrentWhileFull = 0;
            return {
                heldLen: window.__deferred.heldReleases.length,
                popsDelta: window.__deferred.popScopes - ${popsBeforeOverflow},
                submits: window.__deferred.submits,
                pops: window.__deferred.popScopes,
            };
        })()`);
        let overflowRecoveredSubmits = 0;
        let overflowPixelChanged = false;
        let overflowColors = 0;
        if (atFull.heldLen < 12) {
            await cdp.evaluate("window.__releaseDeferredPops();");
            errors.push(`scroll burst did not fill all 4 validation slots (held=${atFull.heldLen}/12)`);
        } else {
            if (atFull.popsDelta > 12) {
                errors.push(`pending validation queue exceeded 4 slots (${atFull.popsDelta} scopes > 12)`);
            }
            const hashWhileFull = await screenshotHash();
            for (let i = 0; i < 3; i++) {
                await cdp.send("Input.dispatchMouseEvent", {
                    type: "mouseWheel",
                    x: Math.round(viewW / 2),
                    y: Math.round(viewH / 2),
                    deltaX: 0,
                    deltaY: 420,
                });
                await pause(60);
            }
            await pause(250);
            const duringOverflow = await cdp.evaluate(`({
                popsExtra: window.__deferred.popScopes - ${atFull.pops},
                submitsWhileFull: window.__deferred.submitsWhileFull,
                getCurrentWhileFull: window.__deferred.getCurrentWhileFull,
                submitsBeforeRelease: window.__deferred.submits,
            })`);
            if (duringOverflow.popsExtra > 0) {
                errors.push(`overflow pushed ${duringOverflow.popsExtra} extra error scopes past the 4-slot cap`);
            }
            if (duringOverflow.submitsWhileFull > 0) {
                errors.push(
                    `overflow submitted ${duringOverflow.submitsWhileFull} unvalidated frame(s) while validation queue was full`
                );
            }
            if (duringOverflow.getCurrentWhileFull > 0) {
                errors.push(
                    `overflow acquired ${duringOverflow.getCurrentWhileFull} canvas texture(s) while validation queue was full`
                );
            }
            await cdp.evaluate("window.__releaseDeferredPops();");
            try {
                await cdp.until(`window.__deferred.submits > ${duringOverflow.submitsBeforeRelease}`, 3000);
            } catch {
                // Reported below with exact counters.
            }
            await waitIdle();
            const afterOverflowRelease = await cdp.evaluate("window.__deferred.submits");
            overflowRecoveredSubmits = afterOverflowRelease - duringOverflow.submitsBeforeRelease;
            if (overflowRecoveredSubmits <= 0) {
                errors.push("releasing full validation queue while idle did not draw the deferred newest frame");
            }
            const hashAfterOverflow = await screenshotHash();
            overflowPixelChanged = hashAfterOverflow !== hashWhileFull;
            if (!overflowPixelChanged) {
                errors.push("canvas pixels did not update to the deferred scroll position after overflow recovery");
            }
            overflowColors = await distinctColors("deferred-overflow.png");
            if (overflowColors < MIN_COLORS) {
                errors.push(`canvas stayed blank after overflow recovery (${overflowColors} distinct colors)`);
            }
        }

        logStep("(deferred-submit:recovery)");
        // 4) Real submit validation failure while idle (after queue overflow too)
        //    triggers automatic recovery redraw and valid rendered pixels.
        await cdp.evaluate("window.__deferred.holdPops = true; window.__deferred.destroyNextScopedOutput = true;");
        for (let i = 0; i < 16; i++) {
            await cdp.send("Input.dispatchMouseEvent", {
                type: "mouseWheel",
                x: Math.round(viewW / 2),
                y: Math.round(viewH / 2),
                deltaX: 0,
                deltaY: 260,
            });
            await pause(60);
            const st = await cdp.evaluate("({ d: window.__deferred.destroyedCount, h: window.__deferred.heldReleases.length })");
            if (st.d > 0 && st.h >= 12) break;
        }
        await waitIdle();
        const failInfo = await cdp.evaluate(`({
            destroyed: window.__deferred.destroyedCount,
            submitsBeforeRelease: window.__deferred.submits,
        })`);
        let recoveredSubmits = 0;
        let recoveredColors = 0;
        if (failInfo.destroyed === 0) {
            await cdp.evaluate("window.__releaseDeferredPops();");
            errors.push("injected destroyed output texture did not trigger on a scoped submission");
        } else {
            await cdp.evaluate("window.__releaseDeferredPops();");
            try {
                await cdp.until(
                    `window.__deferred.capturedErrors >= 1 && window.__deferred.submits > ${failInfo.submitsBeforeRelease}`,
                    3000
                );
            } catch {
                // Reported below with exact counters.
            }
            await pause(300);
            const afterFail = await cdp.evaluate(`({
                capturedErrors: window.__deferred.capturedErrors,
                submits: window.__deferred.submits,
            })`);
            recoveredSubmits = afterFail.submits - failInfo.submitsBeforeRelease;
            if (afterFail.capturedErrors === 0) {
                errors.push("destroyed output texture produced no captured validation error");
            }
            if (recoveredSubmits <= 0) {
                errors.push("captured submit failure while idle scheduled no recovery redraw");
            }
            recoveredColors = await distinctColors("deferred-recovery.png");
            if (recoveredColors < MIN_COLORS) {
                errors.push(`canvas stayed blank after idle recovery (${recoveredColors} distinct colors)`);
            }
        }
        summary = `afterPop=${nextAfterPop ?? "none"} idleReuseOffscreen=${idleReuse.offscreenPasses} overflowSubmits=${overflowRecoveredSubmits} overflowChanged=${overflowPixelChanged} recoveredSubmits=${recoveredSubmits} colors=${recoveredColors}`;
        await leave();
    } finally {
        await cdp.send("Page.removeScriptToEvaluateOnNewDocument", { identifier });
        await cdp.send("Emulation.clearDeviceMetricsOverride");
    }
    const lines = cdp.logs.slice(start);
    errors.push(...lines.filter(line => FAILURE.test(line) && !EXPECTED_SUBMIT_FAILURE.test(line)));
    results.push({ page: "(deferred-submit)", errors, console: lines });
    console.log(`[+${elapsed()}] ${errors.length ? "FAIL" : "ok  "} (deferred-submit) ${summary}`);
    for (const error of new Set(errors.map(error => error.split("\n")[0]))) console.log("     " + error);
}


// On WebGL2, opening the text selection menu and dragging a selection handle
// for the loupe on a tab with no cranpose-liquid widgets must still draw from
// prebuilt GLSL templates (zero [runtime-shader-fallback] warnings).
async function textSelectionMenuAndLoupe() {
    logStep("(text-selection-menu-loupe)");
    const start = cdp.logs.length;
    const errors = [];
    await open("tab=text-input", backend);
    await cdp.until(ENABLE_MIRROR);
    const fieldSel = `[data-cranpose-node][aria-label="Basic text field"]`;
    await cdp.until(`!!document.querySelector('${fieldSel}')`);
    await waitForSettledFrame(backend);
    const rect = await cdp.evaluate(`(() => {
        const r = document.querySelector('${fieldSel}').getBoundingClientRect();
        return { left: r.left, top: r.top, width: r.width, height: r.height };
    })()`);
    // Band covering the SelectionEnd lollipop dot below the text baseline, wide
    // enough for any font metric. Comparing before vs after selection locates
    // the dot directly without hardcoding a word width.
    const dotClip = {
        x: Math.round(rect.left),
        y: Math.round(rect.top + rect.height - 8),
        width: Math.min(240, Math.round(rect.width)),
        height: 36,
        scale: 1,
    };
    const beforeDot = (await cdp.send("Page.captureScreenshot", { format: "png", clip: dotClip })).data;
    const pressX = Math.round(rect.left + 28);
    const pressY = Math.round(rect.top + rect.height * 0.5);
    const item = label => `[...document.querySelectorAll('[data-cranpose-node]')].find(n => (n.getAttribute('aria-label') || n.textContent || '').trim() === '${label}')`;
    const copyBtn = item("Copy");
    // A long press on "Type here..." selects a word, and its end opens LiquidTextMenu.
    // Hold the touch until the field shows the selection, so slow frames cannot lift it too early.
    const selected = `(document.querySelector('${fieldSel}').getAttribute('data-cranpose-selection') || '0:0')
        .split(':').reduce((anchor, focus) => anchor !== focus)`;
    await cdp.send("Input.dispatchTouchEvent", {
        type: "touchStart",
        touchPoints: [{ x: pressX, y: pressY, id: 1 }],
    });
    try {
        await cdp.until(selected, 4000);
    } catch {
        errors.push(`long-press on Basic text field at (${pressX}, ${pressY}) selected no word`);
    }
    await cdp.send("Input.dispatchTouchEvent", {
        type: "touchEnd",
        touchPoints: [],
    });
    let menuOpened = false;
    try {
        await cdp.until(`!!(${copyBtn})`, 4000);
        menuOpened = true;
    } catch {
        errors.push(`the end of the long press did not open the text selection menu`);
    }
    await waitForSettledFrame(backend);
    const afterDot = (await cdp.send("Page.captureScreenshot", { format: "png", clip: dotClip })).data;
    const handleDot = await cdp.evaluate(`(async () => {
        const load = async b64 => {
            const img = new Image();
            img.src = "data:image/png;base64," + b64;
            await img.decode();
            const ctx = new OffscreenCanvas(${dotClip.width}, ${dotClip.height}).getContext("2d");
            ctx.drawImage(img, 0, 0, ${dotClip.width}, ${dotClip.height});
            return ctx.getImageData(0, 0, ${dotClip.width}, ${dotClip.height}).data;
        };
        const a = await load(${JSON.stringify(beforeDot)});
        const b = await load(${JSON.stringify(afterDot)});
        let sx = 0, sy = 0, count = 0;
        for (let y = 0; y < ${dotClip.height}; y++) {
            for (let x = 0; x < ${dotClip.width}; x++) {
                const i = (y * ${dotClip.width} + x) * 4;
                const d = Math.abs(a[i] - b[i]) + Math.abs(a[i + 1] - b[i + 1]) + Math.abs(a[i + 2] - b[i + 2]);
                if (d > 60) {
                    sx += x;
                    sy += y;
                    count++;
                }
            }
        }
        return count >= 12 ? { x: ${dotClip.x} + Math.round(sx / count), y: ${dotClip.y} + Math.round(sy / count), count } : null;
    })()`);
    let loupeDragged = false;
    if (!handleDot) {
        errors.push(`SelectionEnd handle dot did not appear below Basic text field in clip (${dotClip.x},${dotClip.y} ${dotClip.width}x${dotClip.height})`);
    } else {
        // Drag the located SelectionEnd dot to engage SelectionLoupe.
        // While dragging, TextSelectionMenu dissolves (`drag_pos.is_none()` becomes false) and SelectionLoupe draws.
        // Hold the finger down until the dissolve completes and SelectionLoupe renders a settled frame.
        await cdp.send("Input.dispatchTouchEvent", {
            type: "touchStart",
            touchPoints: [{ x: handleDot.x, y: handleDot.y, id: 2 }],
        });
        for (let step = 1; step <= 6; step++) {
            await pause(45);
            await cdp.send("Input.dispatchTouchEvent", {
                type: "touchMove",
                touchPoints: [{ x: handleDot.x + step * 10, y: handleDot.y, id: 2 }],
            });
            if (!loupeDragged && await cdp.evaluate(`!(${copyBtn})`)) {
                loupeDragged = true;
            }
        }
        if (!loupeDragged) {
            try {
                await cdp.until(`!(${copyBtn})`, 4000);
                loupeDragged = true;
            } catch {
                // Reported below.
            }
        }
        if (loupeDragged) {
            await waitForSettledFrame(backend);
        }
        await cdp.send("Input.dispatchTouchEvent", {
            type: "touchEnd",
            touchPoints: [],
        });
        if (!loupeDragged) {
            errors.push(`dragging SelectionEnd handle from (${handleDot.x}, ${handleDot.y}, dotPx=${handleDot.count}) did not engage SelectionLoupe`);
        } else {
            // Confirm Copy returns after release, proving the handle drag kept the selection live.
            try {
                await cdp.until(`!!(${copyBtn})`, 4000);
            } catch {
                errors.push(`text selection menu did not return after releasing SelectionEnd handle from (${handleDot.x}, ${handleDot.y})`);
            }
        }
    }
    // A right click opens the menu of the field and not that of the browser. It
    // goes past the text, clear of the handles of the touched selection.
    const clickX = Math.round(rect.left + rect.width - 16);
    const click = async (button, buttons) => {
        for (const [type, held] of [["mousePressed", buttons], ["mouseReleased", 0]]) {
            await cdp.send("Input.dispatchMouseEvent", { type, x: clickX, y: pressY, button, buttons: held, clickCount: 1 });
        }
    };
    let clickMenu = false;
    let step = "a left click did not collapse the selection";
    try {
        await click("left", 1);
        await cdp.until(`!(${copyBtn})`, 4000);
        step = "a right click did not open the menu alone";
        await cdp.evaluate(`addEventListener("contextmenu", event => { globalThis.browserMenu = !event.defaultPrevented; })`);
        await click("right", 2);
        await cdp.until(`!!(${item("Select all")}) && globalThis.browserMenu === false`, 4000);
        clickMenu = true;
    } catch {
        errors.push(`Basic text field: ${step}, browserMenu=${await cdp.evaluate("globalThis.browserMenu")}`);
    }
    await waitForSettledFrame(backend);
    await leave();
    const lines = cdp.logs.slice(start);
    errors.push(...lines.filter(line => FAILURE.test(line)));
    results.push({ page: "(text-selection-menu-loupe)", errors, console: lines });
    const dotInfo = handleDot ? ` dot=(${handleDot.x},${handleDot.y},${handleDot.count}px)` : "";
    console.log(`[+${elapsed()}] ${errors.length ? "FAIL" : "ok  "} (text-selection-menu-loupe) menuOpened=${menuOpened} loupeDragged=${loupeDragged} clickMenu=${clickMenu}${dotInfo}`);
    for (const error of new Set(errors.map(error => error.split("\n")[0]))) console.log("     " + error);
}

// Prints each distinct error once in full, with the pages that showed it.
function printErrors() {
    const pages = new Map();
    for (const result of results) {
        for (const error of new Set(result.errors)) pages.set(error, [...(pages.get(error) ?? []), result.page]);
    }
    for (const [error, where] of pages) console.log(`\n--- on ${where.length} page(s): ${where.join(", ")}\n${error}`);
}

let status = 1;
try {
    // Any page of the site is a secure context that may ask for an adapter.
    const manifest = new URL("asset-manifest.json", url).href;
    await cdp.send("Page.navigate", { url: manifest });
    await cdp.until(`location.href === ${JSON.stringify(manifest)} && document.readyState === 'complete'`);
    if (backend === "webgpu") {
        const adapter = await cdp.evaluate(`(async () => {
            const adapter = await navigator.gpu?.requestAdapter();
            return adapter ? [adapter.info.vendor, adapter.info.architecture, adapter.info.isFallbackAdapter ? '(fallback)' : ''].join(' ') : '';
        })()`);
        assert.ok(adapter, "Chrome offers no WebGPU adapter here, so this check cannot run");
        console.log(`WebGPU adapter: ${adapter}`);
    }
    // The build under test names its own pages, so a new tab is visited
    // without a change here.
    const pages = await visit("", 0, () => cdp.evaluate(`(async () => {
        const manifest = await fetch('asset-manifest.json', { cache: 'no-store' }).then(response => response.json());
        const demo = await import(new URL(manifest.module, document.baseURI).href);
        return demo.demo_startup_pages();
    })()`));
    assert.ok(pages, "the default page did not start, so the demo's page list is unknown");
    for (const [index, query] of pages.entries()) await visit(query, index + 1);
    await firstFrameCommitsBeforeFrameOne();
    await pressCounts();
    await explainerScrollInvariant();
    if (backend === "webgpu") {
        for (const firstStart of FIRST_STARTS) await firstScreenObjectsAheadOfTheApp(firstStart);
        await firstScreenObjectsWithoutADevice();
        for (const drops of DROPS) await droppedGpuMemoryIsFreed(drops);
        await liquidPlaceholdersWhileCompiling();
        await deferredSubmitLifecycle();
        for (const storage of Object.keys(STORAGE)) await corePipelineFailureFallsBackToWebGl(storage);
        for (const moment of Object.keys(START_GATES)) await themeChangesWhileThePageStarts(moment);
    }
    if (backend === "gl") {
        await firstScreenLinksAheadOfTheApp();
        await textSelectionMenuAndLoupe();
        await sameAsWebGpu();
        await backroomsParallelLinkLanding();
    }
    await deviceLoss();
    const failed = results.filter(result => result.errors.length);
    printErrors();
    console.log(`${results.length - failed.length} of ${results.length} pages passed on ${BACKEND.name}`);
    status = failed.length ? 1 : 0;
} finally {
    writeFileSync(join(output, "report.json"), JSON.stringify({ platform: backend, pages: results }, null, 2));
    await close();
}
process.exit(status);

#!/usr/bin/env node
// Opens the packaged web demo on one GPU backend, visits every page it can
// start on and fails on any GPU error, panic or blank frame.
// - webgpu: Chrome's WGSL compiler (Tint) rejects shaders that naga accepts,
//   and only a real WebGPU device catches those.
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

const url = process.argv[2];
const output = process.argv[3];
const backend = process.argv[4] ?? "webgpu";
assert.ok(url && output, "pass the URL of the packaged web demo and an output directory");

// What each backend selects, how the renderer names it and what fails it.
// Chrome reports WebGPU validation as console warnings ("Error while parsing
// WGSL", "[Invalid RenderPipeline ...]"); the renderer logs the same errors
// and a lost device under [gpu-device].
const BACKENDS = {
    webgpu: { name: "WebGPU", selected: "BrowserWebGpu", failure: /WGSL|\[Invalid \w+|WebGPU/ },
    gl: { name: "WebGL2", selected: "Gl", failure: /did not link|GL_INVALID|WebGL: |\[first-screen-glsl\]/ },
};
const BACKEND = BACKENDS[backend];
assert.ok(BACKEND, `the backend is one of ${Object.keys(BACKENDS).join(", ")}`);
const FAILURE = new RegExp(
    `\\[gpu-device\\]|panicked|exception:|Failed to initialize app|${BACKEND.failure.source}`);
const WIDTH = 1280;
const HEIGHT = 1600;
// Uncaptured GPU errors arrive asynchronously, a few frames after the bad call.
const SETTLE_MS = 1500;
// Chrome delivers a page's last GPU warnings after the next navigation starts.
const LEAVE_MS = 500;
// A page that failed to draw shows one flat color.
const MIN_COLORS = 8;
// How long a page that has not drawn yet may still take: a first frame waits
// for its pipelines, and on a loaded runner a cold glass compile can outlast
// the settle (the guide page on an Intel gen-12lp runner).
const FIRST_DRAW_WAIT_MS = 8000;

const pause = ms => new Promise(resolve => setTimeout(resolve, ms));
const { cdp, close } = await launchChrome([`--window-size=${WIDTH},${HEIGHT}`, ...GPU_FLAGS], output);
const results = [];

async function distinctColors(file) {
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
        return new Set(new Uint32Array(pixels.buffer)).size;
    })()`);
}

// Opens one page, runs `whileOpen` on it and returns what that returns.
async function visit(query, index, whileOpen = async () => undefined) {
    const page = new URL(url);
    page.search = query;
    page.searchParams.set("backend", backend);
    const start = cdp.logs.length;
    await cdp.send("Page.navigate", { url: page.href });
    await cdp.until(`location.href === ${JSON.stringify(page.href)}
        && ['running', 'error'].includes(window.__cranposeAppState?.phase)`);
    await pause(SETTLE_MS);
    const phase = await cdp.evaluate("window.__cranposeAppState.phase");
    const shot = `page-${String(index).padStart(2, "0")}.png`;
    let colors = await distinctColors(shot);
    const drawDeadline = Date.now() + FIRST_DRAW_WAIT_MS;
    while (phase === "running" && colors < MIN_COLORS && Date.now() < drawDeadline) {
        await pause(250);
        colors = await distinctColors(shot);
    }
    const found = phase === "running" ? await whileOpen() : undefined;
    await cdp.send("Page.navigate", { url: "about:blank" });
    await cdp.until("location.href === 'about:blank'");
    await pause(LEAVE_MS);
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
    results.push({ page: query || "(default)", colors, errors, console: lines });
    console.log(`${errors.length ? "FAIL" : "ok  "} ${query || "(default)"} colors=${colors}`);
    for (const error of new Set(errors.map(error => error.split("\n")[0]))) console.log("     " + error);
    return found;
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

async function deviceLoss() {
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
    await pause(SETTLE_MS);
    const phase = await cdp.evaluate("window.__cranposeAppState.phase");
    if (phase !== "running") errors.push(`the page stopped in phase ${phase}`);
    const colors = await distinctColors("device-loss.png");
    if (colors < MIN_COLORS) errors.push(`after the recovery the page drew ${colors} distinct colors`);
    await cdp.send("Page.navigate", { url: "about:blank" });
    await cdp.until("location.href === 'about:blank'");
    await pause(LEAVE_MS);
    const lines = cdp.logs.slice(start);
    errors.push(...lines.filter(line => FAILURE.test(line) && !EXPECTED_LOSS.test(line)));
    results.push({ page: "(device loss)", colors, errors, console: lines });
    console.log(`${errors.length ? "FAIL" : "ok  "} (device loss) colors=${colors}`);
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
    await pause(SETTLE_MS);
}

async function leave() {
    await cdp.send("Page.navigate", { url: "about:blank" });
    await cdp.until("location.href === 'about:blank'");
    await pause(LEAVE_MS);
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
    const start = cdp.logs.length;
    const errors = [];
    await open("", "gl");
    const gl = await cells();
    const adapter = await cdp.evaluate("navigator.gpu?.requestAdapter().then(adapter => !!adapter) ?? false");
    await leave();
    if (!adapter) {
        console.log("skip (orientation) Chrome offers no WebGPU adapter to compare with");
        return;
    }
    await open("", "webgpu");
    const webgpu = await cells();
    await leave();
    const rowBytes = 16 * 4;
    const turned = gl.map((_, index) => gl[(19 - Math.floor(index / rowBytes)) * rowBytes + (index % rowBytes)]);
    const difference = picture => picture.reduce((sum, value, index) => sum + Math.abs(value - webgpu[index]), 0) / picture.length;
    const [upright, upsideDown] = [difference(gl), difference(turned)];
    if (!(upright < 8 && upright * 2 < upsideDown)) {
        errors.push(`WebGL's default page differs from WebGPU's by ${upright.toFixed(1)} a channel, and by ${upsideDown.toFixed(1)} turned upside down`);
    }
    results.push({ page: "(orientation)", errors, console: cdp.logs.slice(start) });
    console.log(`${errors.length ? "FAIL" : "ok  "} (orientation) difference ${upright.toFixed(1)}, upside down ${upsideDown.toFixed(1)}`);
    for (const error of errors) console.log("     " + error);
}

// A press at the middle of the counter page's Increment button, where the
// page shows it, counts once.
async function pressCounts() {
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
    console.log(`${errors.length ? "FAIL" : "ok  "} (press)`);
    for (const error of new Set(errors.map(error => error.split("\n")[0]))) console.log("     " + error);
}

// On WebGPU, opening Liquid UI while its shaders compile in the background must
// draw placeholders without spinning redraws, then replace them once compiled.
async function liquidPlaceholdersWhileCompiling() {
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
        const origAsync = GPUDevice.prototype.createRenderPipelineAsync;
        GPUDevice.prototype.createRenderPipelineAsync = function(desc) {
            const pending = origAsync.call(this, desc);
            const label = desc?.label || '';
            if (label.includes('RuntimeShader') || label.includes('Blur') || label.includes('Mean')) {
                window.__heldPipelines++;
                window.__compiling = true;
                return pending.then(pipe => new Promise(resolve => setTimeout(() => {
                    window.__resolvedPipelines++;
                    if (window.__resolvedPipelines >= window.__heldPipelines) window.__compiling = false;
                    resolve(pipe);
                }, 400)));
            }
            return pending;
        };
        const origSubmit = GPUQueue.prototype.submit;
        GPUQueue.prototype.submit = function(commandBuffers) {
            if (window.__compiling) window.__submitsDuringCompile++;
            return origSubmit.call(this, commandBuffers);
        };
    })()`);
    const [x, y] = await cdp.evaluate(`(() => {
        const rect = (${liquidTab}).getBoundingClientRect();
        return [rect.left + rect.width / 2, rect.top + rect.height / 2];
    })()`);
    for (const type of ["mouseMoved", "mousePressed", "mouseReleased"]) {
        await cdp.send("Input.dispatchMouseEvent", { type, x, y, button: "left", clickCount: 1 });
    }
    await pause(150);
    const stubPng = (await cdp.send("Page.captureScreenshot", { format: "png" })).data;
    const during = await cdp.evaluate(`({
        held: window.__heldPipelines,
        resolved: window.__resolvedPipelines,
        submits: window.__submitsDuringCompile,
    })`);
    await cdp.until("window.__heldPipelines > 0 && window.__resolvedPipelines >= window.__heldPipelines", 10000);
    await pause(300);
    const finalPng = (await cdp.send("Page.captureScreenshot", { format: "png" })).data;
    const after = await cdp.evaluate(`({
        held: window.__heldPipelines,
        resolved: window.__resolvedPipelines,
        submits: window.__submitsDuringCompile,
    })`);
    await leave();
    if (during.held === 0) errors.push("Liquid UI started no async shader/blur compiles");
    if (during.submits > 3) errors.push(`Liquid UI spun ${during.submits} submits while shaders compiled`);
    if (stubPng === finalPng) errors.push("Liquid UI did not replace its placeholder frame after shaders compiled");
    errors.push(...cdp.logs.slice(start).filter(line => FAILURE.test(line)));
    results.push({ page: "(liquid-placeholders)", errors, console: cdp.logs.slice(start) });
    console.log(`${errors.length ? "FAIL" : "ok  "} (liquid-placeholders) held=${during.held} submits=${during.submits} resolved=${after.resolved}`);
    for (const error of new Set(errors.map(error => error.split("\n")[0]))) console.log("     " + error);
}

// Scrolls every 3D Explainer section by 1 px with a frozen virtual clock and
// checks that y and y + 1 match pixel-for-pixel after the 1 px shift.
async function explainerScrollInvariant() {
    const start = cdp.logs.length;
    const errors = [];
    const scrollW = 700;
    const scrollH = 800;
    const clockHook = `(() => {
        window.__vTime = 1000.0;
        window.__clockFrozen = false;
        window.__appFrames = 0;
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
        return Buffer.from(b64, "base64");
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
                }
            }
        }
        return { diff, maxD };
    };
    try {
        await open("tab=explainer", backend);
        await cdp.until("window.__appFrames >= 3", FIRST_DRAW_WAIT_MS);
        await pause(400);
        await cdp.evaluate("window.__clockFrozen = true;");
        await waitPresent();
        const init = await capture();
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
            await cdp.evaluate("window.__clockFrozen = false;");
            await scrollTo(section.y);
            await pause(400);
            await cdp.evaluate("window.__clockFrozen = true;");
            await waitPresent();
            const img0 = await capture();
            const stats = cropStats(img0, section.y0, section.ch);
            if (stats.colors < MIN_COLORS || stats.nonFlat < 500) {
                errors.push(`${section.name} did not render visible content (colors=${stats.colors}, nonFlat=${stats.nonFlat})`);
                continue;
            }
            await scrollTo(section.y + 1);
            const img1 = await capture();
            const { diff, maxD } = diffShift(img0, img1, section.y0, section.ch);
            if (diff > 0) {
                errors.push(`${section.name} crawled on 1 px scroll: ${diff} px differ (max ${maxD})`);
            }
        }
        await leave();
    } finally {
        await cdp.send("Page.removeScriptToEvaluateOnNewDocument", { identifier });
        await cdp.send("Emulation.clearDeviceMetricsOverride");
    }
    errors.push(...cdp.logs.slice(start).filter(line => FAILURE.test(line)));
    results.push({ page: "(explainer-scroll)", errors, console: cdp.logs.slice(start) });
    console.log(`${errors.length ? "FAIL" : "ok  "} (explainer-scroll)`);
    for (const error of new Set(errors.map(error => error.split("\n")[0]))) console.log("     " + error);
}

// Verifies that cached layers waiting on a parallel WebGL2 link redraw once
// Queue::submit or render_pipeline_is_ready finishes that link before
// Device::read_program_links runs.
async function backroomsParallelLinkLanding() {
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
        await pause(SETTLE_MS);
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
    console.log(`${errors.length ? "FAIL" : "ok  "} (backrooms-parallel-links) deferred=${deferredLinks} redPx=${redPixels}`);
    for (const error of new Set(errors.map(error => error.split("\n")[0]))) console.log("     " + error);
}

// On WebGPU, verifies the async submit-validation lifecycle through public
// browser entry points: (1) partial-repaint reuse (`loadOp === "load"`)
// survives a deferred commit, (2) pending validation is bounded and settles
// cleanly while idle without spurious redraws, and (3) a real submit validation
// failure while idle triggers an automatic recovery redraw without user input.
async function deferredSubmitLifecycle() {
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
        await cdp.evaluate("window.__deferred.holdPops = true; window.__deferred.offscreenPasses = 0;");
        const popsBeforeIdleCache = await cdp.evaluate("window.__deferred.popScopes");
        for (let i = 0; i < 6; i++) {
            await cdp.send("Input.dispatchMouseEvent", {
                type: "mouseMoved",
                x: 100 + i * 30,
                y: 300 + i * 20,
            });
            await pause(55);
            const got = await cdp.evaluate(`window.__deferred.popScopes - ${popsBeforeIdleCache}`);
            if (got > 0) break;
        }
        await waitIdle();
        await cdp.evaluate("window.__deferred.offscreenPasses = 0;");
        const beforeStillHeld = await cdp.evaluate("({ pops: window.__deferred.popScopes, submits: window.__deferred.submits })");
        await cdp.send("Input.dispatchMouseEvent", { type: "mouseMoved", x: 100, y: 300 });
        await pause(100);
        await cdp.send("Input.dispatchMouseEvent", { type: "mouseMoved", x: 130, y: 320 });
        await waitIdle();
        const stillHeld = await cdp.evaluate(`({
            submitsDelta: window.__deferred.submits - ${beforeStillHeld.submits},
            popsDelta: window.__deferred.popScopes - ${beforeStillHeld.pops},
            offscreenPasses: window.__deferred.offscreenPasses,
            submitsBeforeRelease: window.__deferred.submits,
        })`);
        if (stillHeld.popsDelta === 0 || stillHeld.offscreenPasses === 0) {
            errors.push(
                `held hover did not re-stage uncommitted cache entries before release (pops=${stillHeld.popsDelta}, offscreen=${stillHeld.offscreenPasses})`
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
        await cdp.send("Input.dispatchMouseEvent", { type: "mouseMoved", x: 100, y: 300 });
        await pause(100);
        await cdp.send("Input.dispatchMouseEvent", { type: "mouseMoved", x: 130, y: 320 });
        await waitIdle();
        const idleReuse = await cdp.evaluate(`({
            submitsDelta: window.__deferred.submits - ${beforeReuse.submits},
            popsDelta: window.__deferred.popScopes - ${beforeReuse.pops},
            offscreenPasses: window.__deferred.offscreenPasses,
        })`);
        if (idleReuse.submitsDelta === 0) {
            errors.push("idle-cache-reuse hover triggered no repaint frame");
        }
        if (idleReuse.popsDelta > 0 || idleReuse.offscreenPasses > 0) {
            errors.push(
                `idle-settled cache was not reused on follow-up hover (submits=${idleReuse.submitsDelta}, pops=${idleReuse.popsDelta}, offscreenPasses=${idleReuse.offscreenPasses})`
            );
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
    console.log(`${errors.length ? "FAIL" : "ok  "} (deferred-submit) ${summary}`);
    for (const error of new Set(errors.map(error => error.split("\n")[0]))) console.log("     " + error);
}

// On WebGPU, verifies that two `WgpuRenderer` instances sharing one browser
// `GPUDevice` own independent `SubmitValidationPool`s: overlapping in-flight
// submissions fire each renderer's own settled callback, a validation error on
// one renderer rolls back and recovers its pixels without invalidating the
// other renderer's committed layer cache, in both directions.
async function sharedDeviceTwoRenderers() {
    const start = cdp.logs.length;
    const errors = [];
    const hook = `(() => {
        if (typeof GPUDevice === "undefined") return;
        const state = {
            devices: new Set(),
            targets: new Map(),
            probeDevice: null,
            popScopes: 0,
            popScopesResolved: 0,
            capturedErrors: 0,
            offscreenPasses: 0,
            holdPops: false,
            heldReleases: [],
        };
        window.__dual = state;
        window.__releaseDualPops = () => {
            state.holdPops = false;
            const list = state.heldReleases.splice(0);
            for (const release of list) release();
        };
        window.__readDualPixel = async (label, x, y) => {
            const device = state.probeDevice;
            const texture = state.targets.get(label);
            if (!device || !texture) throw new Error(\`missing probe target \${label}\`);
            const buf = device.createBuffer({
                size: 256,
                usage: GPUBufferUsage.COPY_DST | GPUBufferUsage.MAP_READ,
            });
            const enc = device.createCommandEncoder();
            enc.copyTextureToBuffer(
                { texture, origin: { x, y, z: 0 } },
                { buffer: buf, bytesPerRow: 256, rowsPerImage: 1 },
                { width: 1, height: 1, depthOrArrayLayers: 1 },
            );
            device.queue.submit([enc.finish()]);
            await buf.mapAsync(GPUMapMode.READ);
            const px = Array.from(new Uint8Array(buf.getMappedRange(0, 4)));
            buf.unmap();
            buf.destroy();
            return px;
        };
        const origCreateTexture = GPUDevice.prototype.createTexture;
        GPUDevice.prototype.createTexture = function(desc) {
            const texture = origCreateTexture.call(this, desc);
            if (desc?.label === "SharedDeviceProbe Target A" || desc?.label === "SharedDeviceProbe Target B") {
                state.probeDevice = this;
                state.targets.set(desc.label, texture);
            }
            return texture;
        };
        const viewSize = new WeakMap();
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
            if (size && !(size[0] === 160 && size[1] === 120)) {
                state.offscreenPasses++;
            }
            return origBeginPass.call(this, desc);
        };
        const origPop = GPUDevice.prototype.popErrorScope;
        GPUDevice.prototype.popErrorScope = function() {
            state.devices.add(this);
            state.popScopes++;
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
    })();`;
    const EXPECTED_DUAL_FAILURE =
        /\[gpu-device\] submitted wgpu error #[12]:|\[Texture.*\] used in submit while destroyed/;
    const { identifier } = await cdp.send("Page.addScriptToEvaluateOnNewDocument", { source: hook });
    let summary = "";
    try {
        const manifest = new URL("asset-manifest.json", url).href;
        await cdp.send("Page.navigate", { url: manifest });
        await cdp.until(`location.href === ${JSON.stringify(manifest)} && document.readyState === 'complete'`);
        const outcome = await cdp.evaluate(`(async () => {
            const manifest = await fetch('asset-manifest.json', { cache: 'no-store' }).then(r => r.json());
            const demo = await import(new URL(manifest.module, document.baseURI).href);
            await demo.default(new URL(manifest.wasm, document.baseURI).href);
            const { ProbePeer, ProbeCard, ProbeTarget } = demo;
            const probe = await demo.SharedDeviceProbe.open();
            const counts = () => [probe.settled_count(ProbePeer.A), probe.settled_count(ProbePeer.B)];
            const waitTicks = ms => new Promise(r => setTimeout(r, ms));
            const waitResolved = async target => {
                const deadline = Date.now() + 5000;
                while (window.__dual.popScopesResolved < target && Date.now() < deadline) {
                    await waitTicks(15);
                }
                await waitTicks(40);
            };

            // Round 1: overlap failed submit on A and valid submit on B while
            // holding popErrorScope on the shared GPUDevice.
            const c0 = counts();
            const pops0 = window.__dual.popScopes;
            window.__dual.holdPops = true;
            window.__dual.offscreenPasses = 0;
            probe.stage(ProbePeer.A, ProbeCard.First, ProbeTarget.Destroyed);
            probe.stage(ProbePeer.B, ProbeCard.First, ProbeTarget.Valid);
            const held1 = window.__dual.heldReleases.length;
            window.__releaseDualPops();
            await waitResolved(pops0 + held1);
            const c1 = counts();
            const retryA1 = probe.settle(ProbePeer.A);
            const retryB1 = probe.settle(ProbePeer.B);

            // B's committed cache must reuse with zero offscreen rebuilds.
            window.__dual.offscreenPasses = 0;
            const popsBeforeReuseB = window.__dual.popScopes;
            probe.repaint(ProbePeer.B);
            const reuseOffscreenB = window.__dual.offscreenPasses;
            const reusePopsB = window.__dual.popScopes - popsBeforeReuseB;
            const pxB1 = await window.__readDualPixel("SharedDeviceProbe Target B", 42, 56);

            // A rolled back its failed staged cache and must recover exact card pixels.
            const popsBeforeRecoverA = window.__dual.popScopes;
            probe.repaint(ProbePeer.A);
            await waitResolved(popsBeforeRecoverA + 3);
            const retryAAfter = probe.settle(ProbePeer.A);
            const pxA1 = await window.__readDualPixel("SharedDeviceProbe Target A", 42, 56);

            // Round 2: reverse roles (B fails while A succeeds concurrently).
            const c2 = counts();
            const pops2 = window.__dual.popScopes;
            window.__dual.holdPops = true;
            window.__dual.offscreenPasses = 0;
            probe.stage(ProbePeer.B, ProbeCard.Second, ProbeTarget.Destroyed);
            probe.stage(ProbePeer.A, ProbeCard.Second, ProbeTarget.Valid);
            const held2 = window.__dual.heldReleases.length;
            window.__releaseDualPops();
            await waitResolved(pops2 + held2);
            const c3 = counts();
            const retryA2 = probe.settle(ProbePeer.A);
            const retryB2 = probe.settle(ProbePeer.B);

            // A's committed card 2 cache must reuse with zero offscreen rebuilds.
            window.__dual.offscreenPasses = 0;
            const popsBeforeReuseA = window.__dual.popScopes;
            probe.repaint(ProbePeer.A);
            const reuseOffscreenA = window.__dual.offscreenPasses;
            const reusePopsA = window.__dual.popScopes - popsBeforeReuseA;
            const pxA2 = await window.__readDualPixel("SharedDeviceProbe Target A", 110, 56);

            // B rolled back its failed staged card 2 and must recover exact card pixels.
            const popsBeforeRecoverB = window.__dual.popScopes;
            probe.repaint(ProbePeer.B);
            await waitResolved(popsBeforeRecoverB + 3);
            const retryBAfter = probe.settle(ProbePeer.B);
            const pxB2 = await window.__readDualPixel("SharedDeviceProbe Target B", 110, 56);

            probe.free();
            return {
                devices: window.__dual.devices.size,
                capturedErrors: window.__dual.capturedErrors,
                held1,
                deltaA1: c1[0] - c0[0],
                deltaB1: c1[1] - c0[1],
                retryA1,
                retryB1,
                retryAAfter,
                reuseOffscreenB,
                reusePopsB,
                pxA1,
                pxB1,
                held2,
                deltaA2: c3[0] - c2[0],
                deltaB2: c3[1] - c2[1],
                retryA2,
                retryB2,
                retryBAfter,
                reuseOffscreenA,
                reusePopsA,
                pxA2,
                pxB2,
            };
        })()`);
        if (outcome.devices !== 1) {
            errors.push(`expected 1 shared GPUDevice, observed ${outcome.devices}`);
        }
        if (outcome.held1 !== 6 || outcome.held2 !== 6) {
            errors.push(`overlapping submits did not hold 6 scopes per round (r1=${outcome.held1}, r2=${outcome.held2})`);
        }
        if (outcome.deltaA1 <= 0 || outcome.deltaB1 <= 0) {
            errors.push(`round 1 missed per-renderer settled callback (deltaA=${outcome.deltaA1}, deltaB=${outcome.deltaB1})`);
        }
        if (outcome.deltaA2 <= 0 || outcome.deltaB2 <= 0) {
            errors.push(`round 2 missed per-renderer settled callback (deltaA=${outcome.deltaA2}, deltaB=${outcome.deltaB2})`);
        }
        if (!outcome.retryA1 || outcome.retryB1 || outcome.retryAAfter) {
            errors.push(`round 1 settle flags wrong (retryA=${outcome.retryA1}, retryB=${outcome.retryB1}, afterA=${outcome.retryAAfter})`);
        }
        if (outcome.retryA2 || !outcome.retryB2 || outcome.retryBAfter) {
            errors.push(`round 2 settle flags wrong (retryA=${outcome.retryA2}, retryB=${outcome.retryB2}, afterB=${outcome.retryBAfter})`);
        }
        if (outcome.reuseOffscreenB !== 0 || outcome.reusePopsB !== 0) {
            errors.push(`round 1 renderer B lost cached layer reuse (offscreen=${outcome.reuseOffscreenB}, pops=${outcome.reusePopsB})`);
        }
        if (outcome.reuseOffscreenA !== 0 || outcome.reusePopsA !== 0) {
            errors.push(`round 2 renderer A lost cached layer reuse (offscreen=${outcome.reuseOffscreenA}, pops=${outcome.reusePopsA})`);
        }
        if (!(outcome.pxA1[1] > 150 && outcome.pxA1[0] < 60)) {
            errors.push(`round 1 renderer A did not recover green card pixels: ${JSON.stringify(outcome.pxA1)}`);
        }
        if (!(outcome.pxB1[2] > 150 && outcome.pxB1[1] > 130)) {
            errors.push(`round 1 renderer B drew wrong cyan card pixels: ${JSON.stringify(outcome.pxB1)}`);
        }
        if (!(outcome.pxA2[0] > 150 && outcome.pxA2[2] > 150)) {
            errors.push(`round 2 renderer A drew wrong magenta card pixels: ${JSON.stringify(outcome.pxA2)}`);
        }
        if (!(outcome.pxB2[0] > 150 && outcome.pxB2[1] > 110 && outcome.pxB2[2] < 60)) {
            errors.push(`round 2 renderer B did not recover orange card pixels: ${JSON.stringify(outcome.pxB2)}`);
        }
        if (outcome.capturedErrors < 2) {
            errors.push(`expected >= 2 captured validation errors, saw ${outcome.capturedErrors}`);
        }
        summary = `devices=${outcome.devices} held=${outcome.held1}/${outcome.held2} cbA=${outcome.deltaA1}/${outcome.deltaA2} cbB=${outcome.deltaB1}/${outcome.deltaB2} reuseB=${outcome.reuseOffscreenB} reuseA=${outcome.reuseOffscreenA} pxA1=${outcome.pxA1.join(",")} pxB2=${outcome.pxB2.join(",")}`;
        await leave();
    } finally {
        await cdp.send("Page.removeScriptToEvaluateOnNewDocument", { identifier });
    }
    const lines = cdp.logs.slice(start);
    errors.push(...lines.filter(line => FAILURE.test(line) && !EXPECTED_DUAL_FAILURE.test(line)));
    results.push({ page: "(shared-device-two-renderers)", errors, console: lines });
    console.log(`${errors.length ? "FAIL" : "ok  "} (shared-device-two-renderers) ${summary}`);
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
    await pressCounts();
    await explainerScrollInvariant();
    if (backend === "webgpu") {
        await liquidPlaceholdersWhileCompiling();
        await deferredSubmitLifecycle();
        await sharedDeviceTwoRenderers();
    }
    if (backend === "gl") {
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

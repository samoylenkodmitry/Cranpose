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

// Pre-document WebGL2 probe that runs in either non-parallel mode (hiding
// `KHR_parallel_shader_compile`, like Chrome on Huawei Mate 20 X) or parallel
// mode with delayed `COMPLETION_STATUS_KHR` completion, recording every
// `linkProgram`, `getProgramParameter(LINK_STATUS)`, and completion check with
// its rAF frame number and whether it executed inside `requestAnimationFrame`.
function makeGlProbe({ parallel = false, delayMs = 0, delayRafs = 0 } = {}) {
    return `(() => {
    const PARALLEL = ${JSON.stringify(parallel)};
    const DELAY_MS = ${JSON.stringify(delayMs)};
    const DELAY_RAFS = ${JSON.stringify(delayRafs)};
    const COMPLETION_STATUS_KHR = 0x91B1;
    const LINK_STATUS = 0x8B82;
    const probe = {
        rafCount: 0,
        inRaf: 0,
        links: [],
        linkReads: [],
        completionChecks: [],
        mark() {
            return {
                raf: this.rafCount,
                links: this.links.length,
                linkReads: this.linkReads.length,
                completionChecks: this.completionChecks.length,
            };
        },
    };
    window.__glProbe = probe;
    const shaderSources = new WeakMap();
    const progShaders = new WeakMap();
    const progReady = new WeakMap();
    const origRaf = window.requestAnimationFrame.bind(window);
    window.requestAnimationFrame = function(cb) {
        return origRaf(function(ts) {
            probe.rafCount++;
            probe.inRaf++;
            try { return cb(ts); }
            finally { probe.inRaf--; }
        });
    };
    const proto = WebGL2RenderingContext.prototype;
    const origGetExt = proto.getExtension;
    let hasNativeParallel = false;
    proto.getExtension = function(name) {
        if (name === "KHR_parallel_shader_compile") {
            if (!PARALLEL) return null;
            const ext = origGetExt.call(this, name);
            if (ext) {
                hasNativeParallel = true;
                return ext;
            }
            return { COMPLETION_STATUS_KHR };
        }
        return origGetExt.call(this, name);
    };
    const origSource = proto.shaderSource;
    proto.shaderSource = function(shader, src) {
        shaderSources.set(shader, String(src));
        return origSource.call(this, shader, src);
    };
    const origAttach = proto.attachShader;
    proto.attachShader = function(program, shader) {
        let list = progShaders.get(program);
        if (!list) { list = []; progShaders.set(program, list); }
        list.push(shader);
        return origAttach.call(this, program, shader);
    };
    const isSceneOrEffect = (program) => {
        const list = progShaders.get(program) || [];
        return list.some((sh) => {
            const src = shaderSources.get(sh) || "";
            return src.includes("normal_x") || src.includes("effect_fs") || src.includes("sunlight") || src.includes("silk");
        });
    };
    const isPacedEffect = (program) => {
        const list = progShaders.get(program) || [];
        return list.some((sh) => {
            const src = shaderSources.get(sh) || "";
            return /blur|glass|refract|dispersion|effect_fs/i.test(src);
        });
    };
    const origLink = proto.linkProgram;
    proto.linkProgram = function(program) {
        const now = performance.now();
        if (PARALLEL && (DELAY_MS > 0 || DELAY_RAFS > 0)) {
            progReady.set(program, { ms: now + DELAY_MS, raf: probe.rafCount + DELAY_RAFS });
        }
        probe.links.push({
            raf: probe.rafCount,
            inRaf: probe.inRaf > 0,
            sceneOrEffect: isSceneOrEffect(program),
            pacedEffect: isPacedEffect(program),
            ms: now,
        });
        return origLink.call(this, program);
    };
    const origGetParam = proto.getProgramParameter;
    proto.getProgramParameter = function(program, pname) {
        if (pname === COMPLETION_STATUS_KHR && PARALLEL) {
            const gate = progReady.get(program);
            const delayed = gate && (performance.now() < gate.ms || probe.rafCount < gate.raf);
            const ready = delayed ? false : (hasNativeParallel ? origGetParam.call(this, program, pname) : true);
            probe.completionChecks.push({
                raf: probe.rafCount,
                inRaf: probe.inRaf > 0,
                ready: !!ready,
                ms: performance.now(),
            });
            return ready;
        }
        if (pname === LINK_STATUS) {
            probe.linkReads.push({
                raf: probe.rafCount,
                inRaf: probe.inRaf > 0,
                sceneOrEffect: isSceneOrEffect(program),
                pacedEffect: isPacedEffect(program),
                ms: performance.now(),
            });
        }
        return origGetParam.call(this, program, pname);
    };
})();`;
}

async function withGlProbe(options, fn) {
    const { identifier } = await cdp.send("Page.addScriptToEvaluateOnNewDocument", {
        source: makeGlProbe(options),
    });
    try {
        return await fn();
    } finally {
        await cdp.send("Page.removeScriptToEvaluateOnNewDocument", { identifier });
        await leave();
    }
}

async function screenshotHash() {
    const { data } = await cdp.send("Page.captureScreenshot", {
        format: "png",
        clip: { x: 0, y: 44, width: WIDTH, height: HEIGHT - 44, scale: 0.25 },
    });
    return createHash("sha256").update(Buffer.from(data, "base64")).digest("hex");
}

async function openImmediate(query, pageBackend) {
    const page = new URL(url);
    page.search = query;
    page.searchParams.set("backend", pageBackend);
    await cdp.send("Page.navigate", { url: page.href });
    await cdp.until(`location.href === ${JSON.stringify(page.href)}
        && window.__cranposeAppState?.phase === 'running'`);
}

async function waitForLinksQuiet(minLinks, timeoutMs = 15000) {
    let prevLinks = -1;
    let prevReads = -1;
    let quiet = 0;
    const deadline = Date.now() + timeoutMs;
    while (Date.now() < deadline) {
        const state = await cdp.evaluate("({ links: window.__glProbe.links.length, reads: window.__glProbe.linkReads.length })");
        if (state.links >= minLinks && state.links === prevLinks && state.reads === prevReads && state.reads >= state.links) {
            if (++quiet >= 3) return state;
        } else {
            prevLinks = state.links;
            prevReads = state.reads;
            quiet = 0;
        }
        await pause(150);
    }
    return cdp.evaluate("({ links: window.__glProbe.links.length, reads: window.__glProbe.linkReads.length })");
}

async function waitForPaintVisible(timeoutMs = 8000) {
    const deadline = Date.now() + timeoutMs;
    let colors = 0;
    while (Date.now() < deadline) {
        colors = await distinctColors("webgl-explainer-paint-ready.png");
        if (colors >= 200) return colors;
        await pause(40);
    }
    return colors;
}

// On both non-parallel and delayed-parallel WebGL2, verifies Explainer warms
// upcoming scene pipelines strictly outside rAF, runs zero linkProgram and
// zero LINK_STATUS reads inside rAF across startup, warmed scroll, Silk scroll,
// and immediate cold scroll, and captures from the first cold frame without
// showing any intermediate/degraded pixels across compilation (#1947).
async function explainerWarmUpAndFrameIdentity(mode) {
    const label = mode.parallel ? "parallel" : "non-parallel";
    const start = cdp.logs.length;
    const errors = [];
    let summary = "";
    await withGlProbe(mode, async () => {
        // 1. Warmed path: let Paint stand still so scene warm-ups finish outside rAF.
        await openImmediate("tab=explainer", "gl");
        await waitForLinksQuiet(15, 18000);
        const beforeScroll = await cdp.evaluate("window.__glProbe.mark()");
        const startupInRaf = await cdp.evaluate(`({
            links: window.__glProbe.links.filter(e => e.inRaf).length,
            reads: window.__glProbe.linkReads.filter(e => e.inRaf).length,
        })`);
        if (startupInRaf.links > 0 || startupInRaf.reads > 0) {
            errors.push(`Explainer startup ran inside rAF (links=${startupInRaf.links}, reads=${startupInRaf.reads})`);
        }
        const paintWarmedHash = await screenshotHash();
        const paintColors = await distinctColors(`webgl-explainer-paint-${label}.png`);
        if (paintColors < 200) {
            errors.push(`Explainer Paint drew only ${paintColors} colors (oil shaders stayed pending)`);
        }
        const warmedOutside = await cdp.evaluate("window.__glProbe.links.filter(e => !e.inRaf).length");
        if (warmedOutside < 15) {
            errors.push(`Explainer warmed only ${warmedOutside} programs outside rAF while still on Paint`);
        }
        // Wheel in the page margin below the tab bar so the pointer does not hover a stamp and trigger a peel animation.
        await cdp.send("Input.dispatchMouseEvent", {
            type: "mouseWheel", x: 12, y: 200, deltaX: 0, deltaY: HEIGHT,
        });
        await cdp.evaluate("new Promise(r => requestAnimationFrame(() => requestAnimationFrame(r)))");
        const warmedFirstHash = await screenshotHash();
        await waitForLinksQuiet(beforeScroll.links, 8000);
        await pause(300);
        const warmedReadyHash = await screenshotHash();
        const warmedColors = await distinctColors(`webgl-explainer-warmed-${label}.png`);
        const afterScroll = await cdp.evaluate(`({
            linksInRaf: window.__glProbe.links.slice(${beforeScroll.links}).filter(e => e.inRaf).length,
            readsInRaf: window.__glProbe.linkReads.slice(${beforeScroll.linkReads}).filter(e => e.inRaf).length,
        })`);
        if (warmedColors < MIN_COLORS) errors.push(`warmed Stamps drew only ${warmedColors} colors`);
        if (warmedReadyHash === paintWarmedHash) {
            errors.push("warmed Explainer wheel scroll did not advance past Paint");
        }
        if (warmedFirstHash !== warmedReadyHash && warmedFirstHash !== paintWarmedHash) {
            errors.push("warmed Explainer showed an intermediate frame across the scroll compile window");
        }
        if (afterScroll.linksInRaf > 0 || afterScroll.readsInRaf > 0) {
            errors.push(`warmed Explainer scroll ran inside rAF (links=${afterScroll.linksInRaf}, reads=${afterScroll.readsInRaf})`);
        }

        // Scroll a second viewport onto Silk: zero links and zero LINK_STATUS reads inside rAF.
        const beforeSilk = await cdp.evaluate("window.__glProbe.mark()");
        await cdp.send("Input.dispatchMouseEvent", {
            type: "mouseWheel", x: 12, y: 200, deltaX: 0, deltaY: HEIGHT,
        });
        await pause(300);
        const afterSilk = await cdp.evaluate(`({
            linksInRaf: window.__glProbe.links.slice(${beforeSilk.links}).filter(e => e.inRaf).length,
            readsInRaf: window.__glProbe.linkReads.slice(${beforeSilk.linkReads}).filter(e => e.inRaf).length,
        })`);
        if (afterSilk.linksInRaf > 0 || afterSilk.readsInRaf > 0) {
            errors.push(`warmed Silk scroll ran inside rAF (links=${afterSilk.linksInRaf}, reads=${afterSilk.readsInRaf})`);
        }

        // 2. Cold immediate scroll path: scroll before Stamps warm-ups complete,
        // capture from the very first frame (no delay), reject any in-rAF link
        // or LINK_STATUS read, and verify every frame is either intact Paint
        // (before reveal) or identical to the final ready Stamps frame.
        await leave();
        await openImmediate("tab=explainer", "gl");
        const coldPaintColors = await waitForPaintVisible(8000);
        if (coldPaintColors < 200) {
            errors.push(`cold Explainer Paint drew only ${coldPaintColors} colors`);
        }
        const paintHash = await screenshotHash();
        const beforeCold = await cdp.evaluate("window.__glProbe.mark()");
        await cdp.send("Input.dispatchMouseEvent", {
            type: "mouseWheel", x: 12, y: 200, deltaX: 0, deltaY: HEIGHT,
        });
        const coldDeadline = Date.now() + 12000;
        let firstRevealedHash = null;
        let intermediateFrames = 0;
        let settledStreak = 0;
        let sampledFrames = 0;
        while (Date.now() < coldDeadline) {
            const hash = await screenshotHash();
            sampledFrames++;
            if (hash !== paintHash) {
                if (firstRevealedHash === null) firstRevealedHash = hash;
                if (hash !== warmedReadyHash) {
                    intermediateFrames++;
                } else {
                    settledStreak++;
                    if (settledStreak >= 3) break;
                }
            }
            await cdp.evaluate("new Promise(r => requestAnimationFrame(r))");
        }
        await waitForLinksQuiet(beforeCold.links, 8000);
        const readyHash = await screenshotHash();
        const coldInRaf = await cdp.evaluate(`({
            links: window.__glProbe.links.filter(e => e.inRaf).length,
            reads: window.__glProbe.linkReads.filter(e => e.inRaf).length,
            totalLinks: window.__glProbe.links.length,
        })`);
        if (firstRevealedHash === null) {
            errors.push("cold Explainer scroll never revealed Stamps");
        } else if (firstRevealedHash !== warmedReadyHash) {
            errors.push("first cold visible Stamps frame differed from warmed ready frame");
        }
        if (intermediateFrames > 0) {
            errors.push(`cold Explainer showed ${intermediateFrames} intermediate frame(s) during compilation`);
        }
        if (readyHash !== warmedReadyHash) {
            errors.push("cold Explainer ready frame differed from warmed ready frame");
        }
        if (coldInRaf.links > 0 || coldInRaf.reads > 0) {
            errors.push(`cold Explainer path ran inside rAF (links=${coldInRaf.links}, reads=${coldInRaf.reads})`);
        }
        summary = `warmedOutside=${warmedOutside} startupInRaf=${startupInRaf.links}/${startupInRaf.reads} stampsInRaf=${afterScroll.linksInRaf}/${afterScroll.readsInRaf} silkInRaf=${afterSilk.linksInRaf}/${afterSilk.readsInRaf} coldInRaf=${coldInRaf.links}/${coldInRaf.reads} coldSamples=${sampledFrames} intermediate=${intermediateFrames}`;
    });
    errors.push(...cdp.logs.slice(start).filter(line => FAILURE.test(line)));
    results.push({ page: `(webgl-explainer-identity-${label})`, errors, console: cdp.logs.slice(start) });
    console.log(`${errors.length ? "FAIL" : "ok  "} (webgl-explainer-identity-${label}) ${summary}`);
    for (const error of new Set(errors.map(error => error.split("\n")[0]))) console.log("     " + error);
}

// On non-parallel WebGL2, verifies Held suppression, Moving 20-frame initial /
// 6-frame follow-up pacing, stale job drops, delayed completion updating cached
// placeholders, and queue overflow recovery, with zero in-rAF links/reads.
async function webglPacingStatesNonParallel() {
    const start = cdp.logs.length;
    const errors = [];
    let summary = "";
    await withGlProbe({ parallel: false }, async () => {
        // 1. Held suppression + Moving 20-frame initial wait + 6-frame follow-up.
        // Warm base 2D pipelines on Counter first so switching to Glass Tiles
        // presents its 2D placeholder frame immediately (unheld) with all
        // Bucket-2 glass/blur pipelines still uncompiled.
        await openImmediate("tab=counter", "gl");
        await cdp.until(ENABLE_MIRROR);
        await waitForLinksQuiet(1, 10000);
        const clickTab = async label => {
            const expr = `[...document.querySelectorAll('[data-cranpose-node]')].find(n => (n.getAttribute('aria-label') || n.textContent || '').trim() === ${JSON.stringify(label)})`;
            await cdp.until(`!!(${expr})`);
            await cdp.evaluate(`(${expr}).click()`);
        };
        const nextTwoFrames = () =>
            cdp.evaluate("new Promise(r => requestAnimationFrame(() => requestAnimationFrame(r)))");
        const onCounter = `!!document.querySelector('[data-cranpose-node][aria-label="Increment"]')`;
        await cdp.until(onCounter);
        const counterHash = await screenshotHash();
        await clickTab("Glass Tiles");
        await cdp.until(`!(${onCounter})`);
        // Wait for Glass Tiles's 2D placeholder frame to reveal (canvas leaves Counter).
        const revealDeadline = Date.now() + 8000;
        let placeholderHash = counterHash;
        while (Date.now() < revealDeadline) {
            placeholderHash = await screenshotHash();
            if (placeholderHash !== counterHash) break;
            await pause(30);
        }
        await cdp.send("Input.dispatchTouchEvent", {
            type: "touchStart",
            touchPoints: [{ x: 40, y: 360, radiusX: 10, radiusY: 10, force: 1, id: 1 }],
        });
        await pause(120);
        const heldMark = await cdp.evaluate("window.__glProbe.mark()");
        await pause(650);
        const heldLinks = await cdp.evaluate(`window.__glProbe.links.slice(${heldMark.links}).length`);
        if (heldLinks > 0) {
            errors.push(`Held touch ran ${heldLinks} linkProgram calls on glass-tiles`);
        }

        await cdp.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
        const releaseMark = await cdp.evaluate("window.__glProbe.mark()");
        await cdp.until(`window.__glProbe.links.slice(${releaseMark.links}).filter(e => e.pacedEffect).length >= 2`, 10000);
        await pause(300);
        const moving = await cdp.evaluate(`(() => {
            const links = window.__glProbe.links.slice(${releaseMark.links}).filter(e => e.pacedEffect);
            const allLinks = window.__glProbe.links;
            const allReads = window.__glProbe.linkReads;
            return {
                firstDelta: links[0] ? links[0].raf - ${releaseMark.raf} : -1,
                secondDelta: links[1] ? links[1].raf - links[0].raf : -1,
                linksInRaf: allLinks.filter(e => e.inRaf).length,
                readsInRaf: allReads.filter(e => e.inRaf).length,
                totalLinks: links.length,
            };
        })()`);
        if (moving.firstDelta < 18) {
            errors.push(`first Moving demanded link waited only ${moving.firstDelta} frames (expected ~20)`);
        }
        if (moving.secondDelta < 5 || moving.secondDelta >= 18) {
            errors.push(`follow-up Moving demanded link waited ${moving.secondDelta} frames (expected ~6)`);
        }
        if (moving.linksInRaf > 0 || moving.readsInRaf > 0) {
            errors.push(`Moving paced builds ran inside rAF (links=${moving.linksInRaf}, reads=${moving.readsInRaf})`);
        }
        const settledGlassHash = await screenshotHash();
        if (settledGlassHash === placeholderHash) {
            errors.push("Glass Tiles never replaced its placeholder after non-parallel links finished");
        }

        // 2. Stale demanded jobs drop when switching away before they compile,
        // and re-entering the tab cleanly re-queues and compiles them.
        await leave();
        await openImmediate("tab=counter", "gl");
        await cdp.until(ENABLE_MIRROR);
        await waitForLinksQuiet(1, 10000);
        await cdp.until(onCounter);
        await clickTab("Glass Tiles");
        await cdp.until(`!(${onCounter})`);
        await nextTwoFrames();
        await clickTab("Counter App");
        await cdp.until(onCounter);
        await nextTwoFrames();
        const staleMark = await cdp.evaluate("window.__glProbe.mark()");
        await pause(1000);
        const staleAfter = await cdp.evaluate(`({
            links: window.__glProbe.links.slice(${staleMark.links}).filter(e => e.pacedEffect).length,
            inRafLinks: window.__glProbe.links.filter(e => e.inRaf).length,
            inRafReads: window.__glProbe.linkReads.filter(e => e.inRaf).length,
        })`);
        if (staleAfter.links > 0) {
            errors.push(`switching back from Glass Tiles to Counter App still compiled ${staleAfter.links} stale demanded shaders`);
        }
        if (staleAfter.inRafLinks > 0 || staleAfter.inRafReads > 0) {
            errors.push(`stale-drop check ran inside rAF (links=${staleAfter.inRafLinks}, reads=${staleAfter.inRafReads})`);
        }
        // Re-enter Glass Tiles and confirm dropped demanded shaders re-queue and compile.
        const reenterMark = await cdp.evaluate("window.__glProbe.mark()");
        await clickTab("Glass Tiles");
        await cdp.until(`!(${onCounter})`);
        await cdp.until(`window.__glProbe.links.slice(${reenterMark.links}).filter(e => e.pacedEffect).length >= 2`, 10000);
        const reentered = await cdp.evaluate(`window.__glProbe.links.slice(${reenterMark.links}).filter(e => e.pacedEffect).length`);
        if (reentered < 2) {
            errors.push(`re-entering Glass Tiles after stale drop compiled only ${reentered} paced shaders`);
        }

        // 3. Queue pressure / overflow burst across shader- and shape-heavy tabs
        // must never leave links or reads inside rAF or leave a tab stuck.
        for (const tab of ["Explainer", "Patchwork", "Gauntlet", "Liquid UI", "Shaders", "Explainer"]) {
            await clickTab(tab);
            await nextTwoFrames();
        }
        const overflowQuiet = await waitForLinksQuiet(20, 20000);
        const burstColors = await distinctColors("webgl-overflow-non-parallel.png");
        const burstInRaf = await cdp.evaluate(`({
            links: window.__glProbe.links.filter(e => e.inRaf).length,
            reads: window.__glProbe.linkReads.filter(e => e.inRaf).length,
        })`);
        if (burstColors < 200) {
            errors.push(`Explainer after burst drew only ${burstColors} colors (pipelines stuck after queue pressure)`);
        }
        if (burstInRaf.links > 0 || burstInRaf.reads > 0) {
            errors.push(`queue burst ran inside rAF (links=${burstInRaf.links}, reads=${burstInRaf.reads})`);
        }
        summary = `held=${heldLinks} moving=${moving.firstDelta}/${moving.secondDelta}f inRaf=${burstInRaf.links}/${burstInRaf.reads} staleAfter=${staleAfter.links} reentered=${reentered} burstLinks=${overflowQuiet.links}`;
    });
    errors.push(...cdp.logs.slice(start).filter(line => FAILURE.test(line)));
    results.push({ page: "(webgl-pacing-non-parallel)", errors, console: cdp.logs.slice(start) });
    console.log(`${errors.length ? "FAIL" : "ok  "} (webgl-pacing-non-parallel) ${summary}`);
    for (const error of new Set(errors.map(error => error.split("\n")[0]))) console.log("     " + error);
}

// On parallel WebGL2 (`KHR_parallel_shader_compile`), delays COMPLETION_STATUS_KHR
// so links finish well after the last queued job starts under continuous motion
// (`Glass Tiles`), proving completion checks keep running until every started
// link finishes and cached placeholders update, with zero in-rAF links/reads
// and clean recovery after a multi-tab queue burst.
async function webglParallelDelayedCompletion() {
    const start = cdp.logs.length;
    const errors = [];
    let summary = "";
    await withGlProbe({ parallel: true, delayMs: 320, delayRafs: 0 }, async () => {
        await openImmediate("tab=counter", "gl");
        await cdp.until(ENABLE_MIRROR);
        await waitForLinksQuiet(1, 10000);
        const clickTab = async label => {
            const expr = `[...document.querySelectorAll('[data-cranpose-node]')].find(n => (n.getAttribute('aria-label') || n.textContent || '').trim() === ${JSON.stringify(label)})`;
            await cdp.until(`!!(${expr})`);
            await cdp.evaluate(`(${expr}).click()`);
        };
        const nextTwoFrames = () =>
            cdp.evaluate("new Promise(r => requestAnimationFrame(() => requestAnimationFrame(r)))");
        const onCounter = `!!document.querySelector('[data-cranpose-node][aria-label="Increment"]')`;
        await cdp.until(onCounter);
        const counterHash = await screenshotHash();
        await clickTab("Glass Tiles");
        await cdp.until(`!(${onCounter})`);
        const revealDeadline = Date.now() + 8000;
        let placeholderHash = counterHash;
        while (Date.now() < revealDeadline) {
            placeholderHash = await screenshotHash();
            if (placeholderHash !== counterHash) break;
            await pause(30);
        }
        // Wait until at least one glass/blur link has started while still delayed.
        await cdp.until("window.__glProbe.links.filter(e => e.pacedEffect).length >= 1", 8000);
        const mid = await cdp.evaluate(`({
            pacedLinks: window.__glProbe.links.filter(e => e.pacedEffect).length,
            pacedReads: window.__glProbe.linkReads.filter(e => e.pacedEffect).length,
            falseChecks: window.__glProbe.completionChecks.filter(e => !e.ready).length,
        })`);
        // Under continuous motion on Glass Tiles, wait until every started
        // parallel link finishes and its LINK_STATUS is read outside rAF.
        await cdp.until(`(() => {
            const p = window.__glProbe;
            const pacedLinks = p.links.filter(e => e.pacedEffect).length;
            const pacedReads = p.linkReads.filter(e => e.pacedEffect).length;
            return pacedLinks >= 2 && pacedReads >= pacedLinks;
        })()`, 12000);
        await pause(250);
        const settledHash = await screenshotHash();
        const afterMotion = await cdp.evaluate(`({
            links: window.__glProbe.links.length,
            reads: window.__glProbe.linkReads.length,
            pacedLinks: window.__glProbe.links.filter(e => e.pacedEffect).length,
            pacedReads: window.__glProbe.linkReads.filter(e => e.pacedEffect).length,
            falseChecks: window.__glProbe.completionChecks.filter(e => !e.ready).length,
            linksInRaf: window.__glProbe.links.filter(e => e.inRaf).length,
            readsInRaf: window.__glProbe.linkReads.filter(e => e.inRaf).length,
        })`);
        if (afterMotion.falseChecks === 0) {
            errors.push("parallel GL test never observed delayed COMPLETION_STATUS_KHR == false");
        }
        if (afterMotion.pacedReads < afterMotion.pacedLinks) {
            errors.push(`parallel GL stopped checking links under motion (reads=${afterMotion.pacedReads} < links=${afterMotion.pacedLinks})`);
        }
        if (settledHash === placeholderHash) {
            errors.push("parallel GL cached placeholders did not update after delayed links finished");
        }
        if (afterMotion.linksInRaf > 0 || afterMotion.readsInRaf > 0) {
            errors.push(`parallel GL ran inside rAF (links=${afterMotion.linksInRaf}, reads=${afterMotion.readsInRaf})`);
        }

        // Queue burst under delayed parallel completion: switch rapidly across
        // heavy tabs and verify all pipelines settle with zero in-rAF links/reads.
        for (const tab of ["Explainer", "Patchwork", "Gauntlet", "Liquid UI", "Shaders", "Explainer"]) {
            await clickTab(tab);
            await nextTwoFrames();
        }
        const quiet = await waitForLinksQuiet(20, 20000);
        const burstColors = await distinctColors("webgl-overflow-parallel.png");
        const burstInRaf = await cdp.evaluate(`({
            links: window.__glProbe.links.filter(e => e.inRaf).length,
            reads: window.__glProbe.linkReads.filter(e => e.inRaf).length,
        })`);
        if (burstColors < 200) {
            errors.push(`parallel GL Explainer after burst drew only ${burstColors} colors`);
        }
        if (burstInRaf.links > 0 || burstInRaf.reads > 0) {
            errors.push(`parallel GL burst ran inside rAF (links=${burstInRaf.links}, reads=${burstInRaf.reads})`);
        }
        summary = `paced=${afterMotion.pacedReads}/${afterMotion.pacedLinks} delayedChecks=${afterMotion.falseChecks} mid=${mid.pacedReads}/${mid.pacedLinks} burstLinks=${quiet.links} inRaf=${burstInRaf.links}/${burstInRaf.reads}`;
    });
    errors.push(...cdp.logs.slice(start).filter(line => FAILURE.test(line)));
    results.push({ page: "(webgl-parallel-delayed)", errors, console: cdp.logs.slice(start) });
    console.log(`${errors.length ? "FAIL" : "ok  "} (webgl-parallel-delayed) ${summary}`);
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
    if (backend === "webgpu") await liquidPlaceholdersWhileCompiling();
    if (backend === "gl") {
        await sameAsWebGpu();
        await explainerWarmUpAndFrameIdentity({ parallel: false });
        await explainerWarmUpAndFrameIdentity({ parallel: true, delayMs: 80, delayRafs: 0 });
        await webglPacingStatesNonParallel();
        await webglParallelDelayedCompletion();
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

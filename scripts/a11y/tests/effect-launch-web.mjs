#!/usr/bin/env node
// Runs the standalone many-effect-layers launch benchmark wasm probe in headless
// Chrome on WebGPU or WebGL2 for separate `first` (cold) and `second` (warm)
// launches, asserts zero GPU validation errors and a populated canvas, and writes
// report.json for scripts/perf/effect_launch_gate.py (#2513).
import assert from "node:assert/strict";
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { GPU_FLAGS, launchChrome } from "../chrome.mjs";

const url = process.argv[2];
const output = process.argv[3];
const backend = process.argv[4] ?? "webgpu";
assert.ok(url && output, "pass the URL of the probe site and an output directory");

const BACKENDS = {
    webgpu: {
        arg: "webgpu",
        platform: "web-webgpu",
        expected: "BrowserWebGpu",
        failure: /WGSL|\[Invalid \w+|WebGPU/,
    },
    gl: {
        arg: "webgl",
        platform: "web-webgl",
        expected: "Gl",
        failure: /did not link|GL_INVALID|WebGL: /,
    },
};
const SPEC = BACKENDS[backend];
assert.ok(SPEC, `backend must be one of ${Object.keys(BACKENDS).join(", ")}`);

const FAILURE = new RegExp(
    `\\[gpu-device\\]|panicked|exception:|${SPEC.failure.source}`
);
const WIDTH = 400;
const HEIGHT = 440;
const LAYERS = Number(process.env.EFFECT_LAUNCH_LAYERS ?? 64);
const VARIANTS = Number(process.env.EFFECT_LAUNCH_VARIANTS ?? 16);
const REST_FRAMES = Number(process.env.EFFECT_LAUNCH_REST_FRAMES ?? 6);
const TIMEOUT_MS = Number(process.env.EFFECT_LAUNCH_TIMEOUT_MS ?? 30000);
const MIN_COLORS = 8;

const { cdp, close } = await launchChrome(
    [`--window-size=${WIDTH},${HEIGHT}`, ...GPU_FLAGS],
    output
);

async function distinctCanvasColors(shotName) {
    const { data } = await cdp.send("Page.captureScreenshot", {
        format: "png",
        clip: { x: 0, y: 0, width: WIDTH, height: HEIGHT, scale: 0.5 },
    });
    writeFileSync(join(output, shotName), Buffer.from(data, "base64"));
    return cdp.evaluate(`(async () => {
        const img = new Image();
        img.src = 'data:image/png;base64,${data}';
        await img.decode();
        const ctx = new OffscreenCanvas(img.width, img.height).getContext('2d');
        ctx.drawImage(img, 0, 0);
        const px = ctx.getImageData(0, 0, img.width, img.height).data;
        return new Set(new Uint32Array(px.buffer)).size;
    })()`);
}

async function runStart(startName) {
    const pageUrl = new URL(`index.html?backend=${SPEC.arg}&start=${startName}`, url).href;
    const logStart = cdp.logs.length;
    await cdp.send("Page.navigate", { url: pageUrl });
    await cdp.until(`location.href === ${JSON.stringify(pageUrl)} && document.readyState === 'complete'`);
    const rawJson = await cdp.evaluate(`(async () => {
        const mod = await import('./pkg/effect_layers_bench.js');
        await mod.default();
        return await mod.run_effect_launch(
            ${JSON.stringify(SPEC.arg)},
            ${JSON.stringify(startName)},
            ${LAYERS},
            ${VARIANTS},
            ${REST_FRAMES},
            ${TIMEOUT_MS}
        );
    })()`);
    const entry = JSON.parse(rawJson);
    const colors = await distinctCanvasColors(`${SPEC.platform}-${startName}.png`);
    entry.distinct_sample_colors = colors;
    try {
        const { metrics } = await cdp.send("Performance.getMetrics");
        const heap = metrics.find(m => m.name === "JSHeapUsedSize");
        if (heap) {
            entry.js_heap_used_bytes = Math.round(heap.value);
        }
    } catch {
        // Performance.getMetrics is optional telemetry.
    }
    await cdp.send("Page.navigate", { url: "about:blank" });
    await cdp.until("location.href === 'about:blank'");
    const lines = cdp.logs.slice(logStart);
    const errors = lines.filter(line => FAILURE.test(line));
    if (entry.backend !== SPEC.expected) {
        errors.push(`expected backend ${SPEC.expected}, got ${entry.backend}`);
    }
    if (colors < MIN_COLORS) {
        errors.push(`canvas rendered only ${colors} distinct colors (min ${MIN_COLORS})`);
    }
    return { entry, errors };
}

let status = 1;
try {
    await cdp.send("Performance.enable");
    const first = await runStart("first");
    const second = await runStart("second");
    const report = {
        platform: SPEC.platform,
        starts: { first: first.entry, second: second.entry },
    };
    writeFileSync(join(output, "report.json"), JSON.stringify(report, null, 2) + "\n");
    const allErrors = [
        ...first.errors.map(e => `first: ${e}`),
        ...second.errors.map(e => `second: ${e}`),
    ];
    if (allErrors.length > 0) {
        for (const err of allErrors) console.error(`FAIL (${SPEC.platform}): ${err}`);
    } else {
        console.log(
            `ok   (${SPEC.platform}) first_passes=${JSON.stringify(first.entry.first_frame_passes)} ` +
            `second_passes=${JSON.stringify(second.entry.first_frame_passes)} ` +
            `colors=${first.entry.distinct_sample_colors}/${second.entry.distinct_sample_colors}`
        );
        status = 0;
    }
} finally {
    await close();
}
process.exit(status);

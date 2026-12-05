#!/usr/bin/env node
// Real Chrome WebGL2 pixel-parity check for the antialiased default framebuffer.
//
// Compares the displayed WebGL2 canvas against single-sampled WebGL2 (`antialias: false`)
// and browser CPU (`PixelsRenderer`) output across:
// - 2D fractional unturned fill rects, rounded rects, chevron lines, and static text
// - Multisample::Off 3D scenes
// - Overlapping Multisample::X4 3D scenes with coincident half-covered edges
// - Shifted 3D glass and 2D backdrop reads
// - Direct single Multisample::X4 scene with 2D overlay (verifying 0 resolve blits)
// - Shifted opaque-prefix canvas copies on both antialiased and single-sampled contexts
// - Missing (`antialias: false`) and mismatched (`SAMPLES = 2` and `8`) antialiasing
import assert from "node:assert/strict";
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { GPU_FLAGS, launchChrome } from "../chrome.mjs";

const url = process.argv[2];
const output = process.argv[3];
assert.ok(url && output, "pass the URL of the packaged web demo and an output directory");

const WIDTH = 320;
const HEIGHT = 240;
const FAILURE = /\[gpu-device\]|panicked|exception:|Failed to initialize app|did not link|GL_INVALID|WebGL: /;
const pause = ms => new Promise(resolve => setTimeout(resolve, ms));

const { cdp, close } = await launchChrome([`--window-size=${WIDTH},${HEIGHT}`, ...GPU_FLAGS], output);

async function setupViewport() {
    await cdp.send("Emulation.setDeviceMetricsOverride", {
        width: WIDTH,
        height: HEIGHT,
        deviceScaleFactor: 1,
        mobile: false,
    });
}

// Installs a WebGL2 instrumentation hook before page scripts run.
// `mode`: "default" | "no_aa" | "samples_2" | "samples_8"
async function installGlHook(mode) {
    const source = `(() => {
        const mode = ${JSON.stringify(mode)};
        window.__glProbe = {
            samples: -1,
            antialiasAttr: null,
            blits: 0,
            canvasResolveBlits: 0,
            blitToCanvas: 0,
            copies: 0,
            directCanvasCopies: 0,
            shiftedCopies: 0,
        };
        const origGetContext = HTMLCanvasElement.prototype.getContext;
        HTMLCanvasElement.prototype.getContext = function(type, opts) {
            let nextOpts = opts;
            if (type === "webgl2" && mode === "no_aa") {
                nextOpts = Object.assign({}, opts || {}, { antialias: false });
            }
            const ctx = origGetContext.call(this, type, nextOpts);
            if (ctx && type === "webgl2" && !ctx.__cranposeWrapped) {
                ctx.__cranposeWrapped = true;
                const attrs = ctx.getContextAttributes?.();
                window.__glProbe.antialiasAttr = attrs ? !!attrs.antialias : null;
                const origGetParam = ctx.getParameter.bind(ctx);
                if (mode === "samples_2" || mode === "samples_8") {
                    const fake = mode === "samples_2" ? 2 : 8;
                    ctx.getParameter = function(pname) {
                        if (pname === ctx.SAMPLES && origGetParam(ctx.FRAMEBUFFER_BINDING) === null) {
                            return fake;
                        }
                        return origGetParam(pname);
                    };
                }
                const origBlit = ctx.blitFramebuffer.bind(ctx);
                ctx.blitFramebuffer = function(...args) {
                    window.__glProbe.blits += 1;
                    if (origGetParam(ctx.READ_FRAMEBUFFER_BINDING) === null) {
                        window.__glProbe.canvasResolveBlits += 1;
                    }
                    if (origGetParam(ctx.DRAW_FRAMEBUFFER_BINDING) === null) {
                        window.__glProbe.blitToCanvas += 1;
                    }
                    return origBlit(...args);
                };
                const origCopy2d = ctx.copyTexSubImage2D.bind(ctx);
                ctx.copyTexSubImage2D = function(target, level, xoff, yoff, x, y, w, h) {
                    window.__glProbe.copies += 1;
                    if (origGetParam(ctx.READ_FRAMEBUFFER_BINDING) === null) {
                        window.__glProbe.directCanvasCopies += 1;
                    }
                    if (xoff !== x || yoff !== y) window.__glProbe.shiftedCopies += 1;
                    return origCopy2d(target, level, xoff, yoff, x, y, w, h);
                };
                ctx.bindFramebuffer(ctx.FRAMEBUFFER, null);
                window.__glProbe.samples = ctx.getParameter(ctx.SAMPLES);
            }
            return ctx;
        };
    })();`;
    const { identifier } = await cdp.send("Page.addScriptToEvaluateOnNewDocument", { source });
    return identifier;
}

async function captureDisplayedRgba(pngName) {
    const { data } = await cdp.send("Page.captureScreenshot", {
        format: "png",
        clip: { x: 0, y: 0, width: WIDTH, height: HEIGHT, scale: 1 },
    });
    if (pngName) writeFileSync(join(output, pngName), Buffer.from(data, "base64"));
    const b64 = await cdp.evaluate(`(async () => {
        const img = new Image();
        img.src = 'data:image/png;base64,${data}';
        await img.decode();
        const canvas = new OffscreenCanvas(${WIDTH}, ${HEIGHT});
        const ctx = canvas.getContext('2d');
        ctx.drawImage(img, 0, 0);
        const bytes = ctx.getImageData(0, 0, ${WIDTH}, ${HEIGHT}).data;
        let bin = "";
        for (let i = 0; i < bytes.length; i += 0x8000) {
            bin += String.fromCharCode.apply(null, bytes.subarray(i, i + 0x8000));
        }
        return btoa(bin);
    })()`);
    return Buffer.from(b64, "base64");
}

async function captureCase(tab, backend, mode, pngName, clicks = 0, resetProbeBeforeClicks = false) {
    await setupViewport();
    const hookId = backend === "gl" ? await installGlHook(mode) : null;
    const start = cdp.logs.length;
    try {
        const page = new URL(url);
        page.searchParams.set("tab", tab);
        page.searchParams.set("backend", backend);
        await cdp.send("Page.navigate", { url: page.href });
        await cdp.until(`location.href === ${JSON.stringify(page.href)}
            && window.__cranposeAppState?.phase === 'running'`, 15_000);
        await pause(900);
        if (clicks > 0) {
            if (resetProbeBeforeClicks) {
                await cdp.evaluate(`if (window.__glProbe) {
                    window.__glProbe.blits = 0;
                    window.__glProbe.canvasResolveBlits = 0;
                    window.__glProbe.blitToCanvas = 0;
                    window.__glProbe.copies = 0;
                    window.__glProbe.directCanvasCopies = 0;
                    window.__glProbe.shiftedCopies = 0;
                }`);
            }
            for (let i = 0; i < clicks; i++) {
                for (const type of ["mouseMoved", "mousePressed", "mouseReleased"]) {
                    await cdp.send("Input.dispatchMouseEvent", {
                        type, x: 10, y: 10, button: "left", clickCount: 1,
                    });
                }
                await pause(250);
            }
        }
        const rgba = await captureDisplayedRgba(pngName);
        const probe = backend === "gl"
            ? await cdp.evaluate("window.__glProbe")
            : null;
        await cdp.send("Page.navigate", { url: "about:blank" });
        await cdp.until("location.href === 'about:blank'");
        await pause(300);
        const lines = cdp.logs.slice(start);
        const errors = lines.filter(line => FAILURE.test(line));
        return { rgba, probe, errors, lines };
    } finally {
        if (hookId) {
            await cdp.send("Page.removeScriptToEvaluateOnNewDocument", { identifier: hookId });
        }
    }
}

function compareRgba(label, a, b, tolerance = 0) {
    assert.equal(a.length, b.length, `${label}: RGBA size mismatch`);
    let diff = 0;
    let maxDiff = 0;
    let first = null;
    for (let i = 0; i < a.length; i += 4) {
        const d = Math.max(
            Math.abs(a[i] - b[i]),
            Math.abs(a[i + 1] - b[i + 1]),
            Math.abs(a[i + 2] - b[i + 2]),
            Math.abs(a[i + 3] - b[i + 3]),
        );
        if (d > tolerance) {
            diff += 1;
            if (!first) {
                const px = i / 4;
                first = {
                    x: px % WIDTH,
                    y: Math.floor(px / WIDTH),
                    a: [a[i], a[i + 1], a[i + 2], a[i + 3]],
                    b: [b[i], b[i + 1], b[i + 2], b[i + 3]],
                };
            }
        }
        if (d > maxDiff) maxDiff = d;
    }
    return { diff, maxDiff, first };
}

function cropRect(rgba, x0, y0, w, h) {
    const out = Buffer.alloc(w * h * 4);
    for (let y = 0; y < h; y++) {
        const src = ((y0 + y) * WIDTH + x0) * 4;
        rgba.copy(out, y * w * 4, src, src + w * 4);
    }
    return out;
}

const report = [];
let failures = 0;

function record(name, ok, detail) {
    report.push({ name, ok, detail });
    console.log(`${ok ? "ok  " : "FAIL"} ${name}: ${detail}`);
    if (!ok) failures += 1;
}

try {
    // 1. Ordinary 2D: default WebGL2 (antialias: true) vs single-sampled WebGL2 vs CPU.
    const cpu2d = await captureCase("webgl_msaa_2d", "cpu", "default", "2d-cpu.png");
    const gl2dNoAa = await captureCase("webgl_msaa_2d", "gl", "no_aa", "2d-noaa.png");
    const gl2dAa = await captureCase("webgl_msaa_2d", "gl", "default", "2d-aa.png");
    record(
        "2d-aa-vs-noaa",
        gl2dAa.errors.length === 0 && compareRgba("2d", gl2dAa.rgba, gl2dNoAa.rgba, 0).diff === 0,
        `samples=${gl2dAa.probe?.samples} diff=${compareRgba("2d", gl2dAa.rgba, gl2dNoAa.rgba, 0).diff} errors=${gl2dAa.errors.length}`,
    );
    const cpuRegions = [
        ["integer-rect", 16, 12, 76, 44],
        ["stroked-rounded-rect", 114, 22, 94, 62],
        ["chevron-lines", 222, 36, 46, 30],
        ["text-label", 20, 124, 140, 48],
    ];
    let cpuDiffs = 0;
    let cpuMax = 0;
    for (const [name, x, y, w, h] of cpuRegions) {
        const cmp = compareRgba(
            `2d-cpu-${name}`,
            cropRect(gl2dAa.rgba, x, y, w, h),
            cropRect(cpu2d.rgba, x, y, w, h),
            2,
        );
        cpuDiffs += cmp.diff;
        if (cmp.maxDiff > cpuMax) cpuMax = cmp.maxDiff;
    }
    record(
        "2d-aa-vs-cpu",
        cpuDiffs === 0,
        `diff_past_2=${cpuDiffs} max=${cpuMax}`,
    );

    // 2. Multisample::Off 3D scene: must match single-sampled WebGL2 (no hardware AA).
    const offNoAa = await captureCase("webgl_msaa_off", "gl", "no_aa", "off-noaa.png");
    const offAa = await captureCase("webgl_msaa_off", "gl", "default", "off-aa.png");
    const cmpOff = compareRgba("off", offAa.rgba, offNoAa.rgba, 0);
    record(
        "scene-off-aa-vs-noaa",
        offAa.errors.length === 0 && cmpOff.diff === 0,
        `samples=${offAa.probe?.samples} diff=${cmpOff.diff} max=${cmpOff.maxDiff} errors=${offAa.errors.length}`,
    );

    // 3. Overlapping X4 scenes: must match single-sampled WebGL2 and retain purple edges.
    const ovNoAa = await captureCase("webgl_msaa_overlap", "gl", "no_aa", "overlap-noaa.png");
    const ovAa = await captureCase("webgl_msaa_overlap", "gl", "default", "overlap-aa.png");
    const cmpOv = compareRgba("overlap", ovAa.rgba, ovNoAa.rgba, 0);
    let purple = 0;
    for (let i = 0; i < ovAa.rgba.length; i += 4) {
        if (ovAa.rgba[i] > 40 && ovAa.rgba[i + 2] > 80) purple += 1;
    }
    record(
        "overlap-x4-aa-vs-noaa",
        ovAa.errors.length === 0 && cmpOv.diff === 0 && purple > 10,
        `samples=${ovAa.probe?.samples} diff=${cmpOv.diff} purple=${purple} errors=${ovAa.errors.length}`,
    );

    // 4. Shifted glass (3D glass + 2D backdrop blur): must match single-sampled WebGL2.
    const glsNoAa = await captureCase("webgl_msaa_glass", "gl", "no_aa", "glass-noaa.png");
    const glsAa = await captureCase("webgl_msaa_glass", "gl", "default", "glass-aa.png");
    const cmpGls = compareRgba("glass", glsAa.rgba, glsNoAa.rgba, 0);
    record(
        "glass-shifted-aa-vs-noaa",
        glsAa.errors.length === 0 && cmpGls.diff === 0,
        `samples=${glsAa.probe?.samples} diff=${cmpGls.diff} max=${cmpGls.maxDiff} errors=${glsAa.errors.length}`,
    );

    // 5. Direct X4 scene + 2D overlay: uses direct 4x FB (0 blits on steady frame!) and matches.
    const dirNoAa = await captureCase("webgl_msaa_direct", "gl", "no_aa", "direct-noaa.png");
    const dirAa = await captureCase("webgl_msaa_direct", "gl", "default", "direct-aa.png", 1, true);
    const cmpDir = compareRgba("direct", dirAa.rgba, dirNoAa.rgba, 1);
    const expectDirect = dirAa.probe?.samples === 4;
    record(
        "direct-x4-overlay-aa-vs-noaa",
        dirAa.errors.length === 0 && cmpDir.diff === 0 && (!expectDirect || dirAa.probe.blits === 0),
        `samples=${dirAa.probe?.samples} blits=${dirAa.probe?.blits} diff_past_1=${cmpDir.diff} max=${cmpDir.maxDiff} errors=${dirAa.errors.length}`,
    );

    // 6. Shifted opaque-prefix canvas copy:
    //    - On antialias: true (4x): resolves via RBO with 0 GL errors and matches no_aa.
    //    - On antialias: false (0/1x): keeps direct copyTexSubImage2D with 0 blits.
    const pfxNoAa = await captureCase("webgl_msaa_prefix", "gl", "no_aa", "prefix-noaa.png", 4);
    const pfxAa = await captureCase("webgl_msaa_prefix", "gl", "default", "prefix-aa.png", 4);
    const cardNoAa = cropRect(pfxNoAa.rgba, 48, 24, 180, 56);
    const cardAa = cropRect(pfxAa.rgba, 48, 24, 180, 56);
    const cmpPfx = compareRgba("prefix-card", cardAa, cardNoAa, 0);
    record(
        "shifted-prefix-copy-aa",
        pfxAa.errors.length === 0
            && cmpPfx.diff === 0
            && pfxAa.probe.shiftedCopies > 0
            && pfxAa.probe.canvasResolveBlits > 0,
        `samples=${pfxAa.probe?.samples} shiftedCopies=${pfxAa.probe?.shiftedCopies} canvasResolveBlits=${pfxAa.probe?.canvasResolveBlits} cardDiff=${cmpPfx.diff} errors=${pfxAa.errors.length}`,
    );
    record(
        "shifted-prefix-copy-single-sample-stays-direct",
        pfxNoAa.errors.length === 0
            && pfxNoAa.probe.directCanvasCopies > 0
            && pfxNoAa.probe.shiftedCopies > 0
            && pfxNoAa.probe.canvasResolveBlits === 0,
        `samples=${pfxNoAa.probe?.samples} directCanvasCopies=${pfxNoAa.probe?.directCanvasCopies} shiftedCopies=${pfxNoAa.probe?.shiftedCopies} canvasResolveBlits=${pfxNoAa.probe?.canvasResolveBlits} errors=${pfxNoAa.errors.length}`,
    );

    // 7. Mismatched sample counts (2x and 8x): 0 GL errors, never blits into
    //    the multisampled default framebuffer, exact pixels.
    for (const mode of ["samples_2", "samples_8"]) {
        const mis2d = await captureCase("webgl_msaa_2d", "gl", mode, `mismatched-${mode}-2d.png`);
        const misDir = await captureCase("webgl_msaa_direct", "gl", mode, `mismatched-${mode}-direct.png`, 2);
        const misPfx = await captureCase("webgl_msaa_prefix", "gl", mode, `mismatched-${mode}-prefix.png`, 3);
        const d2d = compareRgba(`${mode}-2d`, mis2d.rgba, gl2dNoAa.rgba, 0).diff;
        const dDir = compareRgba(`${mode}-dir`, misDir.rgba, dirNoAa.rgba, 1).diff;
        const blitToCanvas = (mis2d.probe?.blitToCanvas ?? 0)
            + (misDir.probe?.blitToCanvas ?? 0)
            + (misPfx.probe?.blitToCanvas ?? 0);
        const allErrs = [...mis2d.errors, ...misDir.errors, ...misPfx.errors];
        record(
            `mismatched-${mode}`,
            allErrs.length === 0 && d2d === 0 && dDir === 0 && blitToCanvas === 0,
            `samples=${misDir.probe?.samples} d2d=${d2d} dDir=${dDir} blitToCanvas=${blitToCanvas} errors=${allErrs.length}`,
        );
    }
} finally {
    writeFileSync(join(output, "webgl-msaa-report.json"), JSON.stringify(report, null, 2));
    await close();
}

process.exit(failures ? 1 : 0);

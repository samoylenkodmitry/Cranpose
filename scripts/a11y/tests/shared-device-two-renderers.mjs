#!/usr/bin/env node
// On WebGPU, verifies that two `WgpuRenderer` instances sharing one browser
// `GPUDevice` own independent `SubmitValidationPool`s: overlapping in-flight
// submissions fire each renderer's own settled callback, a validation error on
// one renderer rolls back and recovers its pixels without invalidating the
// other renderer's committed layer cache, in both directions.
import assert from "node:assert/strict";
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { GPU_FLAGS, launchChrome } from "../chrome.mjs";

const url = process.argv[2];
const output = process.argv[3];
assert.ok(url && output, "pass the URL of the shared-device probe site and an output directory");

const FAILURE = /\[gpu-device\]|panicked|exception:|WGSL|\[Invalid \w+|WebGPU/;
const EXPECTED_DUAL_FAILURE =
    /\[gpu-device\] submitted wgpu error #[12]:|\[Texture.*\] used in submit while destroyed/;

const { cdp, close } = await launchChrome(["--window-size=400,300", ...GPU_FLAGS], output);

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

const errors = [];
let summary = "";
let status = 1;
try {
    await cdp.send("Page.addScriptToEvaluateOnNewDocument", { source: hook });
    const entry = new URL("index.html", url).href;
    await cdp.send("Page.navigate", { url: entry });
    await cdp.until(`location.href === ${JSON.stringify(entry)} && document.readyState === 'complete'`);
    const adapter = await cdp.evaluate(`(async () => {
        const adapter = await navigator.gpu?.requestAdapter();
        return adapter ? [adapter.info.vendor, adapter.info.architecture, adapter.info.isFallbackAdapter ? '(fallback)' : ''].join(' ') : '';
    })()`);
    assert.ok(adapter, "Chrome offers no WebGPU adapter here, so this check cannot run");
    console.log(`WebGPU adapter: ${adapter}`);

    const outcome = await cdp.evaluate(`(async () => {
        const mod = await import('./pkg/cranpose_render_wgpu_shared_device_web.js');
        await mod.default();
        const { ProbePeer, ProbeCard, ProbeTarget } = mod;
        const probe = await mod.SharedDeviceProbe.open();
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
        await probe.stage(ProbePeer.A, ProbeCard.First, ProbeTarget.Destroyed);
        await probe.stage(ProbePeer.B, ProbeCard.First, ProbeTarget.Valid);
        const held1 = window.__dual.heldReleases.length;
        window.__releaseDualPops();
        await waitResolved(pops0 + held1);
        const c1 = counts();
        const retryA1 = probe.settle(ProbePeer.A);
        const retryB1 = probe.settle(ProbePeer.B);

        // B's committed cache must reuse with zero offscreen rebuilds.
        window.__dual.offscreenPasses = 0;
        const popsBeforeReuseB = window.__dual.popScopes;
        await probe.repaint(ProbePeer.B);
        const reuseOffscreenB = window.__dual.offscreenPasses;
        const reusePopsB = window.__dual.popScopes - popsBeforeReuseB;
        const pxB1 = await window.__readDualPixel("SharedDeviceProbe Target B", 42, 56);

        // A rolled back its failed staged cache and must recover exact card pixels.
        const popsBeforeRecoverA = window.__dual.popScopes;
        await probe.repaint(ProbePeer.A);
        await waitResolved(popsBeforeRecoverA + 3);
        const retryAAfter = probe.settle(ProbePeer.A);
        const pxA1 = await window.__readDualPixel("SharedDeviceProbe Target A", 42, 56);

        // Round 2: reverse roles (B fails while A succeeds concurrently).
        const c2 = counts();
        const pops2 = window.__dual.popScopes;
        window.__dual.holdPops = true;
        window.__dual.offscreenPasses = 0;
        await probe.stage(ProbePeer.B, ProbeCard.Second, ProbeTarget.Destroyed);
        await probe.stage(ProbePeer.A, ProbeCard.Second, ProbeTarget.Valid);
        const held2 = window.__dual.heldReleases.length;
        window.__releaseDualPops();
        await waitResolved(pops2 + held2);
        const c3 = counts();
        const retryA2 = probe.settle(ProbePeer.A);
        const retryB2 = probe.settle(ProbePeer.B);

        // A's committed card 2 cache must reuse with zero offscreen rebuilds.
        window.__dual.offscreenPasses = 0;
        const popsBeforeReuseA = window.__dual.popScopes;
        await probe.repaint(ProbePeer.A);
        const reuseOffscreenA = window.__dual.offscreenPasses;
        const reusePopsA = window.__dual.popScopes - popsBeforeReuseA;
        const pxA2 = await window.__readDualPixel("SharedDeviceProbe Target A", 110, 56);

        // B rolled back its failed staged card 2 and must recover exact card pixels.
        const popsBeforeRecoverB = window.__dual.popScopes;
        await probe.repaint(ProbePeer.B);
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
    await cdp.send("Page.navigate", { url: "about:blank" });
    await new Promise(resolve => setTimeout(resolve, 400));
    errors.push(...cdp.logs.filter(line => FAILURE.test(line) && !EXPECTED_DUAL_FAILURE.test(line)));
    console.log(`${errors.length ? "FAIL" : "ok  "} (shared-device-two-renderers) ${summary}`);
    for (const error of new Set(errors)) console.log("     " + error);
    status = errors.length ? 1 : 0;
} finally {
    writeFileSync(join(output, "report.json"), JSON.stringify({ summary, errors, console: cdp.logs }, null, 2));
    await close();
}
process.exit(status);

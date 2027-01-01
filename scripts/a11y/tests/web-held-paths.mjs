#!/usr/bin/env node
// Opens the path fills of crates/cranpose/tests/effects-web on a WebGPU that
// compiles their programs late. A program for paths reads the sides between
// their slices. The one that draws every kind of shape stands in for it and
// reads the slices themselves, so the page lays its paths out anew once theirs
// land. It must show the same picture before and after that.
import assert from "node:assert/strict";
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { GPU_FLAGS, launchChrome } from "../chrome.mjs";

const [url, output] = process.argv.slice(2);
assert.ok(url && output, "pass the URL of the effects page and an output directory");

// The colours of a stand-in's slice may round apart from those of a side.
const MOST_LEVELS_APART = 1;
// The paths cover this many pixels of the page at least.
const FEWEST_PAINTED = 20000;
const PAGE_SETUP = `
    window.paths = { held: [], landed: new Set(), drawn: 0, frames: 0, errors: [] };
    let release;
    const released = new Promise(done => { release = done; });
    paths.release = release;
    const { createRenderPipelineAsync } = GPUDevice.prototype;
    GPUDevice.prototype.createRenderPipelineAsync = async function (descriptor) {
        const built = createRenderPipelineAsync.call(this, descriptor);
        if (!descriptor.vertex.entryPoint?.startsWith("vs_side")) return built;
        paths.held.push(descriptor.vertex.entryPoint);
        await released;
        const pipeline = await built;
        paths.landed.add(pipeline);
        return pipeline;
    };
    const { setPipeline } = GPURenderPassEncoder.prototype;
    GPURenderPassEncoder.prototype.setPipeline = function (pipeline) {
        paths.drawn += paths.landed.has(pipeline);
        return setPipeline.call(this, pipeline);
    };
    addEventListener("unhandledrejection", event => paths.errors.push(String(event.reason)));
    const { submit } = GPUQueue.prototype;
    GPUQueue.prototype.submit = function (buffers) {
        paths.frames++;
        return submit.call(this, buffers);
    };
`;
const PATHS = { x: 0, y: 0, width: 220, height: 320, scale: 1 };
const wait = milliseconds => new Promise(done => setTimeout(done, milliseconds));

const { cdp, close } = await launchChrome(["--window-size=400,900", ...GPU_FLAGS], output);

// Waits until the page submits no more frames.
async function rest() {
    let known, frames;
    do {
        known = frames;
        await wait(500);
        frames = await cdp.evaluate("paths.frames");
    } while (frames !== known);
}

// Clicks the page twice, which moves its paths and moves them back, and gives
// the picture of the last frame.
async function pictureAfterMoves(name) {
    for (let click = 0; click < 2; click++) {
        for (const type of ["mousePressed", "mouseReleased"]) {
            await cdp.send("Input.dispatchMouseEvent", { type, x: 100, y: 45, button: "left", clickCount: 1 });
        }
        await rest();
    }
    const { data } = await cdp.send("Page.captureScreenshot", { format: "png", clip: PATHS });
    writeFileSync(join(output, `${name}.png`), Buffer.from(data, "base64"));
    return data;
}

const compare = (one, other) => `(async () => {
    const pixels = async data => {
        const image = await createImageBitmap(await (await fetch("data:image/png;base64," + data)).blob());
        const canvas = new OffscreenCanvas(image.width, image.height).getContext("2d");
        canvas.drawImage(image, 0, 0);
        return canvas.getImageData(0, 0, image.width, image.height).data;
    };
    const [one, other] = [await pixels("${one}"), await pixels("${other}")];
    let apart = 0, painted = 0;
    for (let at = 0; at < one.length; at++) {
        apart = Math.max(apart, Math.abs(one[at] - other[at]));
        painted += Number(at % 4 === 2 && one[at] !== one[2]);
    }
    return { apart, painted };
})()`;

try {
    await cdp.send("Page.addScriptToEvaluateOnNewDocument", { source: PAGE_SETUP });
    await cdp.send("Page.navigate", { url: new URL("?paths", url).href });
    await cdp.until("window.paths?.frames > 0");
    await rest();
    // The page asks for these programs once a frame follows its first whole one.
    const before = await pictureAfterMoves("before");
    const held = await cdp.evaluate("paths.held");
    assert.ok(held.length > 0, "the page asks for programs of its paths");
    await cdp.evaluate("paths.release()");
    await cdp.until("paths.landed.size === paths.held.length");
    const after = await pictureAfterMoves("after");
    assert.ok(await cdp.evaluate("paths.drawn") > 0, "the page draws with them once they land");
    assert.deepEqual(await cdp.evaluate("paths.errors"), []);
    assert.deepEqual(cdp.logs.filter(line => /error|panicked|exception|fell back/i.test(line)), []);
    const { apart, painted } = await cdp.evaluate(compare(before, after));
    assert.ok(painted >= FEWEST_PAINTED, `the stand-in paints ${painted} pixels`);
    assert.ok(apart <= MOST_LEVELS_APART, `the pictures lie ${apart} levels apart`);
    console.log(`ok   (web-held-paths) ${held.length} programs land late, ${painted} pixels stay as they are`);
} finally {
    await close();
}

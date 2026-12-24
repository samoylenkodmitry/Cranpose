#!/usr/bin/env node
// Opens the page of crates/cranpose/tests/effects-web on a WebGL whose programs
// hold the browser's GPU process while they compile, as in Chrome without
// KHR_parallel_shader_compile: at their link, as on a phone, or at the first draw
// with them, as with Mesa on Linux. A call that asks the GPU process for an
// answer waits until the compiles sent before it are done, and a fence signals
// then. Once the first frame is drawn, no call of the page may wait for a
// compile: such a page answers no input. The page must still come to the picture that it draws with
// links in the background, so no stand-in may stay. A layer that rests draws
// from its kept copy after some frames, which moves a channel by 1 at most.
import assert from "node:assert/strict";
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { GPU_FLAGS, launchChrome } from "../chrome.mjs";

const [url, output] = process.argv.slice(2);
assert.ok(url && output, "pass the URL of the effects page and an output directory");

// How long the GPU process takes for a program.
const COMPILE_MS = 40;
// The page links this many programs after its first frame at least: with fewer
// this check would tell nothing.
const LINKS_BEHIND_FIRST_FRAME = 10;
const ANSWERS = [
    "getProgramParameter", "getShaderParameter", "getProgramInfoLog", "getUniformBlockIndex", "getUniformLocation",
    "getError", "readPixels", "getBufferSubData", "checkFramebufferStatus", "clientWaitSync",
];
const PAGE_SETUP = `
    Object.defineProperty(Navigator.prototype, "gpu", { get() { return undefined; } });
    window.links = { framesDrawn: 0, sent: 0, sentInFirstFrame: 0, read: 0, waits: [] };
    const ask = window.requestAnimationFrame;
    window.requestAnimationFrame = callback => ask.call(window, time => {
        callback(time);
        if (links.framesDrawn++ === 0) links.sentInFirstFrame = links.sent;
    });
    const gl = WebGL2RenderingContext.prototype;
    const { linkProgram, getProgramParameter } = gl;
    gl.linkProgram = function (program) { links.sent++; return linkProgram.call(this, program); };
    gl.getProgramParameter = function (program, name) {
        if (name === gl.LINK_STATUS) links.read++;
        return getProgramParameter.call(this, program, name);
    };
`;
const DRAWS = ["drawArrays", "drawElements", "drawArraysInstanced", "drawElementsInstanced"];
const compilesAt = when => `
    const { getExtension, getSupportedExtensions, fenceSync, getSyncParameter } = gl;
    const parallel = "KHR_parallel_shader_compile";
    gl.getExtension = function (name) { return name === parallel ? null : getExtension.call(this, name); };
    gl.getSupportedExtensions = function () {
        return getSupportedExtensions.call(this).filter(name => name !== parallel);
    };
    let compiled = 0, used;
    const uncompiled = new Set();
    const compile = program => {
        if (uncompiled.delete(program)) compiled = Math.max(performance.now(), compiled) + ${COMPILE_MS};
    };
    const { linkProgram: link, useProgram } = gl;
    gl.linkProgram = function (program) {
        uncompiled.add(program);
        if (${when === "link"}) compile(program);
        return link.call(this, program);
    };
    gl.useProgram = function (program) { used = program; return useProgram.call(this, program); };
    for (const name of ${JSON.stringify(DRAWS)}) {
        const draw = gl[name];
        gl[name] = function (...values) { compile(used); return draw.apply(this, values); };
    }
    for (const name of ${JSON.stringify(ANSWERS)}) {
        const answer = gl[name];
        gl[name] = function (...values) {
            const wait = compiled - performance.now();
            if (wait > 0) {
                if (links.framesDrawn > 0) links.waits.push(name + " waits " + wait.toFixed(1) + " ms");
                while (performance.now() < compiled);
            }
            return answer.apply(this, values);
        };
    }
    const behind = new WeakMap();
    gl.fenceSync = function (...values) {
        const fence = fenceSync.apply(this, values);
        behind.set(fence, compiled);
        return fence;
    };
    gl.getSyncParameter = function (fence, name) {
        const signaled = performance.now() >= behind.get(fence);
        return name === gl.SYNC_STATUS && !signaled ? gl.UNSIGNALED : getSyncParameter.call(this, fence, name);
    };
`;
const wait = milliseconds => new Promise(done => setTimeout(done, milliseconds));

// The largest difference of a channel between two pictures.
const difference = (cdp, ...pictures) => cdp.evaluate(`(async () => {
    const [one, other] = await Promise.all(${JSON.stringify(pictures)}.map(async data => {
        const image = await createImageBitmap(await (await fetch("data:image/png;base64," + data)).blob());
        const canvas = new OffscreenCanvas(image.width, image.height).getContext("2d");
        canvas.drawImage(image, 0, 0);
        return canvas.getImageData(0, 0, image.width, image.height).data;
    }));
    return one.length === other.length ? one.reduce((most, value, at) => Math.max(most, Math.abs(value - other[at])), 0) : 255;
})()`);

// Opens the page at `address` after `setup` and hands back its picture once it
// read every link it sent and sends no more, with what it noted and the
// picture's distance from `whole`.
async function open(address, setup, picture, whole) {
    const { cdp, close } = await launchChrome(["--window-size=400,800", ...GPU_FLAGS], output);
    try {
        await cdp.send("Page.addScriptToEvaluateOnNewDocument", { source: PAGE_SETUP + setup });
        await cdp.send("Page.navigate", { url: new URL(address, url).href });
        await cdp.until("window.links?.framesDrawn > 0 && window.effects !== undefined");
        let noted = {}, before;
        do {
            before = noted.sent;
            await wait(1000);
            noted = await cdp.evaluate("links");
        } while (noted.sent !== before || noted.read < noted.sent);
        const { data } = await cdp.send("Page.captureScreenshot", { format: "png" });
        writeFileSync(join(output, picture), Buffer.from(data, "base64"));
        assert.deepEqual(cdp.logs.filter(line => /error|panicked|exception|fell back/i.test(line)), []);
        return { ...noted, data, apart: whole && await difference(cdp, data, whole) };
    } finally {
        await close();
    }
}

const whole = await open("index.html", "", "whole.png");
for (const when of ["link", "draw"]) {
    for (const [name, address] of [["still", "index.html"], ["frame-loop", "index.html?frame-loop"]]) {
        const held = await open(address, compilesAt(when), `${name}-${when}.png`, whole.data);
        const behind = held.sent - held.sentInFirstFrame, page = `${name}, compiles at the ${when}`;
        assert.ok(behind >= LINKS_BEHIND_FIRST_FRAME, `${page}: ${behind} links after the first frame`);
        assert.deepEqual(held.waits, [], `${page}: the page waits for compiles after its first frame`);
        assert.ok(held.apart <= 1, `${page}: the page rests on another picture, ${held.apart} apart, see ${output}`);
        console.log(`ok   (web-held-links) ${page}: no wait for ${behind} programs after the first frame`);
    }
}

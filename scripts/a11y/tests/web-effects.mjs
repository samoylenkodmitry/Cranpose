#!/usr/bin/env node
// Opens the page of crates/cranpose/tests/effects-web on WebGL. The page has no
// shader of its own, so the module must hold no WGSL compiler, and each runtime
// shader of the framework must build from its GLSL without an error. An app that
// asks for frames and changes nothing in them must get the pipelines it draws
// with too, as must one with a finger on the screen, and an app at rest must ask
// for no frame. The page's canvas has no depth, and the squares of a 3D scene must
// hide each other all the same. A glass before them must show what they drew.
import assert from "node:assert/strict";
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { GPU_FLAGS, launchChrome } from "../chrome.mjs";

const [url, output] = process.argv.slice(2);
assert.ok(url && output, "pass the URL of the effects page and an output directory");

// The shaders that the page draws at rest: the runtime ones, and the fixed ones
// that take pipeline constants. The page lists them on WebGL alone. It also draws
// a mesh, a turned layer and an offset: their shaders take no constants, so only
// an error tells of them.
const DRAWN = [
    "LIQUID_GLASS", "GRADIENT_BLUR", "GRADIENT_CUT_MASK", "ROUNDED_ALPHA_MASK", "GRADIENT_FADE_DST_OUT",
    "GPU_TEXT_BRUSH_EFFECT", "SHAPE", "BLUR",
];
// The shader that a pressed toggle draws besides.
const DRAWN_PRESSED = "LIQUID_VIBRANCY";
// The shaders of the other controls in motion. The page builds them and the
// pressed toggle's ahead while it rests.
const WARMED_UP = ["LIQUID_TAB_LIGHTING", "LIQUID_CONTROL_CONTENT", "LIQUID_FLOATING_LIGHTING"];
const ALL = [...DRAWN, DRAWN_PRESSED, ...WARMED_UP];
// A message of the WGSL parser.
const COMPILER = "no definition in scope for identifier";
const PAGE_SETUP = `
    Object.defineProperty(Navigator.prototype, "gpu", { get() { return undefined; } });
    window.framesAsked = 0;
    const ask = window.requestAnimationFrame;
    window.requestAnimationFrame = callback => { framesAsked++; return ask.call(window, callback); };
`;
const wait = milliseconds => new Promise(done => setTimeout(done, milliseconds));

// How many frames the page asks for in a second once it built all it waits for.
async function framesAtRest(cdp) {
    let asked;
    for (let second = 0; second < 10 && asked !== 0; second++) {
        const before = await cdp.evaluate("framesAsked");
        await wait(1000);
        asked = await cdp.evaluate("framesAsked") - before;
    }
    return asked;
}

const pressToggle = cdp =>
    cdp.send("Input.dispatchMouseEvent", { type: "mousePressed", x: 45, y: 334, button: "left", clickCount: 1 });

// Opens the page at `address`, runs `atStart` once its code is there, waits until
// it built `shaders`, then runs `atEnd`.
async function check(address, folder, shaders, { atStart = async () => {}, atEnd = async () => {} } = {}) {
    mkdirSync(folder, { recursive: true });
    const { cdp, close } = await launchChrome(["--window-size=400,800", ...GPU_FLAGS], folder);
    const built = new Set();
    const read = async () => {
        for (const line of (await cdp.evaluate("effects.built_stages()")).split("\n")) built.add(line.split("|")[2]);
        return shaders.filter(name => !built.has(name));
    };
    try {
        await cdp.send("Page.addScriptToEvaluateOnNewDocument", { source: PAGE_SETUP });
        await cdp.send("Page.navigate", { url: new URL(address, url).href });
        await cdp.until("window.effects !== undefined");
        await atStart(cdp);
        const holdsCompiler = await cdp.evaluate(`(async () => {
            const wasm = await (await fetch('pkg/cranpose_effects_web_bg.wasm')).arrayBuffer();
            return new TextDecoder('latin1').decode(wasm).includes(${JSON.stringify(COMPILER)});
        })()`);
        assert.equal(holdsCompiler, false, "the page of the framework's effects links the WGSL compiler");
        let missing = await read();
        for (let tries = 0; tries < 200 && missing.length > 0; tries++) {
            await wait(200);
            missing = await read();
        }
        const { data } = await cdp.send("Page.captureScreenshot", { format: "png" });
        writeFileSync(join(folder, "effects.png"), Buffer.from(data, "base64"));
        writeFileSync(join(folder, "report.json"), JSON.stringify({ built: [...built], console: cdp.logs }, null, 2));
        assert.deepEqual(cdp.logs.filter(line => /error|panicked|exception|fell back/i.test(line)), []);
        assert.deepEqual(missing, [], `${folder}: the page did not build these shaders`);
        await atEnd(cdp);
    } catch (error) {
        console.error(cdp.logs.join("\n").slice(0, 4000));
        throw error;
    } finally {
        await close();
    }
}

// The colours of the page's pixels at `points`.
const pixels = async (cdp, points) => {
    const { data } = await cdp.send("Page.captureScreenshot", { format: "png" });
    return cdp.evaluate(`(async () => {
        const image = await createImageBitmap(await (await fetch("data:image/png;base64,${data}")).blob());
        const canvas = new OffscreenCanvas(image.width, image.height).getContext("2d");
        canvas.drawImage(image, 0, 0);
        return ${JSON.stringify(points)}.map(([x, y]) => canvas.getImageData(x, y, 1, 1).data.join(" "));
    })()`);
};

const [RED, GREEN, BLUE, BLACK] = ["255 0 0 255", "0 255 0 255", "0 0 255 255", "0 0 0 255"];

async function crossedPanes(cdp) {
    const context = "document.querySelector('canvas').getContext('webgl2').getContextAttributes()";
    const { depth, stencil } = await cdp.evaluate(context);
    assert.deepEqual({ depth, stencil }, { depth: false, stencil: false }, "the canvas's own buffers");
    const scene = [[100, 150], [200, 150], [215, 150], [255, 150], [10, 10], [100, 205]];
    const points = [0, 300].flatMap(top => scene.map(([x, y]) => [x, top + y]));
    const drawn = [0, 300].flatMap(() => [RED, BLUE, BLUE, BLACK, GREEN, BLACK]);
    let seen;
    for (let tries = 0; tries < 50 && seen?.join() !== drawn.join(); tries++) {
        await wait(200);
        seen = await pixels(cdp, points);
    }
    assert.deepEqual(seen, drawn, "in both scenes each square hides a half of the other, and the glass shows what lies behind it");
}

await check("index.html", output, ALL, {
    atEnd: async cdp => assert.equal(await framesAtRest(cdp), 0, "the page at rest asks for frames"),
});
await check("index.html?crossed-panes", join(output, "crossed-panes"), [], { atEnd: crossedPanes });
await check("index.html?frame-loop", join(output, "frame-loop"), DRAWN);
await check("index.html", join(output, "held"), [...DRAWN, DRAWN_PRESSED], { atStart: pressToggle });
console.log(`ok   (web-effects) WebGL built ${ALL.length} shaders of the framework without a WGSL compiler`);

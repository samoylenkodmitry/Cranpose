#!/usr/bin/env node
// Opens the page of crates/cranpose/tests/effects-web on WebGL. The page has no
// shader of its own, so the module must hold no WGSL compiler, and each runtime
// shader of the framework must build from its GLSL without an error.
import assert from "node:assert/strict";
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { GPU_FLAGS, launchChrome } from "../chrome.mjs";

const [url, output] = process.argv.slice(2);
assert.ok(url && output, "pass the URL of the effects page and an output directory");

// The runtime shaders, and the fixed ones that take pipeline constants. The page
// lists them on WebGL alone. It also draws a mesh, a turned layer and an offset:
// their shaders take no constants, so only an error tells of them.
const SHADERS = [
    "LIQUID_GLASS", "GRADIENT_BLUR", "GRADIENT_CUT_MASK", "ROUNDED_ALPHA_MASK", "GRADIENT_FADE_DST_OUT",
    "LIQUID_VIBRANCY", "LIQUID_TAB_LIGHTING", "LIQUID_CONTROL_CONTENT", "LIQUID_FLOATING_LIGHTING",
    "GPU_TEXT_BRUSH_EFFECT", "SHAPE", "BLUR",
];
// A message of the WGSL parser.
const COMPILER = "no definition in scope for identifier";

const { cdp, close } = await launchChrome(["--window-size=400,800", ...GPU_FLAGS], output);
const built = new Set();
const read = async () => {
    for (const line of (await cdp.evaluate("effects.built_stages()")).split("\n")) built.add(line.split("|")[2]);
    return SHADERS.filter(name => !built.has(name));
};
try {
    const source = "Object.defineProperty(Navigator.prototype, 'gpu', { get() { return undefined; } });";
    await cdp.send("Page.addScriptToEvaluateOnNewDocument", { source });
    await cdp.send("Page.navigate", { url: new URL("index.html", url).href });
    await cdp.until("window.effects !== undefined");
    const holdsCompiler = await cdp.evaluate(`(async () => {
        const wasm = await (await fetch('pkg/cranpose_effects_web_bg.wasm')).arrayBuffer();
        return new TextDecoder('latin1').decode(wasm).includes(${JSON.stringify(COMPILER)});
    })()`);
    assert.equal(holdsCompiler, false, "the page of the framework's effects links the WGSL compiler");
    let missing = await read();
    for (let wait = 0; wait < 200 && missing.length > 0; wait++) {
        await new Promise(done => setTimeout(done, 200));
        missing = await read();
    }
    const { data } = await cdp.send("Page.captureScreenshot", { format: "png" });
    writeFileSync(join(output, "effects.png"), Buffer.from(data, "base64"));
    writeFileSync(join(output, "report.json"), JSON.stringify({ built: [...built], console: cdp.logs }, null, 2));
    assert.deepEqual(cdp.logs.filter(line => /error|panicked|exception|fell back/i.test(line)), []);
    assert.deepEqual(missing, [], "the page did not build these shaders");
    console.log(`ok   (web-effects) WebGL built ${SHADERS.length} shaders of the framework without a WGSL compiler`);
} catch (error) {
    console.error(cdp.logs.join("\n").slice(0, 4000));
    throw error;
} finally {
    await close();
}

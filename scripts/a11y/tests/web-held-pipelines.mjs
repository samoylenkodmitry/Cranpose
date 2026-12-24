#!/usr/bin/env node
// Opens the page of crates/cranpose/tests/effects-web on a WebGPU whose compiles
// in the background take their time. The page shows a glass first. A click folds
// the edge of that glass and shows all the other effects. The page may hold a few
// programs of effects open at once at most, because more take the threads that its
// frames need, and no frame may wait for one. The folded glass draws its last look
// meanwhile, so its program comes after those that have nothing in their place.
import assert from "node:assert/strict";
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { GPU_FLAGS, launchChrome } from "../chrome.mjs";

const [url, output] = process.argv.slice(2);
assert.ok(url && output, "pass the URL of the effects page and an output directory");

// How long a compile in the background stays open at least.
const COMPILE_MS = 150;
// The click shows this many effects at least that have nothing in their place.
const NEW_EFFECTS = 10;
const MOST_AT_ONCE = 4;
const PAGE_SETUP = `
    window.compiles = { effects: [], open: 0, openEffects: 0, most: 0, held: [], errors: [] };
    const { createRenderPipelineAsync, createRenderPipeline } = GPUDevice.prototype;
    GPUDevice.prototype.createRenderPipelineAsync = async function (descriptor) {
        const effect = Number(descriptor.label === "RuntimeShader Effect Pipeline");
        compiles.open++;
        compiles.openEffects += effect;
        if (effect) {
            const constants = descriptor.fragment.constants ?? {};
            const folded = "GLASS_PANE_OFF" in constants && !constants.GLASS_FOLD_OFF;
            compiles.effects.push(folded ? "folded glass" : "other");
            compiles.most = Math.max(compiles.most, compiles.openEffects);
        }
        try {
            const built = createRenderPipelineAsync.call(this, descriptor);
            await new Promise(done => setTimeout(done, ${COMPILE_MS}));
            return await built;
        } catch (error) {
            compiles.errors.push(String(error));
            throw error;
        } finally {
            compiles.open--;
            compiles.openEffects -= effect;
        }
    };
    GPUDevice.prototype.createRenderPipeline = function (descriptor) {
        compiles.held.push(descriptor.label);
        return createRenderPipeline.call(this, descriptor);
    };
`;
const wait = milliseconds => new Promise(done => setTimeout(done, milliseconds));

const { cdp, close } = await launchChrome(["--window-size=400,900", ...GPU_FLAGS], output);

// What the page compiled since the last call, once it compiles no more.
async function settled() {
    let known, compiles;
    do {
        known = compiles?.effects.length;
        await wait(1000);
        compiles = await cdp.evaluate("compiles");
    } while (compiles.effects.length !== known || compiles.open > 0);
    await cdp.evaluate("Object.assign(compiles, { effects: [], most: 0, held: [] })");
    return compiles;
}

async function picture(name) {
    const { data } = await cdp.send("Page.captureScreenshot", { format: "png" });
    writeFileSync(join(output, name), Buffer.from(data, "base64"));
}

try {
    await cdp.send("Page.addScriptToEvaluateOnNewDocument", { source: PAGE_SETUP });
    await cdp.send("Page.navigate", { url: new URL("?glass-first", url).href });
    await cdp.until("window.compiles?.effects.length > 0");
    await settled();
    await picture("glass.png");
    for (const type of ["mousePressed", "mouseReleased"]) {
        await cdp.send("Input.dispatchMouseEvent", { type, x: 90, y: 45, button: "left", clickCount: 1 });
    }
    const { effects, most, held, errors } = await settled();
    await picture("effects.png");
    writeFileSync(join(output, "compiles.json"), JSON.stringify({ effects, most, held }, null, 1));
    assert.deepEqual(errors, []);
    assert.deepEqual(cdp.logs.filter(line => /error|panicked|exception|fell back/i.test(line)), []);
    assert.deepEqual(held, [], "a frame waits for a program");
    assert.ok(most <= MOST_AT_ONCE, `the page holds ${most} programs of effects open at once`);
    const ahead = effects.indexOf("folded glass");
    assert.ok(ahead >= NEW_EFFECTS, `${ahead} programs of effects go ahead of the folded glass`);
    console.log(`ok   (web-held-pipelines) ${effects.length} effects, ${most} at once, ${ahead} ahead of the folded glass`);
} finally {
    await close();
}

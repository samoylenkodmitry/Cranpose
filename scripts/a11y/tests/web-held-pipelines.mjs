#!/usr/bin/env node
// Opens the page of crates/cranpose/tests/effects-web on a WebGPU whose compiles
// in the background take their time. The page shows a glass first. A click folds
// the edge of that glass and shows all the other effects. The page may hold a few
// compiles open at once at most, because more take the threads that its frames
// need, and no frame may wait for one. The folded glass draws its last look
// meanwhile, so its program comes after those that have nothing in their place.
import assert from "node:assert/strict";
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { GPU_FLAGS, launchChrome } from "../chrome.mjs";

const [url, output] = process.argv.slice(2);
assert.ok(url && output, "pass the URL of the effects page and an output directory");

// How long a compile in the background stays open at least.
const COMPILE_MS = 150;
// The click asks for this many programs at least: with fewer this check would
// tell nothing.
const COMPILES_BEHIND_CLICK = 20;
const MOST_AT_ONCE = 4;
const PAGE_SETUP = `
    window.compiles = { sent: [], open: 0, most: 0, held: [], errors: [] };
    const kind = ({ label, fragment }) => {
        const constants = fragment?.constants ?? {};
        return "GLASS_PANE_OFF" in constants && !constants.GLASS_FOLD_OFF ? "folded glass" : label;
    };
    const { createRenderPipelineAsync, createRenderPipeline } = GPUDevice.prototype;
    GPUDevice.prototype.createRenderPipelineAsync = async function (descriptor) {
        compiles.sent.push(kind(descriptor));
        compiles.most = Math.max(compiles.most, ++compiles.open);
        try {
            const built = createRenderPipelineAsync.call(this, descriptor);
            await new Promise(done => setTimeout(done, ${COMPILE_MS}));
            return await built;
        } catch (error) {
            compiles.errors.push(String(error));
            throw error;
        } finally {
            compiles.open--;
        }
    };
    GPUDevice.prototype.createRenderPipeline = function (descriptor) {
        compiles.held.push(kind(descriptor));
        return createRenderPipeline.call(this, descriptor);
    };
`;
const wait = milliseconds => new Promise(done => setTimeout(done, milliseconds));

const { cdp, close } = await launchChrome(["--window-size=400,900", ...GPU_FLAGS], output);

// What the page compiled since the last call, once it compiles no more.
async function settled() {
    let sent, compiles;
    do {
        sent = compiles?.sent.length;
        await wait(1000);
        compiles = await cdp.evaluate("compiles");
    } while (compiles.sent.length !== sent || compiles.open > 0);
    await cdp.evaluate("Object.assign(compiles, { sent: [], most: 0, held: [] })");
    return compiles;
}

async function picture(name) {
    const { data } = await cdp.send("Page.captureScreenshot", { format: "png" });
    writeFileSync(join(output, name), Buffer.from(data, "base64"));
}

try {
    await cdp.send("Page.addScriptToEvaluateOnNewDocument", { source: PAGE_SETUP });
    await cdp.send("Page.navigate", { url: new URL("?glass-first", url).href });
    await cdp.until("window.compiles?.sent.length > 0");
    await settled();
    await picture("glass.png");
    for (const type of ["mousePressed", "mouseReleased"]) {
        await cdp.send("Input.dispatchMouseEvent", { type, x: 90, y: 45, button: "left", clickCount: 1 });
    }
    const { sent, most, held, errors } = await settled();
    await picture("effects.png");
    writeFileSync(join(output, "compiles.json"), JSON.stringify({ sent, most, held }, null, 1));
    assert.deepEqual(errors, []);
    assert.deepEqual(cdp.logs.filter(line => /error|panicked|exception|fell back/i.test(line)), []);
    assert.ok(sent.length >= COMPILES_BEHIND_CLICK, `the click asks for ${sent.length} programs`);
    assert.ok(most <= MOST_AT_ONCE, `the page holds ${most} compiles open at once`);
    assert.deepEqual(held, [], "a frame waits for a program");
    const folded = sent.indexOf("folded glass");
    console.log(`ok   (web-held-pipelines) ${sent.length} programs, ${most} at once at most, the folded glass ${folded + 1}.`);
} finally {
    await close();
}

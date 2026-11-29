#!/usr/bin/env node
// Opens the packaged web demo in browsers that cannot start the GPU renderer:
// 1. Safari's Lockdown Mode removes WebAssembly from the page.
// 2. Scripts disabled shows the noscript notice with no spinner text.
// 3. A browser with no GPU (`--disable-gpu --disable-software-rasterizer --disable-webgl`)
//    stops before `create_surface` and shows a plain-language graphics acceleration notice
//    with folded technical details.
// 4. A browser where `navigator.gpu` exists with `requestAdapter() === null` and no WebGL2
//    context (e.g. after a GPU process crash or hardware acceleration off) shows the same
//    readable notice instead of a raw wgpu `CreateSurfaceError`.
import assert from "node:assert/strict";
import { launchChrome } from "../chrome.mjs";

const url = process.argv[2];
const output = process.argv[3];
assert.ok(url && output, "pass the URL of the packaged web demo and an output directory");

// The lines of text the page shows a reader.
const SHOWN_LINES = `document.body.innerText.split("\\n").map(line => line.trim()).filter(Boolean)`;

async function assertNoGpuNotice(cdp, label) {
    await cdp.until("window.__cranposeAppState?.phase === 'error'", 30_000);
    const view = await cdp.evaluate(`(() => {
        const overlay = document.querySelector("[data-cranpose-startup-error]");
        const details = overlay ? overlay.querySelector("details") : null;
        const closedText = document.body.innerText;
        const detailsWasClosed = details ? !details.open : false;
        if (details) details.open = true;
        const expandedDetails = details ? details.innerText : "";
        return {
            hasOverlay: !!overlay,
            alertCount: [...document.querySelectorAll('[role="alert"]')].filter(el => {
                const style = getComputedStyle(el);
                const rect = el.getBoundingClientRect();
                return style.display !== "none" && style.visibility !== "hidden"
                    && rect.width > 0 && rect.height > 0;
            }).length,
            heading: overlay?.querySelector("h1")?.textContent?.trim() ?? "",
            closedText,
            detailsWasClosed,
            expandedDetails,
            hasReload: !!overlay?.querySelector("button"),
        };
    })()`);
    assert.equal(view.hasOverlay, true, `${label}: framework renders the startup error overlay`);
    assert.equal(view.alertCount, 1, `${label}: page shows exactly one visible alert`);
    assert.equal(view.heading, "Cranpose couldn\u2019t start", `${label}: heading matches`);
    assert.match(view.closedText, /graphics acceleration turned off/i, `${label}: explains graphics acceleration is off`);
    assert.match(view.closedText, /neither WebGPU nor WebGL/i, `${label}: states neither WebGPU nor WebGL is available`);
    assert.match(view.closedText, /Use graphics acceleration when available/, `${label}: names Chrome/Edge setting`);
    assert.match(view.closedText, /chrome:\/\/gpu/, `${label}: mentions chrome://gpu`);
    assert.match(view.closedText, /Firefox/i, `${label}: mentions Firefox`);
    assert.match(view.closedText, /Safari/i, `${label}: mentions Safari`);
    assert.doesNotMatch(view.closedText, /CreateSurfaceError|canvas already in use/, `${label}: hides raw wgpu surface error`);
    assert.equal(view.detailsWasClosed, true, `${label}: technical details start folded`);
    assert.match(view.expandedDetails, /WebGPU adapter: unavailable/, `${label}: folded details name WebGPU probe`);
    assert.match(view.expandedDetails, /WebGL2 context: unavailable/, `${label}: folded details name WebGL2 probe`);
    assert.equal(view.hasReload, true, `${label}: offers a reload button`);
    console.log(`ok   ${label}`);
}

let failure;
{
    const { cdp, close } = await launchChrome([], output);
    try {
        await cdp.send("Page.addScriptToEvaluateOnNewDocument", { source: "delete globalThis.WebAssembly;" });
        await cdp.send("Page.navigate", { url });
        await cdp.until("window.__cranposeAppState?.phase === 'error'");
        const [heading, reason, ...rest] = await cdp.evaluate(SHOWN_LINES);
        assert.equal(heading, "Cranpose couldn\u2019t start", "the page shows one heading");
        assert.match(reason, /WebAssembly.*Lockdown Mode/, "the page names the cause and Safari's Lockdown Mode");
        assert.deepEqual(rest, ["Reload"], "the page offers a reload and nothing else");
        console.log("ok   a page without WebAssembly names Lockdown Mode");

        await cdp.send("Emulation.setScriptExecutionDisabled", { value: true });
        await cdp.send("Page.navigate", { url });
        await cdp.until("document.readyState === 'complete'");
        assert.deepEqual(await cdp.evaluate(SHOWN_LINES), [
            "Cranpose",
            "The demo needs JavaScript. Turn JavaScript on in the browser\u2019s settings, then reload the page.",
        ], "a page without scripts asks for them and shows no spinner text");
        console.log("ok   a page without scripts asks for JavaScript");
    } catch (error) {
        failure = error;
        console.log("FAIL " + error.message);
        for (const line of cdp.logs.slice(-40)) console.log("     " + line);
    } finally {
        await close();
    }
}

if (!failure) {
    const { cdp, close } = await launchChrome(
        ["--disable-gpu", "--disable-software-rasterizer", "--disable-webgl"],
        output,
    );
    try {
        await cdp.send("Page.navigate", { url });
        await assertNoGpuNotice(cdp, "a browser launched with GPU disabled shows the plain graphics acceleration notice");
    } catch (error) {
        failure = error;
        console.log("FAIL " + error.message);
        for (const line of cdp.logs.slice(-40)) console.log("     " + line);
    } finally {
        await close();
    }
}

if (!failure) {
    const { cdp, close } = await launchChrome([], output);
    try {
        await cdp.send("Page.addScriptToEvaluateOnNewDocument", {
            source: `
                Object.defineProperty(navigator, "gpu", {
                    configurable: true,
                    value: { requestAdapter: () => Promise.resolve(null) },
                });
                const origGetContext = HTMLCanvasElement.prototype.getContext;
                HTMLCanvasElement.prototype.getContext = function(type, ...args) {
                    if (type === "webgl2" || type === "webgl") return null;
                    return origGetContext.call(this, type, ...args);
                };
            `,
        });
        await cdp.send("Page.navigate", { url });
        await assertNoGpuNotice(
            cdp,
            "a browser with navigator.gpu returning no adapter and no WebGL2 stops before create_surface",
        );
    } catch (error) {
        failure = error;
        console.log("FAIL " + error.message);
        for (const line of cdp.logs.slice(-40)) console.log("     " + line);
    } finally {
        await close();
    }
}

if (failure) process.exit(1);

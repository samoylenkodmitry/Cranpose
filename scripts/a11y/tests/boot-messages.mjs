#!/usr/bin/env node
// Opens the packaged web demo in browsers that cannot start the GPU renderer:
// 1. Safari's Lockdown Mode removes WebAssembly from the page.
// 2. Scripts disabled shows the noscript notice with no spinner text.
// 3. A browser with no GPU (`--disable-gpu --disable-software-rasterizer --disable-webgl`)
//    stops before `create_surface` and shows a probe-backed notice with folded details.
// 4. A browser where `navigator.gpu` exists with `requestAdapter() === null` and no WebGL2
//    context shows the same probe-backed notice instead of a raw wgpu `CreateSurfaceError`.
// 5. A rejected WebGPU probe or throwing WebGL2 probe surfaces the browser's errors without
//    guessing a cause.
// 6. A forced backend override (`?backend=gl` or `?backend=webgpu`) that fails while the other
//    backend works says which backend is available and does not report false probe failures.
import assert from "node:assert/strict";
import { launchChrome } from "../chrome.mjs";

const url = process.argv[2];
const output = process.argv[3];
assert.ok(url && output, "pass the URL of the packaged web demo and an output directory");

// The lines of text the page shows a reader.
const SHOWN_LINES = `document.body.innerText.split("\\n").map(line => line.trim()).filter(Boolean)`;

async function readOverlay(cdp) {
    await cdp.until("window.__cranposeAppState?.phase === 'error'", 30_000);
    return cdp.evaluate(`(() => {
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
}

function assertCommonOverlay(view, label) {
    assert.equal(view.hasOverlay, true, `${label}: framework renders the startup error overlay`);
    assert.equal(view.alertCount, 1, `${label}: page shows exactly one visible alert`);
    assert.equal(view.heading, "Cranpose couldn\u2019t start", `${label}: heading matches`);
    assert.doesNotMatch(view.closedText, /CreateSurfaceError|canvas already in use/, `${label}: hides raw wgpu surface error`);
    assert.doesNotMatch(view.closedText, /graphics acceleration turned off/i, `${label}: does not claim a cause the probe did not observe`);
    assert.equal(view.detailsWasClosed, true, `${label}: technical details start folded`);
    assert.equal(view.hasReload, true, `${label}: offers a reload button`);
}

function assertBrowserHelpCopy(view, label) {
    assert.match(view.closedText, /Use graphics acceleration when available/, `${label}: names Chrome/Edge setting`);
    assert.match(view.closedText, /chrome:\/\/gpu/, `${label}: mentions chrome://gpu`);
    assert.match(view.closedText, /Use recommended performance settings/, `${label}: names Firefox prerequisite checkbox`);
    assert.match(view.closedText, /Use hardware acceleration when available/, `${label}: names Firefox acceleration checkbox`);
    assert.match(view.closedText, /restart Firefox/i, `${label}: notes Firefox restart`);
    assert.match(view.closedText, /Settings for this Website/, `${label}: names Safari per-site settings`);
    assert.match(view.closedText, /Enable Lockdown Mode/, `${label}: names Safari Lockdown Mode toggle`);
    assert.doesNotMatch(view.closedText, /enable WebGL in Safari/i, `${label}: omits nonexistent Safari WebGL setting`);
}

async function assertNoGpuNotice(cdp, label) {
    const view = await readOverlay(cdp);
    assertCommonOverlay(view, label);
    assert.match(view.closedText, /did not provide WebGPU.*or WebGL2/i, `${label}: states both backends failed`);
    assertBrowserHelpCopy(view, label);
    assert.match(view.expandedDetails, /WebGPU: unavailable/, `${label}: folded details name WebGPU probe`);
    assert.match(view.expandedDetails, /WebGL2: unavailable/, `${label}: folded details name WebGL2 probe`);
    console.log(`ok   ${label}`);
    return view;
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
        const view = await assertNoGpuNotice(
            cdp,
            "a browser with navigator.gpu returning no adapter and no WebGL2 stops before create_surface",
        );
        assert.match(view.expandedDetails, /requestAdapter\(\) returned null/, "reports null adapter");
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
                    value: {
                        requestAdapter: () => Promise.reject(new DOMException("GPU adapter blocked by policy", "SecurityError")),
                    },
                });
                const origGetContext = HTMLCanvasElement.prototype.getContext;
                HTMLCanvasElement.prototype.getContext = function(type, ...args) {
                    if (type === "webgl2" || type === "webgl") {
                        throw new Error("WebGL2 context creation blocked");
                    }
                    return origGetContext.call(this, type, ...args);
                };
            `,
        });
        await cdp.send("Page.navigate", { url });
        const label = "a rejected WebGPU probe and throwing WebGL2 probe surface their browser errors";
        const view = await readOverlay(cdp);
        assertCommonOverlay(view, label);
        assertBrowserHelpCopy(view, label);
        assert.match(view.closedText, /SecurityError: GPU adapter blocked by policy/, `${label}: shows WebGPU rejection`);
        assert.match(view.closedText, /Error: WebGL2 context creation blocked/, `${label}: shows WebGL2 throw`);
        assert.match(view.expandedDetails, /WebGPU: error \(SecurityError: GPU adapter blocked by policy\)/, `${label}: details record WebGPU error`);
        assert.match(view.expandedDetails, /WebGL2: error \(Error: WebGL2 context creation blocked\)/, `${label}: details record WebGL2 error`);
        console.log(`ok   ${label}`);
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
                    value: { requestAdapter: () => Promise.resolve({ features: new Set() }) },
                });
                const origGetContext = HTMLCanvasElement.prototype.getContext;
                HTMLCanvasElement.prototype.getContext = function(type, ...args) {
                    if (type === "webgl2" || type === "webgl") return null;
                    return origGetContext.call(this, type, ...args);
                };
            `,
        });
        const forcedGl = new URL(url);
        forcedGl.searchParams.set("backend", "gl");
        await cdp.send("Page.navigate", { url: forcedGl.toString() });
        const label = "a forced ?backend=gl override that fails while WebGPU works names WebGPU as available";
        const view = await readOverlay(cdp);
        assertCommonOverlay(view, label);
        assert.match(view.closedText, /WebGL2 is unavailable.*though WebGPU is available/i, `${label}: explains WebGPU works`);
        assert.match(view.closedText, /Reload without \?backend=gl/, `${label}: tells reader how to drop override`);
        assert.match(view.expandedDetails, /backend preference: gl/, `${label}: records gl preference`);
        assert.match(view.expandedDetails, /WebGPU: available \(skipped by \?backend=gl\)/, `${label}: reports WebGPU available`);
        assert.doesNotMatch(view.expandedDetails, /requestAdapter\(\) returned null/, `${label}: never reports a false null adapter`);
        assert.match(view.expandedDetails, /WebGL2: unavailable/, `${label}: reports WebGL2 unavailable`);
        console.log(`ok   ${label}`);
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
                    value: { requestAdapter: () => Promise.reject(new Error("WebGPU disabled by test")) },
                });
                const origGetContext = HTMLCanvasElement.prototype.getContext;
                HTMLCanvasElement.prototype.getContext = function(type, ...args) {
                    if (type === "webgl2") return { getExtension: () => null };
                    return origGetContext.call(this, type, ...args);
                };
            `,
        });
        const forcedWebGpu = new URL(url);
        forcedWebGpu.searchParams.set("backend", "webgpu");
        await cdp.send("Page.navigate", { url: forcedWebGpu.toString() });
        const label = "a forced ?backend=webgpu override that fails while WebGL2 works names WebGL2 as available";
        const view = await readOverlay(cdp);
        assertCommonOverlay(view, label);
        assert.match(view.closedText, /WebGPU is unavailable.*WebGPU disabled by test.*though WebGL2 is available/i, `${label}: reports WebGPU error and WebGL2 availability`);
        assert.match(view.closedText, /Reload without \?backend=webgpu/, `${label}: tells reader how to drop override`);
        assert.match(view.expandedDetails, /backend preference: webgpu/, `${label}: records webgpu preference`);
        assert.match(view.expandedDetails, /WebGPU: error \(Error: WebGPU disabled by test\)/, `${label}: details record WebGPU error`);
        assert.match(view.expandedDetails, /WebGL2: available \(skipped by \?backend=webgpu\)/, `${label}: details record WebGL2 available`);
        console.log(`ok   ${label}`);
    } catch (error) {
        failure = error;
        console.log("FAIL " + error.message);
        for (const line of cdp.logs.slice(-40)) console.log("     " + line);
    } finally {
        await close();
    }
}

if (failure) process.exit(1);

#!/usr/bin/env node
// Opens a combined-bundle Cranpose web app (`renderer-wgpu` + `renderer-pixels`
// in one module), triggers a post-probe GPU startup failure so the runtime swaps
// the canvas in the DOM and starts the CPU 2D renderer, moves the live canvas
// into a floating child window, pauses the original page's animation frames, and
// confirms the floating window drives frames and redraws on interaction and resize.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { GPU_FLAGS, launchChrome } from "../chrome.mjs";

const url = process.argv[2];
const output = process.argv[3];
assert.ok(url && output, "pass the URL of the combined web demo and an output directory");

const pause = ms => new Promise(resolve => setTimeout(resolve, ms));

const { cdp, close } = await launchChrome(["--window-size=900,760"], output);

let failure;
try {
    await cdp.send("Page.addScriptToEvaluateOnNewDocument", {
        source: `
            window.__combinedState = {
                initialCanvas: null,
                adapterCalls: 0,
                hiddenPageRafCalls: 0,
                floatingRafCalls: 0,
                pauseOriginalPage: false,
            };
            document.addEventListener("DOMContentLoaded", () => {
                window.__combinedState.initialCanvas = document.getElementById("coroflow-canvas");
            });
            const origPageRaf = window.requestAnimationFrame.bind(window);
            window.requestAnimationFrame = (cb) => {
                if (window.__combinedState.pauseOriginalPage) {
                    window.__combinedState.hiddenPageRafCalls += 1;
                    return 0;
                }
                return origPageRaf(cb);
            };
            // Return an adapter for the first probe so the combined bundle enters
            // wgpu startup and locks the original canvas to a GPU context, fail
            // wgpu's open_device adapter request, and hide WebGL so Auto skips the
            // WebGL2 step and swaps to the CPU 2D renderer.
            Object.defineProperty(navigator, "gpu", {
                configurable: true,
                value: {
                    requestAdapter: () => {
                        window.__combinedState.adapterCalls += 1;
                        return Promise.resolve(
                            window.__combinedState.adapterCalls === 1
                                ? { features: new Set() }
                                : null,
                        );
                    },
                },
            });
            const origGetContext = HTMLCanvasElement.prototype.getContext;
            HTMLCanvasElement.prototype.getContext = function(type, ...args) {
                if (type === "webgl2" || type === "webgl") return null;
                return origGetContext.call(this, type, ...args);
            };
        `,
    });

    await cdp.send("Page.navigate", { url });
    await cdp.until(`(() => {
        const canvas = document.getElementById("coroflow-canvas");
        if (!canvas || canvas.getAttribute("data-cranpose-backend") !== "cpu") return false;
        if (canvas.width <= 0 || canvas.height <= 0) return false;
        const ctx = canvas.getContext("2d");
        if (!ctx) return false;
        const data = ctx.getImageData(0, 0, canvas.width, canvas.height).data;
        const colors = new Set();
        for (let i = 0; i < data.length; i += 16) {
            colors.add((data[i] << 24) | (data[i + 1] << 16) | (data[i + 2] << 8) | data[i + 3]);
            if (colors.size >= 8) return true;
        }
        return false;
    })()`, 30_000);

    const swapped = await cdp.evaluate(`(() => {
        const live = document.getElementById("coroflow-canvas");
        return {
            replaced: !!window.__combinedState.initialCanvas && live !== window.__combinedState.initialCanvas,
            backend: live?.getAttribute("data-cranpose-backend") ?? "",
            adapterCalls: window.__combinedState.adapterCalls,
            noticeLabel: document.querySelector("[data-cranpose-cpu-notice] .label")?.textContent?.trim() ?? "",
        };
    })()`);
    assert.equal(swapped.replaced, true, "combined fallback must replace the GPU-bound canvas in the DOM");
    assert.equal(swapped.backend, "cpu", "combined fallback must select CPU 2D backend");
    assert.equal(swapped.noticeLabel, "Drawing without a GPU", "combined fallback must show CPU notice");

    // Move the live canvas into a floating window (a distinct Document + Window)
    // and pause the original page's requestAnimationFrame as browsers do when the
    // opener tab is hidden.
    await cdp.evaluate(`(() => {
        const live = document.getElementById("coroflow-canvas");
        const frame = document.createElement("iframe");
        frame.id = "floating-host";
        frame.style.cssText = "position:fixed;left:0;top:0;width:760px;height:720px;border:0;z-index:10;";
        document.body.appendChild(frame);
        const floatDoc = frame.contentDocument;
        const floatStyle = floatDoc.createElement("style");
        floatStyle.textContent = "html, body { margin: 0; height: 100%; overflow: hidden; } canvas { display: block; width: 100vw; height: 100vh; }";
        floatDoc.head.appendChild(floatStyle);
        const floatWin = frame.contentWindow;
        const origFloatRaf = floatWin.requestAnimationFrame.bind(floatWin);
        floatWin.requestAnimationFrame = (cb) => {
            window.__combinedState.floatingRafCalls += 1;
            return origFloatRaf(cb);
        };
        floatDoc.body.appendChild(live);
        window.__combinedState.pauseOriginalPage = true;
    })()`);

    await pause(150);
    const beforeHash = await cdp.evaluate(`(() => {
        const canvas = document.getElementById("floating-host").contentDocument.getElementById("coroflow-canvas");
        const data = canvas.getContext("2d").getImageData(0, 0, canvas.width, canvas.height).data;
        let binary = "";
        const chunk = 0x8000;
        for (let i = 0; i < data.length; i += chunk) {
            binary += String.fromCharCode.apply(null, data.subarray(i, i + chunk));
        }
        return { width: canvas.width, height: canvas.height, b64: btoa(binary) };
    })()`);
    const hashBefore = createHash("sha256").update(Buffer.from(beforeHash.b64, "base64")).digest("hex");

    // Click the Diagnostics tab button inside the floating window (bottom-right of the tab bar),
    // which requires the floating window's own rAF loop to run while the original page is paused.
    await cdp.evaluate(`(() => {
        const frame = document.getElementById("floating-host");
        const canvas = frame.contentDocument.getElementById("coroflow-canvas");
        const rect = canvas.getBoundingClientRect();
        const x = rect.left + rect.width * 0.72;
        const y = rect.top + rect.height - 28;
        for (const type of ["pointermove", "pointerdown", "pointerup"]) {
            canvas.dispatchEvent(new PointerEvent(type, {
                bubbles: true,
                cancelable: true,
                clientX: x,
                clientY: y,
                pointerId: 1,
                pointerType: "mouse",
                isPrimary: true,
                button: 0,
                buttons: type === "pointerdown" ? 1 : 0,
            }));
        }
    })()`);

    await cdp.until("window.__combinedState.floatingRafCalls >= 1", 10_000);
    await pause(250);

    // Also resize the floating window so CanvasWatch follows the live canvas into
    // the floating window and reshapes + redraws it there.
    await cdp.evaluate(`(() => {
        const frame = document.getElementById("floating-host");
        frame.style.width = "600px";
        frame.style.height = "520px";
    })()`);
    await cdp.until(`(() => {
        const canvas = document.getElementById("floating-host").contentDocument.getElementById("coroflow-canvas");
        return canvas.width !== ${beforeHash.width} && canvas.width > 0 && canvas.height > 0;
    })()`, 10_000);
    await pause(250);

    const after = await cdp.evaluate(`(() => {
        const canvas = document.getElementById("floating-host").contentDocument.getElementById("coroflow-canvas");
        const data = canvas.getContext("2d").getImageData(0, 0, canvas.width, canvas.height).data;
        const colors = new Set();
        for (let i = 0; i < data.length; i += 16) {
            colors.add((data[i] << 24) | (data[i + 1] << 16) | (data[i + 2] << 8) | data[i + 3]);
            if (colors.size >= 8) break;
        }
        let binary = "";
        const chunk = 0x8000;
        for (let i = 0; i < data.length; i += chunk) {
            binary += String.fromCharCode.apply(null, data.subarray(i, i + chunk));
        }
        return {
            width: canvas.width,
            height: canvas.height,
            colorCount: colors.size,
            b64: btoa(binary),
            hiddenPageRafCalls: window.__combinedState.hiddenPageRafCalls,
            floatingRafCalls: window.__combinedState.floatingRafCalls,
        };
    })()`);
    const hashAfter = createHash("sha256").update(Buffer.from(after.b64, "base64")).digest("hex");

    assert.ok(after.floatingRafCalls >= 1, "floating window must drive animation frames for the swapped CPU canvas");
    assert.equal(after.hiddenPageRafCalls, 0, "hidden original page must not be asked for frames after canvas floats");
    assert.ok(after.colorCount >= 8, "floating CPU canvas must render visible content after resize");
    assert.notEqual(hashAfter, hashBefore, "floating CPU canvas pixels must update after interaction and resize");
    console.log(
        `ok   combined-bundle CPU fallback follows swapped canvas into floating window (floating rAF=${after.floatingRafCalls}, hidden page rAF=${after.hiddenPageRafCalls}, ${beforeHash.width}x${beforeHash.height} -> ${after.width}x${after.height})`,
    );
} catch (error) {
    failure = error;
    console.log("FAIL combined-bundle floating window fallback: " + error.message);
    for (const line of cdp.logs.slice(-40)) console.log("     " + line);
} finally {
    await close();
}
if (failure) process.exit(1);

// Verify WebGL2 First Start opens exactly one WebGL2 context on the live canvas
// (no throwaway probe canvas) and skips IndexedDB before any cache was saved.
const glRun = await launchChrome(["--window-size=900,760", ...GPU_FLAGS], output);
try {
    await glRun.cdp.send("Page.addScriptToEvaluateOnNewDocument", {
        source: `
            window.__coldStartStats = { glCalls: 0, idbOpens: 0, connected: [] };
            const origGetContext = HTMLCanvasElement.prototype.getContext;
            HTMLCanvasElement.prototype.getContext = function(type, ...args) {
                if (type === "webgl2" || type === "webgl") {
                    window.__coldStartStats.glCalls += 1;
                    window.__coldStartStats.connected.push(this.isConnected);
                }
                return origGetContext.call(this, type, ...args);
            };
            if (window.indexedDB && typeof indexedDB.open === "function") {
                const origOpen = indexedDB.open.bind(indexedDB);
                indexedDB.open = function(...args) {
                    window.__coldStartStats.idbOpens += 1;
                    return origOpen(...args);
                };
            }
            Object.defineProperty(navigator, "gpu", {
                configurable: true,
                value: { requestAdapter: () => Promise.resolve(null) },
            });
        `,
    });
    await glRun.cdp.send("Page.navigate", { url });
    await glRun.cdp.until(
        `document.getElementById("coroflow-canvas")?.getAttribute("data-cranpose-backend") === "gl"`,
        30_000,
    );
    await pause(250);
    const cold = await glRun.cdp.evaluate("window.__coldStartStats");
    assert.equal(cold.glCalls, 1, "WebGL2 cold start must create exactly one WebGL2 context");
    assert.deepEqual(cold.connected, [true], "WebGL2 context must be created on the live canvas, not a probe canvas");
    assert.equal(cold.idbOpens, 0, "First Start must not open IndexedDB before any cache was saved");
    console.log("ok   WebGL2 cold start creates one live context and skips IndexedDB on first start");
} catch (error) {
    failure = error;
    console.log("FAIL WebGL2 cold start check: " + error.message);
    for (const line of glRun.cdp.logs.slice(-40)) console.log("     " + line);
} finally {
    await glRun.close();
}
if (failure) process.exit(1);

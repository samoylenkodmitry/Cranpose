#!/usr/bin/env node
// Opens the built Cranpose gauntlet web page in headless Chrome on WebGL2
// across every gauntlet tier (1..16) at phone and desktop viewports and fails
// if any tier links an unrecorded WebGL2 program inside a frame (Frame 0 or
// subsequent frames such as Frame 4 admission-gate transitions).
import assert from "node:assert/strict";
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { GPU_FLAGS, launchChrome } from "../chrome.mjs";

const url = process.argv[2];
const output = process.argv[3];
assert.ok(url && output, "pass the URL of the built gauntlet page and an output directory");

const TIERS = Array.from({ length: 16 }, (_, index) => index + 1);
const FRAMES_PER_TIER = 12;
const VIEWPORTS = [
    {
        name: "phone",
        metrics: { width: 360, height: 780, deviceScaleFactor: 3, mobile: true },
        userAgent: "Mozilla/5.0 (Linux; Android 14; Pixel 9) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/141.0.0.0 Mobile Safari/537.36",
    },
    {
        name: "desktop",
        metrics: { width: 1280, height: 800, deviceScaleFactor: 2, mobile: false },
        userAgent: null,
    },
];

// `Web canvas css=` is logged immediately after `PipelineLanding::start`
// finishes pre-warming recorded first-screen programs and before Frame 0 draws.
const HOOK = `
(() => {
    window.__prewarm = 0;
    window.__inFrame = [];
    window.__canvasReady = false;
    window.__rafCount = 0;
    window.__errors = [];
    const origRaf = window.requestAnimationFrame.bind(window);
    window.requestAnimationFrame = cb => origRaf(ts => {
        window.__rafCount++;
        return cb(ts);
    });
    for (const fn of ["info", "log", "debug"]) {
        const orig = console[fn].bind(console);
        console[fn] = (...args) => {
            if (args.some(a => typeof a === "string" && a.includes("Web canvas css="))) {
                window.__canvasReady = true;
            }
            return orig(...args);
        };
    }
    const origError = console.error.bind(console);
    console.error = (...args) => {
        window.__errors.push(args.map(String).join(" ").slice(0, 240));
        return origError(...args);
    };
    window.addEventListener("error", event => {
        window.__errors.push(String(event.message || event.error || "window error").slice(0, 240));
    });
    window.addEventListener("unhandledrejection", event => {
        window.__errors.push(String(event.reason || "unhandledrejection").slice(0, 240));
    });
    const origLink = WebGL2RenderingContext.prototype.linkProgram;
    WebGL2RenderingContext.prototype.linkProgram = function(program) {
        if (!window.__canvasReady) {
            window.__prewarm++;
        } else {
            window.__inFrame.push({ raf: window.__rafCount });
        }
        return origLink.call(this, program);
    };
})();
`;

const results = [];
const failures = [];

for (const viewport of VIEWPORTS) {
    const { width, height } = viewport.metrics;
    for (const tier of TIERS) {
        const label = `${viewport.name}-t${tier}`;
        const { cdp, close } = await launchChrome(
            [`--window-size=${width},${height}`, ...GPU_FLAGS],
            output,
            { logName: `chrome-${label}.log` },
        );
        try {
            await cdp.send("Emulation.setDeviceMetricsOverride", viewport.metrics);
            if (viewport.userAgent) {
                await cdp.send("Emulation.setUserAgentOverride", { userAgent: viewport.userAgent });
            }
            await cdp.send("Page.addScriptToEvaluateOnNewDocument", { source: HOOK });
            const pageUrl = new URL(url);
            pageUrl.searchParams.set("backend", "gl");
            pageUrl.searchParams.set("tier", String(tier));
            await cdp.send("Page.navigate", { url: pageUrl.href });
            await cdp.until(`window.__rafCount >= ${FRAMES_PER_TIER}`, 30_000);
            const state = await cdp.evaluate(
                "({ ready: window.__canvasReady, prewarm: window.__prewarm, inFrame: window.__inFrame, errors: window.__errors })",
            );
            const byRaf = {};
            for (const item of state.inFrame) {
                byRaf[item.raf] = (byRaf[item.raf] || 0) + 1;
            }
            results.push({ viewport: viewport.name, tier, ...state, byRaf });
            console.log(
                `${label}: prewarm=${state.prewarm} inFrame=${state.inFrame.length}${state.inFrame.length ? ` byRaf=${JSON.stringify(byRaf)}` : ""}`,
            );
            if (!state.ready) {
                failures.push(`${label}: WebGL2 canvas did not log readiness marker`);
            }
            if (state.prewarm === 0) {
                failures.push(`${label}: expected pre-warmed WebGL2 programs before Frame 0, got 0`);
            }
            if (state.errors.length > 0) {
                failures.push(`${label}: runtime errors: ${state.errors.join(" | ")}`);
            }
            if (state.inFrame.length > 0) {
                failures.push(
                    `${label}: built ${state.inFrame.length} unrecorded WebGL2 program(s) in frame(s) ${JSON.stringify(byRaf)}`,
                );
            }
        } finally {
            await close();
        }
    }
}

writeFileSync(join(output, "gauntlet-programs.json"), `${JSON.stringify({ results, failures }, null, 2)}\n`);
if (failures.length > 0) {
    console.error(`gauntlet-programs FAILED (${failures.length} failure(s)):\n${failures.map(f => `  - ${f}`).join("\n")}`);
    process.exit(1);
}
console.log(`gauntlet-programs PASS: ${results.length}/${results.length} tiers built 0 unrecorded WebGL2 programs in frames.`);

#!/usr/bin/env node
// Opens a page whose document asks early for its module and for the files of its
// first screen (scripts/web/request_early.sh), in browsers with a WebGPU
// adapter, without one and without WebGPU. Checks that the app starts, that the
// document asks for the WebGL programs only where the page draws on WebGL
// (including a next start whose cached probe recorded no WebGPU adapter) and
// for the WebGPU pipelines only in a first start that may draw with them, and that
// the module takes the document's answer about the adapter. An app on
// WebGPU asks for its own adapter after that answer. After no answer, a wrong
// one or a late one to the document's request for the programs the page starts
// as without it. A window that changes its height after the page linked its
// programs ahead, as the toolbar of a phone's browser makes it, gets a canvas of
// its new size, and the app does not wait for the links to size it.
import assert from "node:assert/strict";
import { GPU_FLAGS, launchChrome } from "../chrome.mjs";
import { LATE_ANSWER, NO_ANSWER, WRONG_ANSWER, pageRequests } from "../page-requests.mjs";

const [url, output] = process.argv.slice(2);
assert.ok(url && output, "pass the URL of the page and an output directory");

const PROGRAMS = "first_screen_glsl.txt";
const PIPELINES = "first_screen_webgpu.json";
const MODULE = "_bg.wasm";
const DOCUMENT = new URL(url).pathname;

const { cdp, close } = await launchChrome(["--window-size=1000,800", ...GPU_FLAGS], output);
const { open, openWith, askedBy } = pageRequests(cdp, url);

const ADAPTERS = {
    found: "return ask.call(this, options);",
    none: "return Promise.resolve(null);",
};
// Keeps who asked for an adapter until the app has its backend. An app on WebGL
// asks once more seconds later, for its next start.
const watched = gpu => gpu === "no WebGPU" ? "delete Navigator.prototype.gpu;" : `if (navigator.gpu) {
    const ask = GPU.prototype.requestAdapter;
    window.__questions = [];
    GPU.prototype.requestAdapter = function(options) {
        if (!document.querySelector("canvas[data-cranpose-backend]")) {
            window.__questions.push(/\\.js/.test(new Error().stack) ? "module" : "document");
        }
        ${ADAPTERS[gpu]}
    };
}`;

const askers = file => askedBy(file).map(by => (by === DOCUMENT ? "document" : "module"));

// Opens the page and says who asked for an adapter, for the programs and for the
// pipelines, and what the app draws on.
async function start({ on: [platform, platformVersion], gpu, later = false, query, answer }) {
    if (!later) await cdp.send("Storage.clearDataForOrigin", { origin: new URL(url).origin, storageTypes: "local_storage" });
    await cdp.send("Emulation.setUserAgentOverride", {
        userAgent: `Mozilla/5.0 (${platform}) Chrome/159.0.0.0`,
        userAgentMetadata: { platform, platformVersion, architecture: "", model: "", mobile: false },
    });
    const { identifier } = await cdp.send("Page.addScriptToEvaluateOnNewDocument", { source: watched(gpu) });
    await (answer ? openWith({ [PROGRAMS]: [answer] }) : open({ query }));
    await cdp.send("Page.removeScriptToEvaluateOnNewDocument", { identifier });
    const drawsOn = await cdp.evaluate("document.querySelector('canvas').dataset.cranposeBackend");
    // The next start goes by what this one leaves once its pipelines compiled.
    if (drawsOn === "webgpu") await cdp.until("localStorage.getItem('cranpose_first_screen_webgpu') !== null");
    return { questions: await cdp.evaluate("window.__questions ?? []"), programs: askers(PROGRAMS), pipelines: askers(PIPELINES), drawsOn };
}

// Says that a page linked a program, and keeps the sizes that its canvas took
// after that and before the app read the outcome of a link.
const LINKED = "the page links its programs";
const WATCHED_SIZES = `
    window.__waited = [];
    let linked = false, read = false;
    const { linkProgram, getProgramParameter, LINK_STATUS } = WebGL2RenderingContext.prototype;
    WebGL2RenderingContext.prototype.linkProgram = function(program) {
        if (!linked) console.log("${LINKED}");
        linked = true;
        return linkProgram.call(this, program);
    };
    WebGL2RenderingContext.prototype.getProgramParameter = function(program, name) {
        read ||= name === LINK_STATUS;
        return getProgramParameter.call(this, program, name);
    };
    for (const side of ["width", "height"]) {
        const own = Object.getOwnPropertyDescriptor(HTMLCanvasElement.prototype, side);
        Object.defineProperty(HTMLCanvasElement.prototype, side, {
            ...own,
            set(size) {
                if (linked && !read && this[side] !== size) window.__waited.push([side, size]);
                own.set.call(this, size);
            },
        });
    }
`;

// Waits for a line of the page's log. A question to a page that still opens may
// fail.
async function logged(line) {
    for (const deadline = Date.now() + 10_000; !cdp.logs.some(log => log.includes(line)); ) {
        assert.ok(Date.now() < deadline, `the page logs no line "${line}"`);
        await new Promise(done => setTimeout(done, 5));
    }
}

// The window loses the height of a toolbar while the page, whose programs link
// already, still waits for its module.
async function startUnderToolbar() {
    const { identifier } = await cdp.send("Page.addScriptToEvaluateOnNewDocument", { source: watched("no WebGPU") + WATCHED_SIZES });
    const metrics = height => cdp.send("Emulation.setDeviceMetricsOverride", { width: 412, height, deviceScaleFactor: 2.625, mobile: false });
    await metrics(860);
    await Promise.all([
        openWith({ [MODULE]: [LATE_ANSWER] }),
        logged(LINKED).then(() => metrics(804)),
    ]);
    await cdp.send("Page.removeScriptToEvaluateOnNewDocument", { identifier });
    return cdp.evaluate(`(() => {
        const { width, height } = document.querySelector("canvas");
        return { size: [width, height], waited: window.__waited };
    })()`);
}

const ANDROID = ["Android", "10.0.0"];
const NEWER_ANDROID = ["Android", "13.0.0"];
const DESKTOP = ["Linux", "6.17.0"];
const WEBGL = "gl";
const CASES = [
    ["Android without an adapter", { on: ANDROID, gpu: "none" }, ["document"], ["document"], [], WEBGL],
    ["its next start", { on: ANDROID, gpu: "none", later: true }, [], ["document"], [], WEBGL],
    ["no answer to the document", { on: ANDROID, gpu: "none", answer: NO_ANSWER }, ["document"], ["document", "document"], [], WEBGL],
    ["a wrong answer to the document", { on: ANDROID, gpu: "none", answer: WRONG_ANSWER }, ["document"], ["document", "document"], [], WEBGL],
    ["a late answer to the document", { on: ANDROID, gpu: "none", answer: LATE_ANSWER }, ["document"], ["document"], [], WEBGL],
    ["Android with an adapter", { on: ANDROID, gpu: "found" }, ["document", "module"], [], [], "webgpu"],
    ["a newer Android without an adapter", { on: NEWER_ANDROID, gpu: "none" }, ["module"], ["module"], ["document"], WEBGL],
    ["a newer Android with an adapter", { on: NEWER_ANDROID, gpu: "found" }, ["module"], [], ["document"], "webgpu"],
    ["another system without an adapter", { on: DESKTOP, gpu: "none" }, ["module"], ["module"], ["document"], WEBGL],
    ["another system with an adapter", { on: DESKTOP, gpu: "found" }, ["module"], [], ["document"], "webgpu"],
    ["the next start there", { on: DESKTOP, gpu: "found", later: true }, ["module", "module"], [], [], "webgpu"],
    ["a browser without WebGPU", { on: DESKTOP, gpu: "no WebGPU" }, [], ["document"], [], WEBGL],
    ["a page that wants WebGL", { on: ANDROID, gpu: "found", query: "?backend=gl" }, [], ["document"], [], WEBGL],
];

try {
    await cdp.send("Network.enable");
    for (const [name, browser, questions, programs, pipelines, drawsOn] of CASES) {
        assert.deepEqual(await start(browser), { questions, programs, pipelines, drawsOn }, name);
        console.log(`ok   (early-links) ${name}`);
    }
    assert.deepEqual(await startUnderToolbar(), { size: [1082, 2111], waited: [] }, "a toolbar after the links");
    console.log("ok   (early-links) a toolbar after the links");
} catch (error) {
    console.error(cdp.logs.join("\n").slice(0, 4000));
    throw error;
} finally {
    await close();
}

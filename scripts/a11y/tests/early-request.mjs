#!/usr/bin/env node
// Opens a page whose document asks for its module early
// (scripts/web/request_early.sh) and checks that the app starts:
// 1. with one request for the module, which goes ahead of the module's script;
// 2. at a later visit from the code that Chrome compiled at an earlier one;
// 3. after the early request found no answer or a wrong one, by its own request;
// 4. where the page's policy forbids the early script, by its own request.
// Without WebAssembly, or without both WebGPU and WebGL 2, the early script asks
// for nothing.
import assert from "node:assert/strict";
import { ENABLE_MIRROR } from "../cdp.mjs";
import { GPU_FLAGS, launchChrome } from "../chrome.mjs";

const [url, output] = process.argv.slice(2);
assert.ok(url && output, "pass the URL of the page and an output directory");

const WASM_EVENTS = "disabled-by-default-devtools.timeline";
const CODE_USED = "v8.wasm.moduleCacheHit";
// Chrome keeps the compiled code some seconds after the page's last hot
// function, which a loaded host moves.
const VISITS_FOR_CODE = 5;
const VISIT_MS = 5_000;
const pause = ms => new Promise(resolve => setTimeout(resolve, ms));

const { cdp, close } = await launchChrome(["--window-size=1000,800", ...GPU_FLAGS], output);
let requests = [];
let traced = [];
let answer = null;
let tracingEnded = null;
cdp.ws.addEventListener("message", ({ data }) => {
    const { method, params } = JSON.parse(data);
    if (method === "Network.requestWillBeSent") requests.push(new URL(params.request.url).pathname);
    if (method === "Tracing.dataCollected") traced.push(...params.value);
    if (method === "Tracing.tracingComplete") tracingEnded();
    if (method === "Fetch.requestPaused") answer(params);
});

// Opens the page and gives the files that it asked for until its app shows a
// text.
async function open() {
    await cdp.send("Page.navigate", { url: "about:blank" });
    requests = [];
    await cdp.send("Page.navigate", { url });
    await cdp.until(ENABLE_MIRROR);
    await cdp.until("!!document.querySelector('span[data-cranpose-node]')");
    return requests;
}

const modulesIn = files => files.filter(file => file.endsWith(".wasm"));

// Opens the page while `answers` get the requests for files that match
// `pattern`, one each. A request beyond them goes to the server.
async function openWith(pattern, answers) {
    const left = [...answers];
    answer = ({ requestId, request }) => {
        const next = left.shift();
        if (next) next(requestId, request);
        else cdp.send("Fetch.continueRequest", { requestId });
    };
    await cdp.send("Fetch.enable", { patterns: [{ urlPattern: pattern }] });
    const files = await open();
    await cdp.send("Fetch.disable");
    assert.equal(left.length, 0, `the page asks for ${pattern}`);
    return files;
}

try {
    await cdp.send("Network.enable");

    const first = await open();
    assert.equal(modulesIn(first).length, 1, `one request for the module, not ${first}`);
    const script = modulesIn(first)[0].replace("_bg.wasm", ".js");
    assert.ok(first.indexOf(modulesIn(first)[0]) < first.indexOf(script), `the module goes ahead of its script: ${first}`);
    assert.equal(first.filter(file => file === script).length, 1, "one request for the module's script");
    console.log("ok   (early-request) one request for the module, ahead of its script");

    let visits = 1;
    let used = null;
    while (!used && visits < VISITS_FOR_CODE) {
        await pause(VISIT_MS);
        traced = [];
        await cdp.send("Tracing.start", { categories: WASM_EVENTS, transferMode: "ReportEvents" });
        const files = await open();
        const ended = new Promise(resolve => { tracingEnded = resolve; });
        await cdp.send("Tracing.end");
        await ended;
        assert.equal(modulesIn(files).length, 1, "one request for the module at a later visit");
        visits += 1;
        used = traced.find(({ name }) => name === CODE_USED);
    }
    assert.ok(used, `visit ${visits} uses the code compiled earlier; Chrome told ${[...new Set(traced.map(({ name }) => name).filter(name => name.includes("wasm")))]}`);
    console.log(`ok   (early-request) visit ${visits} starts from code compiled earlier`);

    const fails = requestId => cdp.send("Fetch.failRequest", { requestId, errorReason: "ConnectionReset" });
    const missing = requestId => cdp.send("Fetch.fulfillRequest", { requestId, responseCode: 503 });
    for (const [name, wrong] of [["no answer", fails], ["a wrong answer", missing]]) {
        const files = await openWith("*.wasm", [wrong]);
        assert.equal(modulesIn(files).length, 2, `${name}: the page asks again`);
        console.log(`ok   (early-request) the app starts after ${name}`);
    }

    const page = await (await fetch(url)).text();
    const guarded = requestId => cdp.send("Fetch.fulfillRequest", {
        requestId,
        responseCode: 200,
        responseHeaders: [
            { name: "Content-Type", value: "text/html; charset=utf-8" },
            { name: "Content-Security-Policy", value: "script-src 'self' 'nonce-app' 'wasm-unsafe-eval'" },
        ],
        body: Buffer.from(page.replaceAll('<script type="module"', '<script nonce="app" type="module"')).toString("base64"),
    });
    const files = await openWith(url, [guarded]);
    assert.equal(modulesIn(files).length, 1, "the page's own request");
    assert.ok(files.indexOf(script) < files.indexOf(modulesIn(files)[0]), `the policy forbids the early request: ${files}`);
    console.log("ok   (early-request) the app starts where the page's policy forbids the early script");

    for (const [missing, source] of [
        ["WebAssembly", "delete globalThis.WebAssembly;"],
        ["WebGPU and WebGL 2", "delete Navigator.prototype.gpu; delete globalThis.WebGL2RenderingContext;"],
    ]) {
        const { identifier } = await cdp.send("Page.addScriptToEvaluateOnNewDocument", { source });
        await cdp.send("Page.navigate", { url: "about:blank" });
        requests = [];
        await cdp.send("Page.navigate", { url });
        await cdp.until("document.readyState === 'complete' && performance.now() > 1000");
        await cdp.send("Page.removeScriptToEvaluateOnNewDocument", { identifier });
        const asked = requests.find(file => file === script || file.endsWith(".wasm"));
        assert.equal(asked, script, `a browser without ${missing} gets no early request`);
        console.log(`ok   (early-request) no early request without ${missing}`);
    }
} catch (error) {
    console.error(cdp.logs.join("\n").slice(0, 4000));
    throw error;
} finally {
    await close();
}

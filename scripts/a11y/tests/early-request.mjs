#!/usr/bin/env node
// Opens a page whose document asks for its module early
// (scripts/web/request_early.sh) and checks that the app starts:
// 1. with one request for the module, which goes ahead of the module's script;
// 2. at a later visit from the code that Chrome compiled at an earlier one;
// 3. after the early request found no answer or a wrong one, by its own request;
// 4. from the newer page, once the server has no script for this one;
// 5. where the page's policy forbids the early script, by its own request.
// Without WebAssembly, or without both WebGPU and WebGL 2, the early script asks
// for nothing.
import assert from "node:assert/strict";
import { GPU_FLAGS, launchChrome } from "../chrome.mjs";
import { NO_ANSWER, OWN_ANSWER, WRONG_ANSWER, pageRequests } from "../page-requests.mjs";

const [url, output] = process.argv.slice(2);
assert.ok(url && output, "pass the URL of the page and an output directory");

const WASM_EVENTS = "disabled-by-default-devtools.timeline";
const CODE_USED = "v8.wasm.moduleCacheHit";
// V8 gives a module to Chrome's code cache once its second compiler took the
// functions that ran often. A page whose first screen stands still runs none
// often enough, so it keeps nothing and loses nothing. These flags let the first
// functions count, so the check sees whether Chrome can keep the code of a module
// that the document asked for.
const KEEP_CODE_EARLY = "--js-flags=--wasm-tiering-budget=1000,--wasm-caching-threshold=1";
// Chrome writes the code while a visit lasts and after it, so the check comes back
// until a visit uses it.
const VISITS_FOR_CODE = 20;
const VISIT_MS = 500;
const pause = ms => new Promise(resolve => setTimeout(resolve, ms));

const { cdp, close } = await launchChrome(["--window-size=1000,800", KEEP_CODE_EARLY, ...GPU_FLAGS], output);
const { open, openWith } = pageRequests(cdp, url);
let traced = [];
let tracingEnded = null;
cdp.ws.addEventListener("message", ({ data }) => {
    const { method, params } = JSON.parse(data);
    if (method === "Tracing.dataCollected") traced.push(...params.value);
    if (method === "Tracing.tracingComplete") tracingEnded();
});

const modulesIn = files => files.filter(file => file.endsWith(".wasm"));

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

    for (const [name, wrong] of [["no answer", NO_ANSWER], ["a wrong answer", WRONG_ANSWER]]) {
        const files = await openWith({ ".wasm": [wrong] });
        assert.equal(modulesIn(files).length, 2, `${name}: the page asks again`);
        console.log(`ok   (early-request) the app starts after ${name}`);
    }

    const page = await (await fetch(url)).text();
    const documentOf = (text, headers = []) => ["Fetch.fulfillRequest", {
        responseCode: 200,
        responseHeaders: [{ name: "Content-Type", value: "text/html; charset=utf-8" }, ...headers],
        body: Buffer.from(text).toString("base64"),
    }];
    const module = modulesIn(first)[0].slice(1);
    // The server's own page and script come after the read of the newer page. The
    // early script and the page's import may each ask for the script before it.
    const newer = documentOf(page.replaceAll(module, module.replace("_bg.wasm", "2_bg.wasm")));
    const answers = {
        "/": [OWN_ANSWER, () => { answers[".js"] = []; return newer; }],
        ".js": [WRONG_ANSWER, WRONG_ANSWER],
    };
    const replaced = await openWith(answers);
    assert.equal(replaced.filter(file => file === new URL(url).pathname).length, 3, `the page, the newer one and a visit to it: ${replaced}`);
    console.log("ok   (early-request) a newer page takes the place of one without its script");

    const policy = { name: "Content-Security-Policy", value: "script-src 'self' 'nonce-app' 'wasm-unsafe-eval'" };
    const guarded = documentOf(page.replaceAll('<script type="module"', '<script nonce="app" type="module"'), [policy]);
    const files = await openWith({ "/": [guarded] });
    assert.equal(modulesIn(files).length, 1, "the page's own request");
    assert.ok(files.indexOf(script) < files.indexOf(modulesIn(files)[0]), `the policy forbids the early request: ${files}`);
    console.log("ok   (early-request) the app starts where the page's policy forbids the early script");

    for (const [missing, source] of [
        ["WebAssembly", "delete globalThis.WebAssembly;"],
        ["WebGPU and WebGL 2", "delete Navigator.prototype.gpu; delete globalThis.WebGL2RenderingContext;"],
    ]) {
        const { identifier } = await cdp.send("Page.addScriptToEvaluateOnNewDocument", { source });
        const files = await open({ ready: "document.readyState === 'complete' && performance.now() > 1000" });
        await cdp.send("Page.removeScriptToEvaluateOnNewDocument", { identifier });
        const first = files.find(file => file === script || file.endsWith(".wasm"));
        assert.equal(first, script, `a browser without ${missing} gets no early request`);
        console.log(`ok   (early-request) no early request without ${missing}`);
    }
} catch (error) {
    console.error(cdp.logs.join("\n").slice(0, 4000));
    throw error;
} finally {
    await close();
}

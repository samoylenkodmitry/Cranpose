#!/usr/bin/env node
// Opens the packaged web demo from a server that lets the browser keep each file
// for ten minutes, as GitHub Pages does, and puts a newer release on it between
// two visits. Its document names the files of its own release and asks for them
// early (scripts/web/request_early.sh). Checks that:
// 1. a visit loads the module of one bundle, with one request, or none where the
//    browser still has the module;
// 2. a page whose module or script the server no longer has gives way to the page
//    of the newer release, once, and shows no error before it;
// 3. a page whose files are gone and that has no newer one shows its error.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { createServer } from "node:http";
import { GPU_FLAGS, launchChrome } from "../chrome.mjs";

const [upstream, output] = process.argv.slice(2);
assert.ok(upstream && output, "pass the URL of the page and an output directory");

const FOLDERS = /assets\/(?=[0-9a-f]{64}\/)/g;
const NEWER = "assets/newer-";
const HELD_BYTES = 65_536;

const page = await (await fetch(upstream)).text();
const [gpu, cpu] = ["GPU", "CPU"].map(name => page.match(new RegExp(`const ${name} = .*?\\./(assets/\\w+/)`))?.[1]);
assert.ok(gpu && cpu, "the page names a bundle for a GPU and one without");

// What the server has. `newer` is the release after the one of `page`, with the
// same files in folders of other names. "a read" gives it to a script that reads
// the page and to no visit, as one of a site's servers may.
let site = {};
let asked = [];
const kept = new Map();

async function fileAt(path) {
    if (!kept.has(path)) {
        const answer = await fetch(new URL(path, upstream));
        kept.set(path, { ok: answer.ok, type: answer.headers.get("content-type"), body: Buffer.from(await answer.arrayBuffer()) });
    }
    return kept.get(path);
}

const server = createServer(async (request, response) => {
    const path = new URL(request.url, upstream).pathname.slice(1);
    const visit = request.headers["sec-fetch-dest"] === "document";
    const ask = { path, visit, left: false };
    asked.push(ask);
    if (site.down) return request.socket.destroy();
    const answer = { ...await fileAt(path.replace(NEWER, "assets/")) };
    if (path === "" && (site.newer === "a read" ? !visit : site.newer)) answer.body = Buffer.from(page.replace(FOLDERS, NEWER));
    if (path.startsWith(NEWER) ? !site.newer : site.gone?.(path)) answer.ok = false;
    const etag = `"${createHash("sha256").update(answer.body).digest("hex")}"`;
    const headers = { "Cache-Control": `max-age=${site.age ?? 600}`, ETag: etag, "Content-Type": answer.type };
    if (!answer.ok) return response.writeHead(404).end();
    if (request.headers["if-none-match"] === etag) return response.writeHead(304, headers).end();
    response.writeHead(200, headers);
    if (!site.held?.(path)) return response.end(answer.body);
    response.on("close", () => { ask.left = true; });
    response.write(answer.body.subarray(0, HELD_BYTES));
});
await new Promise(resolve => server.listen(0, "127.0.0.1", resolve));
const url = `http://127.0.0.1:${server.address().port}/`;

const { cdp, close } = await launchChrome(["--window-size=1000,800", ...GPU_FLAGS], output);
let phases = [];
cdp.ws.addEventListener("message", ({ data }) => {
    const { method, params } = JSON.parse(data);
    if (method === "Runtime.bindingCalled" && params.name === "phaseSeen") phases.push(params.payload);
});

const STATE = "JSON.stringify({ ...(window.__cranposeAppState ?? {}), backend: document.querySelector('canvas[data-cranpose-backend]')?.dataset.cranposeBackend })";
const pause = ms => new Promise(resolve => setTimeout(resolve, ms));

// Opens the page and gives its state once it runs or shows an error. A page that
// gives way to another takes its answers with it.
async function visit(query = "") {
    await cdp.send("Page.navigate", { url: "about:blank" });
    asked = [];
    phases = [];
    await cdp.send("Page.navigate", { url: url + query });
    for (const start = Date.now(); Date.now() - start < 30_000; await pause(50)) {
        const state = JSON.parse(await cdp.evaluate(STATE).catch(() => "{}"));
        if (state.phase === "running" || state.phase === "error") return state;
    }
    throw new Error(`the page starts or shows an error; it asked for ${asked.map(({ path }) => path)}`);
}

// Waits until the browser has closed the connection of a held answer. Chrome may
// keep it for five seconds after the page gave the request up.
async function ends(ask, what) {
    for (const start = Date.now(); !ask.left; await pause(10)) {
        assert.ok(Date.now() - start < 10_000, what);
    }
}

// Leaves the browser with the page and without those of its files that match
// `lost`, as when it needed the room.
async function keepAllBut(lost, query) {
    site = {};
    await cdp.send("Network.clearBrowserCache");
    await cdp.send("Network.setBlockedURLs", { urls: lost });
    const { phase } = await visit(query);
    assert.equal(phase, lost.length === 0 ? "running" : "error", "the first visit");
    await cdp.send("Network.setBlockedURLs", { urls: [] });
}

const MODULE = "desktop_app_bg.wasm";
const SCRIPT = "desktop_app.js";
const NO_GPU = `GPU.prototype.requestAdapter = async () => null;
    for (const canvas of [HTMLCanvasElement, OffscreenCanvas]) {
        const { getContext } = canvas.prototype;
        canvas.prototype.getContext = function(kind, ...how) { return kind === "webgl2" ? null : getContext.call(this, kind, ...how); };
    }`;
const NO_STORAGE = "Object.defineProperty(window, 'sessionStorage', { get() { throw new DOMException('blocked', 'SecurityError'); } });";

const old = path => path.startsWith("assets/") && !path.startsWith(NEWER);
const modules = () => asked.filter(({ path }) => path.endsWith(MODULE)).map(({ path }) => path);
const visits = () => asked.filter(({ path, visit }) => path === "" && visit).length;

const CASES = [
    ["the page's module is gone", { lost: ["*.wasm"], then: { newer: true, gone: old } }, { runs: NEWER, visits: 1 }],
    ["the page's script is gone", { lost: ["*.js"], then: { newer: true, gone: path => old(path) && path.endsWith(SCRIPT) } }, { runs: NEWER, visits: 1 }],
    ["the server still has the page's files", { lost: ["*.wasm"], then: { newer: true } }, { runs: gpu, visits: 0 }],
    ["the browser still has the page's files", { lost: [], then: { newer: true, gone: old } }, { runs: gpu, visits: 0 }],
    ["the network is down", { lost: ["*.wasm"], then: { down: true } }, { visits: 0 }],
    ["the files are gone and the page is the same", { lost: ["*.wasm"], then: { gone: old } }, { visits: 0 }],
    ["a visit still gives the old page", { lost: ["*.wasm"], then: { newer: "a read", gone: old } }, { visits: 1 }],
    ["the page may store nothing", { lost: ["*.wasm"], then: { newer: true, gone: old }, source: NO_STORAGE }, { visits: 0 }],
    ["the module without a GPU is gone", { lost: ["*.wasm"], then: { newer: true, gone: path => path.startsWith(cpu) }, source: NO_GPU }, { runs: NEWER, visits: 1 }],
];

try {
    await cdp.send("Network.enable");
    await cdp.send("Runtime.addBinding", { name: "phaseSeen" });
    await cdp.send("Page.addScriptToEvaluateOnNewDocument", {
        source: "new MutationObserver(() => phaseSeen(document.body?.dataset.phase ?? '')).observe(document, { subtree: true, childList: true, attributeFilter: ['data-phase'] });",
    });

    site = { age: 0 };
    const first = await visit();
    assert.equal(first.phase, "running", first.error);
    assert.deepEqual(modules(), [gpu + MODULE], "one request for one module");
    assert.ok(asked.findIndex(({ path }) => path.endsWith(MODULE)) < asked.findIndex(({ path }) => path.endsWith(SCRIPT)), "the module goes first");
    await visit();
    assert.deepEqual(modules(), [], "no question about a module that the browser has, however old");
    console.log("ok   (page-releases) one module, asked for once");

    await cdp.send("Network.clearBrowserCache");
    assert.equal((await visit("?backend=cpu")).backend, "cpu");
    assert.deepEqual(modules(), [cpu + MODULE], "a page without a GPU by its address asks for one module");
    console.log("ok   (page-releases) ?backend=cpu asks for its own module alone");

    const without = await cdp.send("Page.addScriptToEvaluateOnNewDocument", { source: NO_GPU });
    await cdp.send("Network.clearBrowserCache");
    site = { held: path => path === gpu + MODULE };
    assert.equal((await visit()).backend, "cpu");
    assert.deepEqual(modules(), [gpu + MODULE, cpu + MODULE]);
    await ends(asked.find(({ path }) => path === gpu + MODULE), "the request for the first module ends");
    await cdp.send("Page.removeScriptToEvaluateOnNewDocument", without);
    console.log("ok   (page-releases) a browser without a GPU ends its request for the first module");

    for (const [name, { lost, then, source = "" }, expected] of CASES) {
        const { identifier } = await cdp.send("Page.addScriptToEvaluateOnNewDocument", { source });
        await cdp.send("Storage.clearDataForOrigin", { origin: new URL(url).origin, storageTypes: "local_storage" });
        await cdp.evaluate("sessionStorage.clear()").catch(() => {});
        await keepAllBut(lost);
        site = then;
        const state = await visit();
        await cdp.send("Page.removeScriptToEvaluateOnNewDocument", { identifier });
        const seen = `${name}: ${JSON.stringify(state)} after ${asked.map(({ path }) => path)}`;
        if (expected.runs) {
            assert.equal(state.phase, "running", seen);
            assert.ok(state.bundle.startsWith(`./${expected.runs}`), seen);
            assert.ok(!phases.includes("error"), `no error before the newer page: ${phases}`);
        } else {
            assert.equal(state.phase, "error", seen);
        }
        assert.equal(visits(), expected.visits, seen);
        console.log(`ok   (page-releases) ${name}`);
    }
} catch (error) {
    console.error(cdp.logs.join("\n").slice(0, 4000));
    throw error;
} finally {
    await close();
    server.closeAllConnections();
    server.close();
}

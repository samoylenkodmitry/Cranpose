// The runs that record a web app's first screen: the page in headless Chrome
// at a phone's viewport and at a desktop's on a dense and on a plain screen, on
// WebGL and on the backend the page picks itself.
import { createServer } from "node:http";
import { readFile } from "node:fs/promises";
import { extname, join, normalize } from "node:path";
import { GPU_FLAGS, launchChrome } from "../a11y/chrome.mjs";

const TYPES = { ".html": "text/html", ".js": "text/javascript", ".mjs": "text/javascript", ".wasm": "application/wasm", ".json": "application/json" };

// A loaded host can keep Chrome from answering in time.
const TRIES = 3;

async function withTries(name, run) {
    for (let tries = 1; ; tries++) {
        try {
            return await run();
        } catch (error) {
            const failure = `${name}, try ${tries} of ${TRIES}: ${error.message || error}`;
            if (tries === TRIES) throw new Error(failure, { cause: error });
            console.log(failure);
        }
    }
}

// The viewports a first screen is recorded at: a phone's, with its user
// agent, and a desktop's window on a dense screen and on a plain one. An app may
// smooth its edges with other pipelines on a plain screen. The density of 1.5 is
// nearest to those from 1 to 1.7. Each run has a size of its own: the app and the
// page's script pick the framework's pipelines by size alone.
const viewports = ([phone = "", desktop = "", desktopGl = desktop]) => [
    {
        width: 412, height: 915, deviceScaleFactor: 2.625, mobile: true,
        userAgent: "Mozilla/5.0 (Linux; Android 14; Pixel 9) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/141.0.0.0 Mobile Safari/537.36",
        query: phone,
        glQuery: phone,
    },
    { width: 1280, height: 800, deviceScaleFactor: 2, mobile: false, query: desktop, glQuery: desktopGl },
    { width: 1366, height: 768, deviceScaleFactor: 1.5, mobile: false, query: desktop, glQuery: desktopGl },
];

// Serves the built site in SITE and opens SITE/PAGE once for each run, with
// the page's recording of its first screen switched on. `queries` are those of
// the phone, the desktop and the desktop on WebGL, as `name=value&...`.
// `served` turns a file's bytes into the ones the page gets, and `script` runs
// in the page before its own. Calls `recorded` with the page's CDP session and
// the run's name once the first screen is recorded. A run that fails starts
// again, with a call of its own. Chrome's own output of the last run goes to
// PROFILE/chrome.log.
export async function recordFirstScreens({ site, page, profile, queries = [], served = body => body, script = "" }, recorded) {
    const server = createServer(async (request, response) => {
        const path = normalize(decodeURIComponent(new URL(request.url, "http://localhost").pathname));
        if (path.split("/").includes("..")) {
            response.writeHead(403);
            response.end();
            return;
        }
        try {
            const body = served(await readFile(join(site, path)));
            response.writeHead(200, { "Content-Type": TYPES[extname(path)] ?? "application/octet-stream" });
            response.end(body);
        } catch {
            response.writeHead(404);
            response.end();
        }
    });
    await new Promise(resolve => server.listen(0, "127.0.0.1", resolve));
    try {
        const pageUrl = new URL(page, `http://127.0.0.1:${server.address().port}/`);
        const urls = viewport => {
            const own = new URL(pageUrl);
            for (const [name, value] of new URLSearchParams(viewport.query)) own.searchParams.set(name, value);
            const gl = new URL(pageUrl);
            for (const [name, value] of new URLSearchParams(viewport.glQuery)) gl.searchParams.set(name, value);
            gl.searchParams.set("backend", "gl");
            return [[viewport, gl], [viewport, own]];
        };
        const record = async (name, viewport, url) => {
            // The second flag gives Chrome 159 and later a WebGL on a machine
            // without a GPU.
            const { cdp, close } = await launchChrome(
                [`--window-size=${viewport.width},${viewport.height}`, "--enable-unsafe-swiftshader", ...GPU_FLAGS],
                profile,
            );
            try {
                const { userAgent, query, glQuery, ...metrics } = viewport;
                await cdp.send("Emulation.setDeviceMetricsOverride", metrics);
                if (userAgent) await cdp.send("Emulation.setUserAgentOverride", { userAgent });
                await cdp.send("Page.addScriptToEvaluateOnNewDocument", { source: `globalThis.__cranposeRecordFirstScreen = true;\n${script}` });
                await cdp.send("Page.navigate", { url: url.href });
                await cdp.until("globalThis.__cranposeFirstScreenPipelines !== undefined");
                await recorded(cdp, name);
            } finally {
                await close();
            }
        };
        for (const [viewport, url] of viewports(queries).flatMap(urls)) {
            const name = `${viewport.width}x${viewport.height}@${viewport.deviceScaleFactor} ${url.search || "(own backend)"}`;
            await withTries(name, () => record(name, viewport, url));
        }
    } finally {
        server.close();
    }
}

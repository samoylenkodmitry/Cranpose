import { spawn } from "node:child_process";
import { closeSync, existsSync, mkdtempSync, openSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { delimiter, join } from "node:path";
import { Cdp } from "./cdp.mjs";

const pause = ms => new Promise(resolve => setTimeout(resolve, ms));

// Headless Chrome on Linux offers WebGPU only behind these switches: the GPU
// through Vulkan, or SwiftShader where there is none. macOS uses Metal.
export const GPU_FLAGS = process.platform === "linux"
    ? ["--enable-unsafe-webgpu", "--enable-features=Vulkan", "--use-angle=vulkan"]
    : [];

// The Chrome to start, as scripts/a11y/web_robot.py finds it: CHROME, else
// Chromium or Chrome on the PATH, else Chrome's place on a Mac.
function chromePath() {
    if (process.env.CHROME) return process.env.CHROME;
    const directories = (process.env.PATH ?? "").split(delimiter).filter(Boolean);
    for (const name of ["chromium", "google-chrome"]) {
        const found = directories.map(directory => join(directory, name)).find(path => existsSync(path));
        if (found) return found;
    }
    return "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";
}

// Starts headless Chrome with `flags` and connects to its page.
// Pass `options.profileDir` to reuse an existing user-data directory; callers that
// pass `profileDir` own deleting it after the browser closes.
// Chrome's own stderr goes to `output`/`options.logName` (default `chrome.log`).
export async function launchChrome(flags, output, options = {}) {
    const chrome = chromePath();
    let port = Number(process.env.A11Y_DEBUG_PORT ?? 0);
    const ownProfile = !options.profileDir;
    const profile = options.profileDir ?? mkdtempSync(join(tmpdir(), "a11y-chrome-"));
    if (!ownProfile) {
        // Clear any port file left by an earlier process sharing this profile.
        rmSync(join(profile, "DevToolsActivePort"), { force: true });
    }
    const logName = options.logName ?? "chrome.log";
    const browserLog = output ? openSync(join(output, logName), "w") : null;
    let browserError;
    const browser = spawn(
        chrome,
        [
            "--headless=new",
            `--remote-debugging-port=${port}`,
            `--user-data-dir=${profile}`,
            "--no-first-run",
            "--no-default-browser-check",
            // Without these Chrome on a Linux runner waits for a desktop keyring
            // and never loads a page.
            "--password-store=basic",
            "--use-mock-keychain",
            // Chrome quits once its DevTools pipe on fd 3 closes. This process
            // holds the other end of the pipe, so Chrome exits with this
            // process even when a SIGKILL skips `close`.
            "--remote-debugging-pipe",
            ...flags,
            "about:blank",
        ],
        { stdio: ["ignore", "ignore", browserLog ?? "inherit", "pipe", "pipe"] },
    );
    browser.on("error", error => { browserError = error; });
    const cdp = new Cdp();

    async function close() {
        const stillRunning = () => !browserError && browser.exitCode === null && browser.signalCode === null;
        if (stillRunning() && !ownProfile) {
            const exited = new Promise(resolve => browser.once("exit", resolve));
            // Graceful close lets Chromium flush HTTP, wasm, and GPU shader caches to `profile`.
            await Promise.race([cdp.send("Browser.close").catch(() => {}), pause(3000)]);
            await Promise.race([exited, pause(3000)]);
        }
        cdp.close();
        if (stillRunning()) {
            const exited = new Promise(resolve => browser.once("exit", resolve));
            browser.kill();
            const timedOut = await Promise.race([
                exited.then(() => false),
                pause(5000).then(() => true),
            ]);
            if (timedOut && stillRunning()) {
                browser.kill("SIGKILL");
                await exited;
            }
        }
        if (browserLog !== null) closeSync(browserLog);
        if (ownProfile) {
            // Chrome's helper processes can still write into the profile after
            // the browser exits; rmSync retries the ENOTEMPTY that leaves.
            rmSync(profile, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 });
        }
    }

    try {
        let page;
        for (let attempt = 0; attempt < 50 && !page; attempt += 1) {
            if (browserError) throw browserError;
            if (browser.exitCode !== null || browser.signalCode !== null) throw new Error("Chrome exited before connecting");
            try {
                if (port === 0) port = Number(readFileSync(join(profile, "DevToolsActivePort"), "utf8").split("\n")[0]);
                const list = await fetch(`http://127.0.0.1:${port}/json/list`).then(response => response.json());
                page = list.find(target => target.type === "page");
            } catch {}
            if (!page) await pause(200);
        }
        if (!page) throw new Error("chrome did not answer on the debugging port");
        await cdp.connect(page.webSocketDebuggerUrl);
        await cdp.send("Page.enable");
        await cdp.send("Runtime.enable");
        await cdp.send("Log.enable");
    } catch (error) {
        await close();
        throw error;
    }
    return { cdp, close, pid: browser.pid, profile };
}

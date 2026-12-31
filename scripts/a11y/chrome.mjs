import { execFileSync, spawn } from "node:child_process";
import {
    closeSync,
    existsSync,
    mkdtempSync,
    openSync,
    readdirSync,
    readFileSync,
    rmSync,
    statSync,
    writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { delimiter, join } from "node:path";
import { Cdp } from "./cdp.mjs";

const OWNER_PID_FILE = ".a11y-owner.pid";
const LEGACY_GRACE_MS = 60_000;
const SIGNAL_NUMBERS = { SIGHUP: 1, SIGINT: 2, SIGTERM: 15 };

const pause = ms => new Promise(resolve => setTimeout(resolve, ms));
const sleepBuf = new Int32Array(new SharedArrayBuffer(4));
const sleepSync = ms => Atomics.wait(sleepBuf, 0, 0, ms);

// Headless Chrome on Linux offers WebGPU only behind these switches: the GPU
// through Vulkan, or SwiftShader where there is none. macOS uses Metal.
export const GPU_FLAGS = process.platform === "linux"
    ? ["--enable-unsafe-webgpu", "--enable-features=Vulkan", "--use-angle=vulkan"]
    : [];

const activeInstances = new Set();
const cleanupPaths = new Set();
const sweptPrefixes = new Set();
let hooksInstalled = false;
let shuttingDown = false;

function isLinuxZombie(pid) {
    if (process.platform !== "linux") return false;
    try {
        const stat = readFileSync(`/proc/${pid}/stat`, "utf8");
        const closeParen = stat.lastIndexOf(")");
        if (closeParen < 0) return false;
        return stat.slice(closeParen + 2).startsWith("Z");
    } catch {
        return false;
    }
}

function pidAlive(pid) {
    if (!Number.isInteger(pid) || pid <= 1) return false;
    try {
        process.kill(pid, 0);
        return !isLinuxZombie(pid);
    } catch (error) {
        return error.code === "EPERM";
    }
}

function removeDirSync(path) {
    if (!path || !existsSync(path)) return;
    rmSync(path, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 });
}

function readProcessTable() {
    const childrenByParent = new Map();
    const cmdlineByPid = new Map();
    if (process.platform === "linux") {
        let entries;
        try {
            entries = readdirSync("/proc");
        } catch {
            return { childrenByParent, cmdlineByPid };
        }
        for (const name of entries) {
            if (!/^\d+$/.test(name)) continue;
            const pid = Number(name);
            try {
                const stat = readFileSync(`/proc/${pid}/stat`, "utf8");
                const closeParen = stat.lastIndexOf(")");
                if (closeParen < 0) continue;
                const fields = stat.slice(closeParen + 2).split(" ");
                if (fields[0] === "Z") continue;
                const ppid = Number(fields[1]);
                if (Number.isFinite(ppid)) {
                    let kids = childrenByParent.get(ppid);
                    if (!kids) {
                        kids = [];
                        childrenByParent.set(ppid, kids);
                    }
                    kids.push(pid);
                }
                const rawCmd = readFileSync(`/proc/${pid}/cmdline`);
                cmdlineByPid.set(pid, rawCmd.toString("utf8").replaceAll("\0", " "));
            } catch {
                // Process exited while scanning /proc.
            }
        }
        return { childrenByParent, cmdlineByPid };
    }
    if (process.platform !== "win32") {
        try {
            const text = execFileSync("ps", ["-axo", "pid=,ppid=,command="], {
                encoding: "utf8",
                maxBuffer: 16 * 1024 * 1024,
            });
            for (const line of text.split("\n")) {
                const match = /^\s*(\d+)\s+(\d+)\s+(.*)$/.exec(line);
                if (!match) continue;
                const pid = Number(match[1]);
                const ppid = Number(match[2]);
                let kids = childrenByParent.get(ppid);
                if (!kids) {
                    kids = [];
                    childrenByParent.set(ppid, kids);
                }
                kids.push(pid);
                cmdlineByPid.set(pid, match[3]);
            }
        } catch {
            // Ignore ps failures on restricted environments.
        }
    }
    return { childrenByParent, cmdlineByPid };
}

export function collectProfileTreePids(rootPid, profile, childrenByParent, cmdlineByPid) {
    const marker = `--user-data-dir=${profile}`;
    const seen = new Set();
    const queue = [];
    if (Number.isInteger(rootPid) && rootPid !== process.pid && (cmdlineByPid.has(rootPid) || childrenByParent.has(rootPid))) {
        seen.add(rootPid);
        queue.push(rootPid);
    }
    for (const [pid, cmd] of cmdlineByPid) {
        if (pid !== process.pid && cmd.includes(marker) && !seen.has(pid)) {
            seen.add(pid);
            queue.push(pid);
        }
    }
    while (queue.length > 0) {
        const cur = queue.pop();
        const kids = childrenByParent.get(cur);
        if (!kids) continue;
        for (const kid of kids) {
            if (kid !== process.pid && !seen.has(kid)) {
                seen.add(kid);
                queue.push(kid);
            }
        }
    }
    return seen;
}

function listProfilePids(rootPid, profile) {
    if (process.platform === "win32") {
        return pidAlive(rootPid) ? [rootPid] : [];
    }
    const { childrenByParent, cmdlineByPid } = readProcessTable();
    return [...collectProfileTreePids(rootPid, profile, childrenByParent, cmdlineByPid)];
}

function signalChromeTree(browser, profile, signalName) {
    const rootPid = browser.pid;
    if (process.platform !== "win32" && Number.isInteger(rootPid)) {
        try {
            process.kill(-rootPid, signalName);
        } catch {
            // Group already exited or not a group leader.
        }
    }
    try {
        browser.kill(signalName);
    } catch {
        // Already exited.
    }
    if (process.platform !== "win32") {
        for (const pid of listProfilePids(rootPid, profile)) {
            try {
                process.kill(pid, signalName);
            } catch {
                // Exited between scan and signal.
            }
        }
    }
}

export async function waitForProfileTreeExit(rootPid, profile, timeoutMs = 5000) {
    const deadline = Date.now() + timeoutMs;
    while (Date.now() < deadline) {
        if (listProfilePids(rootPid, profile).length === 0) return true;
        await pause(50);
    }
    return listProfilePids(rootPid, profile).length === 0;
}

function forceCleanupSync() {
    for (const instance of [...activeInstances]) {
        instance.forceCloseSync();
    }
    for (const path of [...cleanupPaths]) {
        cleanupPaths.delete(path);
        try {
            removeDirSync(path);
        } catch {
            // Best-effort during synchronous exit.
        }
    }
}

function installProcessHooks() {
    if (hooksInstalled) return;
    hooksInstalled = true;

    const onSignal = signalName => {
        if (shuttingDown) return;
        shuttingDown = true;
        for (const sig of Object.keys(SIGNAL_NUMBERS)) {
            if (signalHandlers[sig]) process.removeListener(sig, signalHandlers[sig]);
        }
        const exitCode = 128 + (SIGNAL_NUMBERS[signalName] ?? 15);
        const timer = setTimeout(() => {
            forceCleanupSync();
            process.exit(exitCode);
        }, 6000);
        timer.unref();
        Promise.allSettled([...activeInstances].map(instance => instance.close()))
            .finally(() => {
                clearTimeout(timer);
                forceCleanupSync();
                process.exit(exitCode);
            });
    };

    const signalHandlers = {};
    for (const sig of Object.keys(SIGNAL_NUMBERS)) {
        if (sig === "SIGHUP" && process.platform === "win32") continue;
        signalHandlers[sig] = () => onSignal(sig);
        process.on(sig, signalHandlers[sig]);
    }
    process.on("exit", forceCleanupSync);
}

export function sweepStaleProfiles(prefix = "a11y-chrome-", options = {}) {
    const baseDir = options.baseDir ?? tmpdir();
    const keep = new Set(cleanupPaths);
    if (options.keepDir) keep.add(options.keepDir);
    const legacyGraceMs = options.legacyGraceMs ?? LEGACY_GRACE_MS;
    let names;
    try {
        names = readdirSync(baseDir).filter(name => name.startsWith(prefix));
    } catch {
        return [];
    }
    if (names.length === 0) return [];

    const candidates = [];
    const now = Date.now();
    for (const name of names) {
        const full = join(baseDir, name);
        if (keep.has(full)) continue;
        let stat;
        try {
            stat = statSync(full);
        } catch {
            continue;
        }
        if (!stat.isDirectory()) continue;
        const ownerFile = join(full, OWNER_PID_FILE);
        if (existsSync(ownerFile)) {
            let ownerPid;
            try {
                ownerPid = Number(readFileSync(ownerFile, "utf8").trim());
            } catch {
                continue;
            }
            if (pidAlive(ownerPid)) continue;
        } else if (now - stat.mtimeMs < legacyGraceMs) {
            continue;
        }
        candidates.push(full);
    }
    if (candidates.length === 0) return [];

    const { cmdlineByPid } = readProcessTable();
    const cmdlines = [...cmdlineByPid.values()];
    const removed = [];
    for (const full of candidates) {
        if (cmdlines.some(cmd => cmd.includes(full))) continue;
        try {
            removeDirSync(full);
            if (!existsSync(full)) removed.push(full);
        } catch {
            // Ignore races with another process removing the same dir.
        }
    }
    return removed;
}

export function createOwnedTempDir(prefix, options = {}) {
    installProcessHooks();
    const baseDir = options.baseDir ?? tmpdir();
    const dir = mkdtempSync(join(baseDir, prefix));
    writeFileSync(join(dir, OWNER_PID_FILE), `${process.pid}\n`);
    cleanupPaths.add(dir);
    if (!sweptPrefixes.has(`${baseDir}\0${prefix}`)) {
        sweptPrefixes.add(`${baseDir}\0${prefix}`);
        sweepStaleProfiles(prefix, { baseDir, keepDir: dir });
    }
    let removed = false;
    function remove() {
        if (removed) return;
        removed = true;
        cleanupPaths.delete(dir);
        removeDirSync(dir);
    }
    return { dir, remove };
}

// The Chrome to start, as scripts/a11y/web_robot.py finds it: CHROME, else
// Chromium or Chrome on the PATH, else Chrome's place on a Mac.
export function chromePath() {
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
    installProcessHooks();
    const chrome = chromePath();
    let port = Number(process.env.A11Y_DEBUG_PORT ?? 0);
    const ownProfile = !options.profileDir;
    const ownedTemp = ownProfile ? createOwnedTempDir("a11y-chrome-") : null;
    const profile = ownedTemp ? ownedTemp.dir : options.profileDir;
    if (!ownProfile) {
        // Clear any port file left by an earlier process sharing this profile.
        rmSync(join(profile, "DevToolsActivePort"), { force: true });
    }
    const logName = options.logName ?? "chrome.log";
    let browserLog = output ? openSync(join(output, logName), "w") : null;
    let browserError;
    const browser = spawn(
        chrome,
        [
            "--headless=new",
            `--remote-debugging-port=${port}`,
            `--user-data-dir=${profile}`,
            "--no-first-run",
            "--no-default-browser-check",
            // On a Mac Chrome copies its whole app at each start, and a Chrome
            // that a SIGKILL ends leaves the copy behind.
            "--disable-features=MacAppCodeSignClone",
            // From version 159 on, Chrome gives no WebGL on a machine without a
            // GPU unless it is asked.
            "--enable-unsafe-swiftshader",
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
        {
            detached: process.platform !== "win32",
            stdio: ["ignore", "ignore", browserLog ?? "inherit", "pipe", "pipe"],
        },
    );
    browser.on("error", error => { browserError = error; });
    const cdp = new Cdp();

    const stillRunning = () => !browserError && browser.exitCode === null && browser.signalCode === null;
    let closePromise = null;
    let closedSync = false;

    function closeLogFd() {
        if (browserLog !== null) {
            const fd = browserLog;
            browserLog = null;
            try {
                closeSync(fd);
            } catch {
                // Already closed.
            }
        }
    }

    function forceCloseSync() {
        if (closedSync) return;
        closedSync = true;
        activeInstances.delete(instance);
        try {
            cdp.close();
        } catch {
            // Ignore CDP close errors during exit.
        }
        if (stillRunning() || listProfilePids(browser.pid, profile).length > 0) {
            signalChromeTree(browser, profile, "SIGKILL");
            const deadline = Date.now() + 1500;
            while (Date.now() < deadline && listProfilePids(browser.pid, profile).length > 0) {
                sleepSync(50);
            }
        }
        closeLogFd();
        if (ownedTemp) {
            ownedTemp.remove();
        }
    }

    async function close() {
        if (closePromise) return closePromise;
        closePromise = (async () => {
            try {
                if (stillRunning() && !ownProfile) {
                    const exited = new Promise(resolve => browser.once("exit", resolve));
                    // Graceful close lets Chromium flush HTTP, wasm, and GPU shader caches to `profile`.
                    await Promise.race([cdp.send("Browser.close").catch(() => {}), pause(3000)]);
                    await Promise.race([exited, pause(3000)]);
                }
                cdp.close();
                if (stillRunning() || listProfilePids(browser.pid, profile).length > 0) {
                    const exited = stillRunning()
                        ? new Promise(resolve => browser.once("exit", resolve))
                        : Promise.resolve();
                    signalChromeTree(browser, profile, "SIGTERM");
                    const exitedFast = await Promise.race([
                        Promise.all([exited, waitForProfileTreeExit(browser.pid, profile, 5000)]).then(
                            ([, treeGone]) => treeGone,
                        ),
                        pause(5000).then(() => false),
                    ]);
                    if (!exitedFast && (stillRunning() || listProfilePids(browser.pid, profile).length > 0)) {
                        signalChromeTree(browser, profile, "SIGKILL");
                        await Promise.race([exited, pause(5000)]);
                        await waitForProfileTreeExit(browser.pid, profile, 5000);
                    }
                }
                closeLogFd();
                if (ownedTemp) {
                    ownedTemp.remove();
                }
            } finally {
                closedSync = true;
                activeInstances.delete(instance);
            }
        })();
        return closePromise;
    }

    const instance = { close, forceCloseSync };
    activeInstances.add(instance);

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

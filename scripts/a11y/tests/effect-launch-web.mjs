#!/usr/bin/env node
// Runs the standalone many-effect-layers launch benchmark wasm probe in headless
// Chrome on WebGPU or WebGL2. Each start runs in its own Chrome process: `first`
// uses a fresh user-data directory and shuts down completely; `second` launches a
// new Chrome process against that same user-data directory so on-disk caches stay
// warm with no live browser or GPU process memory carried over (#2513).
import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { performance } from "node:perf_hooks";
import { fileURLToPath } from "node:url";
import { GPU_FLAGS, launchChrome } from "../chrome.mjs";

const DISTURBER_SCRIPT = fileURLToPath(new URL("../../perf/host_disturber.py", import.meta.url));
const DISTURBER_ARGS = [
    ...(process.env.EFFECT_LAUNCH_MAX_OTHER_CORES
        ? ["--max-other-cores", process.env.EFFECT_LAUNCH_MAX_OTHER_CORES]
        : []),
    ...(process.env.EFFECT_LAUNCH_MAX_FORKS_PER_SEC
        ? ["--max-forks-per-sec", process.env.EFFECT_LAUNCH_MAX_FORKS_PER_SEC]
        : []),
];

async function startHostMonitor(profileDir) {
    const child = spawn(
        "python3",
        [DISTURBER_SCRIPT, "monitor", "--profile-marker", profileDir, ...DISTURBER_ARGS],
        { stdio: ["pipe", "pipe", "pipe"] },
    );
    let stdout = "";
    let stderr = "";
    child.stdout.setEncoding("utf8");
    child.stderr.setEncoding("utf8");
    child.stderr.on("data", chunk => { stderr += chunk; });
    const ready = new Promise((resolve, reject) => {
        const onData = chunk => {
            stdout += chunk;
            const newline = stdout.indexOf("\n");
            if (newline >= 0) {
                const line = stdout.slice(0, newline).trim();
                stdout = stdout.slice(newline + 1);
                child.stdout.off("data", onData);
                if (line === "ready") resolve();
                else reject(new Error(`host monitor returned unexpected banner: ${line}`));
            }
        };
        child.stdout.on("data", onData);
        child.once("error", reject);
        child.once("exit", code => reject(new Error(`host monitor exited before ready (${code}): ${stderr.trim()}`)));
    });
    await ready;
    child.stdout.on("data", chunk => { stdout += chunk; });
    let stopped = false;
    return {
        excludePid(pid) {
            if (!stopped && child.stdin.writable) {
                child.stdin.write(`exclude ${pid}\n`);
            }
        },
        async stop() {
            if (stopped) return null;
            stopped = true;
            const exited = new Promise((resolve, reject) => {
                child.once("error", reject);
                child.once("close", code => resolve(code));
            });
            if (child.stdin.writable) child.stdin.end("stop\n");
            const code = await exited;
            if (code !== 0) {
                throw new Error(`host monitor exited (${code}): ${stderr.trim()}`);
            }
            const line = stdout.trim().split("\n").pop();
            return JSON.parse(line);
        },
        abort() {
            if (!stopped) {
                stopped = true;
                child.kill();
            }
        },
    };
}

function waitForQuietHost() {
    const waitArgs = process.env.EFFECT_LAUNCH_QUIET_WAIT_SECS
        ? ["--quiet-wait-secs", process.env.EFFECT_LAUNCH_QUIET_WAIT_SECS]
        : [];
    execFileSync("python3", [DISTURBER_SCRIPT, "wait-quiet", ...DISTURBER_ARGS, ...waitArgs], {
        stdio: "ignore",
    });
}

function applyDisturbance(entry, summary, attempts) {
    entry.disturbed = Boolean(summary.disturbed);
    entry.other_cores = summary.other_cores;
    entry.forks_per_sec = summary.forks_per_sec;
    entry.other_forks = summary.other_forks;
    entry.attempts = attempts;
    if (summary.disturbance_reasons?.length) {
        entry.disturbance_reasons = summary.disturbance_reasons;
    }
    if (summary.disturbed && summary.disturbers?.length) {
        entry.disturbers = summary.disturbers;
    }
}

function formatDisturbance(entry) {
    const parts = [...(entry.disturbance_reasons ?? [])];
    if (entry.disturbers?.length) {
        parts.push(`top: ${entry.disturbers.slice(0, 3).map(row => `${row.command} ${row.cores}c`).join(", ")}`);
    }
    return parts.join("; ");
}

const url = process.argv[2];
const output = process.argv[3];
const backend = process.argv[4] ?? "webgpu";
assert.ok(url && output, "pass the URL of the probe site and an output directory");

const BACKENDS = {
    webgpu: {
        arg: "webgpu",
        platform: "web-webgpu",
        expected: "BrowserWebGpu",
        failure: /WGSL|\[Invalid \w+|WebGPU/,
    },
    gl: {
        arg: "webgl",
        platform: "web-webgl",
        expected: "Gl",
        failure: /did not link|GL_INVALID|WebGL: /,
    },
};
const SPEC = BACKENDS[backend];
assert.ok(SPEC, `backend must be one of ${Object.keys(BACKENDS).join(", ")}`);

const FAILURE = new RegExp(
    `\\[gpu-device\\]|panicked|exception:|${SPEC.failure.source}`
);
const WIDTH = 400;
const HEIGHT = 440;
const LAYERS = Number(process.env.EFFECT_LAUNCH_LAYERS ?? 64);
const VARIANTS = Number(process.env.EFFECT_LAUNCH_VARIANTS ?? 16);
const REST_FRAMES = Number(process.env.EFFECT_LAUNCH_REST_FRAMES ?? 6);
const SPAN_SECS = Number(process.env.EFFECT_LAUNCH_SPAN_SECS ?? 10);
const RSS_POLL_MS = 100;
const MAX_CHANNEL_DIFF = 2;

const pause = ms => new Promise(resolve => setTimeout(resolve, ms));

function classifyRole(pid, rootPid, cmdline) {
    if (pid === rootPid) return "browser";
    if (cmdline.includes("--type=gpu-process")) return "gpu";
    if (cmdline.includes("--type=renderer")) return "renderer";
    return "other";
}

function collectTreePids(rootPid, profileDir, childrenByParent, cmdlineByPid) {
    const marker = `--user-data-dir=${profileDir}`;
    const seen = new Set();
    const queue = [];
    if (cmdlineByPid.has(rootPid) || childrenByParent.has(rootPid)) {
        seen.add(rootPid);
        queue.push(rootPid);
    }
    for (const [pid, cmd] of cmdlineByPid) {
        if (cmd.includes(marker) && !seen.has(pid)) {
            seen.add(pid);
            queue.push(pid);
        }
    }
    while (queue.length > 0) {
        const cur = queue.pop();
        const kids = childrenByParent.get(cur);
        if (!kids) continue;
        for (const kid of kids) {
            if (!seen.has(kid)) {
                seen.add(kid);
                queue.push(kid);
            }
        }
    }
    return seen;
}

function summarizeTree(rootPid, pids, rssBytesByPid, cmdlineByPid) {
    let totalBytes = 0;
    let browserBytes = 0;
    let gpuBytes = 0;
    let rendererBytes = 0;
    let otherBytes = 0;
    let count = 0;
    const alive = [];
    for (const pid of pids) {
        const bytes = rssBytesByPid.get(pid);
        if (bytes === undefined) continue;
        count += 1;
        alive.push(pid);
        totalBytes += bytes;
        const role = classifyRole(pid, rootPid, cmdlineByPid.get(pid) ?? "");
        if (role === "browser") browserBytes += bytes;
        else if (role === "gpu") gpuBytes += bytes;
        else if (role === "renderer") rendererBytes += bytes;
        else otherBytes += bytes;
    }
    return { count, pids: alive, totalBytes, browserBytes, gpuBytes, rendererBytes, otherBytes };
}

function readLinuxProcessTreeRss(rootPid, profileDir) {
    const childrenByParent = new Map();
    const cmdlineByPid = new Map();
    const entries = readdirSync("/proc");
    for (const name of entries) {
        if (!/^\d+$/.test(name)) continue;
        const pid = Number(name);
        try {
            const stat = readFileSync(`/proc/${pid}/stat`, "utf8");
            const closeParen = stat.lastIndexOf(")");
            if (closeParen < 0) continue;
            const fields = stat.slice(closeParen + 2).split(" ");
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
            // Ignore short-lived processes that exited while scanning /proc.
        }
    }
    const pids = collectTreePids(rootPid, profileDir, childrenByParent, cmdlineByPid);
    const rssBytesByPid = new Map();
    for (const pid of pids) {
        try {
            const status = readFileSync(`/proc/${pid}/status`, "utf8");
            const match = /^VmRSS:\s+(\d+)\s+kB$/m.exec(status);
            if (match) {
                rssBytesByPid.set(pid, Number(match[1]) * 1024);
            }
        } catch {
            // Process exited between stat and status read.
        }
    }
    return summarizeTree(rootPid, pids, rssBytesByPid, cmdlineByPid);
}

function readPsProcessTreeRss(rootPid, profileDir) {
    const text = execFileSync("ps", ["-axo", "pid=,ppid=,rss=,command="], {
        encoding: "utf8",
        maxBuffer: 16 * 1024 * 1024,
    });
    const childrenByParent = new Map();
    const cmdlineByPid = new Map();
    const rssBytesByPid = new Map();
    for (const line of text.split("\n")) {
        const match = /^\s*(\d+)\s+(\d+)\s+(\d+)\s+(.*)$/.exec(line);
        if (!match) continue;
        const pid = Number(match[1]);
        const ppid = Number(match[2]);
        const rssKb = Number(match[3]);
        const cmd = match[4];
        let kids = childrenByParent.get(ppid);
        if (!kids) {
            kids = [];
            childrenByParent.set(ppid, kids);
        }
        kids.push(pid);
        cmdlineByPid.set(pid, cmd);
        rssBytesByPid.set(pid, rssKb * 1024);
    }
    const pids = collectTreePids(rootPid, profileDir, childrenByParent, cmdlineByPid);
    return summarizeTree(rootPid, pids, rssBytesByPid, cmdlineByPid);
}

function readChromeProcessTreeRss(rootPid, profileDir) {
    if (process.platform === "linux") {
        return readLinuxProcessTreeRss(rootPid, profileDir);
    }
    return readPsProcessTreeRss(rootPid, profileDir);
}

async function waitForTreeExit(rootPid, profileDir) {
    const deadline = performance.now() + 6000;
    const killAfter = performance.now() + 3000;
    let signaled = false;
    while (performance.now() < deadline) {
        const snap = readChromeProcessTreeRss(rootPid, profileDir);
        if (snap.count === 0) return;
        if (!signaled && performance.now() >= killAfter) {
            signaled = true;
            for (const pid of snap.pids) {
                try {
                    process.kill(pid, "SIGKILL");
                } catch {}
            }
        }
        await pause(50);
    }
    const left = readChromeProcessTreeRss(rootPid, profileDir);
    if (left.count > 0) {
        throw new Error(`Chrome helper processes did not exit: ${left.pids.join(", ")}`);
    }
}

async function captureCanvasPng(cdp, shotName) {
    const { data } = await cdp.send("Page.captureScreenshot", {
        format: "png",
        clip: { x: 0, y: 0, width: WIDTH, height: HEIGHT, scale: 0.5 },
    });
    writeFileSync(join(output, shotName), Buffer.from(data, "base64"));
    const colors = await cdp.evaluate(`(async () => {
        const img = new Image();
        img.src = 'data:image/png;base64,${data}';
        await img.decode();
        const ctx = new OffscreenCanvas(img.width, img.height).getContext('2d');
        ctx.drawImage(img, 0, 0);
        const px = ctx.getImageData(0, 0, img.width, img.height).data;
        return new Set(new Uint32Array(px.buffer)).size;
    })()`);
    return { base64: data, colors };
}

async function runReferenceAndCompare(profileDir, shots) {
    const { cdp, close, pid } = await launchChrome(
        [`--window-size=${WIDTH},${HEIGHT}`, ...GPU_FLAGS],
        output,
        { profileDir, logName: "chrome-reference.log" }
    );
    try {
        const pageUrl = new URL(`index.html?backend=${SPEC.arg}&start=reference`, url).href;
        const logStart = cdp.logs.length;
        await cdp.send("Page.navigate", { url: pageUrl });
        await cdp.until(`location.href === ${JSON.stringify(pageUrl)} && document.readyState === 'complete'`);
        const rawRef = await cdp.evaluate(`(async () => {
            const mod = await import('./pkg/effect_layers_bench.js');
            await mod.default();
            return await mod.render_effect_reference(
                ${JSON.stringify(SPEC.arg)},
                ${LAYERS},
                ${VARIANTS}
            );
        })()`);
        const refMeta = JSON.parse(rawRef);
        const refShot = await captureCanvasPng(cdp, `${SPEC.platform}-reference.png`);
        const comparison = await cdp.evaluate(`(async () => {
            const decode = async b64 => {
                const img = new Image();
                img.src = 'data:image/png;base64,' + b64;
                await img.decode();
                const ctx = new OffscreenCanvas(img.width, img.height).getContext('2d');
                ctx.drawImage(img, 0, 0);
                return ctx.getImageData(0, 0, img.width, img.height);
            };
            const ref = await decode(${JSON.stringify(refShot.base64)});
            const bgR = ref.data[0], bgG = ref.data[1], bgB = ref.data[2];
            const emptyBands = [];
            for (const [name, y0Frac, y1Frac] of [
                ["backdrop", 0.02, 0.08],
                ["procedural", 0.14, 0.30],
                ["sampled", 0.36, 0.52],
                ["blur", 0.58, 0.66],
            ]) {
                const y0 = Math.floor(ref.height * y0Frac);
                const y1 = Math.max(y0 + 1, Math.floor(ref.height * y1Frac));
                let lit = 0;
                for (let y = y0; y < y1; y++) {
                    for (let x = 0; x < ref.width; x++) {
                        const i = (y * ref.width + x) * 4;
                        const delta = Math.max(
                            Math.abs(ref.data[i] - bgR),
                            Math.abs(ref.data[i + 1] - bgG),
                            Math.abs(ref.data[i + 2] - bgB)
                        );
                        if (delta > 16) lit += 1;
                    }
                }
                if (lit === 0) emptyBands.push(name);
            }
            const compare = async b64 => {
                const got = await decode(b64);
                if (got.width !== ref.width || got.height !== ref.height) {
                    return { sizeMismatch: [got.width, got.height, ref.width, ref.height] };
                }
                let differingPixels = 0;
                let maxChannelDiff = 0;
                let firstDiff = null;
                for (let y = 0; y < ref.height; y++) {
                    for (let x = 0; x < ref.width; x++) {
                        const i = (y * ref.width + x) * 4;
                        const d = Math.max(
                            Math.abs(got.data[i] - ref.data[i]),
                            Math.abs(got.data[i + 1] - ref.data[i + 1]),
                            Math.abs(got.data[i + 2] - ref.data[i + 2]),
                            Math.abs(got.data[i + 3] - ref.data[i + 3])
                        );
                        if (d > maxChannelDiff) maxChannelDiff = d;
                        if (d > ${MAX_CHANNEL_DIFF}) {
                            differingPixels += 1;
                            if (!firstDiff) {
                                firstDiff = {
                                    x,
                                    y,
                                    got: Array.from(got.data.slice(i, i + 4)),
                                    expected: Array.from(ref.data.slice(i, i + 4)),
                                };
                            }
                        }
                    }
                }
                return { differingPixels, maxChannelDiff, firstDiff };
            };
            const results = {};
            for (const [name, b64] of Object.entries(${JSON.stringify(shots)})) {
                results[name] = await compare(b64);
            }
            return { emptyBands, results };
        })()`);
        const errors = cdp.logs
            .slice(logStart)
            .filter(line => FAILURE.test(line))
            .map(line => `reference: ${line}`);
        if (refMeta.backend !== SPEC.expected) {
            errors.push(`reference: expected backend ${SPEC.expected}, got ${refMeta.backend}`);
        }
        if (comparison.emptyBands.length > 0) {
            errors.push(`reference: empty content bands: ${comparison.emptyBands.join(", ")}`);
        }
        for (const startName of Object.keys(shots)) {
            const diff = comparison.results[startName];
            if (diff.sizeMismatch) {
                errors.push(`${startName}: screenshot size mismatch ${diff.sizeMismatch.join("x")}`);
            } else if (diff.differingPixels > 0) {
                const sample = diff.firstDiff;
                errors.push(
                    `${startName}: picture mismatch against synchronous reference ` +
                    `(${diff.differingPixels} px over channel diff ${MAX_CHANNEL_DIFF}, ` +
                    `max=${diff.maxChannelDiff}, first=(${sample.x},${sample.y}) ` +
                    `got=[${sample.got}] expected=[${sample.expected}])`
                );
            }
        }
        return { comparison: comparison.results, errors };
    } finally {
        await close();
        await waitForTreeExit(pid, profileDir);
    }
}

async function runStart(startName, profileDir, options = {}) {
    const launchStart = options.launchStart ?? startName;
    const spanSecs = options.spanSecs ?? SPAN_SECS;
    const delayAsyncPipelinesMs = options.delayAsyncPipelinesMs ?? 0;
    const monitorHost = options.monitorHost ?? false;
    const attempts = options.attempts ?? 1;
    const monitor = monitorHost ? await startHostMonitor(profileDir) : null;
    const spawnMonoMs = performance.now();
    let launched;
    try {
        launched = await launchChrome(
            [`--window-size=${WIDTH},${HEIGHT}`, ...GPU_FLAGS],
            output,
            { profileDir, logName: `chrome-${startName}.log` }
        );
    } catch (error) {
        monitor?.abort();
        throw error;
    }
    const { cdp, close, pid } = launched;
    monitor?.excludePid(pid);
    let peakTotalBytes = 0;
    let peakGpuBytes = 0;
    let peakProcessCount = 0;
    const samplePeak = () => {
        const snap = readChromeProcessTreeRss(pid, profileDir);
        if (snap.totalBytes > peakTotalBytes) peakTotalBytes = snap.totalBytes;
        if (snap.gpuBytes > peakGpuBytes) peakGpuBytes = snap.gpuBytes;
        if (snap.count > peakProcessCount) peakProcessCount = snap.count;
        return snap;
    };
    samplePeak();
    const timer = setInterval(samplePeak, RSS_POLL_MS);
    try {
        await cdp.send("Performance.enable");
        const pageUrl = new URL(`index.html?backend=${SPEC.arg}&start=${launchStart}`, url).href;
        const logStart = cdp.logs.length;
        await cdp.send("Page.navigate", { url: pageUrl });
        await cdp.until(`location.href === ${JSON.stringify(pageUrl)} && document.readyState === 'complete'`);
        const beforeCallElapsedMs = Math.max(0, performance.now() - spawnMonoMs);
        const evalJson = await cdp.evaluate(`(async () => {
            let delayedPipelines = 0;
            const delayMs = ${delayAsyncPipelinesMs};
            if (delayMs > 0 && typeof GPUDevice !== 'undefined' && GPUDevice.prototype.createRenderPipelineAsync) {
                const origAsync = GPUDevice.prototype.createRenderPipelineAsync;
                GPUDevice.prototype.createRenderPipelineAsync = function (...args) {
                    delayedPipelines += 1;
                    const pending = origAsync.apply(this, args);
                    return pending.then(
                        pipeline => new Promise(resolve => setTimeout(() => resolve(pipeline), delayMs))
                    );
                };
            }
            const offsetMs = Math.max(0, ${beforeCallElapsedMs} - performance.now());
            const mod = await import('./pkg/effect_layers_bench.js');
            await mod.default();
            const raw = delayMs > 0
                ? await mod.render_effect_delayed_reuse(
                    ${JSON.stringify(SPEC.arg)},
                    ${LAYERS},
                    ${VARIANTS},
                    ${REST_FRAMES},
                    ${spanSecs}
                )
                : await mod.run_effect_launch(
                    ${JSON.stringify(SPEC.arg)},
                    ${JSON.stringify(launchStart)},
                    ${LAYERS},
                    ${VARIANTS},
                    ${REST_FRAMES},
                    ${spanSecs},
                    offsetMs
                );
            return JSON.stringify({ raw, delayedPipelines });
        })()`);
        const { raw: rawJson, delayedPipelines } = JSON.parse(evalJson);
        clearInterval(timer);
        const disturbance = monitor ? await monitor.stop() : null;
        // Read resting memory across Chrome's full process tree while the GPU surface rests,
        // before captureScreenshot allocates readback buffers.
        const restingSnap = samplePeak();
        const entry = JSON.parse(rawJson);
        if (disturbance) {
            applyDisturbance(entry, disturbance, attempts);
        }
        entry.pid = pid;
        entry.resting_footprint_bytes = restingSnap.totalBytes;
        entry.peak_footprint_bytes = Math.max(peakTotalBytes, restingSnap.totalBytes);
        entry.footprint_source = "chrome_process_tree_rss";
        entry.browser_process_count = restingSnap.count;
        entry.browser_peak_process_count = Math.max(peakProcessCount, restingSnap.count);
        entry.browser_rss_bytes = restingSnap.browserBytes;
        entry.gpu_process_rss_bytes = restingSnap.gpuBytes;
        entry.gpu_process_peak_rss_bytes = Math.max(peakGpuBytes, restingSnap.gpuBytes);
        entry.renderer_rss_bytes = restingSnap.rendererBytes;
        entry.other_process_rss_bytes = restingSnap.otherBytes;

        const shot = await captureCanvasPng(cdp, `${SPEC.platform}-${startName}.png`);
        entry.distinct_sample_colors = shot.colors;
        try {
            const { metrics } = await cdp.send("Performance.getMetrics");
            const heap = metrics.find(m => m.name === "JSHeapUsedSize");
            if (heap) {
                entry.js_heap_used_bytes = Math.round(heap.value);
            }
        } catch {
            // Performance.getMetrics is optional telemetry.
        }
        const lines = cdp.logs.slice(logStart);
        const errors = lines.filter(line => FAILURE.test(line));
        if (entry.backend !== SPEC.expected) {
            errors.push(`expected backend ${SPEC.expected}, got ${entry.backend}`);
        }
        if (entry.resting_footprint_bytes <= 0 || entry.peak_footprint_bytes <= 0) {
            errors.push("failed to read positive Chrome process-tree RSS");
        }
        if (entry.gpu_process_peak_rss_bytes <= 0) {
            errors.push("Chrome GPU process RSS was missing from process-tree sample");
        }
        if (delayAsyncPipelinesMs > 0) {
            const minPostCachedFrames = 3;
            if (delayedPipelines <= 0) {
                errors.push("expected delayed createRenderPipelineAsync calls on WebGPU");
            }
            if (
                entry.settled_frame <= 0 ||
                entry.total_frames < entry.settled_frame + 1 + minPostCachedFrames ||
                entry.post_settled_frames < minPostCachedFrames
            ) {
                errors.push(
                    `delayed compile presented fewer than ${minPostCachedFrames} frames after settle ` +
                    `(settled_frame=${entry.settled_frame}, total_frames=${entry.total_frames}, post_settled_frames=${entry.post_settled_frames})`
                );
            }
            if (
                entry.post_settled_cached_frames < minPostCachedFrames ||
                entry.post_settled_layer_cache_hits < minPostCachedFrames ||
                entry.last_frame_layer_cache_hits <= 0
            ) {
                errors.push(
                    `delayed compile recorded fewer than ${minPostCachedFrames} cached post-settlement frames ` +
                    `(post_settled_cached=${entry.post_settled_cached_frames}, post_settled_hits=${entry.post_settled_layer_cache_hits}, last_frame_hits=${entry.last_frame_layer_cache_hits})`
                );
            }
        }
        return { entry, errors, pngBase64: shot.base64, delayedPipelines };
    } finally {
        clearInterval(timer);
        monitor?.abort();
        await close();
        await waitForTreeExit(pid, profileDir);
    }
}

let profileDir = mkdtempSync(join(tmpdir(), "effect-launch-chrome-"));
const delayedProfileDir =
    SPEC.arg === "webgpu" ? mkdtempSync(join(tmpdir(), "effect-launch-delayed-")) : null;
let status = 1;
try {
    let first = await runStart("first", profileDir, { monitorHost: true, attempts: 1 });
    if (first.entry.disturbed) {
        console.log(`[${SPEC.platform} first] attempt 1 disturbed (${formatDisturbance(first.entry)}); rerunning once`);
        waitForQuietHost();
        rmSync(profileDir, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 });
        profileDir = mkdtempSync(join(tmpdir(), "effect-launch-chrome-"));
        first = await runStart("first", profileDir, { monitorHost: true, attempts: 2 });
    }
    let second = await runStart("second", profileDir, { monitorHost: true, attempts: 1 });
    if (second.entry.disturbed) {
        console.log(`[${SPEC.platform} second] attempt 1 disturbed (${formatDisturbance(second.entry)}); rerunning once`);
        waitForQuietHost();
        second = await runStart("second", profileDir, { monitorHost: true, attempts: 2 });
    }
    const delayed = delayedProfileDir
        ? await runStart("delayed", delayedProfileDir, {
            launchStart: "first",
            spanSecs: Math.max(6, Math.min(SPAN_SECS, 10)),
            delayAsyncPipelinesMs: 180,
        })
        : null;
    const shots = {
        first: first.pngBase64,
        second: second.pngBase64,
        ...(delayed ? { delayed: delayed.pngBase64 } : {}),
    };
    const reference = await runReferenceAndCompare(profileDir, shots);
    const allErrors = [
        ...first.errors.map(e => `first: ${e}`),
        ...second.errors.map(e => `second: ${e}`),
        ...(delayed ? delayed.errors.map(e => `delayed: ${e}`) : []),
        ...reference.errors,
    ];
    if (first.entry.pid === second.entry.pid) {
        allErrors.push(`first and second shared browser pid ${first.entry.pid}`);
    }
    const report = {
        platform: SPEC.platform,
        starts: { first: first.entry, second: second.entry },
    };
    writeFileSync(join(output, "report.json"), JSON.stringify(report, null, 2) + "\n");
    if (allErrors.length > 0) {
        for (const err of allErrors) console.error(`FAIL (${SPEC.platform}): ${err}`);
    } else {
        const delayedSummary = delayed
            ? ` delayed_pipelines=${delayed.delayedPipelines} delayed_settled=${delayed.entry.settled_frame}/${delayed.entry.total_frames} delayed_post_frames=${delayed.entry.post_settled_frames} delayed_post_cached=${delayed.entry.post_settled_cached_frames} delayed_post_hits=${delayed.entry.post_settled_layer_cache_hits} delayed_last_hits=${delayed.entry.last_frame_layer_cache_hits} delayed_diff_max=${reference.comparison.delayed.maxChannelDiff}`
            : "";
        console.log(
            `ok   (${SPEC.platform}) pids=${first.entry.pid}/${second.entry.pid} ` +
            `launch_ms=${first.entry.launch_duration_ms}/${second.entry.launch_duration_ms} ` +
            `fps=${JSON.stringify(first.entry.fps_by_second)}/${JSON.stringify(second.entry.fps_by_second)} ` +
            `rss_mib=${(first.entry.peak_footprint_bytes / 1048576).toFixed(1)}/` +
            `${(second.entry.peak_footprint_bytes / 1048576).toFixed(1)} ` +
            `gpu_rss_mib=${(first.entry.gpu_process_rss_bytes / 1048576).toFixed(1)}/` +
            `${(second.entry.gpu_process_rss_bytes / 1048576).toFixed(1)} ` +
            `colors=${first.entry.distinct_sample_colors}/${second.entry.distinct_sample_colors} ` +
            `diff_max=${reference.comparison.first.maxChannelDiff}/${reference.comparison.second.maxChannelDiff}` +
            delayedSummary
        );
        status = 0;
    }
} finally {
    rmSync(profileDir, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 });
    if (delayedProfileDir) {
        rmSync(delayedProfileDir, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 });
    }
}
process.exit(status);

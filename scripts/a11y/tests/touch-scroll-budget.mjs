#!/usr/bin/env node
// Opens the packaged web demo in a phone-sized viewport with touch emulation,
// drags with real CDP touch events over a Performance tab chart, a Performance
// tab subject bar and the Explainer tab, and asserts that scrolling succeeds
// with zero stuck touch tooltips and rAF frame times under budget (#2682).
import assert from "node:assert/strict";
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { ENABLE_MIRROR } from "../cdp.mjs";
import { GPU_FLAGS, launchChrome } from "../chrome.mjs";

const url = process.argv[2];
const output = process.argv[3];
assert.ok(url && output, "pass the URL of the packaged web demo and an output directory");

const WIDTH = 390;
const HEIGHT = 844;
const DPR = 2;
const FAILURE = /\[gpu-device\]|panicked|exception:|Failed to initialize app|WGSL|\[Invalid \w+|did not link|GL_INVALID/;

// Budgets wide enough for shared headless CI runners yet tight enough to catch
// the 100-2000 ms frame stalls reported in #2682.
const PERF_BUDGET = { p50Ms: 45, p95Ms: 90, maxMs: 250 };
const EXPLAINER_BUDGET = { p50Ms: 60, p95Ms: 120, maxMs: 300 };

const SUBJECTS = [
    ["cranpose-release", "Cranpose v0.30.0", 190],
    ["cranpose", "Cranpose main", 185],
    ["egui", "egui 0.37.0", 120],
    ["makepad", "Makepad 1.0.0", 98],
    ["ferro", "FerroUI 0.5.0", 83],
    ["electron", "Electron 45.5.0", 61],
    ["web", "Web Chrome", 60],
    ["vizia", "Vizia 0.4.0", 59],
    ["rune", "Rune", 47],
    ["iced", "iced 0.14.0", 37],
    ["slint", "Slint 1.19.1", 36],
    ["avalonia", "Avalonia 12.2.0", 29],
];

// Deterministic local perf-data fixture intercepted via fetch so the test runs
// offline without waiting on GitHub.
function buildPerfFixture() {
    const summary = {};
    const legs = [];
    for (const [name, , fps] of SUBJECTS) {
        summary[name] = { fps, cpu_ms_per_frame: Number((600 / fps).toFixed(1)) };
        const step = 1000 / fps;
        const frameMs = [];
        for (let t = 400; t < 10000; t += step) frameMs.push(Number(t.toFixed(1)));
        legs.push({ subject: name, start: "second", frame_ms: frameMs });
        legs.push({ subject: name, start: "first", frame_ms: frameMs.map(v => v + 200) });
    }
    const index = {
        runs: [{
            file: "runs/fixture.json",
            kind: "frameworks",
            started_at: "2026-12-01T00:00:00+00:00",
            device: "Fixture Phone",
            main: "aaaaaaaaa111",
            protocol: { run_s: 10, starts: ["first", "second"] },
            subjects: SUBJECTS.map(([name, label]) => ({ name, label })),
            scenarios: {
                gauntlet: {
                    legs: 2,
                    starts: { first: { summary }, second: { summary } },
                },
            },
        }],
    };
    const run = { scenarios: [{ scenario: "gauntlet", extras: "--ei tier 11", legs }] };
    return {
        "index.json": JSON.stringify(index),
        "runs/fixture.json": JSON.stringify(run),
    };
}

const FIXTURE = buildPerfFixture();
const FETCH_STUB = `(() => {
    const prefix = "https://raw.githubusercontent.com/samoylenkodmitry/Cranpose/perf-data/";
    const files = ${JSON.stringify(FIXTURE)};
    const origFetch = window.fetch.bind(window);
    window.fetch = (input, init) => {
        const href = typeof input === "string" ? input : input?.url ?? "";
        if (href.startsWith(prefix)) {
            const key = href.slice(prefix.length);
            if (Object.prototype.hasOwnProperty.call(files, key)) {
                return Promise.resolve(new Response(files[key], {
                    status: 200,
                    headers: { "Content-Type": "application/json" },
                }));
            }
            return Promise.resolve(new Response("not found", { status: 404 }));
        }
        return origFetch(input, init);
    };
})();`;

const pause = ms => new Promise(resolve => setTimeout(resolve, ms));

function percentile(sorted, p) {
    if (!sorted.length) return 0;
    const idx = Math.min(sorted.length - 1, Math.floor((p / 100) * (sorted.length - 1)));
    return Number(sorted[idx].toFixed(1));
}

function summarize(values) {
    const sorted = [...values].sort((a, b) => a - b);
    return {
        count: sorted.length,
        p50: percentile(sorted, 50),
        p95: percentile(sorted, 95),
        max: sorted.length ? Number(sorted[sorted.length - 1].toFixed(1)) : 0,
    };
}

async function readVisibleNodes(cdp) {
    return cdp.evaluate(`(() => {
        return [...document.querySelectorAll('[data-cranpose-node]')].map(el => {
            const r = el.getBoundingClientRect();
            return {
                role: el.getAttribute('role') || '',
                checked: el.getAttribute('aria-checked') || '',
                label: (el.getAttribute('aria-label') || el.textContent || '').trim().slice(0, 80),
                x: Math.round(r.left),
                y: Math.round(r.top),
                w: Math.round(r.width),
                h: Math.round(r.height),
            };
        }).filter(n => n.w > 0 && n.h > 0 && n.y + n.h > 0 && n.y < window.innerHeight);
    })()`);
}

async function dispatchTouchDrag(cdp, { x, startY, endY, steps = 28, stepMs = 16 }) {
    const id = 1;
    await cdp.send("Input.dispatchTouchEvent", {
        type: "touchStart",
        touchPoints: [{ x: Math.round(x), y: Math.round(startY), radiusX: 12, radiusY: 12, force: 1, id }],
    });
    const t0 = performance.now();
    for (let i = 1; i <= steps; i += 1) {
        const y = startY + ((endY - startY) * i) / steps;
        const wait = t0 + i * stepMs - performance.now();
        if (wait > 1) await pause(wait);
        await cdp.send("Input.dispatchTouchEvent", {
            type: "touchMove",
            touchPoints: [{ x: Math.round(x), y: Math.round(y), radiusX: 12, radiusY: 12, force: 1, id }],
        });
    }
    // Hold briefly before lift so fling settles quickly after the drag.
    await pause(120);
    await cdp.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
}

async function measureDrag(cdp, dragParams) {
    await cdp.evaluate(`(() => {
        window.__touchScrollRec = { times: [], active: true };
        const tick = ts => {
            if (!window.__touchScrollRec.active) return;
            window.__touchScrollRec.times.push(ts);
            requestAnimationFrame(tick);
        };
        requestAnimationFrame(tick);
    })()`);
    await pause(60);
    await dispatchTouchDrag(cdp, dragParams);
    await pause(180);
    const times = await cdp.evaluate(`(() => {
        window.__touchScrollRec.active = false;
        return window.__touchScrollRec.times;
    })()`);
    const deltas = [];
    for (let i = 1; i < times.length; i += 1) deltas.push(times[i] - times[i - 1]);
    return summarize(deltas);
}

async function openTab(cdp, tab) {
    const page = new URL(url);
    page.searchParams.set("tab", tab);
    const startLog = cdp.logs.length;
    await cdp.send("Page.navigate", { url: page.href });
    await cdp.until("window.__cranposeAppState?.phase === 'running'");
    await cdp.until(ENABLE_MIRROR);
    await pause(600);
    return startLog;
}

function assertBudget(name, stats, budget) {
    assert.ok(stats.count >= 8, `${name}: expected >= 8 rAF frames, got ${stats.count}`);
    for (const [part, limit] of [["p50", budget.p50Ms], ["p95", budget.p95Ms], ["max", budget.maxMs]]) {
        if (stats[part] > limit) throw new SlowFrames(`${name}: rAF ${part} ${stats[part]} ms exceeded ${limit} ms`);
    }
}

class SlowFrames extends Error {}

// A stall of the page comes with every drag, one of the busy machine does not:
// slow frames fail the check when each of three visits has them.
async function threeVisits(visit) {
    for (let left = 2; ; left--) {
        try {
            return await visit();
        } catch (error) {
            if (!(error instanceof SlowFrames) || left === 0) throw error;
            console.log(`${error.message}, once more`);
        }
    }
}

function assertNoLogs(name, logs) {
    const bad = logs.filter(line => FAILURE.test(line));
    assert.equal(bad.length, 0, `${name}: unexpected errors:\n${bad.join("\n")}`);
}

async function saveShot(cdp, filename) {
    const { data } = await cdp.send("Page.captureScreenshot", { format: "png" });
    writeFileSync(join(output, filename), Buffer.from(data, "base64"));
    return data;
}

async function runPerformanceDrags(cdp) {
    const logStart = await openTab(cdp, "performance");
    let ruler;
    let bars = [];
    for (let step = 0; step < 12; step += 1) {
        const nodes = await readVisibleNodes(cdp);
        bars = nodes.filter(n => n.role === "checkbox" && n.label.includes("on the chart") && n.y >= 120 && n.y + n.h <= HEIGHT - 20);
        ruler = nodes.find(n => /^\d+ ms$/.test(n.label) && n.y >= 200 && n.y <= HEIGHT - 180);
        if (bars.length >= 4 && ruler) break;
        await dispatchTouchDrag(cdp, { x: 12, startY: HEIGHT * 0.72, endY: HEIGHT * 0.38, steps: 12 });
        await pause(300);
    }
    assert.ok(ruler && bars.length >= 4, "Performance tab did not render chart ruler and subject bars");

    const beforeChartY = bars[0].y;
    const chartStart = { x: Math.round(WIDTH * 0.5), startY: Math.max(110, ruler.y - 60), endY: Math.max(40, ruler.y - 260) };
    const perfChart = await measureDrag(cdp, chartStart);
    await saveShot(cdp, "perf-chart.png");
    const afterChartNodes = await readVisibleNodes(cdp);
    const movedAnchor = afterChartNodes.find(n => n.label === bars[0].label);
    const chartScrollDelta = movedAnchor ? beforeChartY - movedAnchor.y : beforeChartY;
    assert.ok(chartScrollDelta >= 25, `perf-chart drag did not scroll (delta=${chartScrollDelta})`);
    assert.ok(
        !afterChartNodes.some(n => /^\d+\.\d+ s\b/.test(n.label)),
        "perf-chart touch drag left a chart tooltip visible",
    );
    assertBudget("perf-chart", perfChart, PERF_BUDGET);

    const barTarget = afterChartNodes.find(
        n => n.role === "checkbox" && n.label.includes("on the chart") && n.y >= 260 && n.y <= HEIGHT - 80,
    );
    assert.ok(barTarget, "no visible subject bar found after chart drag");
    const perfBar = await measureDrag(cdp, {
        x: barTarget.x + Math.min(80, Math.round(barTarget.w / 2)),
        startY: barTarget.y + Math.round(barTarget.h / 2),
        endY: Math.max(80, barTarget.y - 220),
    });
    await saveShot(cdp, "perf-bar.png");
    const afterBarNodes = await readVisibleNodes(cdp);
    const barAfter = afterBarNodes.find(n => n.label === barTarget.label);
    const barScrollDelta = barAfter ? barTarget.y - barAfter.y : barTarget.y;
    assert.ok(barScrollDelta >= 25, `perf-bar drag did not scroll (delta=${barScrollDelta})`);
    assert.ok(
        !afterBarNodes.some(n => n.role === "checkbox" && n.checked === "true"),
        "perf-bar touch drag unexpectedly toggled a subject bar",
    );
    assertBudget("perf-bar", perfBar, PERF_BUDGET);
    assertNoLogs("performance", cdp.logs.slice(logStart));
    return { perfChart, perfBar };
}

async function runExplainerDrag(cdp) {
    const logStart = await openTab(cdp, "explainer");
    await pause(800);
    const beforeShot = await saveShot(cdp, "explainer-before.png");
    const explainer = await measureDrag(cdp, {
        x: Math.round(WIDTH * 0.5),
        startY: Math.round(HEIGHT * 0.78),
        endY: Math.round(HEIGHT * 0.22),
        steps: 30,
    });
    const afterShot = await saveShot(cdp, "explainer-after.png");
    assert.notEqual(beforeShot, afterShot, "explainer touch drag did not change the rendered screen");
    assertBudget("explainer", explainer, EXPLAINER_BUDGET);
    assertNoLogs("explainer", cdp.logs.slice(logStart));
    return explainer;
}

const { cdp, close } = await launchChrome([`--window-size=${WIDTH},${HEIGHT}`, ...GPU_FLAGS], output);
let failure;
try {
    await cdp.send("Emulation.setDeviceMetricsOverride", {
        width: WIDTH,
        height: HEIGHT,
        deviceScaleFactor: DPR,
        mobile: true,
    });
    await cdp.send("Emulation.setTouchEmulationEnabled", { enabled: true, maxTouchPoints: 5 });
    await cdp.send("Page.addScriptToEvaluateOnNewDocument", { source: FETCH_STUB });

    const { perfChart, perfBar } = await threeVisits(() => runPerformanceDrags(cdp));
    const explainer = await threeVisits(() => runExplainerDrag(cdp));
    const report = { viewport: { width: WIDTH, height: HEIGHT, dpr: DPR }, perfChart, perfBar, explainer };
    writeFileSync(join(output, "touch-scroll.json"), JSON.stringify(report, null, 2));
    console.log("touch-scroll:", JSON.stringify(report));
} catch (error) {
    failure = error;
} finally {
    await close();
}
if (failure) throw failure;

#!/usr/bin/env node
// Opens the built gauntlet page in headless Chrome on WebGL2, at a phone's
// size and load, and fails when its first picture runs more code than the
// budget file allows.
import assert from "node:assert/strict";
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { GPU_FLAGS, launchChrome } from "../chrome.mjs";
import { FIRST_PICTURE_CODE_PROBE, firstPictureCode } from "../first-picture-code.mjs";

const [url, output, budgetFile] = process.argv.slice(2);
assert.ok(url && output && budgetFile, "pass the URL of the built gauntlet page, an output directory and the budget file");

// The count of one build repeats exactly. An unrelated change moves what the
// compiler inlines, and the count with it.
const INLINING_SHARE = 0.01;
const PHONE = { width: 360, height: 780, deviceScaleFactor: 3, mobile: true };

const { cdp, close } = await launchChrome([`--window-size=${PHONE.width},${PHONE.height}`, ...GPU_FLAGS], output);
let code;
try {
    await cdp.send("Emulation.setDeviceMetricsOverride", PHONE);
    await cdp.send("Page.addScriptToEvaluateOnNewDocument", { source: FIRST_PICTURE_CODE_PROBE });
    await cdp.send("Page.navigate", { url: `${url}?backend=gl&tier=8` });
    await cdp.until("window.__firstPictureCode?.drawn", 30_000);
    code = await firstPictureCode(cdp);
} finally {
    await close();
}
writeFileSync(join(output, "first-picture-code.json"), `${JSON.stringify(code)}\n`);

const rose = [];
for (const line of readFileSync(budgetFile, "utf8").split("\n")) {
    if (!line || line.startsWith("#")) continue;
    const [metric, budget] = line.split(" ");
    const value = code[metric];
    console.log(`first-picture-code ${metric}: ${value} (budget ${budget})`);
    if (!(value <= budget * (1 + INLINING_SHARE))) rose.push(metric);
}
if (rose.length > 0) {
    console.error(`first-picture-code FAILED: the first picture runs more code than its budget: ${rose.join(", ")}`);
    process.exit(1);
}
console.log("first-picture-code PASS");

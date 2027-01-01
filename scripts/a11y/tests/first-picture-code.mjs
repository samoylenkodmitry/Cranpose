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

// An unrelated change moves what the compiler inlines, and the count with it.
const INLINING_SHARE = 0.01;
// The count of one build repeats exactly while the browser links the page's
// programs in time for its first frame. On a busy machine it links them late:
// the first picture is then one of a later frame, and the count holds the code
// of that frame's update too. So a count past its budget is taken again.
const VISITS = 3;
const PHONE = { width: 360, height: 780, deviceScaleFactor: 3, mobile: true };

const budgets = readFileSync(budgetFile, "utf8").split("\n")
    .filter(line => line && !line.startsWith("#"))
    .map(line => line.split(" "));

// The metrics of `code` past their budgets.
function over(code) {
    return budgets.filter(([metric, budget]) => !(code[metric] <= budget * (1 + INLINING_SHARE))).map(([metric]) => metric);
}

// Counts one first visit, in a browser of its own.
async function countVisit() {
    const { cdp, close } = await launchChrome([`--window-size=${PHONE.width},${PHONE.height}`, ...GPU_FLAGS], output);
    try {
        await cdp.send("Emulation.setDeviceMetricsOverride", PHONE);
        await cdp.send("Page.addScriptToEvaluateOnNewDocument", { source: FIRST_PICTURE_CODE_PROBE });
        await cdp.send("Page.navigate", { url: `${url}?backend=gl&tier=8` });
        await cdp.until("window.__firstPictureCode?.drawn", 30_000);
        return await firstPictureCode(cdp);
    } finally {
        await close();
    }
}

let code;
for (let visit = 0; visit < VISITS && (!code || over(code).length > 0); visit++) {
    const counted = await countVisit();
    if (!code || counted.bytes < code.bytes) code = counted;
}
writeFileSync(join(output, "first-picture-code.json"), `${JSON.stringify(code)}\n`);

const rose = over(code);
for (const [metric, budget] of budgets) console.log(`first-picture-code ${metric}: ${code[metric]} (budget ${budget})`);
if (rose.length > 0) {
    console.error(`first-picture-code FAILED: the first picture runs more code than its budget: ${rose.join(", ")}`);
    process.exit(1);
}
console.log("first-picture-code PASS");

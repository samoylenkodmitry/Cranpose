// node record_first_screen.mjs SITE PAGE OUT_DIR [PHONE_QUERY [DESKTOP_QUERY [DESKTOP_GL_QUERY]]]
//
// Records the pipelines a Cranpose web app's first screen draws with, for
// its next build to embed (CRANPOSE_FIRST_SCREEN_PIPELINES): serves the
// built site in SITE, opens SITE/PAGE in headless Chrome at a phone's viewport
// and at a desktop's on a dense and on a plain screen, on WebGL and on the
// backend the page picks itself,
// and writes each run's first screen to OUT_DIR/first_screen_pipelines.bin,
// one set after another. A run that recorded what an earlier one did, as
// one on a Chrome without WebGPU does, adds nothing. PHONE_QUERY and
// DESKTOP_QUERY, as `name=value&...`, join PAGE's query at each viewport,
// for a page that a phone and a desktop open with different ones; an optional
// DESKTOP_GL_QUERY overrides DESKTOP_QUERY for the desktop WebGL run. As it
// starts, the page builds the set of its backend recorded at the size
// nearest its own, so the browser compiles them while the page composes its
// first screen.
//
// The WebGL stages the runs built their pipelines with go to
// OUT_DIR/first_screen_stages.txt, a line each, from which
// `cranpose-first-screen-glsl` writes the exact GLSL the page fetches
// beside its wasm. Chrome's own output of the last run goes to
// OUT_DIR/chrome.log.
import { mkdir, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { recordFirstScreens } from "./first_screen_runs.mjs";

const [site, page, out, ...queries] = process.argv.slice(2);
if (!site || !page || !out) {
    console.error("usage: node record_first_screen.mjs SITE PAGE OUT_DIR [PHONE_QUERY [DESKTOP_QUERY [DESKTOP_GL_QUERY]]]");
    process.exit(2);
}

await mkdir(out, { recursive: true });
const sets = [];
const stages = new Set();
await recordFirstScreens({ site, page, profile: out, queries }, async (cdp, run) => {
    const set = Buffer.from(await cdp.evaluate("Array.from(globalThis.__cranposeFirstScreenPipelines)"));
    const recorded = sets.some(earlier => earlier.equals(set));
    if (!recorded) sets.push(set);
    const listed = (await cdp.evaluate("globalThis.__cranposeFirstScreenStages ?? ''")).split("\n").filter(Boolean);
    listed.forEach(stage => stages.add(stage));
    console.log(`${run}: ${set.length} bytes${recorded ? ", recorded already" : ""}, ${listed.length} WebGL stages`);
});
await writeFile(join(out, "first_screen_pipelines.bin"), Buffer.concat(sets));
await writeFile(join(out, "first_screen_stages.txt"), [...stages].sort().join("\n") + "\n");

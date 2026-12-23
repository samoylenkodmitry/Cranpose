// node record_first_screen_code.mjs SITE PAGE MODULE MARKED OUT [PHONE_QUERY [DESKTOP_QUERY [DESKTOP_GL_QUERY]]]
//
// Records which code of a Cranpose web app's MODULE its first screen runs.
// MARKED is the copy of MODULE from `cranpose-first-screen-code mark`, which
// marks each block that runs in a memory of its own. Opens SITE/PAGE as
// record_first_screen.mjs does, with MARKED in MODULE's place, and joins the
// marks of all runs in OUT, for `cranpose-first-screen-code move`. Each run
// goes on for a while after its first picture, since the frames that follow
// share its second.
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { recordFirstScreens } from "./first_screen_runs.mjs";

const AFTER_FIRST_PICTURE_MS = 1500;
const EXPORT = "__cranposeFirstScreenCode";

const [site, page, module, marked, out, ...queries] = process.argv.slice(2);
if (!site || !page || !module || !marked || !out) {
    console.error("usage: node record_first_screen_code.mjs SITE PAGE MODULE MARKED OUT [PHONE_QUERY [DESKTOP_QUERY [DESKTOP_GL_QUERY]]]");
    process.exit(2);
}

// Keeps the instance that exports the marks and reads them out as base64.
const script = `
for (const name of ["instantiate", "instantiateStreaming"]) {
    const original = WebAssembly[name];
    WebAssembly[name] = async (...given) => {
        const made = await original.apply(WebAssembly, given);
        globalThis.${EXPORT} ??= (made.instance ?? made).exports.${EXPORT};
        return made;
    };
}
globalThis.${EXPORT}Marks = () => {
    const marks = new Uint8Array(globalThis.${EXPORT}.buffer);
    let text = "";
    for (let at = 0; at < marks.length; at += 8192) text += String.fromCharCode(...marks.subarray(at, at + 8192));
    return btoa(text);
};`;

const [plain, copy] = await Promise.all([readFile(module), readFile(marked)]);
const profile = await mkdtemp(join(tmpdir(), "first-screen-code-"));
let marks;
try {
    await recordFirstScreens({ site, page, profile, queries, served: body => body.equals(plain) ? copy : body, script }, async (cdp, run) => {
        await new Promise(resolve => setTimeout(resolve, AFTER_FIRST_PICTURE_MS));
        const own = Buffer.from(await cdp.evaluate(`${EXPORT}Marks()`), "base64");
        marks = marks ? marks.map((mark, at) => mark | own[at]) : own;
        console.log(`${run}: ${own.reduce((ran, mark) => ran + (mark === 1), 0)} blocks ran, ${marks.reduce((ran, mark) => ran + (mark === 1), 0)} in all runs`);
    });
} finally {
    await rm(profile, { recursive: true, force: true });
}
await writeFile(out, marks);

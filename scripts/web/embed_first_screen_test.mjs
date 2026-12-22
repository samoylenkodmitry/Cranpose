// Contract test for scripts/web/embed_first_screen.mjs.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdir, mkdtemp, readFile, realpath, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const script = join(here, "embed_first_screen.mjs");

const root = await realpath(await mkdtemp(join(tmpdir(), "embed-first-screen-test-")));
try {
    const pkg = join(root, "pkg");
    const snippetDir = join(pkg, "snippets", "cranpose-deadbeef");
    await mkdir(snippetDir, { recursive: true });
    const snippetFile = join(snippetDir, "inline0.js");
    const initial = [
        "let __cranposeFirstScreenGlsl = false;",
        'let __cranposeFirstScreenPipelinesB64 = "";',
        "export function firstScreenPipelines() { return __cranposeFirstScreenPipelinesB64; }",
        'export function firstScreenGlsl() { return new URL("../../first_screen_glsl.txt", import.meta.url).href; }',
        "",
    ].join("\n");
    await writeFile(snippetFile, initial, "utf8");
    // Snippets of another crate: three that export names as this step does not
    // read, and one that awaits and has names of the module's own.
    await mkdir(join(pkg, "snippets", "other"));
    await writeFile(join(pkg, "snippets", "other", "kept.js"), "const kept = 'kept';\nexport { kept };\n", "utf8");
    await writeFile(join(pkg, "snippets", "other", "awaits.js"), "const page = Promise.resolve('awaited');\nexport const awaited = await page;\nexport function awaited$again() { return awaited; }\n", "utf8");
    await writeFile(join(pkg, "snippets", "other", "pair.js"), "export const first = 'first', second = 'second';\n", "utf8");
    await writeFile(join(pkg, "snippets", "other", "whole.js"), "export const left = 'left', right = 'right';\n", "utf8");
    const moduleFile = join(pkg, "app.js");
    await writeFile(join(pkg, "package.json"), '{ "type": "module" }', "utf8");
    await writeFile(moduleFile, [
        "import { firstScreenPipelines } from './snippets/cranpose-deadbeef/inline0.js';",
        "import { kept } from './snippets/other/kept.js';",
        "import { awaited, awaited$again as again } from './snippets/other/awaits.js';",
        "import { first, second } from './snippets/other/pair.js';",
        "import * as import2 from './snippets/other/whole.js';",
        'import * as import1 from "./snippets/cranpose-deadbeef/inline0.js"',
        "export const page = {",
        "    pipelines: firstScreenPipelines(),",
        "    sameSnippet: import1.firstScreenPipelines === firstScreenPipelines,",
        "    glsl: import1.firstScreenGlsl(),",
        "    kept,",
        "    awaited: [awaited, again()],",
        "    pair: [first, second],",
        "    whole: { ...import2 },",
        "};",
        "",
    ].join("\n"), "utf8");

    const payload = Buffer.from([0x43, 0x50, 0x46, 0x32, 0x01, 0x02, 0xfe, 0xff]);
    const binPath = join(root, "first_screen_pipelines.bin");
    await writeFile(binPath, payload);

    execFileSync(process.execPath, [script, pkg, binPath], { stdio: "pipe" });

    const patched = await readFile(snippetFile, "utf8");
    assert.match(patched, /let __cranposeFirstScreenGlsl = true;/);
    const expectedB64 = payload.toString("base64");
    assert.ok(
        patched.includes(`let __cranposeFirstScreenPipelinesB64 = "${expectedB64}";`),
        "patched snippet must carry exact base64 payload"
    );

    // The page's module holds the snippet now: it runs with the snippets gone,
    // and the snippet still finds the files beside the module.
    const module = await readFile(moduleFile, "utf8");
    assert.deepEqual(module.match(/^import .*$/gm), [
        "import { kept } from './snippets/other/kept.js';",
        "import { first, second } from './snippets/other/pair.js';",
        "import * as import2 from './snippets/other/whole.js';",
    ]);
    await rm(join(snippetDir, "inline0.js"));
    await rm(join(pkg, "snippets", "other", "awaits.js"));
    const { page } = await import(pathToFileURL(moduleFile).href);
    assert.deepEqual(page, {
        pipelines: expectedB64,
        sameSnippet: true,
        glsl: pathToFileURL(join(pkg, "first_screen_glsl.txt")).href,
        kept: "kept",
        awaited: ["awaited", "awaited"],
        pair: ["first", "second"],
        whole: { left: "left", right: "right" },
    });
    await writeFile(snippetFile, patched, "utf8");

    assert.throws(
        () => execFileSync(process.execPath, [script, pkg, binPath], { stdio: "pipe" }),
        "re-patching an already embedded snippet must fail"
    );

    // Empty payload must be rejected.
    const emptyBin = join(root, "empty.bin");
    await writeFile(emptyBin, Buffer.alloc(0));
    await writeFile(snippetFile, initial, "utf8");
    assert.throws(
        () => execFileSync(process.execPath, [script, pkg, emptyBin], { stdio: "pipe" }),
        "empty pipeline payload must fail"
    );

    console.log("embed_first_screen_test: ok");
} finally {
    await rm(root, { recursive: true, force: true });
}

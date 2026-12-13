// Contract test for scripts/web/embed_first_screen.mjs.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const script = join(here, "embed_first_screen.mjs");

const root = await mkdtemp(join(tmpdir(), "embed-first-screen-test-"));
try {
    const pkg = join(root, "pkg");
    const snippetDir = join(pkg, "snippets", "cranpose-deadbeef");
    await mkdir(snippetDir, { recursive: true });
    const snippetFile = join(snippetDir, "inline0.js");
    const initial = [
        "let __cranposeFirstScreenGlsl = false;",
        'let __cranposeFirstScreenPipelinesB64 = "";',
        "export function firstScreenPipelines() { return __cranposeFirstScreenPipelinesB64; }",
        "",
    ].join("\n");
    await writeFile(snippetFile, initial, "utf8");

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

    // Running twice fails loudly because markers are already consumed.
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

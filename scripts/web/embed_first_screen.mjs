// node embed_first_screen.mjs PKG_DIR PIPELINES_BIN
//
// Embeds recorded first-screen pipeline bytes into the wasm-bindgen snippet
// emitted by `crates/cranpose/src/web/first_screen_glsl.rs` and enables the
// early `first_screen_glsl.txt` fetch without recompiling the wasm module.
// Then puts the snippets into the page's module (fold_snippets.mjs).
import { readdir, readFile, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { foldSnippets } from "./fold_snippets.mjs";

const GLSL_MARKER = "let __cranposeFirstScreenGlsl = false;";
const GLSL_ENABLED = "let __cranposeFirstScreenGlsl = true;";
const PIPELINES_MARKER = 'let __cranposeFirstScreenPipelinesB64 = "";';

async function findSnippetFiles(dir) {
    const entries = await readdir(dir, { withFileTypes: true });
    const files = [];
    for (const entry of entries) {
        const full = join(dir, entry.name);
        if (entry.isDirectory()) {
            files.push(...(await findSnippetFiles(full)));
        } else if (entry.isFile() && entry.name.endsWith(".js")) {
            files.push(full);
        }
    }
    return files;
}

const [pkgDir, pipelinesPath] = process.argv.slice(2);
if (!pkgDir || !pipelinesPath) {
    console.error("usage: node embed_first_screen.mjs PKG_DIR PIPELINES_BIN");
    process.exit(2);
}

const pipelines = await readFile(pipelinesPath);
if (pipelines.length === 0) {
    console.error(`embed_first_screen: ${pipelinesPath} is empty`);
    process.exit(1);
}

const snippetsDir = join(pkgDir, "snippets");
let jsFiles;
try {
    jsFiles = await findSnippetFiles(snippetsDir);
} catch (error) {
    console.error(`embed_first_screen: cannot read ${snippetsDir}: ${error.message}`);
    process.exit(1);
}

const matches = [];
for (const file of jsFiles) {
    const text = await readFile(file, "utf8");
    if (text.includes(GLSL_MARKER) && text.includes(PIPELINES_MARKER)) {
        matches.push({ file, text });
    }
}

if (matches.length !== 1) {
    console.error(
        `embed_first_screen: expected 1 snippet with first-screen markers under ${snippetsDir}, found ${matches.length}`
    );
    process.exit(1);
}

const { file, text } = matches[0];
const b64 = pipelines.toString("base64");
const updated = text
    .replace(GLSL_MARKER, GLSL_ENABLED)
    .replace(PIPELINES_MARKER, `let __cranposeFirstScreenPipelinesB64 = "${b64}";`);

if (!updated.includes(GLSL_ENABLED) || !updated.includes(`"${b64}"`)) {
    console.error(`embed_first_screen: failed to patch ${file}`);
    process.exit(1);
}

await writeFile(file, updated, "utf8");
console.log(`Embedded ${pipelines.length} bytes of first-screen pipelines in ${file}`);
console.log(`Put ${await foldSnippets(pkgDir)} snippets into the page's module`);

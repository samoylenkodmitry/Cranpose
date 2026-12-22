// Puts the scripts that wasm-bindgen writes under `snippets/` into the
// module that imports them, so that a page reads one script before it asks
// for its wasm: the browser learns of the snippets only once it has the
// module, and asks for the wasm only once it has the snippets.
import { readdir, readFile, writeFile } from "node:fs/promises";
import { join } from "node:path";

const IMPORT = /^import (?:\{([^}]*)\}|\* as (\w+)) from (['"])(\.\/snippets\/[^'"]+)\3;?$/gm;
const EXPORT = /^export (?=(?:(?:async )?function\*?|class|const) (\w+))/gm;

// The snippet at `path` as statements that leave its exports in `name`, or
// null where it imports, or exports in a way this does not read. They sit in
// a block of the module: a snippet keeps its own names and may await there.
function folded(path, name, source) {
    const names = [];
    const body = source
        .replace(EXPORT, (_, exported) => {
            names.push(exported);
            return "";
        })
        .replaceAll("import.meta.url", "snippetUrl");
    if (/\bimport\b|^\s*export\b/m.test(body)) return null;
    const url = `new URL(${JSON.stringify(path)}, import.meta.url).href`;
    return `let ${name};\n{\nconst snippetUrl = ${url};\n${body}\n${name} = { ${names.join(", ")} };\n}\n`;
}

// Folds the snippets of each module in `pkgDir`; tells how many it folded.
export async function foldSnippets(pkgDir) {
    let count = 0;
    for (const name of await readdir(pkgDir)) {
        if (!name.endsWith(".js")) continue;
        const module = await readFile(join(pkgDir, name), "utf8");
        const snippets = new Map();
        for (const [, , , , path] of module.matchAll(IMPORT)) {
            if (snippets.has(path)) continue;
            const variable = `__snippet${snippets.size}`;
            const text = folded(path, variable, await readFile(join(pkgDir, path), "utf8"));
            if (text) snippets.set(path, { variable, text });
        }
        if (snippets.size === 0) continue;
        const whole = module.replace(IMPORT, (line, names, namespace, _, path) => {
            const snippet = snippets.get(path);
            if (!snippet) return line;
            const { variable, text } = snippet;
            snippet.text = "";
            return `${text}const ${names ? `{${names.replaceAll(" as ", ": ")}}` : namespace} = ${variable};`;
        });
        await writeFile(join(pkgDir, name), whole);
        count += snippets.size;
    }
    return count;
}

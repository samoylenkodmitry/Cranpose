// Puts the scripts that wasm-bindgen writes under `snippets/` into the
// module that imports them, so that a page reads one script before it asks
// for its wasm: the browser learns of the snippets only once it has the
// module, and asks for the wasm only once it has the snippets.
import { readdir, readFile, writeFile } from "node:fs/promises";
import { join } from "node:path";

const IMPORT = /^import (?:\{([^}]*)\}|\* as ([\w$]+)) from (['"])(\.\/snippets\/[^'"]+)\3;?$/gm;
const EXPORT = /^export (?=((?:async )?function\*?|class|const) ([\w$]+)(.*))/gm;

// The names that an import binds, "*" for the whole snippet.
function boundNames([, names]) {
    return names === undefined ? ["*"] : names.split(",").map(name => name.trim().split(" as ")[0]).filter(Boolean);
}

// The snippet at `path` as statements that leave its exports in `name`, or
// null where it imports, or where this does not read each of its exports
// that the module binds. They sit in a block of the module: a snippet keeps
// its own names and may await there.
function folded(path, name, source, bound) {
    const names = [];
    let readsAll = true;
    const body = source
        .replace(EXPORT, (_, kind, exported, rest) => {
            names.push(exported);
            // `const a = 1, b = 2;` exports more than the name read here.
            if (kind === "const" && !/^[^,`]*;$/.test(rest)) readsAll = false;
            return "";
        })
        .replaceAll("import.meta.url", "snippetUrl");
    if (/\bimport\b|^\s*export\b/m.test(body)) return null;
    if (!bound.every(imported => (imported === "*" ? readsAll : names.includes(imported)))) return null;
    const url = `new URL(${JSON.stringify(path)}, import.meta.url).href`;
    return `let ${name};\n{\nconst snippetUrl = ${url};\n${body}\n${name} = { ${names.join(", ")} };\n}\n`;
}

// Folds the snippets of each module in `pkgDir`; tells how many it folded.
export async function foldSnippets(pkgDir) {
    let count = 0;
    for (const name of await readdir(pkgDir)) {
        if (!name.endsWith(".js")) continue;
        const module = await readFile(join(pkgDir, name), "utf8");
        const imports = Map.groupBy(module.matchAll(IMPORT), found => found[4]);
        const snippets = new Map();
        for (const [path, found] of imports) {
            const variable = `__snippet${snippets.size}`;
            const source = await readFile(join(pkgDir, path), "utf8");
            const text = folded(path, variable, source, found.flatMap(boundNames));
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

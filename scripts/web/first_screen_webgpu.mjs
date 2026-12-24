// The WebGPU objects of a web app's first screen: what the page's start
// creates on its device before it first takes the canvas's texture, which is
// the first screen that the build recorded and embedded. The page's snippet
// (`crates/cranpose/src/web/first_screen_webgpu.rs`) makes them before the
// app's wasm runs. A format that is the browser's own for a canvas is written
// "canvas", as phones and desktops differ there.
import { createHash } from "node:crypto";
import { readdir, readFile, writeFile } from "node:fs/promises";
import { join } from "node:path";

const FILE = "first_screen_webgpu.json";
const MARKER = "let __cranposeFirstScreenWebGpu = null;";
const KINDS = { createShaderModule: "modules", createBindGroupLayout: "groups", createPipelineLayout: "layouts", createRenderPipelineAsync: "pipelines" };

// Runs in the page before its own scripts and leaves its record in
// `__cranposeFirstScreenWebGpu`.
export const FIRST_SCREEN_WEBGPU_HOOK = `(() => {
    if (typeof GPUDevice === "undefined") return;
    const record = { modules: [], groups: [], layouts: [], pipelines: [] };
    const index = new WeakMap();
    const format = navigator.gpu.getPreferredCanvasFormat();
    const plain = asked => JSON.parse(JSON.stringify(asked, (key, value) => index.get(value) ?? (key === "format" && value === format ? "canvas" : value)));
    for (const [create, kind] of Object.entries(${JSON.stringify(KINDS)})) {
        const own = GPUDevice.prototype[create];
        GPUDevice.prototype[create] = function (asked) {
            const made = own.call(this, asked);
            if (!record.canvas) {
                index.set(made, record[kind].length);
                record[kind].push(plain(asked));
            }
            return made;
        };
    }
    const open = GPUAdapter.prototype.requestDevice;
    GPUAdapter.prototype.requestDevice = function (asked) {
        record.asked ??= { features: Array.from(asked?.requiredFeatures ?? []), limits: { ...asked?.requiredLimits } };
        return open.call(this, asked);
    };
    const take = GPUCanvasContext.prototype.getCurrentTexture;
    GPUCanvasContext.prototype.getCurrentTexture = function () {
        const { id, width, height } = this.canvas;
        record.canvas ??= { id, width, height };
        globalThis.__cranposeFirstScreenWebGpu = record;
        return take.call(this);
    };
})();`;

// What a page left, with the names of the limits that it asked for beyond a
// device's own ones, or null where it drew on no WebGPU canvas.
export function firstScreenWebGpu(cdp) {
    return cdp.evaluate(`(async () => {
        const record = globalThis.__cranposeFirstScreenWebGpu;
        if (!record) return null;
        const plain = await (await navigator.gpu.requestAdapter()).requestDevice();
        const limits = Object.keys(record.asked.limits).filter(name => record.asked.limits[name] !== plain.limits[name]);
        plain.destroy();
        return { ...record, asked: { features: record.asked.features, limits } };
    })()`);
}

function merged(records) {
    const file = { canvas: records[0].canvas.id, screens: [], pipelines: [], layouts: [], groups: [], modules: [] };
    const written = new Map();
    const put = (kind, asked) => {
        const text = kind + JSON.stringify(asked);
        if (!written.has(text)) written.set(text, file[kind].push(asked) - 1);
        return written.get(text);
    };
    for (const { canvas: { width, height }, modules, groups, layouts, pipelines } of records) {
        const layout = asked => put("layouts", { ...asked, bindGroupLayouts: asked.bindGroupLayouts.map(at => put("groups", groups[at])) });
        const stage = asked => ({ ...asked, module: put("modules", modules[asked.module]) });
        const pipeline = asked => put("pipelines", { ...asked, layout: layout(layouts[asked.layout]), vertex: stage(asked.vertex), fragment: stage(asked.fragment) });
        file.screens.push({ width, height, pipelines: pipelines.map(pipeline) });
    }
    return file;
}

// Writes the records of a page's screens beside its wasm and has its snippet
// read them. Tells the size of the file, or null where no record holds a
// pipeline.
export async function embedFirstScreenWebGpu(pkgDir, records) {
    const drawn = records.filter(record => record?.pipelines.length);
    if (drawn.length === 0) return null;
    const text = JSON.stringify(merged(drawn));
    const names = kind => [...new Set(drawn.flatMap(({ asked }) => asked[kind]))];
    const embedded = { build: createHash("sha256").update(text).digest("hex").slice(0, 16), features: names("features"), limits: names("limits") };
    const scripts = (await readdir(pkgDir, { recursive: true })).filter(name => name.endsWith(".js"));
    let patched = 0;
    for (const name of scripts) {
        const source = await readFile(join(pkgDir, name), "utf8");
        if (!source.includes(MARKER)) continue;
        await writeFile(join(pkgDir, name), source.replace(MARKER, () => `let __cranposeFirstScreenWebGpu = ${JSON.stringify(embedded)};`));
        patched += 1;
    }
    if (patched === 0) throw new Error(`no script under ${pkgDir} reads ${FILE}`);
    await writeFile(join(pkgDir, FILE), text);
    return text.length;
}

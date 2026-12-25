// Records the WebGPU objects of a web app's first screen for the page's
// snippet (`first_screen_webgpu.rs`), which makes them before the app's wasm
// runs. A release build, once the page holds its recorded pipelines, runs this
// before the page's own scripts. A start creates the recorded first screen on
// its device before it first takes the canvas's texture. A format that is the
// browser's own for a canvas is written "canvas", as phones and desktops
// differ there.
//
// `recorded()` gives what one page left, or null where it drew on no WebGPU
// canvas. `joined(records)` gives what the build writes: `text` into `file`
// beside the wasm, and `replacement` in the place of `marker` in the page's
// script.
globalThis.__cranposeFirstScreenRecorder = (() => {
    const KINDS = { createShaderModule: "modules", createBindGroupLayout: "groups", createPipelineLayout: "layouts", createRenderPipelineAsync: "pipelines" };
    const record = { modules: [], groups: [], layouts: [], pipelines: [] };
    function watch() {
        const index = new WeakMap();
        const format = navigator.gpu.getPreferredCanvasFormat();
        const plain = asked => JSON.parse(JSON.stringify(asked, (key, value) => index.get(value) ?? (key === "format" && value === format ? "canvas" : value)));
        for (const [create, kind] of Object.entries(KINDS)) {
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
            const logical = pixels => Math.round(pixels / devicePixelRatio);
            record.canvas ??= { id, width: logical(width), height: logical(height) };
            return take.call(this);
        };
    }
    if (typeof GPUDevice !== "undefined") watch();
    return {
        async recorded() {
            if (!record.canvas || record.pipelines.length === 0) return null;
            // The limits that the app asked for beyond a device's own ones.
            const plain = await (await navigator.gpu.requestAdapter()).requestDevice();
            const limits = Object.keys(record.asked.limits).filter(name => record.asked.limits[name] !== plain.limits[name]);
            plain.destroy();
            return { ...record, asked: { features: record.asked.features, limits } };
        },
        async joined(records) {
            const screens = { canvas: records[0].canvas.id, screens: [], pipelines: [], layouts: [], groups: [], modules: [] };
            const written = new Map();
            const put = (kind, asked) => {
                const key = kind + JSON.stringify(asked);
                if (!written.has(key)) written.set(key, screens[kind].push(asked) - 1);
                return written.get(key);
            };
            for (const { canvas: { width, height }, modules, groups, layouts, pipelines } of records) {
                const layout = asked => put("layouts", { ...asked, bindGroupLayouts: asked.bindGroupLayouts.map(at => put("groups", groups[at])) });
                const stage = asked => ({ ...asked, module: put("modules", modules[asked.module]) });
                const pipeline = asked => put("pipelines", { ...asked, layout: layout(layouts[asked.layout]), vertex: stage(asked.vertex), fragment: stage(asked.fragment) });
                screens.screens.push({ width, height, pipelines: pipelines.map(pipeline) });
            }
            const text = JSON.stringify(screens);
            const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", new TextEncoder().encode(text)));
            const build = Array.from(digest.subarray(0, 8), byte => byte.toString(16).padStart(2, "0")).join("");
            const names = kind => [...new Set(records.flatMap(({ asked }) => asked[kind]))];
            const embedded = JSON.stringify({ build, features: names("features"), limits: names("limits") });
            return {
                file: "first_screen_webgpu.json",
                text,
                marker: "let __cranposeFirstScreenWebGpu = null;",
                replacement: `let __cranposeFirstScreenWebGpu = ${embedded};`,
            };
        },
    };
})();

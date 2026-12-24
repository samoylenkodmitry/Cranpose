// Browser probe of the WebGPU device and pipelines of a page's first screen:
// a release page makes them from its `first_screen_webgpu.json` while the
// browser still reads the page's WebAssembly, and the app then draws with
// them. The probe holds the WebAssembly back until a pipeline compiles, or
// for HOLD_MS, so what the page does first does not depend on the network.
// With a FAULT the page's own device fails before the app asks for one.
const HOLD_MS = 5000;

// What happens to the first device of the page: "refused", "lost", or "".
export const DEVICE_FAULTS = ["", "refused", "lost"];
export const DEVICE_REFUSAL = "refused by the first screen's check";

export const firstScreenObjectsProbe = fault => `(() => {
    if (typeof GPUAdapter === "undefined") return;
    const state = { devices: 0, ahead: 0, drawnWith: 0, twice: [] };
    window.__firstScreenObjects = state;
    // An earlier start of this build leaves the next one to the browser's cache.
    try { localStorage.removeItem("cranpose_first_screen_webgpu"); } catch (_) {}
    let release;
    const held = new Promise(resolve => { release = resolve; setTimeout(resolve, ${HOLD_MS}); });
    let appStarted = false;
    for (const name of ["instantiateStreaming", "instantiate"]) {
        const own = WebAssembly[name];
        WebAssembly[name] = async function(...args) {
            await held;
            appStarted = true;
            return own.apply(this, args);
        };
    }
    const open = GPUAdapter.prototype.requestDevice;
    GPUAdapter.prototype.requestDevice = function(...args) {
        state.devices++;
        if ("${fault}" === "refused" && state.devices === 1) {
            release();
            return Promise.reject(new DOMException("${DEVICE_REFUSAL}", "OperationError"));
        }
        return open.apply(this, args);
    };
    // Two descriptors that ask for the same are the same text, whatever the
    // order of their keys and the objects that they name.
    const names = new Map();
    const described = new WeakMap();
    const text = asked => JSON.stringify(asked, (_, value) => described.get(value)
        ?? (value && typeof value === "object" && !Array.isArray(value) ? Object.fromEntries(Object.entries(value).sort()) : value));
    for (const name of ["createShaderModule", "createBindGroupLayout", "createPipelineLayout"]) {
        const own = GPUDevice.prototype[name];
        GPUDevice.prototype[name] = function(descriptor) {
            const made = own.call(this, descriptor);
            const written = name + text(descriptor);
            if (!names.has(written)) names.set(written, "#" + names.size);
            described.set(made, names.get(written));
            return made;
        };
    }
    const asked = new WeakMap();
    const ahead = new WeakSet();
    const compile = GPUDevice.prototype.createRenderPipelineAsync;
    GPUDevice.prototype.createRenderPipelineAsync = function(descriptor) {
        const texts = asked.get(this) ?? new Set();
        asked.set(this, texts);
        const own = text(descriptor);
        if (texts.has(own)) state.twice.push(descriptor.label);
        texts.add(own);
        const made = compile.call(this, descriptor);
        if (!appStarted) {
            state.ahead++;
            made.then(pipeline => ahead.add(pipeline), () => {});
            // The browser tells of the loss a moment after \`destroy\`.
            if ("${fault}" === "lost") {
                this.destroy();
                this.lost.then(release);
            } else {
                release();
            }
        }
        return made;
    };
    const drawn = new Set();
    const bind = GPURenderPassEncoder.prototype.setPipeline;
    GPURenderPassEncoder.prototype.setPipeline = function(pipeline) {
        if (ahead.has(pipeline)) drawn.add(pipeline);
        state.drawnWith = drawn.size;
        return bind.call(this, pipeline);
    };
})();`;

export function firstScreenObjects(cdp) {
    return cdp.evaluate("window.__firstScreenObjects");
}

// What is wrong with the objects of a page that the probe watched with `fault`.
export function firstScreenObjectErrors({ devices, ahead, drawnWith, twice }, fault) {
    const errors = twice.map(text => `a pipeline compiled twice: ${text}`);
    const opened = fault ? 2 : 1;
    if (devices !== opened) errors.push(`the page and the app opened ${devices} devices, not ${opened}`);
    if (fault !== "refused" && ahead === 0) errors.push("the page compiled no pipeline before its WebAssembly was in");
    if (!fault && drawnWith === 0) errors.push(`the app drew with none of the ${ahead} pipelines compiled ahead of it`);
    if (fault && drawnWith > 0) errors.push(`the app drew with ${drawnWith} pipelines of a device that failed`);
    return errors;
}

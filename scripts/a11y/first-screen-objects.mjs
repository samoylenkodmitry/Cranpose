// Browser probe of the WebGPU device and pipelines of a page's first screen:
// a release page makes them from its `first_screen_webgpu.json` while the
// browser still reads the page's WebAssembly, and the app then draws with
// them. The probe holds the WebAssembly back until a pipeline compiles, or
// for HOLD_MS, so what the page does first does not depend on the network.
const HOLD_MS = 5000;

// The starts of a page that compiles its first screen ahead: the first one of a
// new user, the first one after an update of the app, which finds the records of
// a start of the old build, and first ones whose own device is refused, is lost
// before the app asks for one ("lost") or once the app draws with it
// ("lost-late").
export const FIRST_STARTS = ["", "updated", "refused", "lost", "lost-late"];
const DEVICE_FAULTS = ["refused", "lost", "lost-late"];
// The start of a page for which no device opens.
export const NO_DEVICE = "none";
export const DEVICE_REFUSAL = "refused by the first screen's check";

// Forgets what earlier starts left under names that begin with `prefix`. The
// framework reads its IndexedDB only when an entry here says that something is
// there.
const forget = prefix => `try {
        for (const key of Object.keys(localStorage)) if (key.startsWith("${prefix}")) localStorage.removeItem(key);
    } catch (_) {}`;

// Forgets the earlier starts and tells once this one left the records of its
// first screen.
export const FIRST_SCREEN_RECORDS_PROBE = `(() => {
    ${forget("cranpose_")}
    const put = IDBObjectStore.prototype.put;
    IDBObjectStore.prototype.put = function(value, key) {
        if (key.startsWith("first-screen:")) this.transaction.addEventListener("complete", () => { window.__firstScreenRecorded = true; });
        return put.call(this, value, key);
    };
})();`;

export const firstScreenObjectsProbe = start => `(() => {
    if (typeof GPUAdapter === "undefined") return;
    const opened = [];
    const creates = ["createShaderModule", "createBindGroupLayout", "createPipelineLayout", "createRenderPipelineAsync"];
    const state = {
        devices: 0, ahead: 0, drawnWith: 0, twice: [],
        // The calls that the page still answers in place of the browser.
        get answered() {
            const adapter = Object.hasOwn(navigator.gpu, "requestAdapter") ? ["requestAdapter"] : [];
            return [...adapter, ...creates.filter(name => opened.some(device => Object.hasOwn(device, name)))];
        },
    };
    window.__firstScreenObjects = state;
    ${forget(start === "updated" ? "cranpose_first_screen_webgpu" : "cranpose_")}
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
        if ("${start}" === "${NO_DEVICE}" || ("${start}" === "refused" && state.devices === 1)) {
            release();
            return Promise.reject(new DOMException("${DEVICE_REFUSAL}", "OperationError"));
        }
        return open.apply(this, args).then(device => {
            opened.push(device);
            return device;
        });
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
            if ("${start}" === "lost") {
                this.destroy();
                this.lost.then(release);
            } else {
                release();
            }
        }
        return made;
    };
    // The app alone creates buffers.
    const buffer = GPUDevice.prototype.createBuffer;
    GPUDevice.prototype.createBuffer = function(descriptor) {
        const made = buffer.call(this, descriptor);
        if ("${start}" === "lost-late" && state.devices === 1) this.destroy();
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
    return cdp.evaluate("({ ...window.__firstScreenObjects })");
}

// What is wrong with the objects of a page that the probe watched at `start`.
export function firstScreenObjectErrors({ devices, ahead, drawnWith, twice, answered }, start) {
    const fault = DEVICE_FAULTS.includes(start);
    const errors = twice.map(text => `a pipeline compiled twice: ${text}`);
    errors.push(...answered.map(name => `the page still answers ${name}`));
    const opened = fault ? 2 : 1;
    if (devices !== opened) errors.push(`the page and the app opened ${devices} devices, not ${opened}`);
    if (start !== "refused" && ahead === 0) errors.push("the page compiled no pipeline before its WebAssembly was in");
    if (!fault && drawnWith === 0) errors.push(`the app drew with none of the ${ahead} pipelines compiled ahead of it`);
    if (fault && drawnWith > 0) errors.push(`the app drew with ${drawnWith} pipelines of a device that failed`);
    return errors;
}

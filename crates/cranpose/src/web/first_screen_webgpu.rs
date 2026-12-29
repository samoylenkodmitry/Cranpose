// The first screen's WebGPU device and pipelines, made before the wasm runs.
//
// Chrome compiles nothing for a page that still loads and compiles its wasm.
// A release leaves what its start creates on the device in
// `first_screen_webgpu.json` beside its wasm (`record_first_screen_webgpu.js`,
// which cranpose-build reads from this crate). The snippet asks for the
// adapter and the device as the browser loads the wasm-bindgen glue, and
// creates the pipelines of the screen recorded at the logical size and the
// density nearest the canvas's: an app can smooth its edges with other
// pipelines on a plain screen. The app then asks for its own: `navigator.gpu`, the adapter and
// the device answer those calls with the objects already made where the
// descriptors are equal (`makes`), and pass on any other call. So the app
// draws on the one device that the page opened. A page whose first screen
// differs from the recorded one loses the pipelines that it does not ask for
// and no more. The snippet asks for the features and the limits that the app
// asked for in the recording run, as far as this adapter has them.
//
// The calls answer until the first picture shows (`drawn`), as the app creates
// the pipelines of its own shaders while it draws that one. They end with the
// app's start where that took no device from the page (`Answers`). The app asks
// for the recorded screen of the framework (`answers`) until it asked for its
// first screen (`asked_for_first_screen`): its own records outlast an update and
// can name another screen. The page then holds none of its objects, and destroys
// a device that the app did not take.
// The page drops a device that has less than the app asks for, or that was
// lost before the app took it. The app then gets a fresh adapter, as one that
// gave a device gives no other.
//
// Medians of the gauntlet's first picture in headless Chrome on an M3 Pro,
// without and with this: 393 and 374 ms from a server on the same host, 477
// and 385 ms with 100 ms more for the wasm, 880 and 712 ms with 500 ms more. A
// second start finds its pipelines in the browser's cache and came 15 ms
// later with this, as it reads the file. So the page keeps in `localStorage`
// that this build compiled them, and leaves the next start alone. A packaged
// page's document (`cranpose_first_screen_code::request_early`) asks for the
// file ahead of the snippet where that key holds nothing. An adapter
// request before the wasm made the first frame 29 ms later on a Mate 20 X,
// whose Chrome has `navigator.gpu` and no adapter (`first_screen_glsl`). Chrome
// gives an adapter on Android from version 12 on: before that version the page
// starts nothing until an earlier start found WebGPU.
//
// A page may hold a wrapper around the browser's WebGPU objects, so the page
// asks the functions that they have, not those of the browser's prototypes, and
// puts them back.

use wasm_bindgen::prelude::wasm_bindgen;

#[wasm_bindgen(inline_js = r#"
let __cranposeFirstScreenWebGpu = null;
const COMPILED_KEY = "cranpose_first_screen_webgpu";
const CREATES = ["createShaderModule", "createBindGroupLayout", "createPipelineLayout", "createRenderPipelineAsync"];
// What gives the browser's functions back, or null once the page answers no more.
let putBack = [];
let taken = false;
let answers = false;
let compiled = Promise.resolve();
function stored(key) {
    try { return localStorage.getItem(key); } catch (_) { return null; }
}
function leftWebGpu() {
    const flag = "cranpose_webgpu_pipeline_fallback";
    try { if (sessionStorage.getItem(flag) === "1") return true; } catch (_) {}
    return history.state?.[flag] === "1";
}
async function startsOnWebGpu() {
    if (!__cranposeFirstScreenWebGpu || globalThis.__cranposeRecordFirstScreen || typeof document === "undefined" || !navigator.gpu) return false;
    if (["gl", "cpu"].includes(new URLSearchParams(location.search).get("backend")) || leftWebGpu()) return false;
    if ((globalThis.__cranposeGpuProbe?.webgpu ?? "ok") !== "ok" || stored(COMPILED_KEY) === __cranposeFirstScreenWebGpu.build) return false;
    const found = stored("cranpose_webgpu_probe_v1");
    if (found === `${navigator.userAgent}\nnull`) return false;
    if (!/Android/.test(navigator.userAgent) || found === `${navigator.userAgent}\nok`) return true;
    const system = await navigator.userAgentData?.getHighEntropyValues(["platformVersion"]);
    return parseInt(system?.platformVersion) >= 12;
}
export function firstScreenOver() {
    answers = false;
    putBack?.forEach((put) => put());
    putBack = null;
}
function answer(object, name, reply) {
    const own = Object.getOwnPropertyDescriptor(object, name);
    putBack.push(() => (own ? Object.defineProperty(object, name, own) : delete object[name]));
    object[name] = reply;
}
function has({ features, limits }, { requiredFeatures = [], requiredLimits = {} }) {
    return Array.from(requiredFeatures).every((name) => features.has(name))
        && Object.entries(requiredLimits).every(([name, value]) => (name.startsWith("min") ? limits[name] <= value : limits[name] >= value));
}
function open() {
    const { features, limits } = __cranposeFirstScreenWebGpu;
    const { requestAdapter } = navigator.gpu;
    const ask = async (options) => requestAdapter.call(navigator.gpu, options);
    const options = { powerPreference: "high-performance" };
    let device = null;
    let lost = false;
    const opened = ask(options).then(async (adapter) => {
        if (!adapter || !putBack) return adapter;
        const made = await adapter.requestDevice({
            label: "Main Device",
            requiredFeatures: features.filter((name) => adapter.features.has(name)),
            requiredLimits: Object.fromEntries(limits.map((name) => [name, adapter.limits[name]])),
        });
        if (!putBack) {
            made.destroy();
            return ask(options);
        }
        device = made;
        device.lost.then(() => { lost = true; });
        putBack.push(() => { if (!taken) device.destroy(); });
        adapter.requestDevice = (asked) => {
            delete adapter.requestDevice;
            taken = true;
            if (!lost && has(device, asked)) return Promise.resolve(device);
            firstScreenOver();
            device.destroy();
            return ask(options).then((next) => next.requestDevice(asked));
        };
        return adapter;
    });
    const early = (asked) => opened.then((adapter) => (taken || lost ? ask(asked) : adapter), () => ask(asked));
    answer(navigator.gpu, "requestAdapter", early);
    return opened.then(() => device);
}
function makes(device, create, name, key) {
    const own = device[create];
    const made = new Map();
    answer(device, create, (asked) => {
        const early = made.get(key(asked));
        if (!early) return own.call(device, asked);
        return early instanceof Promise ? early.catch(() => own.call(device, asked)) : early;
    });
    return (asked) => {
        const written = key(asked);
        if (!made.has(written)) {
            made.set(written, own.call(device, asked));
            name?.(made.get(written), create + made.size);
        }
        return made.get(written);
    };
}
function nearest({ canvas: id, screens }) {
    const box = document.getElementById(id)?.getBoundingClientRect() ?? { width: innerWidth, height: innerHeight };
    const away = (drawn, side) => Math.abs(Math.log(drawn / Math.max(1, side)));
    const distance = ({ width, height, density }) => away(width, box.width) + away(height, box.height) + Math.abs(Math.log(density / devicePixelRatio));
    return screens.reduce((best, screen) => (distance(screen) < distance(best) ? screen : best));
}
function compile(device, file) {
    answers = true;
    const names = new WeakMap();
    const name = (made, text) => names.set(made, text);
    const written = (asked) => JSON.stringify(asked, (_, value) => names.get(value) ?? value);
    const [module, group, layout, pipeline] = [makes(device, CREATES[0], name, ({ code }) => code), makes(device, CREATES[1], name, written),
        makes(device, CREATES[2], name, written), makes(device, CREATES[3], null, written)];
    const stage = (asked) => ({ ...asked, module: module(file.modules[asked.module]) });
    const format = navigator.gpu.getPreferredCanvasFormat();
    compiled = Promise.allSettled(nearest(file).pipelines.map((index) => {
        const asked = file.pipelines[index];
        const of = file.layouts[asked.layout];
        const targets = asked.fragment.targets.map((target) => (target.format === "canvas" ? { ...target, format } : target));
        return pipeline({
            ...asked,
            layout: layout({ ...of, bindGroupLayouts: of.bindGroupLayouts.map((at) => group(file.groups[at])) }),
            vertex: stage(asked.vertex),
            fragment: { ...stage(asked.fragment), targets },
        });
    })).then(() => {});
}
startsOnWebGpu().then(async (starts) => {
    if (!starts || !putBack) return;
    const read = fetch(new URL("../../first_screen_webgpu.json", import.meta.url)).then((response) => response.json());
    const [file, device] = await Promise.all([read, open()]);
    if (device && putBack && !taken) compile(device, file);
}).catch((error) => console.warn("[first-screen-webgpu] " + error));
export function firstScreenAnswers() {
    return answers && taken;
}
export function firstScreenShown() {
    globalThis.__cranposeFirstScreenRecorder?.showed();
    firstScreenOver();
}
export function firstScreenStarted() {
    if (!taken) firstScreenOver();
}
export function firstScreenAsked() {
    answers = false;
    if (!__cranposeFirstScreenWebGpu) return;
    compiled.then(() => {
        try { localStorage.setItem(COMPILED_KEY, __cranposeFirstScreenWebGpu.build); } catch (_) {}
    });
}
"#)]
extern "C" {
    // Whether the app draws on the page's device and that one answers with the
    // pipelines of the recorded screen.
    #[wasm_bindgen(js_name = firstScreenAnswers)]
    pub(super) fn answers() -> bool;

    // Tells the page that the app asked for the framework's pipelines of its first
    // screen.
    #[wasm_bindgen(js_name = firstScreenAsked)]
    pub(super) fn asked_for_first_screen();

    // Ends the page's answers, once the first picture showed. A recording run
    // ends its record then.
    #[wasm_bindgen(js_name = firstScreenShown)]
    pub(super) fn drawn();

    // Ends the page's answers where the app's start on WebGPU failed.
    #[wasm_bindgen(js_name = firstScreenOver)]
    pub(super) fn failed();

    // Ends the page's answers where the app started without the page's device.
    #[wasm_bindgen(js_name = firstScreenStarted)]
    fn started();
}

// The page's answers during the start of the app. They end with it when the app
// took no device from the page.
pub(super) struct Answers;

impl Drop for Answers {
    fn drop(&mut self) {
        started();
    }
}

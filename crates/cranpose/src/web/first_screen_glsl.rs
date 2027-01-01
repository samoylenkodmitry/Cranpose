// First-screen pipeline records and exact WebGL GLSL for a recorded release
// build (`first_screen_glsl.txt`, see `cranpose_render_wgpu::use_first_screen_glsl`).
//
// A release build embeds its recorded pipelines and enables the early GLSL
// fetch in the generated JS snippet (`scripts/web/embed_first_screen.mjs`)
// without recompiling the Rust module a second time. Compile-time
// `CRANPOSE_FIRST_SCREEN_PIPELINES` continues to work alongside it.
//
// Only a page that will draw on WebGL fetches `first_screen_glsl.txt`: on
// Chrome on an M3 Pro a WebGPU page that fetched it drew its first frame
// 24 ms later on a second start (median of 8). A page asked for WebGL in its
// query, or one whose browser has no `navigator.gpu`, starts the fetch as the
// browser loads the wasm-bindgen glue, which imports this snippet before it
// fetches the wasm. Where the browser has `navigator.gpu` only an adapter
// request tells, and one made as the glue loaded put Chrome's first frame
// on a Mate 20 X (Android 10, `navigator.gpu` but no adapter) 29 ms later
// (median of 8 starts). The snippet asks once the page's first frame is
// out, two animation frames in, and fetches the file where no adapter
// came. The page's own detection takes that answer, or asks then where no
// frame came yet, so a page asks for one adapter as before
// (`auto_instance`). A script in the page's document
// (`cranpose_first_screen_code::request_early`) does both sooner in a first
// start on Android before version 12, where Chrome has no adapter, and leaves
// its answer in `__cranposeGpuProbePromise`. The snippet keeps that answer for
// the next start, which goes by it as if the snippet had asked. The renderer
// waits for a fetch the page started (`take`). The snippet sits in
// `snippets/<crate>/`, two folders below the wasm's.
//
// Once the file is in, and the app has not started, the snippet makes the
// canvas's WebGL2 context and links the programs of the first screen
// recorded at the logical size nearest the canvas's: the browser's GPU process
// links them while the page still reads its wasm. The GL backend takes them from
// the context's `linkedPrograms` (`AdapterContext::take_linked_program` of
// `forks/wgpu/wgpu-hal`). A read of the context waits for every link before
// it, as a new canvas size does, so the snippet enables the extensions, makes
// the reads of the app's start and answers them from there on, and gives the
// canvas the size of `web_canvas_device_size`, all before its first link. The
// context's attributes are the backend's own. On a Mate 20 X the first content
// of a heavy page came 85 ms sooner on a first start (medians of 6 starts).

use wasm_bindgen::prelude::wasm_bindgen;

#[wasm_bindgen(inline_js = r#"
let __cranposeFirstScreenGlsl = false;
let __cranposeFirstScreenPipelinesB64 = "";
let file;
function fetchFile(force = false) {
    if (!force && (!__cranposeFirstScreenGlsl || globalThis.__cranposeRecordFirstScreen)) return;
    file ??= fetch(new URL("../../first_screen_glsl.txt", import.meta.url))
        .then((response) => (response.ok ? response.arrayBuffer() : null))
        .catch(() => null)
        .then((buffer) => {
            if (!buffer) return null;
            const bytes = new Uint8Array(buffer);
            try {
                const screen = firstScreen(bytes);
                if (!probed && !taken) linkFirstScreen(screen);
                return bytes.subarray(0, screen.framework);
            } catch (error) { console.warn("[first-screen-glsl] " + error); }
            return bytes;
        });
}
let taken = false;
let linked = null;
function firstScreen(bytes) {
    const decoder = new TextDecoder();
    let at = 0;
    const field = () => {
        const start = bytes.indexOf(58, at) + 1;
        at = start + Number(decoder.decode(bytes.subarray(at, start - 1)));
        return bytes.subarray(start, at);
    };
    const text = () => decoder.decode(field());
    const number = () => Number(text());
    const skip = (fields) => { while (fields-- > 0) field(); };
    const stage = () => {
        const glsl = text();
        skip(4 * number());
        for (let textures = number(); textures > 0; textures--) {
            skip(4);
            skip(2 * number());
        }
        skip(2 * number() + 1);
        return glsl;
    };
    if (!text().startsWith("cranpose-first-screen-glsl/4/")) return { canvas: "", programs: [] };
    const canvas = text();
    const sizes = () => text().split(" ").filter(Boolean);
    const programs = [];
    for (let count = number(); count > 0; count--) {
        skip(1);
        programs.push({ sizes: sizes(), stages: [stage(), stage()] });
    }
    const framework = at;
    for (let count = number(); count > 0; count--) programs.push({ sizes: sizes(), stages: [text(), text()] });
    return { canvas, programs, framework };
}
function linkFirstScreen({ canvas: id, programs }) {
    const canvas = id && document.getElementById(id);
    // A canvas with a context draws on that one alone: a page whose own probe
    // refused WebGL2 goes on to draw pixels.
    if (!(canvas instanceof HTMLCanvasElement) || (globalThis.__cranposeGpuProbe?.webgl2 ?? "ok") !== "ok") return;
    const box = canvas.getBoundingClientRect();
    const width = Math.round(box.width * devicePixelRatio);
    const height = Math.round(box.height * devicePixelRatio);
    if (!width || !height) return;
    const distance = (size) => {
        const [drawnWidth, drawnHeight] = size.split("x");
        return Math.abs(Math.log(drawnWidth / box.width)) + Math.abs(Math.log(drawnHeight / box.height));
    };
    const nearest = Math.min(...programs.flatMap(({ sizes }) => sizes.map(distance)));
    const own = programs.filter(({ sizes }) => sizes.some((size) => distance(size) === nearest));
    if (canvas.width !== width) canvas.width = width;
    if (canvas.height !== height) canvas.height = height;
    const gl = canvas.getContext("webgl2", { antialias: false, depth: false, stencil: false });
    if (!gl) return;
    linked = gl;
    canvas.addEventListener("webglcontextlost", firstScreenDrawn, { once: true });
    for (const name of ["KHR_parallel_shader_compile", "EXT_disjoint_timer_query_webgl2", "WEBGL_lose_context", "WEBGL_provoking_vertex"]) gl.getExtension(name);
    const adapter = gl.getExtension("WEBGL_debug_renderer_info");
    const read = [gl.VERSION, gl.SHADING_LANGUAGE_VERSION, adapter?.UNMASKED_VENDOR_WEBGL, adapter?.UNMASKED_RENDERER_WEBGL];
    const known = new Map(read.filter(Boolean).map((name) => [name, gl.getParameter(name)]));
    const getParameter = gl.getParameter.bind(gl);
    gl.getParameter = (name) => (known.has(name) ? known.get(name) : getParameter(name));
    gl.linkedPrograms = new Map();
    for (const { stages } of own) {
        const program = gl.createProgram();
        stages.forEach((glsl, index) => {
            const shader = gl.createShader(index === 0 ? gl.VERTEX_SHADER : gl.FRAGMENT_SHADER);
            gl.shaderSource(shader, glsl);
            gl.compileShader(shader);
            gl.attachShader(program, shader);
            gl.deleteShader(shader);
        });
        gl.linkProgram(program);
        // Chrome settles a link at the program's next use, 1-4 ms each on a
        // Mate 20 X, and a use from the page would wait for it.
        gl.validateProgram(program);
        gl.flush();
        gl.linkedPrograms.set(stages.join(""), program);
    }
}
export function firstScreenLinks() {
    return linked !== null;
}
export function firstScreenBuilt() {
    if (linked) delete linked.getParameter;
}
// The programs of the app's own shaders that a recording run links for its first
// picture, as lines of its stages.
const ownPrograms = new Set();
let drawn = false;
export function firstScreenProgram(vertex, fragment) {
    if (!drawn) ownPrograms.add(["GLSL", vertex, fragment].join("\t").replaceAll("\n", "\v"));
}
export function firstScreenPrograms(width, height, canvas) {
    const run = `${width}x${height}|${/[|\r\n]/.test(canvas) ? "" : canvas}|`;
    return Array.from(ownPrograms, (program) => run + program + "\n").join("");
}
export function firstScreenDrawn() {
    drawn = true;
    firstScreenBuilt();
    linked?.linkedPrograms?.forEach((program) => linked.deleteProgram(program));
    if (linked) delete linked.linkedPrograms;
    linked = null;
}
function preloadedWebGpu() {
    const pre = globalThis.__cranposeGpuProbe;
    if (pre && typeof pre.webgpu === "string") return Promise.resolve(pre.webgpu);
    const pending = globalThis.__cranposeGpuProbePromise;
    if (pending && typeof pending.then === "function") {
        return pending.then((result) => {
            const status = typeof result?.webgpu === "string" ? result.webgpu : "null";
            if (result?.firstStart) writeCachedWebGpuVerdict(status);
            return status;
        });
    }
    return null;
}
const PROBE_CACHE_KEY = "cranpose_webgpu_probe_v1";
function currentUserAgent() {
    try { return typeof navigator !== "undefined" ? String(navigator.userAgent || "") : ""; }
    catch (_) { return ""; }
}
function readCachedWebGpuVerdict() {
    try {
        if (typeof localStorage === "undefined") return null;
        const ua = currentUserAgent();
        if (!ua) return null;
        const stored = localStorage.getItem(PROBE_CACHE_KEY);
        if (typeof stored !== "string") return null;
        const prefix = ua + "\n";
        if (!stored.startsWith(prefix)) return null;
        const verdict = stored.slice(prefix.length);
        return verdict === "ok" || verdict === "null" ? verdict : null;
    } catch (_) {
        return null;
    }
}
function writeCachedWebGpuVerdict(status) {
    try {
        if (typeof localStorage === "undefined") return;
        const ua = currentUserAgent();
        if (!ua) return;
        if (status === "ok" || status === "null") {
            localStorage.setItem(PROBE_CACHE_KEY, ua + "\n" + status);
        } else {
            localStorage.removeItem(PROBE_CACHE_KEY);
        }
    } catch (_) {}
}
function liveRequestAdapter() {
    return Promise.resolve()
        .then(() => navigator.gpu
            ? Promise.resolve(navigator.gpu.requestAdapter()).then((a) => (a ? "ok" : "null"))
            : "no-api")
        .catch((e) => "error:" + (e?.name && e?.message ? `${e.name}: ${e.message}` : e?.message || String(e)));
}
const backend = new URLSearchParams(location.search).get("backend");
let probe;
let probed = false;
let usedCachedNull = false;
let refreshedProbe = false;
function startProbe() {
    const pre = preloadedWebGpu();
    if (pre) {
        pre.then((status) => { if (status !== "ok") fetchFile(); });
        return pre;
    }
    if (backend !== "webgpu" && backend !== "cpu" && !globalThis.__cranposeRecordFirstScreen) {
        let hasGpuApi = false;
        try { hasGpuApi = !!navigator.gpu; } catch (_) {}
        if (hasGpuApi && readCachedWebGpuVerdict() === "null") {
            usedCachedNull = true;
            fetchFile();
            return Promise.resolve("null");
        }
    }
    const current = liveRequestAdapter();
    current.then((status) => {
        if (status === "ok" || status === "null") writeCachedWebGpuVerdict(status);
        if (status !== "ok") fetchFile();
    });
    return current;
}
export function firstScreenWebGpu() {
    probed = true;
    if (probe) {
        const current = probe;
        probe = undefined;
        return current;
    }
    return startProbe();
}
export function refreshWebGpuProbe() {
    if (!usedCachedNull || refreshedProbe) return;
    refreshedProbe = true;
    setTimeout(() => {
        liveRequestAdapter().then((status) => {
            writeCachedWebGpuVerdict(status);
        });
    }, 2500);
}
if (__cranposeFirstScreenGlsl && !globalThis.__cranposeRecordFirstScreen) {
    const preloaded = preloadedWebGpu();
    let hasGpuApi = false;
    try { hasGpuApi = !!navigator.gpu; } catch (_) {}
    if (preloaded) {
        probe = preloaded;
        if (backend === "gl") fetchFile();
        else if (backend !== "webgpu" && backend !== "cpu") {
            probe.then((status) => { if (status !== "ok") fetchFile(); });
        }
    } else if (backend === "gl" || (backend !== "webgpu" && backend !== "cpu" && !hasGpuApi)) {
        fetchFile();
    } else if (backend !== "webgpu" && backend !== "cpu") {
        if (readCachedWebGpuVerdict() === "null") {
            usedCachedNull = true;
            fetchFile();
            probe = Promise.resolve("null");
        } else {
            requestAnimationFrame(() => requestAnimationFrame(() => {
                if (!probed) probe ??= startProbe();
            }));
        }
    }
}
export function firstScreenGlsl(force) {
    taken = true;
    if (force && !globalThis.__cranposeRecordFirstScreen) fetchFile(true);
    return file;
}
export function firstScreenPipelines() {
    if (!__cranposeFirstScreenPipelinesB64) return new Uint8Array(0);
    const raw = atob(__cranposeFirstScreenPipelinesB64);
    const out = new Uint8Array(raw.length);
    for (let i = 0; i < raw.length; i++) out[i] = raw.charCodeAt(i);
    return out;
}
"#)]
extern "C" {
    // Outcome of the snippet's single WebGPU adapter request (`"ok"`, `"no-api"`,
    // `"null"`, or `"error:<message>"`).
    #[wasm_bindgen(js_name = firstScreenWebGpu)]
    fn webgpu_adapter() -> js_sys::Promise;

    // The fetch of the file, which ends in `null` where it did not load, or
    // `undefined` where the page started none.
    #[wasm_bindgen(js_name = firstScreenGlsl)]
    fn fetched(force: bool) -> wasm_bindgen::JsValue;

    // Whether the snippet made the canvas's context and links programs on it.
    #[wasm_bindgen(js_name = firstScreenLinks)]
    pub(super) fn links() -> bool;

    // Ends the snippet's answers to the reads of the app's start, once the app
    // built the framework's pipelines of its first screen.
    #[wasm_bindgen(js_name = firstScreenBuilt)]
    pub(super) fn built();

    // Deletes the programs the snippet linked and no pipeline took, once the
    // first picture showed. The app builds the pipelines of its own shaders as it
    // draws that one.
    #[wasm_bindgen(js_name = firstScreenDrawn)]
    pub(super) fn drawn();

    // Keeps a program of a recording run until the first picture showed.
    #[wasm_bindgen(js_name = firstScreenProgram)]
    fn own_program(vertex: &str, fragment: &str);

    // The programs kept, a line each as `cranpose-first-screen-glsl` reads them.
    #[wasm_bindgen(js_name = firstScreenPrograms)]
    fn own_program_lines(width: u32, height: u32, canvas: &str) -> String;

    // Recorded first-screen pipeline bytes embedded into the snippet after build.
    #[wasm_bindgen(js_name = firstScreenPipelines)]
    fn embedded_pipelines() -> js_sys::Uint8Array;

    // Re-probes `navigator.gpu.requestAdapter()` asynchronously after first present
    // when this launch used a cached `"null"` verdict from `localStorage`.
    #[wasm_bindgen(js_name = refreshWebGpuProbe)]
    fn refresh_webgpu_probe_js();
}

// Hands the renderer the page's first-screen GLSL where the page fetches
// it, once it came in: a page that fetched it always builds its first screen
// from it, so Chrome's program cache, keyed by the GLSL, serves its next
// start too. Taken only where the file came in by then, a Mate 20 X's
// second start, whose wasm came from the cache sooner, compiled the
// templates its first start had not: its first content came 450 ms later
// in 3 of 6 pairs.
pub(super) async fn take() {
    let fetch = fetched(cfg!(cranpose_first_screen_glsl));
    if fetch.is_undefined() {
        return;
    }
    let file = wasm_bindgen_futures::JsFuture::from(js_sys::Promise::from(fetch))
        .await
        .unwrap_or(wasm_bindgen::JsValue::NULL);
    if file.is_null() {
        log::warn!("[first-screen-glsl] first_screen_glsl.txt did not load");
        return;
    }
    let file = js_sys::Uint8Array::from(file).to_vec();
    if let Err(error) = cranpose_render_wgpu::use_first_screen_glsl(file) {
        log::warn!("[first-screen-glsl] {error}");
    }
}

// Has the snippet keep the programs of the app's own shaders, for a recording run.
pub(super) fn hear_own_programs() {
    let _ = wgpu::hal::OWN_PROGRAMS.set(own_program);
}

// The programs of the app's own shaders that the first picture drew with on
// `canvas` of `viewport` logical pixels.
pub(super) fn own_programs(viewport: (u32, u32), canvas: &str) -> String {
    own_program_lines(viewport.0, viewport.1, canvas)
}

// The snippet's single WebGPU adapter request promise.
pub(super) fn webgpu_adapter_promise() -> js_sys::Promise {
    webgpu_adapter()
}

// Schedules a post-first-present background refresh when a cached `"null"`
// adapter verdict bypassed the startup WebGPU probe.
pub(super) fn refresh_webgpu_probe() {
    refresh_webgpu_probe_js();
}

// Recorded first-screen pipeline bytes embedded in the JS snippet, or empty.
pub(super) fn recorded_pipelines() -> Vec<u8> {
    let bytes = embedded_pipelines();
    if bytes.length() == 0 {
        return Vec::new();
    }
    bytes.to_vec()
}

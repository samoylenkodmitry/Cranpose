use wasm_bindgen::{JsValue, prelude::wasm_bindgen};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum WebBackendPreference {
    Auto,
    WebGpu,
    Gl,
    Cpu,
}

impl WebBackendPreference {
    pub(super) fn query_name(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::WebGpu => "webgpu",
            Self::Gl => "gl",
            Self::Cpu => "cpu",
        }
    }
}

#[cfg(feature = "renderer-pixels")]
pub(super) enum CpuFallbackReason {
    Requested,
    NoGpu { webgpu: JsValue, webgl2: JsValue },
}

pub(super) enum ResolvedWebBackend {
    #[cfg(feature = "renderer-wgpu")]
    WebGpu,
    #[cfg(feature = "renderer-wgpu")]
    Gl { webgpu: Option<JsValue> },
    #[cfg(feature = "renderer-pixels")]
    Cpu(CpuFallbackReason),
}

#[cfg(feature = "renderer-wgpu")]
impl ResolvedWebBackend {
    pub(super) fn wgpu_backends(&self) -> Option<wgpu::Backends> {
        match self {
            Self::WebGpu => Some(wgpu::Backends::BROWSER_WEBGPU),
            Self::Gl { .. } => Some(wgpu::Backends::GL),
            #[cfg(feature = "renderer-pixels")]
            Self::Cpu(_) => None,
        }
    }

    pub(super) fn expected_wgpu_backend(&self) -> Option<wgpu::Backend> {
        match self {
            Self::WebGpu => Some(wgpu::Backend::BrowserWebGpu),
            Self::Gl { .. } => Some(wgpu::Backend::Gl),
            #[cfg(feature = "renderer-pixels")]
            Self::Cpu(_) => None,
        }
    }
}

pub(super) fn requested_web_backend(window: &web_sys::Window) -> WebBackendPreference {
    let query = window.location().search().unwrap_or_default();
    for pair in query.trim_start_matches('?').split('&') {
        let Some((key, value)) = pair.split_once('=') else {
            continue;
        };
        if key != "backend" {
            continue;
        }
        return match value {
            "webgpu" => WebBackendPreference::WebGpu,
            "gl" => WebBackendPreference::Gl,
            "cpu" => WebBackendPreference::Cpu,
            _ => WebBackendPreference::Auto,
        };
    }
    WebBackendPreference::Auto
}

#[wasm_bindgen(inline_js = r#"
export function preloadedWebGl2() {
    const pre = globalThis.__cranposeGpuProbe;
    return pre && typeof pre.webgl2 === "string" ? pre.webgl2 : undefined;
}
export function probeWebGl2() {
    const pre = preloadedWebGl2();
    if (typeof pre === "string") {
        return pre;
    }
    try {
        const c = document.createElement("canvas");
        c.dataset.cranposeProbe = "1";
        let msg = "";
        const onErr = (e) => {
            const s = typeof e?.statusMessage === "string" ? e.statusMessage.trim() : "";
            if (s) msg = s;
        };
        c.addEventListener("webglcontextcreationerror", onErr);
        let ctx;
        try { ctx = c.getContext("webgl2"); }
        finally { c.removeEventListener("webglcontextcreationerror", onErr); }
        if (ctx) {
            try { ctx.getExtension("WEBGL_lose_context")?.loseContext?.(); } catch (_) {}
            return "ok";
        }
        return msg ? "unavail:" + msg : "null";
    } catch (e) {
        return "error:" + (e?.name && e?.message ? `${e.name}: ${e.message}` : e?.message || String(e));
    }
}
"#)]
extern "C" {
    #[cfg(feature = "renderer-wgpu")]
    #[wasm_bindgen(js_name = preloadedWebGl2)]
    fn preloaded_webgl2() -> JsValue;

    #[wasm_bindgen(js_name = probeWebGl2)]
    pub(super) fn raw_probe_webgl2() -> JsValue;
}

#[wasm_bindgen(inline_js = r#"
const FALLBACK_KEY = "cranpose_webgpu_pipeline_fallback";
function storedInSession() {
    try { return sessionStorage.getItem(FALLBACK_KEY) === "1"; }
    catch (_) { return false; }
}
export function webgpuPipelineFallbackFlag() {
    return storedInSession() || history.state?.[FALLBACK_KEY] === "1";
}
// Reloads the page with the flag set. A page without room in its session
// storage, or without the storage, keeps the flag in its history entry, which
// a reload opens again. A page that a reload brought back without the flag
// loses every flag. It reloads no more.
export function reloadWithoutWebGpu() {
    try { sessionStorage.setItem(FALLBACK_KEY, "1"); } catch (_) {}
    if (!storedInSession()) {
        if (performance.getEntriesByType("navigation")[0]?.type === "reload") return false;
        try { history.replaceState({ ...history.state, [FALLBACK_KEY]: "1" }, ""); }
        catch (_) { return false; }
    }
    location.reload();
    return true;
}
"#)]
extern "C" {
    #[wasm_bindgen(js_name = webgpuPipelineFallbackFlag)]
    fn webgpu_pipeline_fallback_active() -> bool;
    #[cfg(feature = "renderer-wgpu")]
    #[wasm_bindgen(js_name = reloadWithoutWebGpu)]
    fn reload_without_webgpu() -> bool;
}

#[cfg(feature = "renderer-wgpu")]
pub(super) fn is_core_webgpu_pipeline(label: &str) -> bool {
    matches!(
        label,
        "Shape Pipeline"
            | "Glyph Atlas Pipeline"
            | "Image Pipeline"
            | "Blit Pipeline"
            | "Projective Blit Pipeline"
            | "Blur Pipeline"
            | "Blur Downsample Pipeline"
    )
}

// Leaves WebGPU, whose pipeline `pipeline_label` failed: the page reloads and
// starts on another backend, or says why it cannot draw.
#[cfg(feature = "renderer-wgpu")]
pub(super) fn leave_webgpu(pipeline_label: &str) {
    if reload_without_webgpu() {
        log::warn!("WebGPU core pipeline failed ({pipeline_label}); reloading without WebGPU");
        return;
    }
    log::error!("WebGPU core pipeline failed ({pipeline_label}); the page cannot leave WebGPU");
    if let Some(canvas) = super::frame_host::canvas() {
        super::no_gpu::show_startup_error(
            &canvas,
            WebBackendPreference::Auto.query_name(),
            &JsValue::from_str(&format!("error:{pipeline_label} failed")),
            &raw_probe_webgl2(),
        );
    }
}

#[cfg(not(feature = "renderer-wgpu"))]
#[wasm_bindgen(inline_js = r#"
export function probeWebGpuAdapter() {
    const pre = globalThis.__cranposeGpuProbe;
    if (pre && typeof pre.webgpu === "string") {
        return Promise.resolve(pre.webgpu);
    }
    const pending = globalThis.__cranposeGpuProbePromise;
    if (pending && typeof pending.then === "function") {
        return pending.then((result) => (typeof result?.webgpu === "string" ? result.webgpu : "null"));
    }
    return Promise.resolve()
        .then(() => navigator.gpu
            ? Promise.resolve(navigator.gpu.requestAdapter()).then((a) => (a ? "ok" : "null"))
            : "no-api")
        .catch((e) => "error:" + (e?.name && e?.message ? `${e.name}: ${e.message}` : e?.message || String(e)));
}
"#)]
extern "C" {
    #[wasm_bindgen(js_name = probeWebGpuAdapter)]
    fn raw_probe_webgpu_adapter() -> js_sys::Promise;
}

// Decides the rendering backend from facts: a real WebGPU adapter, a WebGL2
// context on a fresh canvas, or the CPU pixels renderer when neither GPU
// backend is available. Explicit `?backend=webgpu` / `?backend=gl` requests
// report their failure rather than silently switching away from the requested
// GPU backend.
pub(super) async fn probe_webgpu_status(preference: WebBackendPreference) -> JsValue {
    if preference == WebBackendPreference::Auto && webgpu_pipeline_fallback_active() {
        JsValue::from_str("pipeline-failed")
    } else {
        #[cfg(feature = "renderer-wgpu")]
        let promise = super::first_screen_glsl::webgpu_adapter_promise();
        #[cfg(not(feature = "renderer-wgpu"))]
        let promise = raw_probe_webgpu_adapter();
        wasm_bindgen_futures::JsFuture::from(promise)
            .await
            .unwrap_or_else(|error| error)
    }
}

pub(super) async fn resolve_web_backend(
    canvas: &web_sys::HtmlCanvasElement,
    preference: WebBackendPreference,
) -> Result<ResolvedWebBackend, JsValue> {
    #[cfg(feature = "renderer-pixels")]
    if preference == WebBackendPreference::Cpu {
        return Ok(ResolvedWebBackend::Cpu(CpuFallbackReason::Requested));
    }

    #[cfg(feature = "renderer-wgpu")]
    let preloaded_gl = preloaded_webgl2().as_string().map(JsValue::from);

    let mut webgl2: Option<JsValue> = None;
    if preference == WebBackendPreference::Gl {
        #[cfg(feature = "renderer-wgpu")]
        match preloaded_gl {
            Some(ref gl) if gl != "ok" => webgl2 = Some(gl.clone()),
            _ => return Ok(ResolvedWebBackend::Gl { webgpu: None }),
        }
        #[cfg(not(feature = "renderer-wgpu"))]
        {
            webgl2 = Some(raw_probe_webgl2());
        }
    }

    let webgpu = probe_webgpu_status(preference).await;

    #[cfg(feature = "renderer-wgpu")]
    if preference != WebBackendPreference::Gl
        && preference != WebBackendPreference::Cpu
        && webgpu == "ok"
    {
        return Ok(ResolvedWebBackend::WebGpu);
    }

    #[cfg(feature = "renderer-wgpu")]
    if preference == WebBackendPreference::Auto {
        match preloaded_gl {
            Some(ref gl) if gl != "ok" => webgl2 = Some(gl.clone()),
            _ => {
                return Ok(ResolvedWebBackend::Gl {
                    webgpu: Some(webgpu),
                });
            }
        }
    }

    let webgl2 = webgl2.unwrap_or_else(raw_probe_webgl2);

    #[cfg(feature = "renderer-pixels")]
    if preference == WebBackendPreference::Auto {
        return Ok(ResolvedWebBackend::Cpu(CpuFallbackReason::NoGpu {
            webgpu,
            webgl2,
        }));
    }

    Err(super::no_gpu::show_startup_error(
        canvas,
        preference.query_name(),
        &webgpu,
        &webgl2,
    ))
}

// Cranpose's renderer needs no WebGL extension beyond the ones `glow` itself
// uses, and each one a page enables can wait for the browser's GPU process
// (forks/README.md). Code that renders with Cranpose's device, such as a game
// engine, says what it needs, and then gets every one.
#[cfg(feature = "renderer-wgpu")]
pub(super) fn limit_webgl_extensions(requirements: crate::GpuRequirements) {
    if requirements == crate::GpuRequirements::default() {
        wgpu::hal::gles::ask_only_for_used_extensions();
    }
}

#[cfg(feature = "renderer-wgpu")]
pub(super) fn required_limits_for_web_backend(
    backend: wgpu::Backend,
    adapter_limits: wgpu::Limits,
) -> wgpu::Limits {
    match backend {
        wgpu::Backend::BrowserWebGpu => wgpu::Limits::default().using_resolution(adapter_limits),
        _ => wgpu::Limits::downlevel_webgl2_defaults().using_resolution(adapter_limits),
    }
}

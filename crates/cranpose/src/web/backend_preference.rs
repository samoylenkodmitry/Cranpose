use wasm_bindgen::{JsCast, JsValue};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum WebBackendPreference {
    Auto,
    WebGpu,
    Gl,
}

impl WebBackendPreference {
    pub(super) fn query_name(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::WebGpu => "webgpu",
            Self::Gl => "gl",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ResolvedWebBackend {
    WebGpu,
    Gl,
}

impl ResolvedWebBackend {
    pub(super) fn wgpu_backends(self) -> wgpu::Backends {
        match self {
            Self::WebGpu => wgpu::Backends::BROWSER_WEBGPU,
            Self::Gl => wgpu::Backends::GL,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct NoWebGpu {
    pub(super) preference: WebBackendPreference,
    pub(super) navigator_gpu: bool,
    pub(super) fallback: Option<ResolvedWebBackend>,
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
            _ => WebBackendPreference::Auto,
        };
    }
    WebBackendPreference::Auto
}

#[cfg(not(cranpose_first_screen_glsl))]
#[wasm_bindgen::prelude::wasm_bindgen(inline_js = r#"
export function probeWebGpuAdapter() {
    return navigator.gpu
        ? Promise.resolve()
            .then(() => navigator.gpu.requestAdapter())
            .then((found) => !!found, () => false)
        : Promise.resolve(false);
}
"#)]
extern "C" {
    #[wasm_bindgen::prelude::wasm_bindgen(js_name = probeWebGpuAdapter)]
    fn raw_probe_webgpu_adapter() -> js_sys::Promise;
}

async fn has_webgpu_adapter() -> bool {
    #[cfg(cranpose_first_screen_glsl)]
    {
        super::first_screen_glsl::has_webgpu_adapter().await
    }
    #[cfg(not(cranpose_first_screen_glsl))]
    {
        wasm_bindgen_futures::JsFuture::from(raw_probe_webgpu_adapter())
            .await
            .is_ok_and(|found| found.is_truthy())
    }
}

fn has_navigator_gpu(window: &web_sys::Window) -> bool {
    let navigator = window.navigator();
    js_sys::Reflect::get(&navigator, &JsValue::from_str("gpu"))
        .is_ok_and(|value| !value.is_null() && !value.is_undefined())
}

// Probes WebGL2 on a fresh off-DOM canvas so the app's own canvas stays
// untouched until a working backend is chosen. Releases the probe context
// immediately so it holds no browser GL slot.
fn has_webgl2_context(document: &web_sys::Document) -> bool {
    let Ok(element) = document.create_element("canvas") else {
        return false;
    };
    let Ok(canvas) = element.dyn_into::<web_sys::HtmlCanvasElement>() else {
        return false;
    };
    let Ok(Some(context)) = canvas.get_context("webgl2") else {
        return false;
    };
    if let Ok(get_ext) = js_sys::Reflect::get(&context, &JsValue::from_str("getExtension"))
        && let Some(get_ext) = get_ext.dyn_ref::<js_sys::Function>()
        && let Ok(ext) = get_ext.call1(&context, &JsValue::from_str("WEBGL_lose_context"))
        && !ext.is_null()
        && !ext.is_undefined()
        && let Ok(lose) = js_sys::Reflect::get(&ext, &JsValue::from_str("loseContext"))
        && let Some(lose) = lose.dyn_ref::<js_sys::Function>()
    {
        let _ = lose.call0(&ext);
    }
    true
}

// Decides the rendering backend from facts: a real WebGPU adapter, or a WebGL2
// context on a fresh canvas. Stops before `create_surface` when neither exists.
pub(super) async fn resolve_web_backend(
    window: &web_sys::Window,
    document: &web_sys::Document,
    preference: WebBackendPreference,
) -> Result<ResolvedWebBackend, NoWebGpu> {
    let navigator_gpu = has_navigator_gpu(window);
    match preference {
        WebBackendPreference::Auto => {
            if has_webgpu_adapter().await {
                return Ok(ResolvedWebBackend::WebGpu);
            }
            if has_webgl2_context(document) {
                return Ok(ResolvedWebBackend::Gl);
            }
            Err(NoWebGpu {
                preference,
                navigator_gpu,
                fallback: None,
            })
        }
        WebBackendPreference::WebGpu => {
            if has_webgpu_adapter().await {
                return Ok(ResolvedWebBackend::WebGpu);
            }
            let fallback = has_webgl2_context(document).then_some(ResolvedWebBackend::Gl);
            Err(NoWebGpu {
                preference,
                navigator_gpu,
                fallback,
            })
        }
        WebBackendPreference::Gl => {
            if has_webgl2_context(document) {
                return Ok(ResolvedWebBackend::Gl);
            }
            let fallback = has_webgpu_adapter()
                .await
                .then_some(ResolvedWebBackend::WebGpu);
            Err(NoWebGpu {
                preference,
                navigator_gpu,
                fallback,
            })
        }
    }
}

// Cranpose's renderer needs no WebGL extension beyond the ones `glow` itself
// uses, and each one a page enables can wait for the browser's GPU process
// (forks/README.md). Code that renders with Cranpose's device, such as a game
// engine, says what it needs, and then gets every one.
pub(super) fn limit_webgl_extensions(requirements: crate::GpuRequirements) {
    if requirements == crate::GpuRequirements::default() {
        wgpu::hal::gles::ask_only_for_used_extensions();
    }
}

pub(super) fn required_limits_for_web_backend(
    backend: wgpu::Backend,
    adapter_limits: wgpu::Limits,
) -> wgpu::Limits {
    match backend {
        wgpu::Backend::BrowserWebGpu => wgpu::Limits::default().using_resolution(adapter_limits),
        _ => wgpu::Limits::downlevel_webgl2_defaults().using_resolution(adapter_limits),
    }
}

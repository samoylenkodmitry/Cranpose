use cranpose_render_wgpu::{GpuMemoryBudget, WgpuRenderer, WgpuTextSystem};

#[allow(
    dead_code,
    reason = "used by hosts constructing a renderer before post-frame-0 budget refresh"
)]
pub(crate) fn with_text_default_budget(text_system: WgpuTextSystem) -> WgpuRenderer {
    let renderer = WgpuRenderer::with_text_system(text_system);
    // Text on Linux draws as Compose for desktop asks Skia to draw it there.
    #[cfg(target_os = "linux")]
    let renderer = {
        let mut renderer = renderer;
        renderer.set_font_hinting(cranpose_text::FontHinting::Slight);
        renderer
    };
    renderer
}

#[allow(
    dead_code,
    reason = "used by hosts constructing a renderer from a shared WgpuTextSystem"
)]
pub(crate) fn with_text(text_system: WgpuTextSystem) -> WgpuRenderer {
    apply(with_text_default_budget(text_system))
}

#[allow(
    dead_code,
    reason = "used by enabled platform hosts when renderer-wgpu is built with a shell"
)]
pub(crate) fn apply(mut renderer: WgpuRenderer) -> WgpuRenderer {
    refresh(&mut renderer);
    renderer
}

#[allow(
    dead_code,
    reason = "called when hosts construct a renderer or re-show an extension view"
)]
pub(crate) fn refresh(renderer: &mut WgpuRenderer) {
    let service_limit = cranpose_services::device_info().process_memory_limit_bytes();
    let limit = match (service_limit, crate::host_process_memory_limit_bytes()) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    };
    if let Some(limit_bytes) = limit {
        renderer.set_memory_budget(GpuMemoryBudget::from_process_limit(limit_bytes));
    }
}

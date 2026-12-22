use std::sync::{Arc, Mutex, PoisonError};

use wasm_bindgen::prelude::*;

const WGSL: &str = "
@vertex fn cover() -> @builtin(position) vec4<f32> { return vec4(1.0); }
@fragment fn green() -> @location(0) vec4<f32> { return vec4(0.0, 1.0, 0.0, 1.0); }
";

// What a WebGL device of the page's own reports for a pipeline of WGSL, before
// the page calls `wgpu::enable_wgsl_on_gl()` and after it.
#[wasm_bindgen]
pub async fn errors_of_wgsl_on_webgl(
    canvas: wgpu::web_sys::HtmlCanvasElement,
) -> Result<Vec<String>, JsValue> {
    console_error_panic_hook::set_once();
    let device = webgl_device(canvas)
        .await
        .map_err(|error| JsValue::from_str(&error.to_string()))?;
    let before = errors_while(&device, || create_wgsl_pipeline(&device, "before the call"));
    wgpu::enable_wgsl_on_gl();
    let after = errors_while(&device, || create_wgsl_pipeline(&device, "after the call"));
    Ok(vec![before, after])
}

async fn webgl_device(
    canvas: wgpu::web_sys::HtmlCanvasElement,
) -> Result<wgpu::Device, Box<dyn std::error::Error>> {
    let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
    descriptor.backends = wgpu::Backends::GL;
    let instance = wgpu::Instance::new(descriptor);
    let surface = instance.create_surface(wgpu::SurfaceTarget::Canvas(canvas))?;
    let options = wgpu::RequestAdapterOptions {
        compatible_surface: Some(&surface),
        ..Default::default()
    };
    let adapter = instance.request_adapter(&options).await?;
    let (device, _queue) = adapter
        .request_device(&wgpu::DeviceDescriptor {
            required_limits: wgpu::Limits::downlevel_webgl2_defaults(),
            ..Default::default()
        })
        .await?;
    Ok(device)
}

// The texts of the errors that `device` reports while `work` runs.
fn errors_while(device: &wgpu::Device, work: impl FnOnce()) -> String {
    let errors = Arc::new(Mutex::new(String::new()));
    let reported = Arc::clone(&errors);
    device.on_uncaptured_error(Arc::new(move |error: wgpu::Error| {
        let mut errors = reported.lock().unwrap_or_else(PoisonError::into_inner);
        errors.push_str(&error.to_string());
    }));
    work();
    let mut errors = errors.lock().unwrap_or_else(PoisonError::into_inner);
    std::mem::take(&mut *errors)
}

fn create_wgsl_pipeline(device: &wgpu::Device, label: &str) {
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(label),
        source: wgpu::ShaderSource::Wgsl(WGSL.into()),
    });
    let vertex = wgpu::VertexState {
        module: &module,
        entry_point: None,
        compilation_options: Default::default(),
        buffers: &[],
    };
    let fragment = wgpu::FragmentState {
        module: &module,
        entry_point: None,
        compilation_options: Default::default(),
        targets: &[Some(wgpu::TextureFormat::Rgba8Unorm.into())],
    };
    let _pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: None,
        vertex,
        fragment: Some(fragment),
        primitive: Default::default(),
        depth_stencil: None,
        multisample: Default::default(),
        multiview_mask: None,
        cache: None,
    });
}

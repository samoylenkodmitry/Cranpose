use std::sync::{Arc, Mutex, PoisonError};

use wasm_bindgen::prelude::*;

const WGSL: &str = "
@vertex fn cover() -> @builtin(position) vec4<f32> { return vec4(1.0); }
@fragment fn green() -> @location(0) vec4<f32> { return vec4(0.0, 1.0, 0.0, 1.0); }
@compute @workgroup_size(1) fn nothing() {}
";

// What a WebGL device of the page's own reports, in this order: for a pipeline
// of WGSL before the page calls `wgpu::enable_wgsl_on_gl()` and after it, for an
// empty compute pass, for a compute pipeline, and for a buffer that is too large.
// The last one is the `Debug` of its error.
#[wasm_bindgen]
pub async fn webgl_errors(
    canvas: wgpu::web_sys::HtmlCanvasElement,
) -> Result<Vec<String>, JsValue> {
    console_error_panic_hook::set_once();
    // A command encoder needs the queue to be alive.
    let (device, _queue) = webgl_device(canvas)
        .await
        .map_err(|error| JsValue::from_str(&error.to_string()))?;
    let before = errors_while(&device, || create_wgsl_pipeline(&device, "before the call"));
    wgpu::enable_wgsl_on_gl();
    let after = errors_while(&device, || create_wgsl_pipeline(&device, "after the call"));
    let compute_pass = errors_while(&device, || encode_empty_compute_pass(&device));
    let compute_pipeline = errors_while(&device, || create_compute_pipeline(&device));
    let buffer = errors_while(&device, || create_too_large_buffer(&device));
    Ok(vec![
        text(&before),
        text(&after),
        text(&compute_pass),
        text(&compute_pipeline),
        format!("{buffer:?}"),
    ])
}

async fn webgl_device(
    canvas: wgpu::web_sys::HtmlCanvasElement,
) -> Result<(wgpu::Device, wgpu::Queue), Box<dyn std::error::Error>> {
    let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
    descriptor.backends = wgpu::Backends::GL;
    let instance = wgpu::Instance::new(descriptor);
    let surface = instance.create_surface(wgpu::SurfaceTarget::Canvas(canvas))?;
    let options = wgpu::RequestAdapterOptions {
        compatible_surface: Some(&surface),
        ..Default::default()
    };
    let adapter = instance.request_adapter(&options).await?;
    let descriptor = wgpu::DeviceDescriptor {
        required_limits: wgpu::Limits::downlevel_webgl2_defaults(),
        ..Default::default()
    };
    Ok(adapter.request_device(&descriptor).await?)
}

// The errors that `device` reports while `work` runs.
fn errors_while(device: &wgpu::Device, work: impl FnOnce()) -> Vec<wgpu::Error> {
    let errors = Arc::new(Mutex::new(Vec::new()));
    let reported = Arc::clone(&errors);
    device.on_uncaptured_error(Arc::new(move |error: wgpu::Error| {
        let mut errors = reported.lock().unwrap_or_else(PoisonError::into_inner);
        errors.push(error);
    }));
    work();
    let mut errors = errors.lock().unwrap_or_else(PoisonError::into_inner);
    std::mem::take(&mut *errors)
}

fn text(errors: &[wgpu::Error]) -> String {
    errors.iter().map(ToString::to_string).collect()
}

fn encode_empty_compute_pass(device: &wgpu::Device) {
    let mut encoder = device.create_command_encoder(&Default::default());
    drop(encoder.begin_compute_pass(&Default::default()));
    let _commands = encoder.finish();
}

fn create_compute_pipeline(device: &wgpu::Device) {
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: None,
        source: wgpu::ShaderSource::Wgsl(WGSL.into()),
    });
    let _pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: None,
        layout: None,
        module: &module,
        entry_point: None,
        compilation_options: Default::default(),
        cache: None,
    });
}

fn create_too_large_buffer(device: &wgpu::Device) {
    let _buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 1 << 40,
        usage: wgpu::BufferUsages::VERTEX,
        mapped_at_creation: false,
    });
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

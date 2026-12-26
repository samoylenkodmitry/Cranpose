use std::sync::{Arc, Mutex, PoisonError};

use cranpose_render_wgpu::PictureShader;
use wasm_bindgen::prelude::*;

const WGSL: &str = "
@vertex fn cover() -> @builtin(position) vec4<f32> { return vec4(1.0); }
@fragment fn green() -> @location(0) vec4<f32> { return vec4(0.0, 1.0, 0.0, 1.0); }
@compute @workgroup_size(1) fn nothing() {}
";

// What a WebGL device of the page's own reports, in this order: for a pipeline
// of WGSL before the page calls `wgpu::enable_wgsl_on_gl()` and after it, before
// the call for the pipelines by which `cranpose` writes pictures, for an empty
// compute pass, for a compute pipeline, and for a buffer that is too large. The
// last one is the `Debug` of its error.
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
    let pictures = errors_while(&device, || create_picture_pipelines(&device));
    wgpu::enable_wgsl_on_gl();
    let after = errors_while(&device, || create_wgsl_pipeline(&device, "after the call"));
    let compute_pass = errors_while(&device, || encode_empty_compute_pass(&device));
    let compute_pipeline = errors_while(&device, || create_compute_pipeline(&device));
    let buffer = errors_while(&device, || create_too_large_buffer(&device));
    Ok(vec![
        text(&before),
        text(&after),
        text(&pictures),
        text(&compute_pass),
        text(&compute_pipeline),
        format!("{buffer:?}"),
    ])
}

pub(crate) async fn webgl_device(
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
pub(crate) fn errors_while<T>(device: &wgpu::Device, work: impl FnOnce() -> T) -> Vec<wgpu::Error> {
    let errors = Arc::new(Mutex::new(Vec::new()));
    let reported = Arc::clone(&errors);
    device.on_uncaptured_error(Arc::new(move |error: wgpu::Error| {
        let mut errors = reported.lock().unwrap_or_else(PoisonError::into_inner);
        errors.push(error);
    }));
    drop(work());
    let mut errors = errors.lock().unwrap_or_else(PoisonError::into_inner);
    std::mem::take(&mut *errors)
}

pub(crate) fn text(errors: &[wgpu::Error]) -> String {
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

fn create_picture_pipelines(device: &wgpu::Device) {
    let texture = |filterable| wgpu::BindingType::Texture {
        sample_type: wgpu::TextureSampleType::Float { filterable },
        view_dimension: wgpu::TextureViewDimension::D2,
        multisampled: false,
    };
    let transform = wgpu::BindingType::Buffer {
        ty: wgpu::BufferBindingType::Uniform,
        has_dynamic_offset: false,
        min_binding_size: None,
    };
    let filtering = wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering);
    let video = [texture(true), filtering, transform];
    create_pipeline(
        device,
        &PictureShader::VideoBlit.module(device, "video"),
        ("cover", "blit"),
        Some(&video),
    );
    create_pipeline(
        device,
        &PictureShader::ExternalFrameEncode.module(device, "external frame"),
        ("cover", "encode"),
        Some(&[texture(false)]),
    );
}

pub(crate) fn create_wgsl_pipeline(device: &wgpu::Device, label: &str) -> wgpu::RenderPipeline {
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(label),
        source: wgpu::ShaderSource::Wgsl(WGSL.into()),
    });
    create_pipeline(device, &module, ("cover", "green"), None)
}

// Builds a pipeline whose fragment stage reads `bindings`, or lets the module
// tell its layout.
fn create_pipeline(
    device: &wgpu::Device,
    module: &wgpu::ShaderModule,
    (vertex, fragment): (&str, &str),
    bindings: Option<&[wgpu::BindingType]>,
) -> wgpu::RenderPipeline {
    let layout = bindings.map(|bindings| {
        let entries: Vec<_> = (0..)
            .zip(bindings)
            .map(|(binding, &ty)| wgpu::BindGroupLayoutEntry {
                binding,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty,
                count: None,
            })
            .collect();
        let group = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: None,
            entries: &entries,
        });
        device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: None,
            bind_group_layouts: &[Some(&group)],
            immediate_size: 0,
        })
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: None,
        layout: layout.as_ref(),
        vertex: wgpu::VertexState {
            module,
            entry_point: Some(vertex),
            compilation_options: Default::default(),
            buffers: &[],
        },
        fragment: Some(wgpu::FragmentState {
            module,
            entry_point: Some(fragment),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::TextureFormat::Rgba8Unorm.into())],
        }),
        primitive: Default::default(),
        depth_stencil: None,
        multisample: Default::default(),
        multiview_mask: None,
        cache: None,
    })
}

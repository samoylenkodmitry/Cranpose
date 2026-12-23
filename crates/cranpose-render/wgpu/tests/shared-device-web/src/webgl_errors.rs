use std::sync::{Arc, Mutex, PoisonError};

use cranpose_render_wgpu::PictureShader;
use wasm_bindgen::prelude::*;

const WGSL: &str = "
@vertex fn cover() -> @builtin(position) vec4<f32> { return vec4(1.0); }
@fragment fn green() -> @location(0) vec4<f32> { return vec4(0.0, 1.0, 0.0, 1.0); }
";

// What a WebGL device of the page's own reports for a pipeline of WGSL, before
// the page calls `wgpu::enable_wgsl_on_gl()` and after it, and what it reports
// before the call for the pipelines by which `cranpose` writes pictures.
#[wasm_bindgen]
pub async fn errors_of_wgsl_on_webgl(
    canvas: wgpu::web_sys::HtmlCanvasElement,
) -> Result<Vec<String>, JsValue> {
    console_error_panic_hook::set_once();
    let device = webgl_device(canvas)
        .await
        .map_err(|error| JsValue::from_str(&error.to_string()))?;
    let before = errors_while(&device, || create_wgsl_pipeline(&device, "before the call"));
    let pictures = errors_while(&device, || create_picture_pipelines(&device));
    wgpu::enable_wgsl_on_gl();
    let after = errors_while(&device, || create_wgsl_pipeline(&device, "after the call"));
    Ok(vec![before, after, pictures])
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

fn create_wgsl_pipeline(device: &wgpu::Device, label: &str) {
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(label),
        source: wgpu::ShaderSource::Wgsl(WGSL.into()),
    });
    create_pipeline(device, &module, ("cover", "green"), None);
}

// Builds a pipeline whose fragment stage reads `bindings`, or lets the module
// tell its layout.
fn create_pipeline(
    device: &wgpu::Device,
    module: &wgpu::ShaderModule,
    (vertex, fragment): (&str, &str),
    bindings: Option<&[wgpu::BindingType]>,
) {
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
    let _pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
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
    });
}

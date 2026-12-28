// End-to-end integration test verifying `WgpuRenderer` runs inline with zero
// background thread spawns on `wgpu::Backend::Noop` (the backend variant used
// by external `wgpu::custom` drivers) and routes `RuntimeShader::from_precompiled`
// through `create_shader_module_passthrough` when `PASSTHROUGH_SHADERS` is set.

use std::{borrow::Cow, sync::Arc};

use cranpose_app_shell::{AppShell, default_root_key};
use cranpose_render_wgpu::{
    GpuTarget, PresentOutcome, WgpuRenderer, WorkerSpawnFailureGuard,
    precompiled_stages::{
        clear_external_precompiled_shader_target, clear_registered_precompiled_shader_stages,
        register_precompiled_shader_stages, set_external_precompiled_shader_target,
    },
};
use cranpose_ui::{Box as CranposeBox, BoxSpec, Color, GraphicsLayer, Modifier};
use cranpose_ui_graphics::{
    PrecompiledShader, PrecompiledStage, PrecompiledStageKey, PrecompiledStagePayload,
    PrecompiledWords, RenderEffect, RuntimeShader, canonical_shader_overrides_hash,
    framework_shaders, runtime_shader_source_hash,
};

const NOOP_EFFECT_WGSL: &str = r"
@group(0) @binding(0) var src_tex: texture_2d<f32>;
@group(0) @binding(1) var src_smp: sampler;
struct Params { res: vec2<f32>, inv: vec2<f32>, v: array<vec4<f32>, 8> };
@group(0) @binding(2) var<uniform> params: Params;
struct VertOut { @builtin(position) pos: vec4<f32>, @location(0) uv: vec2<f32> };
@vertex fn fullscreen_vs(@builtin(vertex_index) i: u32) -> VertOut {
    var tri = array<vec2<f32>, 3>(vec2(-1.0, -3.0), vec2(-1.0, 1.0), vec2(3.0, 1.0));
    let p = tri[i];
    return VertOut(vec4(p, 0.0, 1.0), p * vec2(0.5, -0.5) + vec2(0.5, 0.5));
}
@fragment fn effect_fs(in: VertOut) -> @location(0) vec4<f32> {
    return textureSample(src_tex, src_smp, in.uv);
}
";

// Compile-time check that the `wgpu-custom` feature activates `wgpu::custom`.
#[expect(
    dead_code,
    reason = "compile-time signature assertion for wgpu::custom"
)]
fn custom_instance_seam<T: wgpu::custom::InstanceInterface>(driver: T) -> wgpu::Instance {
    wgpu::Instance::from_custom(driver)
}

fn noop_instance_and_adapter() -> (wgpu::Instance, wgpu::Adapter) {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::NOOP,
        backend_options: wgpu::BackendOptions {
            noop: wgpu::NoopBackendOptions::enabled(),
            ..Default::default()
        },
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    let adapter =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
            .expect("noop adapter");
    assert_eq!(adapter.get_info().backend, wgpu::Backend::Noop);
    (instance, adapter)
}

fn create_render_target(device: &wgpu::Device) -> (wgpu::Texture, wgpu::TextureView) {
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("custom-target"),
        size: wgpu::Extent3d {
            width: 64,
            height: 64,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let view = target.create_view(&wgpu::TextureViewDescriptor::default());
    (target, view)
}

fn render_box_with_shader(
    adapter: &wgpu::Adapter,
    device: Arc<wgpu::Device>,
    queue: Arc<wgpu::Queue>,
    shader: RuntimeShader,
) -> Result<(), String> {
    let spawn_guard = WorkerSpawnFailureGuard::install_on_current_thread();

    let mut renderer = WgpuRenderer::new(&[]);
    assert_eq!(
        cranpose_render_common::Renderer::capabilities(&renderer),
        cranpose_render_common::RendererCapabilities::GPU,
    );
    renderer.init_gpu(GpuTarget::on_adapter(
        adapter,
        Arc::clone(&device),
        queue,
        wgpu::TextureFormat::Rgba8Unorm,
    ));

    let mut shell = AppShell::new_with_size_and_density(
        renderer,
        default_root_key(),
        move || {
            let effect_shader = shader.clone();
            CranposeBox(
                Modifier::empty()
                    .fill_max_size()
                    .graphics_layer(move || GraphicsLayer {
                        render_effect: Some(RenderEffect::runtime_shader(effect_shader.clone())),
                        ..Default::default()
                    })
                    .background(Color::rgba(0.2, 0.4, 0.8, 1.0)),
                BoxSpec::default(),
                || {},
            );
        },
        (64, 64),
        (64.0, 64.0),
        1.0,
    );
    shell.update();

    let (target, view) = create_render_target(&device);
    let result = match shell.renderer().render(&target, &view, 64, 64) {
        Ok(PresentOutcome::Presented) => Ok(()),
        other => Err(format!("the frame ended {other:?}")),
    };

    assert_eq!(
        spawn_guard.rejected_spawns(),
        0,
        "no background thread spawns allowed on Backend::Noop",
    );
    result
}

#[test]
fn wgpu_renderer_runs_inline_on_noop_backend_without_spawns() {
    let (_instance, adapter) = noop_instance_and_adapter();
    let features = cranpose_render_wgpu::optional_device_features(&adapter)
        - wgpu::Features::PASSTHROUGH_SHADERS;
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: features,
        ..Default::default()
    }))
    .expect("noop device");
    let device = Arc::new(device);
    let queue = Arc::new(queue);

    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let shader = RuntimeShader::new(NOOP_EFFECT_WGSL);
    render_box_with_shader(&adapter, Arc::clone(&device), queue, shader)
        .expect("noop backend render succeeds");
    let validation_error = pollster::block_on(scope.pop());
    assert!(
        validation_error.is_none(),
        "unexpected validation error on Backend::Noop: {validation_error:?}",
    );
}

fn assert_passthrough_reaches_noop(precompiled: PrecompiledShader) {
    let (_instance, adapter) = noop_instance_and_adapter();
    let features = cranpose_render_wgpu::optional_device_features(&adapter);
    assert!(features.contains(wgpu::Features::PASSTHROUGH_SHADERS));
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: features,
        ..Default::default()
    }))
    .expect("noop device with passthrough");
    let device = Arc::new(device);
    let queue = Arc::new(queue);

    let shader = RuntimeShader::from_precompiled(0x1234_5678, precompiled);

    // `wgpu-core`'s built-in noop backend rejects passthrough modules with
    // `NotCompiledForBackend`; receiving that error confirms Cranpose forwarded
    // the precompiled payload on `Backend::Noop` to `create_shader_module_passthrough`,
    // which an external `wgpu::custom` driver intercepts ahead of `wgpu-core`.
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let _ = render_box_with_shader(&adapter, Arc::clone(&device), queue, shader);
    let error = pollster::block_on(scope.pop()).expect("passthrough call reaches wgpu-core noop");
    let message = error.to_string();
    assert!(
        message.contains("create_shader_module_passthrough"),
        "expected passthrough dispatch on Backend::Noop, got: {message}",
    );
}

#[test]
fn noop_backend_routes_precompiled_binary_and_wgsl_to_passthrough() {
    let fake_sass: &'static [u8] = &[0x75, 0x00, 0x53, 0x41, 0x01, 0x00, 0x00, 0x00];
    assert_passthrough_reaches_noop(PrecompiledShader {
        vertex_entry: Cow::Borrowed("fullscreen_vs"),
        fragment_entry: Cow::Borrowed("effect_fs"),
        metallib: None,
        spirv: Some(PrecompiledWords::Plain(Cow::Borrowed(fake_sass))),
        wgsl: None,
        library_hash: 0xDEAD_BEEF,
        metal_binary_archive: false,
        position_independent: true,
        sizes_input: false,
        operations: 0,
    });
    assert_passthrough_reaches_noop(PrecompiledShader {
        vertex_entry: Cow::Borrowed("fullscreen_vs"),
        fragment_entry: Cow::Borrowed("effect_fs"),
        metallib: None,
        spirv: None,
        wgsl: Some(Cow::Borrowed(NOOP_EFFECT_WGSL)),
        library_hash: 0xDEAD_C0DE,
        metal_binary_archive: false,
        position_independent: true,
        sizes_input: false,
        operations: 0,
    });
}

struct ExternalStageCleanupGuard;

impl Drop for ExternalStageCleanupGuard {
    fn drop(&mut self) {
        clear_external_precompiled_shader_target();
        clear_registered_precompiled_shader_stages();
    }
}

fn render_faded_layer_on_noop(
    adapter: &wgpu::Adapter,
    device: &Arc<wgpu::Device>,
    queue: Arc<wgpu::Queue>,
) -> Option<wgpu::Error> {
    let mut renderer = WgpuRenderer::new(&[]);
    renderer.init_gpu(GpuTarget::on_adapter(
        adapter,
        Arc::clone(device),
        queue,
        wgpu::TextureFormat::Rgba8Unorm,
    ));
    let mut shell = AppShell::new_with_size_and_density(
        renderer,
        default_root_key(),
        || {
            CranposeBox(
                Modifier::empty()
                    .fill_max_size()
                    .graphics_layer(|| GraphicsLayer {
                        alpha: 0.5,
                        ..Default::default()
                    })
                    .background(Color::rgba(0.2, 0.4, 0.8, 1.0)),
                BoxSpec::default(),
                || {},
            );
        },
        (64, 64),
        (64.0, 64.0),
        1.0,
    );
    shell.update();
    let (target, view) = create_render_target(device);
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    drop(shell.renderer().render(&target, &view, 64, 64));
    pollster::block_on(scope.pop())
}

#[test]
fn noop_backend_dispatches_registered_fixed_stages_only_for_matching_compiler_and_target() {
    let _cleanup = ExternalStageCleanupGuard;
    let (_instance, adapter) = noop_instance_and_adapter();
    let features = cranpose_render_wgpu::optional_device_features(&adapter);
    assert!(
        features.contains(wgpu::Features::PASSTHROUGH_SHADERS),
        "noop adapter must expose PASSTHROUGH_SHADERS"
    );

    let overrides = canonical_shader_overrides_hash(&[]);
    let fake_crnp: &'static [u8] = &[0x43, 0x52, 0x4E, 0x50, 0x89, 0x00, 0x00, 0x00];

    let mut registered = Vec::new();
    let texel_blit = framework_shaders::TEXEL_BLIT_WGSL;
    for (source, entries) in [
        (framework_shaders::BLIT_WGSL, ["blit_vs", "blit_fs"]),
        (texel_blit, ["texel_blit_vs", "texel_blit_fs"]),
        (
            texel_blit,
            ["rounded_texel_blit_vs", "rounded_texel_blit_fs"],
        ),
    ] {
        let source = runtime_shader_source_hash(source);
        for entry in entries {
            registered.push((
                PrecompiledStageKey::new(source, overrides, entry, "crnp-v1", "nv-sm89"),
                PrecompiledStage {
                    compiled_entry: Cow::Borrowed(entry),
                    library_hash: 0xC0DE_0089 ^ source,
                    payload: PrecompiledStagePayload::BinaryWords(PrecompiledWords::Plain(
                        Cow::Borrowed(fake_crnp),
                    )),
                },
            ));
        }
    }
    register_precompiled_shader_stages(registered);

    // Mismatched compiler_id / target must never collide with `("crnp-v1", "nv-sm89")`.
    set_external_precompiled_shader_target("crnp-v2", "nv-sm89");
    let (device_wrong_compiler, queue_wrong_compiler) =
        pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            required_features: features,
            ..Default::default()
        }))
        .expect("noop device for wrong compiler");
    let wrong_compiler_err = render_faded_layer_on_noop(
        &adapter,
        &Arc::new(device_wrong_compiler),
        Arc::new(queue_wrong_compiler),
    );
    assert!(
        wrong_compiler_err.is_none(),
        "mismatched compiler_id must not load registered stage: {wrong_compiler_err:?}"
    );

    set_external_precompiled_shader_target("crnp-v1", "nv-sm86");
    let (device_wrong_arch, queue_wrong_arch) =
        pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            required_features: features,
            ..Default::default()
        }))
        .expect("noop device for wrong target");
    let wrong_arch_err = render_faded_layer_on_noop(
        &adapter,
        &Arc::new(device_wrong_arch),
        Arc::new(queue_wrong_arch),
    );
    assert!(
        wrong_arch_err.is_none(),
        "mismatched target arch must not load registered stage: {wrong_arch_err:?}"
    );

    // Matching `(compiler_id, target)` dispatches the folded override stage via passthrough.
    set_external_precompiled_shader_target("crnp-v1", "nv-sm89");
    let (device_match, queue_match) =
        pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            required_features: features,
            ..Default::default()
        }))
        .expect("noop device for matching target");
    let match_err =
        render_faded_layer_on_noop(&adapter, &Arc::new(device_match), Arc::new(queue_match))
            .expect("matching external fixed stage must reach create_shader_module_passthrough");
    let message = match_err.to_string();
    assert!(
        message.contains("create_shader_module_passthrough"),
        "expected passthrough dispatch for matched folded fixed stage, got: {message}"
    );
}

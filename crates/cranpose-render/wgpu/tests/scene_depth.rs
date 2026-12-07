use std::sync::Arc;

use cranpose_app_shell::AppShell;
use cranpose_core::{location_key, remember};
use cranpose_macros::composable;
use cranpose_render_wgpu::{GpuTarget, SCENE_DEPTH_FORMAT, WgpuRenderer};
use cranpose_ui::{
    Color, Modifier, Size,
    space::{Camera, Glass, Mat4, Material, Mesh, MeshSurface, Multisample, Scene3d, Vec3},
    widgets::{Box, BoxSpec},
};

use crate::support;

const WIDTH: u32 = 128;
const HEIGHT: u32 = 128;
const FOCAL_LENGTH: f32 = 128.0;
const EYE_Z: f32 = -200.0;
const SURFACE_Z: f32 = 200.0;

struct HostGpu {
    device: Arc<wgpu::Device>,
    queue: Arc<wgpu::Queue>,
    backend: wgpu::Backend,
    downlevel: wgpu::DownlevelFlags,
}

impl HostGpu {
    fn request() -> Option<Self> {
        let adapter = support::device::headless_adapter(wgpu::Backends::all()).ok()?;
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("scene depth test device"),
            required_features: cranpose_render_wgpu::optional_device_features(&adapter),
            required_limits: wgpu::Limits::default(),
            default_queue: wgpu::QueueDescriptor::default(),
            experimental_features: wgpu::ExperimentalFeatures::disabled(),
            memory_hints: wgpu::MemoryHints::default(),
            trace: wgpu::Trace::Off,
        }))
        .ok()?;
        Some(Self {
            device: Arc::new(device),
            queue: Arc::new(queue),
            backend: adapter.get_info().backend,
            downlevel: adapter.get_downlevel_capabilities().flags,
        })
    }

    fn shell(&self, root: impl FnMut() + 'static) -> AppShell<WgpuRenderer> {
        let mut renderer = WgpuRenderer::new(&[support::TEST_FONT]);
        renderer.set_transparent_background(true);
        renderer.init_gpu(GpuTarget {
            device: Arc::clone(&self.device),
            queue: Arc::clone(&self.queue),
            surface_format: wgpu::TextureFormat::Rgba8Unorm,
            adapter_backend: self.backend,
            adapter_downlevel: self.downlevel,
        });
        let mut shell = AppShell::new_with_size(
            renderer,
            location_key(file!(), line!(), column!()),
            root,
            (WIDTH, HEIGHT),
            (WIDTH as f32, HEIGHT as f32),
        );
        shell.update();
        shell
    }

    fn color_target(&self) -> (wgpu::Texture, wgpu::TextureView) {
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("scene depth colour"),
            size: wgpu::Extent3d {
                width: WIDTH,
                height: HEIGHT,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            texture_binding_view_dimension: None,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        (texture, view)
    }

    fn depth_target(&self, initial: f32) -> (wgpu::Texture, wgpu::TextureView) {
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("scene host depth"),
            size: wgpu::Extent3d {
                width: WIDTH,
                height: HEIGHT,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            texture_binding_view_dimension: None,
            format: SCENE_DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("seed host depth"),
            });
        let depth_attachment = wgpu::RenderPassDepthStencilAttachment {
            view: &view,
            depth_ops: Some(wgpu::Operations {
                load: wgpu::LoadOp::Clear(initial),
                store: wgpu::StoreOp::Store,
            }),
            stencil_ops: Some(wgpu::Operations::default()),
        };
        drop(encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("seed host depth"),
            color_attachments: &[],
            depth_stencil_attachment: Some(depth_attachment),
            ..Default::default()
        }));
        self.queue.submit([encoder.finish()]);
        (texture, view)
    }

    fn read_depth(&self, depth: &wgpu::Texture) -> Vec<f32> {
        const WGSL: &str = "
            @group(0) @binding(0) var depth_tex: texture_depth_2d;
            @vertex fn vs(@builtin(vertex_index) idx: u32) -> @builtin(position) vec4<f32> {
                let uv = vec2<f32>(f32((idx << 1u) & 2u), f32(idx & 2u));
                return vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
            }
            @fragment fn fs(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
                let bits = bitcast<u32>(textureLoad(depth_tex, vec2<i32>(pos.xy), 0));
                return vec4<f32>(
                    f32(bits & 255u),
                    f32((bits >> 8u) & 255u),
                    f32((bits >> 16u) & 255u),
                    f32((bits >> 24u) & 255u),
                ) / 255.0;
            }
        ";
        let shader = self
            .device
            .create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("depth bits"),
                source: wgpu::ShaderSource::Wgsl(WGSL.into()),
            });
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let targets = [Some(format.into())];
        let pipeline = self
            .device
            .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("depth bits"),
                layout: None,
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &targets,
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            });
        let (packed, packed_view) = self.color_target();
        let depth_only = depth.create_view(&wgpu::TextureViewDescriptor {
            aspect: wgpu::TextureAspect::DepthOnly,
            ..Default::default()
        });
        let group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("depth bits"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&depth_only),
            }],
        });
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        let color_attachment = wgpu::RenderPassColorAttachment {
            view: &packed_view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                store: wgpu::StoreOp::Store,
            },
        };
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("depth bits"),
                color_attachments: &[Some(color_attachment)],
                ..Default::default()
            });
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &group, &[]);
            pass.draw(0..3, 0..1);
        }
        self.queue.submit([encoder.finish()]);
        let bytes = support::read_texture(&self.device, &self.queue, &packed);
        bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|&rgba| f32::from_bits(u32::from_le_bytes(rgba)))
            .collect()
    }
}

fn camera() -> Camera {
    Camera::look_at(
        Vec3::new(0.0, 0.0, EYE_Z),
        Vec3::ZERO,
        Vec3::new(0.0, 1.0, 0.0),
        FOCAL_LENGTH,
    )
}

#[composable]
fn SingleSurfaceScene(samples: Multisample, material: Material) {
    let plane = remember(|| Arc::new(Mesh::plane())).with(Arc::clone);
    let transform = Mat4::translation(Vec3::new(-0.5, -0.5, 0.0))
        .then(&Mat4::scaling(Vec3::new(160.0, 160.0, 1.0)))
        .then(&Mat4::translation(Vec3::new(0.0, 0.0, SURFACE_Z)));
    let mut scene = Scene3d::new(camera());
    scene.multisample = samples;
    Box(
        Modifier::empty()
            .required_size(Size::new(WIDTH as f32, HEIGHT as f32))
            .scene3d(move || scene.clone()),
        BoxSpec::default(),
        move || {
            let plane = Arc::clone(&plane);
            let material = material.clone();
            Box(
                Modifier::empty()
                    .required_size(Size::new(64.0, 64.0))
                    .mesh_surface(move || MeshSurface {
                        mesh: Arc::clone(&plane),
                        transform,
                        material: material.clone(),
                        casts_shadow: false,
                        solid: true,
                    })
                    .background(Color(1.0, 0.0, 0.0, 1.0)),
                BoxSpec::default(),
                || {},
            );
        },
    );
}

fn assert_all_far(depth: &[f32], what: &str) {
    let bad = depth
        .iter()
        .enumerate()
        .find(|&(_, &value)| (value - 1.0).abs() >= 1e-6);
    assert!(
        bad.is_none(),
        "{what}: pixel {} held depth {:?}, expected the far plane 1.0",
        bad.map_or(0, |(index, _)| index),
        bad.map(|(_, &value)| value),
    );
}

fn render_host_depth(
    shell: &mut AppShell<WgpuRenderer>,
    color: &(wgpu::Texture, wgpu::TextureView),
    depth: &wgpu::TextureView,
) {
    shell.update();
    shell
        .renderer()
        .render_with_scene_depth(&color.0, &color.1, depth, (WIDTH, HEIGHT))
        .expect("render_with_scene_depth");
}

#[test]
fn empty_frame_clears_fresh_and_stale_host_depth_to_far_plane() {
    let _lock = support::gpu_test_lock();
    let Some(gpu) = HostGpu::request() else {
        return;
    };
    let mut shell = gpu.shell(|| {});
    let color = gpu.color_target();
    for (label, initial) in [("fresh zeros", 0.0), ("stale prior frame", 0.25)] {
        let (depth, depth_view) = gpu.depth_target(initial);
        render_host_depth(&mut shell, &color, &depth_view);
        assert_all_far(&gpu.read_depth(&depth), label);
    }
}

#[test]
fn first_frame_with_glass_scene_clears_host_depth_to_far_plane() {
    let _lock = support::gpu_test_lock();
    let Some(gpu) = HostGpu::request() else {
        return;
    };
    let mut shell = gpu.shell(|| {
        SingleSurfaceScene(Multisample::Off, Material::Glass(Glass::clear(10.0)));
    });
    let color = gpu.color_target();
    let (depth, depth_view) = gpu.depth_target(0.25);
    render_host_depth(&mut shell, &color, &depth_view);
    assert_all_far(&gpu.read_depth(&depth), "first frame glass");
}

#[test]
fn drawn_scene_keeps_surface_depth_in_host_depth() {
    let _lock = support::gpu_test_lock();
    let Some(gpu) = HostGpu::request() else {
        return;
    };
    let expected = 1.0 - camera().near() / (SURFACE_Z - EYE_Z);
    for samples in [Multisample::Off, Multisample::X4] {
        let mut shell = gpu.shell(move || {
            SingleSurfaceScene(samples, Material::Unlit);
        });
        let color = gpu.color_target();
        let (warm_depth, warm_view) = gpu.depth_target(0.25);
        for _ in 0..2 {
            render_host_depth(&mut shell, &color, &warm_view);
            support::wait_for_background_compiler_idle();
        }
        drop(warm_depth);

        let (depth, depth_view) = gpu.depth_target(0.25);
        render_host_depth(&mut shell, &color, &depth_view);
        let values = gpu.read_depth(&depth);
        let center = values[((HEIGHT / 2) * WIDTH + WIDTH / 2) as usize];
        let corner = values[0];
        assert!(
            (center - expected).abs() < 1e-3,
            "{samples:?}: center depth {center} did not match drawn surface depth {expected}"
        );
        assert!(
            (corner - 1.0).abs() < 1e-6,
            "{samples:?}: corner depth {corner} did not reach the far plane 1.0"
        );
    }
}

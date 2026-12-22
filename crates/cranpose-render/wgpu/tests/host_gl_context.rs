// A host that makes a GL context and keeps it current on its own thread, as an OpenXR app does
// with its session's context, hands the renderer a device whose context wgpu does not own.
#![expect(unsafe_code, reason = "makes an EGL context and hands it to wgpu")]

use std::{
    ffi::c_void,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use cranpose_render_common::graph::{
    DrawRunNode, LayerNode, PrimitivePhase, ProjectiveTransform, RenderNode,
};
use cranpose_render_wgpu::pipelines_created;
use cranpose_ui_graphics::{
    Brush, Color, CompositingStrategy, DrawPrimitive, GraphicsLayer, LayerShape, Rect,
    RoundedCornerShape,
};
use khronos_egl as egl;
use wgpu::util::DeviceExt as _;

use crate::{
    first_screen_pipelines::{
        HEIGHT as CLIP_HEIGHT, WIDTH as CLIP_WIDTH, clip_tier_shapes, rounded_clip_card_screen,
    },
    support::{self, LockedRenderer},
};

const SIZE: u32 = 64;
// Mesa's display without a window system, which a test box without a display server has
const PLATFORM_SURFACELESS_MESA: egl::Enum = 0x31DD;
// Above every name a test's context gives its shaders and programs
const PROGRAM_NAMES: u32 = 1024;
// The bindings of the samplers of `TwoTexels`
const LINEAR: u32 = 1;
const NEAREST: u32 = 2;

// An EGL context of the test's own, current on the test's thread.
struct HostContext {
    egl: egl::DynamicInstance<egl::EGL1_5>,
}

impl HostContext {
    fn make_current() -> Result<Self, String> {
        let egl = unsafe { egl::DynamicInstance::<egl::EGL1_5>::load_required() }
            .map_err(|error| format!("libEGL: {error}"))?;
        let display = unsafe {
            egl.get_platform_display(
                PLATFORM_SURFACELESS_MESA,
                egl::DEFAULT_DISPLAY,
                &[egl::ATTRIB_NONE],
            )
        }
        .map_err(|error| format!("EGL display: {error}"))?;
        egl.initialize(display)
            .map_err(|error| format!("EGL: {error}"))?;
        egl.bind_api(egl::OPENGL_ES_API)
            .map_err(|error| format!("EGL: {error}"))?;
        let config = egl
            .choose_first_config(
                display,
                &[
                    egl::RENDERABLE_TYPE,
                    egl::OPENGL_ES3_BIT,
                    egl::SURFACE_TYPE,
                    egl::PBUFFER_BIT,
                    egl::NONE,
                ],
            )
            .map_err(|error| format!("EGL: {error}"))?
            .ok_or("no GLES 3 config")?;
        let context = egl
            .create_context(
                display,
                config,
                None,
                &[egl::CONTEXT_CLIENT_VERSION, 3, egl::NONE],
            )
            .map_err(|error| format!("EGL context: {error}"))?;
        let surface = egl
            .create_pbuffer_surface(
                display,
                config,
                &[egl::WIDTH, 16, egl::HEIGHT, 16, egl::NONE],
            )
            .map_err(|error| format!("EGL surface: {error}"))?;
        egl.make_current(display, Some(surface), Some(surface), Some(context))
            .map_err(|error| format!("EGL: {error}"))?;
        Ok(Self { egl })
    }

    fn adapter(&self) -> Result<wgpu::Adapter, String> {
        let lookup = |name: &str| {
            self.egl
                .get_proc_address(name)
                .map_or(std::ptr::null(), |function| function as *const c_void)
        };
        let exposed = unsafe {
            wgpu::hal::gles::Adapter::new_external(lookup, wgpu::GlBackendOptions::default())
        }
        .ok_or("no GL adapter on the host's context")?;
        let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
        descriptor.backends = wgpu::Backends::GL;
        Ok(unsafe { wgpu::Instance::new(descriptor).create_adapter_from_hal(exposed) })
    }

    // How many programs the context holds.
    fn programs(&self) -> usize {
        let is_program = self
            .egl
            .get_proc_address("glIsProgram")
            .expect("glIsProgram");
        let is_program: extern "system" fn(u32) -> u8 = unsafe { std::mem::transmute(is_program) };
        (1..PROGRAM_NAMES)
            .filter(|&name| is_program(name) != 0)
            .count()
    }
}

#[test]
fn a_host_gl_context_draws_its_first_frame_whole() {
    let host = match HostContext::make_current() {
        Ok(host) => host,
        Err(error) => panic!("this test needs EGL with GLES 3: {error}"),
    };
    // A compiler thread that calls GL with no context current fails and ends
    let compiler_failures = Arc::new(AtomicUsize::new(0));
    let failures = Arc::clone(&compiler_failures);
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if std::thread::current()
            .name()
            .is_some_and(|name| name.starts_with("cranpose-"))
        {
            failures.fetch_add(1, Ordering::Relaxed);
        }
        previous(info);
    }));
    let adapter = host.adapter().expect("GL adapter");
    let mut renderer = LockedRenderer::on_adapter(&adapter).expect("renderer");
    let bounds = Rect {
        x: 0.0,
        y: 0.0,
        width: SIZE as f32,
        height: SIZE as f32,
    };
    let graph = support::page_graph(
        SIZE,
        SIZE,
        vec![RenderNode::DrawRun(DrawRunNode::new(
            PrimitivePhase::BeforeChildren,
            vec![DrawPrimitive::Rect {
                rect: bounds,
                brush: Brush::solid(Color::from_rgba_u8(220, 30, 40, 255)),
                stroke: None,
            }],
        ))],
    );
    // The background compiler's threads have no current context: a frame that waited for them
    // would show stand-ins.
    let frame = support::capture_graph(&mut renderer, &graph, SIZE, SIZE);
    let stats = renderer.last_frame_stats().expect("frame statistics");
    assert!(stats.pipelines_settled(), "{stats:?}");
    let middle = ((SIZE / 2 * SIZE + SIZE / 2) * 4) as usize;
    let pixel = &frame.pixels[middle..middle + 4];
    assert!(pixel[0] > 200 && pixel[1] < 60, "{pixel:?}");
    support::wait_for_background_compiler_idle();
    assert_eq!(compiler_failures.load(Ordering::Relaxed), 0);
}

const FIRST_SCREEN_ENDED: Duration = Duration::from_millis(2100);

fn gl_card_screen(fractional_clip: bool) -> LayerNode {
    // Fractional clip forces per-fragment SegmentClip::Tested; None exercises SegmentClip::Untested.
    let clip = fractional_clip.then_some(Rect {
        x: 0.25,
        y: 0.25,
        width: 63.5,
        height: 49.5,
    });
    let masked_card = crate::shared_test_support::layer_node(
        Rect {
            x: 0.0,
            y: 0.0,
            width: 64.0,
            height: 50.0,
        },
        ProjectiveTransform::translation(8.0, 6.0),
        GraphicsLayer {
            clip: true,
            shape: LayerShape::Rounded(RoundedCornerShape::uniform(10.0)),
            compositing_strategy: CompositingStrategy::Offscreen,
            ..GraphicsLayer::default()
        },
        clip_tier_shapes(clip),
    );
    support::page_graph(
        CLIP_WIDTH,
        CLIP_HEIGHT,
        vec![
            support::solid_rect(
                Rect {
                    x: 0.0,
                    y: 0.0,
                    width: CLIP_WIDTH as f32,
                    height: CLIP_HEIGHT as f32,
                },
                Color::BLACK,
            ),
            RenderNode::Layer(Box::new(masked_card)),
        ],
    )
}

#[test]
fn gl_clip_superset_and_unified_blit_reuse_recorded_programs_with_identical_pixels() {
    let host = match HostContext::make_current() {
        Ok(host) => host,
        Err(error) => panic!("this test needs EGL with GLES 3: {error}"),
    };
    let adapter = host.adapter().expect("GL adapter");
    assert_eq!(adapter.get_info().backend, wgpu::Backend::Gl);

    let mut recorder = LockedRenderer::on_adapter(&adapter).expect("GL recorder renderer");
    support::capture_graph(
        &mut recorder,
        &rounded_clip_card_screen(),
        CLIP_WIDTH,
        CLIP_HEIGHT,
    );
    #[expect(
        clippy::disallowed_methods,
        reason = "test waits out real FIRST_SCREEN_ENDED window"
    )]
    std::thread::sleep(FIRST_SCREEN_ENDED);
    let rounded_records = recorder
        .first_screen_pipelines()
        .expect("GL rounded first screen recorded");
    drop(recorder);

    for fractional_clip in [true, false] {
        let target = gl_card_screen(fractional_clip);
        let mut cold = LockedRenderer::on_adapter(&adapter).expect("cold GL renderer");
        let expected = support::capture_graph(&mut cold, &target, CLIP_WIDTH, CLIP_HEIGHT);
        drop(cold);

        let mut warmed = LockedRenderer::on_adapter(&adapter).expect("warmed GL renderer");
        warmed.build_first_screen_pipelines(&rounded_records, (CLIP_WIDTH, CLIP_HEIGHT));
        support::capture_graph(
            &mut warmed,
            &support::page_graph(CLIP_WIDTH, CLIP_HEIGHT, Vec::new()),
            CLIP_WIDTH,
            CLIP_HEIGHT,
        );
        let before = pipelines_created();
        let drawn = support::capture_graph(&mut warmed, &target, CLIP_WIDTH, CLIP_HEIGHT);
        let built = pipelines_created() - before;
        drop(warmed);

        assert_eq!(
            built, 0,
            "GL renderer pre-warmed with Rounded + unmasked blit must build 0 pipelines for fractional_clip={fractional_clip}"
        );
        let mut diffs = 0usize;
        let mut worst = 0u8;
        let mut first_diff = None;
        for (i, (a, b)) in drawn
            .pixels
            .as_chunks::<4>()
            .0
            .iter()
            .zip(expected.pixels.as_chunks::<4>().0.iter())
            .enumerate()
        {
            if a != b {
                diffs += 1;
                for c in 0..4 {
                    worst = worst.max(a[c].abs_diff(b[c]));
                }
                if first_diff.is_none() {
                    first_diff = Some((i % CLIP_WIDTH as usize, i / CLIP_WIDTH as usize, a, b));
                }
            }
        }
        assert_eq!(
            diffs, 0,
            "GL pixel diff fractional_clip={fractional_clip}: diffs={diffs}, worst={worst}, first={first_diff:?}"
        );
    }
}

const TEXEL_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

// A row of a black and a white texel, bound with a linear and a nearest sampler.
struct TwoTexels {
    device: wgpu::Device,
    queue: wgpu::Queue,
    layout: wgpu::PipelineLayout,
    bound: wgpu::BindGroup,
}

impl TwoTexels {
    fn on(adapter: &wgpu::Adapter) -> Self {
        let (device, queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
                .expect("GL device");
        let texels = device.create_texture_with_data(
            &queue,
            &texel_texture(2, wgpu::TextureUsages::TEXTURE_BINDING),
            wgpu::util::TextureDataOrder::LayerMajor,
            &[0, 0, 0, 0, 255, 255, 255, 0],
        );
        let texels = texels.create_view(&wgpu::TextureViewDescriptor::default());
        let sampler = |filter| {
            device.create_sampler(&wgpu::SamplerDescriptor {
                mag_filter: filter,
                min_filter: filter,
                ..Default::default()
            })
        };
        let (linear, nearest) = (
            sampler(wgpu::FilterMode::Linear),
            sampler(wgpu::FilterMode::Nearest),
        );
        let sampled = wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        };
        let filtering = wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering);
        let bindings = [
            (0, sampled, wgpu::BindingResource::TextureView(&texels)),
            (LINEAR, filtering, wgpu::BindingResource::Sampler(&linear)),
            (NEAREST, filtering, wgpu::BindingResource::Sampler(&nearest)),
        ];
        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: None,
            entries: &bindings
                .clone()
                .map(|(binding, ty, _)| wgpu::BindGroupLayoutEntry {
                    binding,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty,
                    count: None,
                }),
        });
        let bound = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &bind_group_layout,
            entries: &bindings
                .map(|(binding, _, resource)| wgpu::BindGroupEntry { binding, resource }),
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: None,
            bind_group_layouts: &[Some(&bind_group_layout)],
            immediate_size: 0,
        });
        Self {
            device,
            queue,
            layout,
            bound,
        }
    }

    // A shader that reads the row 7/16 of the way across it, through the
    // sampler at `binding`.
    fn shader(&self, binding: u32) -> wgpu::ShaderModule {
        let source = format!(
            "@group(0) @binding(0) var texels: texture_2d<f32>;
            @group(0) @binding({binding}) var texel_sampler: sampler;
            @vertex fn vs(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {{
                let corner = vec2<f32>(f32(index & 1u), f32(index >> 1u));
                return vec4<f32>(corner * 4.0 - 1.0, 0.0, 1.0);
            }}
            @fragment fn fs() -> @location(0) vec4<f32> {{
                return textureSampleLevel(texels, texel_sampler, vec2<f32>(0.4375, 0.5), 0.0);
            }}"
        );
        self.device
            .create_shader_module(wgpu::ShaderModuleDescriptor {
                label: None,
                source: wgpu::ShaderSource::Wgsl(source.into()),
            })
    }

    fn pipeline(
        &self,
        module: &wgpu::ShaderModule,
        blend: Option<wgpu::BlendState>,
    ) -> wgpu::RenderPipeline {
        self.device
            .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: None,
                layout: Some(&self.layout),
                vertex: wgpu::VertexState {
                    module,
                    entry_point: Some("vs"),
                    buffers: &[],
                    compilation_options: Default::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module,
                    entry_point: Some("fs"),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: TEXEL_FORMAT,
                        blend,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: Default::default(),
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            })
    }

    // The red that `pipeline` draws over a quarter of red.
    fn red(&self, pipeline: &wgpu::RenderPipeline) -> u8 {
        let target = self.device.create_texture(&texel_texture(
            1,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        ));
        let view = target.create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: 0.25,
                            ..wgpu::Color::BLACK
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &self.bound, &[]);
            pass.draw(0..3, 0..1);
        }
        self.queue.submit([encoder.finish()]);
        support::read_texture(&self.device, &self.queue, &target)[0]
    }
}

fn texel_texture(width: u32, usage: wgpu::TextureUsages) -> wgpu::TextureDescriptor<'static> {
    wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d {
            width,
            height: 1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: TEXEL_FORMAT,
        usage,
        view_formats: &[],
        texture_binding_view_dimension: None,
    }
}

#[test]
fn gl_pipelines_share_a_program_only_when_their_shaders_and_slots_agree() {
    let host = match HostContext::make_current() {
        Ok(host) => host,
        Err(error) => panic!("this test needs EGL with GLES 3: {error}"),
    };
    let texels = TwoTexels::on(&host.adapter().expect("GL adapter"));
    let before = host.programs();
    let linear = texels.shader(LINEAR);
    let covers = texels.pipeline(&linear, None);
    let sum = wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::One,
        dst_factor: wgpu::BlendFactor::One,
        operation: wgpu::BlendOperation::Add,
    };
    let adds = texels.pipeline(
        &linear,
        Some(wgpu::BlendState {
            color: sum,
            alpha: sum,
        }),
    );
    assert_eq!(host.programs() - before, 1, "one shader, two blends");
    let covers_nearest = texels.pipeline(&texels.shader(NEAREST), None);
    assert_eq!(host.programs() - before, 2, "another sampler for the row");

    // The linear filter mixes 3/8 of the white texel in.
    for (pipeline, expected) in [(&covers, 96), (&adds, 159), (&covers_nearest, 0)] {
        let red = texels.red(pipeline);
        assert!(red.abs_diff(expected) <= 1, "{red}, expected {expected}");
    }
}

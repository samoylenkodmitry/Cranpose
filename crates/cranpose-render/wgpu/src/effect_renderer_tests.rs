use std::borrow::Cow;

use super::*;
use crate::{
    draw_pass::TrackedPass,
    frame_graph::{PassContext, WgpuFrameGraphExecutor, read_uploaded_bytes},
};

const MODES: [TileMode; 4] = [
    TileMode::Clamp,
    TileMode::Repeated,
    TileMode::Mirror,
    TileMode::Decal,
];

fn capture_blur_batch(
    renderer: &mut EffectRenderer,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    source: &OffscreenTarget,
    format: wgpu::TextureFormat,
    downsample: Option<u32>,
    phase: f32,
) -> Vec<u8> {
    let draws: Vec<_> = MODES
        .iter()
        .enumerate()
        .map(|(index, mode)| {
            let dest_rect = (index as u32 * 16, 0, 16, 32);
            let mut source_region = region_uniform((5, 7, 13, 17));
            let mut dest_region = region_uniform(dest_rect);
            source_region[0] += phase;
            dest_region[0] += phase;
            BlurDraw {
                source: BlurSource::Primary,
                uniforms: BlurUniformSpec {
                    axis: Axis::Horizontal,
                    sampled: (32, 32),
                    source: source_region,
                    dest: dest_region,
                    radius: (8.0, 8.0),
                    tile_mode: *mode,
                },
                filter: downsample.map_or(BlurFilter::Kernel, BlurFilter::Downsample),
                scissor: Some(dest_rect),
            }
        })
        .collect();
    capture_effect_batch(device, queue, format, |recorder, target| {
        renderer.encode_blur_pass(
            recorder,
            device,
            BlurPassTarget::cleared(
                ("Tile Mode Test", UploadAllocatorId::BlurHorizontal),
                &target.view,
                (64, 32),
            ),
            BlurSourceSet::single(source),
            draws.iter().copied(),
        );
    })
}

fn capture_effect_batch(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    format: wgpu::TextureFormat,
    record: impl FnOnce(&mut PassContext<'_>, &OffscreenTarget),
) -> Vec<u8> {
    let target = OffscreenTarget::new(device, format, 64, 32);
    let row_bytes = 64 * format.block_copy_size(None).expect("uncompressed target");
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: u64::from(row_bytes * 32),
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut executor = WgpuFrameGraphExecutor::new();
    let execution = executor.execute_single_recorded_pass(device, queue, None, |recorder| {
        record(recorder, &target);
        recorder.record_pass();
        recorder.encoder.copy_texture_to_buffer(
            target.texture().as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row_bytes),
                    rows_per_image: None,
                },
            },
            target.texture().size(),
        );
        Ok(())
    });
    let submission = execution.expect("effect batch").submission;
    read_uploaded_bytes(device, &readback, submission)
}

fn patterned_source(device: &wgpu::Device, queue: &wgpu::Queue) -> OffscreenTarget {
    let source = OffscreenTarget::new(device, wgpu::TextureFormat::Rgba8Unorm, 32, 32);
    let pixels: Vec<_> = (0..32)
        .flat_map(|y| {
            (0..32).flat_map(move |x| [(x * 7) as u8, (y * 5) as u8, ((x + y) * 3) as u8, 255])
        })
        .collect();
    crate::frame_graph::upload_texture(
        queue,
        source.texture().as_image_copy(),
        &pixels,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(128),
            rows_per_image: None,
        },
        source.texture().size(),
    );
    source
}

/// The blur shader with its tile mode read at run time, which every
/// specialization must match pixel for pixel.
fn dynamic_blur_source() -> Cow<'static, str> {
    Cow::Owned(format!(
        "{}{}",
        cranpose_ui_graphics::framework_shaders::FULLSCREEN_QUAD_VS_WGSL,
        include_str!("../tests/fixtures/blur_tile_reference.wgsl"),
    ))
}

#[test]
fn mixed_blur_tile_modes_preserve_dynamic_shader_pixels() {
    let (_lock, device, queue) = crate::frame_graph::upload_test_device();
    let source = patterned_source(&device, &queue);
    for format in [
        wgpu::TextureFormat::Rgba8Unorm,
        wgpu::TextureFormat::Rgba16Float,
    ] {
        let mut renderers = [false, true].map(|reference| {
            let mut renderer = EffectRenderer::new(
                &device,
                PipelineCompiler::inactive(),
                PipelineCacheTarget::unshared(None),
                (format, AnvFastClear::unneeded()),
                device.adapter_info().backend,
                PipelineRecorder::default(),
            );
            if reference {
                renderer.blurs.shader = SharedShader::new(
                    &device,
                    device.adapter_info().backend,
                    "Dynamic Blur Tile Reference",
                    crate::shared_shader::ShaderCode::wgsl(dynamic_blur_source),
                    &[
                        Some(&renderer.effect_texture_bind_group_layout),
                        Some(&renderer.blur_uniform_bind_group_layout),
                    ],
                );
            }
            renderer
        });
        for downsample in [None, Some(2), Some(4)] {
            for phase in [0.0, 0.375] {
                let captures: Vec<_> = renderers
                    .iter_mut()
                    .map(|renderer| {
                        capture_blur_batch(
                            renderer, &device, &queue, &source, format, downsample, phase,
                        )
                    })
                    .collect();
                assert!(captures[0].iter().any(|byte| *byte != 0));
                let differing = captures[0]
                    .iter()
                    .zip(&captures[1])
                    .filter(|(a, b)| a != b)
                    .count();
                assert_eq!(
                    differing, 0,
                    "format={format:?} downsample={downsample:?} phase={phase}"
                );
            }
        }
    }
}

// Draws `options` as a pass draws a layer among others, and hands back the
// layers that it draws as instances.
fn record_prepared_blit(
    renderer: &mut EffectRenderer,
    recorder: &mut impl FrameCommandRecorder,
    device: &wgpu::Device,
    (source, target): (&OffscreenTarget, &OffscreenTarget),
    options: CompositePassOptions,
) -> usize {
    let mut layers = Vec::new();
    let draw = renderer.prepare_composite_draw(
        (recorder, &mut layers),
        device,
        options.load_op,
        &CompositeBatchItem {
            source,
            alpha: options.alpha,
            scissor: options.scissor,
            rounded_mask: options.rounded_mask,
            blend_mode: options.blend_mode,
            dest_viewport: options.dest_viewport,
            source_viewport: options.source_viewport,
            sample_mode: options.sample_mode,
            depth: None,
        },
        &options
            .dest_viewport
            .expect("test destination")
            .pixels(options.scissor),
    );
    let instances = (!layers.is_empty()).then(|| TexelLayer::upload(&layers, recorder, device));
    let mut raw_pass = recorder.begin_color_pass("Blit Test", &target.view, options.load_op);
    let mut pass = TrackedPass::new(
        &mut raw_pass,
        (64, 32),
        crate::gpu_target::AtlasViewportBounds::WithinTarget,
    );
    let texture = source
        .cached_bind_group()
        .expect("prepared composite caches bind group");
    renderer.draw_prepared_composite(
        &mut pass,
        (device, (64, 32)),
        (&draw, 0..1),
        (texture, instances.as_ref()),
    );
    layers.len()
}

fn largest_difference(one: &[u8], other: &[u8]) -> u8 {
    assert_eq!(one.len(), other.len());
    let differences = one.iter().zip(other).map(|(a, b)| a.abs_diff(*b));
    differences.max().unwrap_or(0)
}

#[test]
fn a_layer_drawn_among_others_matches_one_blitted_alone() {
    let (_lock, device, queue) = crate::frame_graph::upload_test_device();
    let source = patterned_source(&device, &queue);
    let backend = device.adapter_info().backend;
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let mut renderer = EffectRenderer::new(
        &device,
        PipelineCompiler::inactive(),
        PipelineCacheTarget::unshared(None),
        (format, AnvFastClear::unneeded()),
        backend,
        PipelineRecorder::default(),
    );
    let stretched = |phase: f32| {
        (
            (phase, phase, 64.0 - phase, 32.0 - phase),
            Some((3.0 + phase, 7.0 + phase, 13.0, 17.0)),
        )
    };
    let copied = Some((3.0, 7.0, 13.0, 17.0));
    let places = [
        stretched(0.0),
        stretched(0.375),
        ((5.0, 3.0, 13.0, 17.0), copied),
        ((-4.0, 20.0, 13.0, 17.0), copied),
        ((0.0, 0.0, 64.0, 32.0), None),
    ];
    let radii = [[3.0, 5.0, 7.0, 6.0], [4.5; 4], [0.0; 4]];
    let mut instances = 0;
    for (place, (rect, texels)) in places.into_iter().enumerate() {
        let inset = [rect.0 + 0.25, rect.1 + 0.5, rect.2 - 0.6, rect.3 - 0.9];
        let masks = [[rect.0, rect.1, rect.2, rect.3], inset]
            .into_iter()
            .flat_map(|rect| radii.map(|radii| Some(RoundedCompositeMask { rect, radii })));
        for rounded_mask in std::iter::once(None).chain(masks) {
            for sample_mode in [CompositeSampleMode::Nearest, CompositeSampleMode::Linear] {
                for blend_mode in [BlendMode::Src, BlendMode::SrcOver, BlendMode::DstOut] {
                    for scissor in [None, Some((1, 5, 12, 21))] {
                        let options = CompositePassOptions {
                            alpha: 0.625,
                            load_op: wgpu::LoadOp::Clear(wgpu::Color {
                                r: 0.2,
                                g: 0.3,
                                b: 0.4,
                                a: 0.5,
                            }),
                            scissor,
                            rounded_mask,
                            blend_mode,
                            dest_viewport: Some(BlitDest {
                                rect,
                                target: (64, 32),
                            }),
                            source_viewport: texels,
                            sample_mode,
                        };
                        let alone =
                            capture_effect_batch(&device, &queue, format, |recorder, target| {
                                renderer.encode_composite_to_view_pass(
                                    recorder,
                                    &device,
                                    &source,
                                    &target.view,
                                    options,
                                );
                            });
                        let among =
                            capture_effect_batch(&device, &queue, format, |recorder, target| {
                                instances += record_prepared_blit(
                                    &mut renderer,
                                    recorder,
                                    &device,
                                    (&source, target),
                                    options,
                                );
                            });
                        let apart = largest_difference(&alone, &among);
                        assert!(
                            apart <= 1,
                            "place={place} sample={sample_mode:?} mask={rounded_mask:?} \
                             blend={blend_mode:?} scissor={scissor:?}: {apart} apart"
                        );
                    }
                }
            }
        }
    }
    assert_eq!(instances > 0, backend != wgpu::Backend::Gl);
}

#[test]
fn cached_blur_kernels_preserve_fractional_radii_axes_and_eviction() {
    let (_lock, device, _queue) = crate::frame_graph::upload_test_device();
    let renderer = EffectRenderer::new(
        &device,
        PipelineCompiler::inactive(),
        PipelineCacheTarget::unshared(None),
        (wgpu::TextureFormat::Rgba8Unorm, AnvFastClear::unneeded()),
        device.adapter_info().backend,
        PipelineRecorder::default(),
    );
    for radius in [(6.25, 6.75), (6.75, 6.25)]
        .into_iter()
        .chain((0..80).map(|index| (index as f32 * 0.375, index as f32 * 0.625)))
        .chain([
            (6.25, 6.75),
            (0.0, 0.0),
            (-1.0, f32::NAN),
            (f32::INFINITY, 2.0),
        ])
    {
        for axis in [Axis::Horizontal, Axis::Vertical] {
            let uniforms = renderer.blur_uniforms(
                axis,
                (64, 32),
                region_uniform((3, 5, 17, 19)),
                region_uniform((7, 11, 17, 19)),
                radius,
                TileMode::Mirror,
            );
            let expected = BlurKernel::of_radius(if axis.is_horizontal() {
                radius.0
            } else {
                radius.1
            });
            assert_eq!(
                uniforms.pairs,
                expected
                    .pairs
                    .map(|pair| [pair.inner, pair.outer, pair.offset, pair.weight]),
                "radius={radius:?}, axis={axis:?}"
            );
            assert_eq!(
                uniforms.kernel,
                [expected.pair_count as f32, expected.total_weight, 0.0, 0.0]
            );
            assert!(
                renderer.blur_kernels.borrow().len() <= renderer.blur_kernels.borrow().cap().get()
            );
        }
    }
}

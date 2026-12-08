use std::sync::mpsc;

fn open_plain_device() -> Option<(wgpu::Adapter, wgpu::Device, wgpu::Queue)> {
    let adapter = crate::support::device::headless_adapter(wgpu::Backends::all()).ok()?;
    let adapter_limits = adapter.limits();
    let limits = if adapter.get_info().backend == wgpu::Backend::Gl {
        wgpu::Limits::downlevel_webgl2_defaults().using_resolution(adapter_limits)
    } else {
        wgpu::Limits::downlevel_defaults().using_resolution(adapter_limits)
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("lazy-indirect-validation-test"),
        required_features: wgpu::Features::empty(),
        required_limits: limits,
        ..Default::default()
    }))
    .ok()?;
    Some((adapter, device, queue))
}

fn map_first_four_bytes(device: &wgpu::Device, buffer: &wgpu::Buffer) -> [u8; 4] {
    let slice = buffer.slice(0..4);
    let (tx, rx) = mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |res| {
        drop(tx.send(res));
    });
    drop(device.poll(wgpu::PollType::wait_indefinitely()));
    rx.recv().expect("map signal").expect("map readback");
    let data = slice.get_mapped_range().expect("mapped range");
    let bytes: [u8; 4] = (*data).try_into().expect("4-byte readback");
    drop(data);
    buffer.unmap();
    bytes
}

fn read_u32(device: &wgpu::Device, queue: &wgpu::Queue, src: &wgpu::Buffer) -> u32 {
    let staging = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("readback"),
        size: 4,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    encoder.copy_buffer_to_buffer(src, 0, &staging, 0, 4);
    queue.submit([encoder.finish()]);
    u32::from_le_bytes(map_first_four_bytes(device, &staging))
}

fn indirect_args_buffer(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    label: &str,
    words: &[u32],
) -> wgpu::Buffer {
    let mut raw = Vec::with_capacity(words.len() * 4);
    for &word in words {
        raw.extend_from_slice(&word.to_le_bytes());
    }
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: raw.len() as u64,
        usage: wgpu::BufferUsages::INDIRECT | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    queue.write_buffer(&buffer, 0, &raw);
    buffer
}

fn create_indirect_draw_pipeline(device: &wgpu::Device) -> wgpu::RenderPipeline {
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("pre-indirect-draw-layout"),
        bind_group_layouts: &[],
        immediate_size: 0,
    });
    crate::support::device::fullscreen_rgba8_pipeline(
        device,
        "indirect-draw-pipeline",
        Some(&layout),
        "@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {\n\
           var pos = array<vec2<f32>, 3>(vec2(-1.0, -1.0), vec2(3.0, -1.0), vec2(-1.0, 3.0));\n\
           return vec4<f32>(pos[i], 0.0, 1.0);\n\
         }\n\
         @fragment fn fs() -> @location(0) vec4<f32> { return vec4<f32>(0.0, 1.0, 0.0, 1.0); }",
    )
}

fn run_indirect_dispatch(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    pipeline: &wgpu::ComputePipeline,
    bind_group: &wgpu::BindGroup,
    output: &wgpu::Buffer,
    args: [u32; 3],
) -> u32 {
    queue.write_buffer(output, 0, &0u32.to_le_bytes());
    let indirect = indirect_args_buffer(device, queue, "indirect-dispatch-args", &args);
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    {
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor::default());
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, bind_group, &[]);
        pass.dispatch_workgroups_indirect(&indirect, 0);
    }
    queue.submit([encoder.finish()]);
    read_u32(device, queue, output)
}

fn run_indirect_draw_pixel(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    pipeline: &wgpu::RenderPipeline,
) -> [u8; 4] {
    let target = device.create_texture(&cranpose_render_wgpu::texture_2d_descriptor(
        Some("indirect-draw-target"),
        (1, 1),
        wgpu::TextureFormat::Rgba8Unorm,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    ));
    let view = target.create_view(&wgpu::TextureViewDescriptor::default());
    let indirect = indirect_args_buffer(device, queue, "indirect-draw-args", &[3, 1, 0, 0]);
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("indirect-draw-readback"),
        size: u64::from(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("indirect-draw-pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        pass.set_pipeline(pipeline);
        pass.draw_indirect(&indirect, 0);
    }
    encoder.copy_texture_to_buffer(
        target.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &readback,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT),
                rows_per_image: Some(1),
            },
        },
        wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
    );
    queue.submit([encoder.finish()]);
    map_first_four_bytes(device, &readback)
}

#[test]
fn fresh_device_defers_indirect_validation_and_writes_staged_buffers() {
    let Some((_, device, queue)) = open_plain_device() else {
        return;
    };
    assert_eq!(
        device.get_internal_counters().hal.compute_pipelines.read(),
        0,
        "fresh device without INDIRECT buffers should not compile validation compute pipelines"
    );
    let dst = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("staged-write-dst"),
        size: 4,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    queue.write_buffer(&dst, 0, &0x1234_5678u32.to_le_bytes());
    assert_eq!(read_u32(&device, &queue, &dst), 0x1234_5678);
    assert_eq!(
        device.get_internal_counters().hal.compute_pipelines.read(),
        0,
        "staged buffer writes should not trigger indirect validation initialization"
    );
}

fn create_indirect_compute_resources(
    device: &wgpu::Device,
) -> (wgpu::ComputePipeline, wgpu::BindGroup, wgpu::Buffer) {
    let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("indirect-compute-bgl"),
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only: false },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        }],
    });
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("pre-indirect-compute-layout"),
        bind_group_layouts: &[Some(&bgl)],
        immediate_size: 0,
    });
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("indirect-compute-shader"),
        source: wgpu::ShaderSource::Wgsl(
            "@group(0) @binding(0) var<storage, read_write> out: u32;\n\
             @compute @workgroup_size(1) fn main() { out = 42u; }"
                .into(),
        ),
    });
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("indirect-compute-pipeline"),
        layout: Some(&layout),
        module: &shader,
        entry_point: Some("main"),
        compilation_options: wgpu::PipelineCompilationOptions::default(),
        cache: None,
    });
    let output = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("indirect-compute-out"),
        size: 4,
        usage: wgpu::BufferUsages::STORAGE
            | wgpu::BufferUsages::COPY_DST
            | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("indirect-compute-bg"),
        layout: &bgl,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: output.as_entire_binding(),
        }],
    });
    (pipeline, bind_group, output)
}

#[test]
fn first_indirect_buffer_initializes_validation_for_dispatch_and_draw() {
    let Some((adapter, device, queue)) = open_plain_device() else {
        return;
    };
    let required = wgpu::DownlevelFlags::INDIRECT_EXECUTION | wgpu::DownlevelFlags::COMPUTE_SHADERS;
    if !adapter
        .get_downlevel_capabilities()
        .flags
        .contains(required)
        || adapter.limits().max_storage_buffers_per_shader_stage < 2
    {
        return;
    }

    // Build both pipelines before any INDIRECT buffer exists to verify layout flags persist.
    let draw_pipeline = create_indirect_draw_pipeline(&device);
    let (compute_pipeline, bind_group, output) = create_indirect_compute_resources(&device);
    assert_eq!(
        device.get_internal_counters().hal.compute_pipelines.read(),
        1
    );

    let zero_sized = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("zero-indirect"),
        size: 0,
        usage: wgpu::BufferUsages::INDIRECT,
        mapped_at_creation: false,
    });
    drop(zero_sized);

    assert_eq!(
        run_indirect_dispatch(
            &device,
            &queue,
            &compute_pipeline,
            &bind_group,
            &output,
            [1, 1, 1],
        ),
        42
    );
    if let Some(over_limit) = device
        .limits()
        .max_compute_workgroups_per_dimension
        .checked_add(1)
    {
        assert_eq!(
            run_indirect_dispatch(
                &device,
                &queue,
                &compute_pipeline,
                &bind_group,
                &output,
                [over_limit, 1, 1],
            ),
            0,
            "lazy indirect validation must clamp out-of-range indirect dispatches"
        );
    }
    assert_eq!(
        run_indirect_draw_pixel(&device, &queue, &draw_pipeline),
        [0, 255, 0, 255],
        "draw_indirect must execute after lazy validation initialization"
    );
}

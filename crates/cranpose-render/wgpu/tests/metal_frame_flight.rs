use std::{
    num::NonZeroU32,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use cranpose_render_common::Renderer;
use cranpose_render_wgpu::GpuTarget;
use cranpose_ui_graphics::{Color, Rect};
use objc2::rc::autoreleasepool;

use crate::{
    metal_kept_surface::{MetalSurfaceFixture, acquire_ready},
    support,
};

const WIDTH: u32 = 64;
const HEIGHT: u32 = 64;
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Bgra8Unorm;
const WAIT_TIMEOUT: Duration = Duration::from_secs(5);
const SERIAL_SIN_ITERS: u32 = 2_000_000;

struct WakeSignal {
    count: AtomicUsize,
    gate: Mutex<usize>,
    ready: Condvar,
}

impl WakeSignal {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            count: AtomicUsize::new(0),
            gate: Mutex::new(0),
            ready: Condvar::new(),
        })
    }

    fn callback(self: &Arc<Self>) -> impl Fn() + Send + Sync + 'static {
        let signal = Arc::clone(self);
        move || {
            let next = signal.count.fetch_add(1, Ordering::AcqRel) + 1;
            {
                let mut guard = signal.gate.lock().expect("wake gate mutex");
                *guard = next;
            }
            signal.ready.notify_all();
        }
    }

    fn wait_for(&self, target: usize, timeout: Duration) -> usize {
        let deadline = Instant::now() + timeout;
        let mut guard = self.gate.lock().expect("wake gate mutex");
        while *guard < target {
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                break;
            };
            let (next, result) = self
                .ready
                .wait_timeout(guard, remaining)
                .expect("wake condvar wait");
            guard = next;
            if result.timed_out() {
                break;
            }
        }
        drop(guard);
        self.count.load(Ordering::Acquire)
    }
}

// One-lane dependent trig chain: stays running on the Metal serial queue long
// enough to keep `present` in flight regardless of GPU core count, using only
// 4 bytes of storage buffer.
fn submit_serial_gpu_delay(device: &wgpu::Device, queue: &wgpu::Queue, iters: u32) {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("frame-flight-serial-delay"),
        source: wgpu::ShaderSource::Wgsl(
            format!(
                "@group(0) @binding(0) var<storage, read_write> out_val: f32;\n\
                 @compute @workgroup_size(1)\n\
                 fn main() {{\n\
                     var acc: f32 = out_val + 0.37;\n\
                     for (var i: u32 = 0u; i < {iters}u; i = i + 1u) {{\n\
                         acc = sin(acc * 1.13 + 0.29);\n\
                     }}\n\
                     out_val = acc;\n\
                 }}"
            )
            .into(),
        ),
    });
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("frame-flight-delay-out"),
        size: 4,
        usage: wgpu::BufferUsages::STORAGE,
        mapped_at_creation: false,
    });
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("frame-flight-delay-pipeline"),
        layout: None,
        module: &shader,
        entry_point: Some("main"),
        compilation_options: wgpu::PipelineCompilationOptions::default(),
        cache: None,
    });
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("frame-flight-delay-bg"),
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: buffer.as_entire_binding(),
        }],
    });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("frame-flight-delay-encoder"),
    });
    {
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("frame-flight-delay-pass"),
            timestamp_writes: None,
        });
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &bind_group, &[]);
        pass.dispatch_workgroups(1, 1, 1);
    }
    queue.submit(Some(encoder.finish()));
}

fn present_solid_with_delay(fixture: &mut MetalSurfaceFixture, color: Color, iters: u32) {
    let graph = support::page_graph(
        WIDTH,
        HEIGHT,
        vec![support::solid_rect(
            Rect {
                x: 0.0,
                y: 0.0,
                width: WIDTH as f32,
                height: HEIGHT as f32,
            },
            color,
        )],
    );
    autoreleasepool(|_| {
        fixture.renderer.scene_mut().describe(&graph);
        let frame = acquire_ready(&fixture.surface);
        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        submit_serial_gpu_delay(&fixture.device, &fixture.queue, iters);
        fixture
            .renderer
            .render_surface_texture(&frame, &view, WIDTH, HEIGHT)
            .expect("Metal surface frame should render");
        fixture.renderer.present(frame);
    });
}

fn reacquire_kept_pixel(
    fixture: &MetalSurfaceFixture,
    target_index: u32,
    attempts: u32,
) -> Option<[u8; 4]> {
    for _ in 0..attempts {
        let mut found = None;
        autoreleasepool(|_| {
            let frame = acquire_ready(&fixture.surface);
            if frame
                .image()
                .is_some_and(|image| image.index == target_index && image.kept)
            {
                let bytes = support::read_texture(&fixture.device, &fixture.queue, &frame.texture);
                found = Some([bytes[0], bytes[1], bytes[2], bytes[3]]);
            }
            fixture.queue.present(frame);
        });
        if found.is_some() {
            return found;
        }
    }
    None
}

#[test]
fn metal_frame_flight_bound_defers_and_wakes_without_polling() {
    let _lock = support::gpu_test_lock();
    let mut fixture = MetalSurfaceFixture::new();
    let wake = WakeSignal::new();
    fixture
        .renderer
        .bound_frames_in_flight(NonZeroU32::MIN, wake.callback());

    assert!(fixture.renderer.can_present_frame());
    present_solid_with_delay(
        &mut fixture,
        Color::from_rgb_u8(40, 120, 210),
        SERIAL_SIN_ITERS,
    );

    assert!(
        !fixture.renderer.can_present_frame(),
        "second frame must defer while the delayed Metal present is still running"
    );
    assert!(fixture.renderer.is_waiting_for_frame_flight());
    // Repeated checks while waiting keep the wake armed without losing it.
    assert!(!fixture.renderer.can_present_frame());

    // Wait solely on Metal's asynchronous completion handler (no device.poll, no sleep).
    assert_eq!(
        wake.wait_for(1, WAIT_TIMEOUT),
        1,
        "Metal completion handler must wake the deferred frame without polling"
    );
    assert!(!fixture.renderer.is_waiting_for_frame_flight());
    assert!(fixture.renderer.can_present_frame());

    fixture.renderer.clear_frame_flight_bound();
    present_solid_with_delay(
        &mut fixture,
        Color::from_rgb_u8(90, 180, 60),
        SERIAL_SIN_ITERS,
    );
    assert!(fixture.renderer.can_present_frame());
    drop(fixture.device.poll(wgpu::PollType::wait_indefinitely()));
    assert_eq!(wake.count.load(Ordering::Acquire), 1);
}

#[test]
fn metal_frame_flight_reinit_resets_and_suppresses_stale_wake() {
    let _lock = support::gpu_test_lock();
    let mut first = MetalSurfaceFixture::new();
    let wake = WakeSignal::new();
    first
        .renderer
        .bound_frames_in_flight(NonZeroU32::MIN, wake.callback());

    present_solid_with_delay(
        &mut first,
        Color::from_rgb_u8(180, 60, 40),
        SERIAL_SIN_ITERS,
    );
    assert!(!first.renderer.can_present_frame());

    let second = MetalSurfaceFixture::new();
    first.renderer.init_gpu(GpuTarget::on_adapter(
        &second.adapter,
        Arc::clone(&second.device),
        Arc::clone(&second.queue),
        FORMAT,
    ));

    // Re-initializing the device must clear in-flight debt immediately.
    assert!(first.renderer.can_present_frame());
    assert!(!first.renderer.is_waiting_for_frame_flight());

    // Draining the retired first device (including its trailing present CB)
    // must not fire a stale wake.
    first.queue.submit(std::iter::empty());
    drop(first.device.poll(wgpu::PollType::wait_indefinitely()));
    assert_eq!(wake.count.load(Ordering::Acquire), 0);

    // The preserved bound and callback still govern the replacement device.
    autoreleasepool(|_| {
        let frame = acquire_ready(&second.surface);
        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        submit_serial_gpu_delay(&second.device, &second.queue, SERIAL_SIN_ITERS);
        first
            .renderer
            .render_surface_texture(&frame, &view, WIDTH, HEIGHT)
            .expect("replacement device frame should render");
        first.renderer.present(frame);
    });
    assert!(!first.renderer.can_present_frame());
    assert_eq!(wake.wait_for(1, WAIT_TIMEOUT), 1);
    assert!(first.renderer.can_present_frame());
}

fn drain_and_read_kept_pixel(fixture: &MetalSurfaceFixture, target_index: u32) -> [u8; 4] {
    fixture.queue.submit(std::iter::empty());
    drop(fixture.device.poll(wgpu::PollType::wait_indefinitely()));
    reacquire_kept_pixel(fixture, target_index, 8).expect("Metal drawable should come back kept")
}

#[test]
fn metal_present_preserves_uninitialized_clear_and_pending_write_texture() {
    let _lock = support::gpu_test_lock();

    // 1. Pending `queue.write_texture` without `queue.submit` must flush on present.
    let write_fixture = MetalSurfaceFixture::new();
    let green_bgra: [u8; 4] = [0, 255, 0, 255];
    let payload: Vec<u8> = green_bgra
        .iter()
        .copied()
        .cycle()
        .take((WIDTH * HEIGHT * 4) as usize)
        .collect();
    let write_id = autoreleasepool(|_| {
        let frame = acquire_ready(&write_fixture.surface);
        let id = frame.image().expect("Metal drawable image").index;
        write_fixture.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &frame.texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &payload,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(WIDTH * 4),
                rows_per_image: Some(HEIGHT),
            },
            wgpu::Extent3d {
                width: WIDTH,
                height: HEIGHT,
                depth_or_array_layers: 1,
            },
        );
        write_fixture.queue.present(frame);
        id
    });
    assert_eq!(
        drain_and_read_kept_pixel(&write_fixture, write_id),
        green_bgra,
        "queue.write_texture to a surface texture must flush before Metal present"
    );

    // 2. Untouched uninitialized surface texture must still clear on present.
    let clear_fixture = MetalSurfaceFixture::new();
    let clear_id = autoreleasepool(|_| {
        let frame = acquire_ready(&clear_fixture.surface);
        let id = frame.image().expect("Metal drawable image").index;
        clear_fixture.queue.present(frame);
        id
    });
    assert_eq!(
        drain_and_read_kept_pixel(&clear_fixture, clear_id),
        [0, 0, 0, 0],
        "untouched Metal surface texture must still clear on present"
    );

    // 3. Normal rendered frame presents intact without the no-op transition submit.
    let render_fixture = MetalSurfaceFixture::new();
    let clear = wgpu::Color {
        r: 40.0 / 255.0,
        g: 120.0 / 255.0,
        b: 210.0 / 255.0,
        a: 1.0,
    };
    let render_id = autoreleasepool(|_| {
        let frame = acquire_ready(&render_fixture.surface);
        let id = frame.image().expect("Metal drawable image").index;
        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        cranpose_render_wgpu::clear_to_background(
            &render_fixture.device,
            &render_fixture.queue,
            &view,
            clear,
        );
        render_fixture.queue.present(frame);
        id
    });
    assert_eq!(
        drain_and_read_kept_pixel(&render_fixture, render_id),
        [210, 120, 40, 255],
        "rendered Metal surface frame must preserve its pixels"
    );
}

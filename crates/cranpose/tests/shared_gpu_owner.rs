use std::{
    sync::{
        Arc, Barrier,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use cranpose::{AppSettings, GpuContext, GuestView, ProcessGpuOwner, prelude::*};
use cranpose_render_wgpu::pipeline_disk_cache::{
    precompiled_modules_created, runtime_modules_created,
};
use cranpose_ui_graphics::{Color, RUNTIME_SHADER_PRELUDE_WGSL, RenderEffect, RuntimeShader};

static OWNER: ProcessGpuOwner<u8> = ProcessGpuOwner::new();

fn open_context() -> Option<GpuContext> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        compatible_surface: None,
        force_fallback_adapter: false,
        apply_limit_buckets: false,
    }))
    .ok()?;
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("shared gpu owner test"),
        required_features: cranpose_render_wgpu::optional_device_features(&adapter),
        ..Default::default()
    }))
    .ok()?;
    Some(GpuContext {
        instance,
        adapter,
        device: Arc::new(device),
        queue: Arc::new(queue),
    })
}

fn render_guest_shader(gpu: &GpuContext, source: &'static str) {
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let mut guest = GuestView::new(
        &AppSettings::default(),
        gpu,
        format,
        32,
        32,
        1.0,
        move || {
            let shader = RuntimeShader::new(source);
            Box(
                Modifier::empty()
                    .fill_max_size()
                    .graphics_layer(move || GraphicsLayer {
                        render_effect: Some(RenderEffect::runtime_shader(shader.clone())),
                        ..Default::default()
                    })
                    .background(Color(0.3, 0.5, 0.8, 1.0)),
                BoxSpec::default(),
                || {},
            );
        },
    )
    .expect("guest view init");
    let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("shared gpu target"),
        size: wgpu::Extent3d {
            width: 32,
            height: 32,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    // As a host does: the pipelines of the first frame build in the background
    // and end with the view, which wants frames until it drew with them.
    let deadline = Instant::now() + Duration::from_secs(30);
    guest.draw(&texture, &view).expect("guest view draw");
    while guest.frame_schedule().needs_frame {
        assert!(Instant::now() < deadline, "the view never came to rest");
        std::thread::sleep(Duration::from_millis(2));
        guest.draw(&texture, &view).expect("guest view draw");
    }
}

#[test]
fn process_gpu_owner_shares_one_device_recreates_on_loss_and_compiles_once() {
    let created = Arc::new(AtomicUsize::new(0));
    let barrier = Arc::new(Barrier::new(2));
    let acquire_once = |created: Arc<AtomicUsize>, barrier: Arc<Barrier>| {
        std::thread::spawn(move || {
            barrier.wait();
            OWNER.acquire(1, || {
                created.fetch_add(1, Ordering::AcqRel);
                open_context().ok_or(()).map(|ctx| (ctx, ()))
            })
        })
    };
    let t1 = acquire_once(Arc::clone(&created), Arc::clone(&barrier));
    let t2 = acquire_once(Arc::clone(&created), barrier);
    let (Ok((first, _)), Ok((second, _))) = (t1.join().unwrap(), t2.join().unwrap()) else {
        return;
    };
    assert_eq!(created.load(Ordering::Acquire), 1);
    assert!(Arc::ptr_eq(&first.device, &second.device));

    static SHADER: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    let source: &'static str = SHADER.get_or_init(|| {
        format!(
            "{RUNTIME_SHADER_PRELUDE_WGSL}
             // two-guest-hosts-shared-owner
             @fragment fn effect_fs(input: VertexOutput) -> @location(0) vec4<f32> {{
                 return vec4<f32>(0.9, 0.2, 0.4, 1.0);
             }}"
        )
    });
    let before = runtime_modules_created() + precompiled_modules_created();
    render_guest_shader(&first, source);
    let after_first = runtime_modules_created() + precompiled_modules_created();
    render_guest_shader(&second, source);
    let after_second = runtime_modules_created() + precompiled_modules_created();
    assert_eq!(after_first - before, 1);
    assert_eq!(after_second, after_first);

    OWNER.invalidate(&first.device);
    let (replacement, _) = OWNER
        .acquire(1, || {
            created.fetch_add(1, Ordering::AcqRel);
            open_context().ok_or(()).map(|ctx| (ctx, ()))
        })
        .expect("replacement device");
    assert_eq!(created.load(Ordering::Acquire), 2);
    assert!(!Arc::ptr_eq(&first.device, &replacement.device));

    // A second host reporting the earlier loss must keep the live replacement.
    OWNER.invalidate(&first.device);
    let (still_live, _) = OWNER
        .acquire(1, || -> Result<(GpuContext, ()), ()> {
            panic!("stale invalidation must not recreate a live device");
        })
        .expect("reuse live replacement");
    assert!(Arc::ptr_eq(&replacement.device, &still_live.device));
    OWNER.invalidate(&replacement.device);
}

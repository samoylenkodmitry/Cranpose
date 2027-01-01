use std::{
    sync::{
        Arc, Barrier, LazyLock,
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
// One for all tests, which run beside each other: Vulkan drivers can crash while two instances
// load them at once.
static INSTANCE: LazyLock<wgpu::Instance> =
    LazyLock::new(|| wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle()));

fn open_context() -> Option<GpuContext> {
    let adapter = pollster::block_on(INSTANCE.request_adapter(&wgpu::RequestAdapterOptions {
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
        instance: INSTANCE.clone(),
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

// Runs the test again in a process of its own. The numbers of shader modules count all tests of a
// process, and each renderer also builds the shaders that another test asked for.
#[expect(
    clippy::disallowed_methods,
    reason = "a private variable tells the test that it is alone"
)]
fn is_not_alone(test: &str) -> bool {
    const ALONE: &str = "CRANPOSE_TEST_COUNTS_MODULES";
    if std::env::var_os(ALONE).is_some() {
        return false;
    }
    let output = std::process::Command::new(std::env::current_exe().expect("test binary"))
        .args(["--exact", test, "--nocapture"])
        .env(ALONE, "1")
        .output()
        .expect("the test starts again");
    let text = String::from_utf8_lossy(&output.stdout);
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{test}:\n{text}\n{errors}");
    assert!(
        text.contains("1 passed"),
        "no test is named {test}:\n{text}"
    );
    true
}

#[test]
fn process_gpu_owner_shares_one_device_recreates_on_loss_and_compiles_once() {
    let name = "process_gpu_owner_shares_one_device_recreates_on_loss_and_compiles_once";
    if is_not_alone(&format!("shared_gpu_owner::{name}")) {
        return;
    }
    let created = Arc::new(AtomicUsize::new(0));
    let barrier = Arc::new(Barrier::new(2));
    let acquire_once = |created: Arc<AtomicUsize>, barrier: Arc<Barrier>| {
        std::thread::spawn(move || {
            barrier.wait();
            OWNER.acquire(1, || {
                created.fetch_add(1, Ordering::AcqRel);
                open_context().ok_or(())
            })
        })
    };
    let t1 = acquire_once(Arc::clone(&created), Arc::clone(&barrier));
    let t2 = acquire_once(Arc::clone(&created), barrier);
    let (Ok(first), Ok(second)) = (t1.join().unwrap(), t2.join().unwrap()) else {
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
    let replacement = OWNER
        .acquire(1, || {
            created.fetch_add(1, Ordering::AcqRel);
            open_context().ok_or(())
        })
        .expect("replacement device");
    assert_eq!(created.load(Ordering::Acquire), 2);
    assert!(!Arc::ptr_eq(&first.device, &replacement.device));

    // A second host reporting the earlier loss must keep the live replacement.
    OWNER.invalidate(&first.device);
    let still_live = OWNER
        .acquire(1, || -> Result<GpuContext, ()> {
            panic!("stale invalidation must not recreate a live device");
        })
        .expect("reuse live replacement");
    assert!(Arc::ptr_eq(&replacement.device, &still_live.device));
    OWNER.invalidate(&replacement.device);
}

// An owner that lives as long as the process, as that of an app does.
fn new_owner() -> &'static ProcessGpuOwner<u8> {
    Box::leak(Box::new(ProcessGpuOwner::new()))
}

// Opens the owner's device on a thread of its own, as an app does before its
// window comes, and returns once the opening began.
fn open_ahead(
    owner: &'static ProcessGpuOwner<u8>,
    open: impl FnOnce() -> Option<GpuContext> + Send + 'static,
) -> std::thread::JoinHandle<Option<GpuContext>> {
    let (began, begins) = std::sync::mpsc::channel();
    let opening = std::thread::spawn(move || {
        owner
            .acquire(1, || {
                began.send(()).expect("the test waits for the opening");
                open().ok_or(())
            })
            .ok()
    });
    begins.recv().expect("the owner asks for a device");
    opening
}

#[test]
fn a_window_takes_the_device_that_opens_ahead_of_it() {
    let owner = new_owner();
    let Some(gpu) = open_context() else {
        return;
    };
    let ahead = Arc::clone(&gpu.device);
    let opening = open_ahead(owner, move || Some(gpu));

    let window = owner
        .acquire(1, || -> Result<GpuContext, ()> {
            panic!("a window that comes during the opening waits for its device");
        })
        .expect("the device that opened ahead");
    assert!(
        Arc::ptr_eq(&window.device, &ahead),
        "the window draws with the device that opened ahead"
    );
    opening.join().expect("the opening ends");
    owner.invalidate(&ahead);
}

#[test]
fn a_device_that_no_window_took_serves_the_next_activity() {
    let owner = new_owner();
    // The activity finishes before its window comes: nobody waits.
    let Some(ahead) = open_ahead(owner, open_context)
        .join()
        .expect("the opening ends")
    else {
        return;
    };

    let next = owner
        .acquire(1, || -> Result<GpuContext, ()> {
            panic!("the next activity of the process opens no second device");
        })
        .expect("the device that opened ahead");
    assert!(
        Arc::ptr_eq(&next.device, &ahead.device),
        "both activities draw with one device"
    );
    owner.invalidate(&ahead.device);
}

#[test]
fn a_window_opens_the_device_that_an_opening_ahead_could_not() {
    let owner = new_owner();
    let Some(gpu) = open_context() else {
        return;
    };
    let own = Arc::clone(&gpu.device);
    let (fail, fails) = std::sync::mpsc::channel::<()>();
    let opening = open_ahead(owner, move || {
        fails.recv().expect("the window comes");
        None
    });
    let window = std::thread::spawn(move || owner.acquire(1, || Ok::<_, ()>(gpu)));
    fail.send(()).expect("the opening waits to fail");

    let window = window
        .join()
        .expect("the window's thread ends")
        .expect("a device");
    assert!(
        Arc::ptr_eq(&window.device, &own),
        "the window opens a device of its own"
    );
    assert!(
        opening.join().expect("the opening ends").is_none(),
        "the opening ahead failed"
    );
    owner.invalidate(&own);
}

#[test]
fn a_window_gets_another_device_in_place_of_a_valid_one_that_does_not_fit_it() {
    let owner = new_owner();
    let Some(ahead) = open_ahead(owner, open_context)
        .join()
        .expect("the opening ends")
    else {
        return;
    };

    // As on Android: the adapter of the open device has no format for the window.
    owner.invalidate(&ahead.device);
    let window = owner
        .acquire(1, || open_context().ok_or(()))
        .expect("a device for the window");
    assert!(ahead.device.is_valid(), "the first device is not lost");
    assert_ne!(
        window, ahead,
        "what was set up on the first device is set up again"
    );

    let keyboard = owner
        .acquire(1, || -> Result<GpuContext, ()> {
            panic!("the keyboard takes the device of the window");
        })
        .expect("the device of the window");
    assert_eq!(keyboard, window, "the process draws with one device again");
    owner.invalidate(&window.device);
}

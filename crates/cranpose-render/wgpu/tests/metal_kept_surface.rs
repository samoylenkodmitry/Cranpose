// End-to-end verification that Metal surfaces with `keep_presented_images(true)`
// repaint the full window (never leaving black pixels around partial-damage
// rects) both when CoreAnimation drops and recreates zeroed back-buffers and
// when the host invalidates kept images on return from occlusion.
#![expect(unsafe_code, reason = "creates a CAMetalLayer and hands it to wgpu")]

use std::{ffi::c_void, sync::Arc};

use cranpose_render_common::{
    Renderer,
    graph::{LayerNode, ProjectiveTransform, RenderNode},
};
use cranpose_render_wgpu::{GpuTarget, WgpuRenderer, presentable_root_usages};
use cranpose_ui_graphics::{Color, GraphicsLayer, Rect, RenderEffect};
use objc2::{
    encode::{Encode, Encoding, RefEncode},
    msg_send,
    rc::{Retained, autoreleasepool},
    runtime::{AnyClass, AnyObject},
};

use crate::{shared_test_support, support};

const WIDTH: u32 = 64;
const HEIGHT: u32 = 64;
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Bgra8Unorm;

#[repr(C)]
#[derive(Clone, Copy)]
struct CgSize {
    width: f64,
    height: f64,
}

// SAFETY: `CgSize` matches CoreGraphics's C struct `CGSize { double width; double height; }` on 64-bit macOS.
unsafe impl Encode for CgSize {
    const ENCODING: Encoding = Encoding::Struct("CGSize", &[f64::ENCODING, f64::ENCODING]);
}

// SAFETY: `CgSize` is `#[repr(C)]` with a valid pointer encoding matching `CGSize*`.
unsafe impl RefEncode for CgSize {
    const ENCODING_REF: Encoding = Encoding::Pointer(&Self::ENCODING);
}

#[repr(C)]
#[derive(Clone, Copy)]
struct MtlUsize3 {
    x: usize,
    y: usize,
    z: usize,
}

// SAFETY: `MTLOrigin` and `MTLSize` are anonymous C structs of three `NSUInteger` fields (`{?=QQQ}`).
unsafe impl Encode for MtlUsize3 {
    const ENCODING: Encoding =
        Encoding::Struct("?", &[usize::ENCODING, usize::ENCODING, usize::ENCODING]);
}

pub(super) struct MetalTextureHandle(Retained<AnyObject>);

pub(super) struct MetalSurfaceFixture {
    // Dropped before `layer` so the surface never outlives its CAMetalLayer.
    pub(super) surface: wgpu::Surface<'static>,
    layer: Retained<AnyObject>,
    pub(super) device: Arc<wgpu::Device>,
    pub(super) queue: Arc<wgpu::Queue>,
    renderer: WgpuRenderer,
}

impl MetalSurfaceFixture {
    pub(super) fn new() -> Self {
        Self::new_with_usage(|_| {
            wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::COPY_DST
        })
    }

    fn new_with_usage(usage_for: impl FnOnce(wgpu::TextureUsages) -> wgpu::TextureUsages) -> Self {
        let layer_cls = AnyClass::get(c"CAMetalLayer").expect("CAMetalLayer class should exist");
        // SAFETY: `CAMetalLayer` responds to `+new` and returns a retained instance.
        let layer: Retained<AnyObject> = unsafe { msg_send![layer_cls, new] };
        let layer_ptr = Retained::as_ptr(&layer).cast_mut().cast::<c_void>();

        let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
        desc.backends = wgpu::Backends::METAL;
        let instance = wgpu::Instance::new(desc);
        // SAFETY: `layer` is retained in `MetalSurfaceFixture` and dropped after `surface`.
        let surface = unsafe {
            instance
                .create_surface_unsafe(wgpu::SurfaceTargetUnsafe::CoreAnimationLayer(layer_ptr))
                .expect("Metal surface should create from CAMetalLayer")
        };
        surface.keep_presented_images(true);

        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: Some(&surface),
            force_fallback_adapter: false,
            apply_limit_buckets: false,
        }))
        .expect("Metal adapter should be available");
        let (device, queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
                .expect("Metal device should open");
        let device = Arc::new(device);
        let queue = Arc::new(queue);

        let caps = surface.get_capabilities(&adapter);
        let config = wgpu::SurfaceConfiguration {
            usage: usage_for(caps.usages),
            format: FORMAT,
            width: WIDTH,
            height: HEIGHT,
            present_mode: wgpu::PresentMode::Fifo,
            desired_maximum_frame_latency: 2,
            alpha_mode: wgpu::CompositeAlphaMode::Opaque,
            color_space: wgpu::SurfaceColorSpace::Srgb,
            view_formats: Vec::new(),
        };
        surface.configure(&device, &config);

        let mut renderer = WgpuRenderer::new(&[support::TEST_FONT]);
        renderer.init_gpu(GpuTarget::on_adapter(
            &adapter,
            Arc::clone(&device),
            Arc::clone(&queue),
            FORMAT,
        ));

        Self {
            layer,
            surface,
            device,
            queue,
            renderer,
        }
    }

    // Retains the underlying `id<MTLTexture>` and drops wgpu's HAL guard before `present`.
    pub(super) fn retain_texture(texture: &wgpu::Texture) -> MetalTextureHandle {
        // SAFETY: `texture` is backed by Metal and live until `present`; the guard drops before return.
        let hal_texture = unsafe { texture.as_hal::<wgpu_hal::api::Metal>() }
            .expect("Metal texture HAL handle should be available");
        let ptr: *const AnyObject = std::ptr::from_ref(hal_texture.raw_handle()).cast();
        // SAFETY: `ptr` points to a live Objective-C `MTLTexture` owned by `hal_texture`.
        let retained =
            unsafe { Retained::retain(ptr.cast_mut()) }.expect("MTLTexture retain should succeed");
        MetalTextureHandle(retained)
    }

    // Reads pixel `(0, 0)` directly through `MTLCommandQueue` so `wgpu-core`'s
    // `PendingWrites` is never flushed after `queue.present`.
    pub(super) fn read_pixel_direct(&self, handle: &MetalTextureHandle) -> [u8; 4] {
        // SAFETY: `self.queue` is backed by Metal; retain the command queue and drop the HAL guard immediately.
        let raw_queue = {
            let hal_queue = unsafe { self.queue.as_hal::<wgpu_hal::api::Metal>() }
                .expect("Metal queue HAL handle should be available");
            let ptr: *const AnyObject = std::ptr::from_ref(hal_queue.as_raw()).cast();
            // SAFETY: `ptr` points to a live Objective-C `MTLCommandQueue` owned by `hal_queue`.
            unsafe { Retained::retain(ptr.cast_mut()) }
                .expect("MTLCommandQueue retain should succeed")
        };
        autoreleasepool(|_| {
            // SAFETY: `raw_queue` is a valid `MTLCommandQueue` whose `device` returns a retained `MTLDevice`.
            let device: Retained<AnyObject> = unsafe { msg_send![&*raw_queue, device] };
            // SAFETY: `MTLResourceStorageModeShared` (`0`) allocates a CPU-readable 256-byte buffer.
            let buffer: Retained<AnyObject> =
                unsafe { msg_send![&*device, newBufferWithLength: 256_usize, options: 0_usize] };
            // SAFETY: `commandBuffer` orders strictly behind every command buffer already committed by `present`.
            let cmd_buf: Retained<AnyObject> = unsafe { msg_send![&*raw_queue, commandBuffer] };
            // SAFETY: `cmd_buf` is uncommitted and creates a valid `MTLBlitCommandEncoder`.
            let blit: Retained<AnyObject> = unsafe { msg_send![&*cmd_buf, blitCommandEncoder] };
            let origin = MtlUsize3 { x: 0, y: 0, z: 0 };
            let size = MtlUsize3 { x: 1, y: 1, z: 1 };
            // SAFETY: `handle.0` is a live 64x64 BGRA8 texture; `buffer` holds 256 bytes (>= 4 bytes).
            unsafe {
                let (): () = msg_send![
                    &*blit,
                    copyFromTexture: &*handle.0,
                    sourceSlice: 0_usize,
                    sourceLevel: 0_usize,
                    sourceOrigin: origin,
                    sourceSize: size,
                    toBuffer: &*buffer,
                    destinationOffset: 0_usize,
                    destinationBytesPerRow: 256_usize,
                    destinationBytesPerImage: 256_usize
                ];
                let (): () = msg_send![&*blit, endEncoding];
                let (): () = msg_send![&*cmd_buf, commit];
                let (): () = msg_send![&*cmd_buf, waitUntilCompleted];
            }
            // SAFETY: `cmd_buf` completed and `buffer` is `MTLResourceStorageModeShared` with length 256.
            let contents: *const c_void = unsafe { msg_send![&*buffer, contents] };
            // SAFETY: `contents` points to at least 4 readable bytes written by the completed blit.
            unsafe { *contents.cast::<[u8; 4]>() }
        })
    }

    fn warm_up_kept(&mut self, frames: u32) -> bool {
        let mut saw_kept = false;
        for i in 0..frames {
            let color = if i % 2 == 0 {
                Color::from_rgb_u8(38, 98, 190)
            } else {
                Color::from_rgb_u8(30, 130, 80)
            };
            self.renderer.scene_mut().describe(&scene(color));
            let frame = acquire_ready(&self.surface);
            saw_kept |= frame.image().is_some_and(|image| image.kept);
            let view = frame
                .texture
                .create_view(&wgpu::TextureViewDescriptor::default());
            assert_eq!(
                self.renderer
                    .render_surface_texture(&frame, &view, WIDTH, HEIGHT)
                    .expect("warm-up frame should render"),
                cranpose_render_wgpu::PresentOutcome::Presented,
                "warm-up frame should present",
            );
            self.renderer.present(frame);
        }
        saw_kept
    }

    fn render_reference(&mut self, button_color: Color) -> Vec<u8> {
        self.renderer.scene_mut().describe(&scene(button_color));
        let (ref_tex, ref_view) = support::render_target(
            &self.device,
            WIDTH,
            HEIGHT,
            FORMAT,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        );
        assert_eq!(
            self.renderer
                .render(&ref_tex, &ref_view, WIDTH, HEIGHT)
                .expect("reference frame should render"),
            cranpose_render_wgpu::PresentOutcome::Presented,
            "reference frame should present",
        );
        support::read_texture(&self.device, &self.queue, &ref_tex)
    }
}

fn scene(button_color: Color) -> LayerNode {
    support::page_graph(
        WIDTH,
        HEIGHT,
        vec![
            support::solid_rect(
                Rect {
                    x: 0.0,
                    y: 0.0,
                    width: WIDTH as f32,
                    height: HEIGHT as f32,
                },
                Color::from_rgb_u8(34, 38, 47),
            ),
            support::solid_rect(
                Rect {
                    x: 8.0,
                    y: 8.0,
                    width: 16.0,
                    height: 16.0,
                },
                button_color,
            ),
        ],
    )
}

pub(super) fn acquire_ready(surface: &wgpu::Surface<'_>) -> wgpu::SurfaceTexture {
    match surface.get_current_texture() {
        wgpu::CurrentSurfaceTexture::Success(frame)
        | wgpu::CurrentSurfaceTexture::Suboptimal(frame) => frame,
        other => panic!("expected surface texture, got {other:?}"),
    }
}

fn clear_texture_black(device: &wgpu::Device, queue: &wgpu::Queue, texture: &wgpu::Texture) {
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    {
        let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("simulate-purged-drawable"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
    }
    queue.submit([encoder.finish()]);
}

fn bounce_layer_back_buffers(layer: &AnyObject) {
    // SAFETY: `layer` is a configured `CAMetalLayer` whose `device`, `setDrawableSize:`,
    // `nextDrawable`, `newCommandQueue`, `commandBuffer`, `presentDrawable:`, `commit`, and
    // `waitUntilCompleted` selectors follow the standard CoreAnimation/Metal signatures.
    unsafe {
        let device: *mut AnyObject = msg_send![layer, device];
        assert!(
            !device.is_null(),
            "configured CAMetalLayer must have a device"
        );
        let cmd_queue: Retained<AnyObject> = msg_send![device, newCommandQueue];
        let _: () = msg_send![
            layer,
            setDrawableSize: CgSize {
                width: (WIDTH + 2) as f64,
                height: HEIGHT as f64,
            }
        ];
        for _ in 0..3 {
            autoreleasepool(|_| {
                let drawable: *mut AnyObject = msg_send![layer, nextDrawable];
                assert!(!drawable.is_null(), "66x64 drawable should be acquired");
                let cb: *mut AnyObject = msg_send![&*cmd_queue, commandBuffer];
                let _: () = msg_send![cb, presentDrawable: drawable];
                let _: () = msg_send![cb, commit];
                let _: () = msg_send![cb, waitUntilCompleted];
            });
        }
        let _: () = msg_send![
            layer,
            setDrawableSize: CgSize {
                width: WIDTH as f64,
                height: HEIGHT as f64,
            }
        ];
    }
}

#[test]
fn reclaimed_and_forgotten_metal_drawables_repaint_whole_without_black_background() {
    let mut fixture = MetalSurfaceFixture::new();
    assert!(
        fixture.warm_up_kept(6),
        "steady Metal drawables should come back kept"
    );
    assert!(
        fixture
            .renderer
            .wait_for_background_pipelines(std::time::Duration::from_secs(5)),
        "shape pipeline should finish compiling before reference capture"
    );

    let target_button = Color::from_rgb_u8(150, 60, 60);
    let reference_pixels = fixture.render_reference(target_button);

    // CoreAnimation drops and recreates the layer's back-buffers while the
    // wgpu surface stays configured: a button-only damage change must repaint
    // the entire drawable instead of leaving the untouched background black.
    fixture
        .device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("device poll should succeed");
    bounce_layer_back_buffers(&fixture.layer);

    let frame = acquire_ready(&fixture.surface);
    let image = frame
        .image()
        .expect("Metal surface frame should carry image metadata");
    assert!(
        !image.kept,
        "recreated Metal drawable must report kept == false even if macOS reuses its IOSurfaceID"
    );
    let view = frame
        .texture
        .create_view(&wgpu::TextureViewDescriptor::default());
    assert_eq!(
        fixture
            .renderer
            .render_surface_texture(&frame, &view, WIDTH, HEIGHT)
            .expect("post-reclaim frame should render"),
        cranpose_render_wgpu::PresentOutcome::Presented,
        "post-reclaim frame should present",
    );
    assert_eq!(
        support::read_texture(&fixture.device, &fixture.queue, &frame.texture),
        reference_pixels,
        "post-reclaim Metal frame must match full reference without black regions"
    );
    fixture.renderer.present(frame);

    // Re-warm to `kept == true`, then call `forget_presented_images()` as
    // desktop and iOS do on `Occluded(false)`.
    assert!(fixture.warm_up_kept(4));
    fixture.surface.forget_presented_images();
    fixture.renderer.scene_mut().describe(&scene(target_button));
    let frame = acquire_ready(&fixture.surface);
    let image = frame
        .image()
        .expect("Metal surface frame should carry image metadata");
    assert!(
        !image.kept,
        "forget_presented_images() must make the next acquired frame report kept == false"
    );
    clear_texture_black(&fixture.device, &fixture.queue, &frame.texture);
    let view = frame
        .texture
        .create_view(&wgpu::TextureViewDescriptor::default());
    assert_eq!(
        fixture
            .renderer
            .render_surface_texture(&frame, &view, WIDTH, HEIGHT)
            .expect("post-forget frame should render"),
        cranpose_render_wgpu::PresentOutcome::Presented,
        "post-forget frame should present",
    );
    assert_eq!(
        support::read_texture(&fixture.device, &fixture.queue, &frame.texture),
        reference_pixels,
        "post-forget frame must repaint the full window over a black drawable"
    );
    fixture.renderer.present(frame);
}

// A drawable that a layer makes late comes with the picture presented last.
#[test]
fn a_late_metal_drawable_takes_the_picture_presented_last() {
    let mut fixture = MetalSurfaceFixture::new();
    let mut last: Option<(u32, Vec<u8>)> = None;
    let mut held = None;
    for red in (0..=240).step_by(20) {
        let frame = acquire_ready(&fixture.surface);
        let image = frame.image().expect("a Metal image has a number");
        assert!(image.copies);
        let picture = support::read_texture(&fixture.device, &fixture.queue, &frame.texture);
        match &last {
            Some((index, shown)) if !image.kept => {
                assert_eq!(image.copy_of, Some(*index));
                assert!(picture == *shown, "the late drawable holds another picture");
                return;
            }
            _ => assert_eq!(image.copy_of, None),
        }
        fixture
            .renderer
            .scene_mut()
            .describe(&scene(Color::from_rgb_u8(red, 60, 60)));
        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        assert_eq!(
            fixture
                .renderer
                .render_surface_texture(&frame, &view, WIDTH, HEIGHT)
                .expect("the frame should render"),
            cranpose_render_wgpu::PresentOutcome::Presented,
        );
        let drawn = support::read_texture(&fixture.device, &fixture.queue, &frame.texture);
        last = Some((image.index, drawn));
        fixture.renderer.present(frame);
        // The layer has to hand out another drawable than this one.
        // SAFETY: the layer is a configured `CAMetalLayer`; `nextDrawable` returns an autoreleased drawable.
        held = autoreleasepool(|_| -> Option<Retained<AnyObject>> {
            unsafe { msg_send![&*fixture.layer, nextDrawable] }
        });
        assert!(held.is_some());
    }
    drop(held);
    panic!("the layer made no drawable late");
}

fn backdrop_scene(left_color: Color) -> LayerNode {
    support::page_graph(
        WIDTH,
        HEIGHT,
        vec![
            support::solid_rect(
                Rect {
                    x: 0.0,
                    y: 0.0,
                    width: WIDTH as f32,
                    height: HEIGHT as f32,
                },
                Color::from_rgb_u8(34, 82, 168),
            ),
            support::solid_rect(
                Rect {
                    x: 0.0,
                    y: 0.0,
                    width: 32.0,
                    height: HEIGHT as f32,
                },
                left_color,
            ),
            RenderNode::Layer(Box::new(shared_test_support::layer_node(
                Rect {
                    x: 0.0,
                    y: 0.0,
                    width: 40.0,
                    height: 40.0,
                },
                ProjectiveTransform::translation(12.0, 12.0),
                GraphicsLayer {
                    backdrop_effect: Some(RenderEffect::blur(4.0)),
                    clip: true,
                    ..GraphicsLayer::default()
                },
                vec![support::solid_rect(
                    Rect {
                        x: 0.0,
                        y: 0.0,
                        width: 40.0,
                        height: 40.0,
                    },
                    Color::from_rgba_u8(255, 255, 255, 40),
                )],
            ))),
        ],
    )
}

fn render_backdrop_drawable(
    fixture: &mut MetalSurfaceFixture,
    warm: &LayerNode,
    target: &LayerNode,
) -> (Vec<u8>, u32) {
    // Wait until the shape and blur pipelines finish compiling on a different
    // backdrop color so the measured drawable frame runs with a cold backdrop read.
    fixture.renderer.scene_mut().describe(warm);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        fixture
            .renderer
            .capture_frame(WIDTH, HEIGHT)
            .expect("pipeline warm-up capture should succeed");
        if !fixture.renderer.awaits_pipelines() {
            drop(fixture.device.poll(wgpu::PollType::wait_indefinitely()));
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "Metal backdrop test pipelines never finished compiling"
        );
        std::thread::yield_now();
    }
    fixture.renderer.scene_mut().describe(target);
    let frame = acquire_ready(&fixture.surface);
    let view = frame
        .texture
        .create_view(&wgpu::TextureViewDescriptor::default());
    assert_eq!(
        fixture
            .renderer
            .render_surface_texture(&frame, &view, WIDTH, HEIGHT)
            .expect("Metal backdrop frame should render"),
        cranpose_render_wgpu::PresentOutcome::Presented,
        "Metal backdrop frame should present"
    );
    let passes = fixture
        .renderer
        .last_frame_stats()
        .expect("frame stats")
        .pass_count;
    let pixels = support::read_texture(&fixture.device, &fixture.queue, &frame.texture);
    assert_eq!(
        fixture.renderer.device_error_count_for_tests(),
        0,
        "Metal backdrop frame must produce no device errors"
    );
    fixture.renderer.present(frame);
    (pixels, passes)
}

#[test]
fn metal_surface_with_backdrop_renders_directly_into_drawable() {
    let mut direct = MetalSurfaceFixture::new_with_usage(|supported| {
        assert!(
            supported.contains(wgpu::TextureUsages::TEXTURE_BINDING),
            "Metal surfaces clear framebufferOnly for extra usages and must expose TEXTURE_BINDING: {supported:?}"
        );
        presentable_root_usages(supported)
    });
    let mut reference = MetalSurfaceFixture::new();
    let warm = backdrop_scene(Color::from_rgb_u8(16, 140, 96));
    let target = backdrop_scene(Color::from_rgb_u8(212, 92, 54));
    let (direct_pixels, direct_passes) = render_backdrop_drawable(&mut direct, &warm, &target);
    let (ref_pixels, ref_passes) = render_backdrop_drawable(&mut reference, &warm, &target);
    let unique_colors: std::collections::BTreeSet<[u8; 4]> =
        direct_pixels.as_chunks::<4>().0.iter().copied().collect();
    assert!(
        unique_colors.len() > 8,
        "backdrop blur must sample across the vertical color edge (unique_colors={})",
        unique_colors.len()
    );
    assert_eq!(
        direct_pixels, ref_pixels,
        "direct Metal backdrop drawable must match converted offscreen capture byte for byte"
    );
    assert_eq!(
        direct_passes + 1,
        ref_passes,
        "direct Metal backdrop root must drop the output conversion pass (direct={direct_passes} ref={ref_passes})"
    );
}

pub(crate) mod command_buffer_counter {
    use std::sync::{
        Mutex, MutexGuard, PoisonError,
        atomic::{AtomicPtr, AtomicUsize, Ordering},
    };

    use objc2::{
        runtime::{AnyObject, Imp, Method, Sel},
        sel,
    };

    type FactoryFn = unsafe extern "C-unwind" fn(*mut AnyObject, Sel) -> *mut AnyObject;

    static HOOK_LOCK: Mutex<()> = Mutex::new(());
    static TARGET_QUEUE: AtomicPtr<AnyObject> = AtomicPtr::new(std::ptr::null_mut());
    static CREATED: AtomicUsize = AtomicUsize::new(0);
    static ORIG_UNRET: AtomicPtr<std::ffi::c_void> = AtomicPtr::new(std::ptr::null_mut());
    static ORIG_RET: AtomicPtr<std::ffi::c_void> = AtomicPtr::new(std::ptr::null_mut());

    // SAFETY: signature matches Objective-C's zero-argument command-buffer factory selectors.
    unsafe extern "C-unwind" fn count_unret(this: *mut AnyObject, cmd: Sel) -> *mut AnyObject {
        dispatch(this, cmd, &ORIG_UNRET)
    }

    // SAFETY: signature matches Objective-C's zero-argument command-buffer factory selectors.
    unsafe extern "C-unwind" fn count_ret(this: *mut AnyObject, cmd: Sel) -> *mut AnyObject {
        dispatch(this, cmd, &ORIG_RET)
    }

    fn dispatch(
        this: *mut AnyObject,
        cmd: Sel,
        slot: &AtomicPtr<std::ffi::c_void>,
    ) -> *mut AnyObject {
        if this == TARGET_QUEUE.load(Ordering::Acquire) {
            CREATED.fetch_add(1, Ordering::Relaxed);
        }
        // SAFETY: `attach` stores the live original `Imp` before replacing the method implementation.
        let orig: FactoryFn = unsafe { std::mem::transmute(slot.load(Ordering::Acquire)) };
        // SAFETY: forwards the untouched Objective-C receiver and selector to the original `Imp`.
        unsafe { orig(this, cmd) }
    }

    pub(crate) struct QueueCounter {
        _lock: MutexGuard<'static, ()>,
        unret_method: *const Method,
        ret_method: *const Method,
    }

    impl QueueCounter {
        pub(crate) fn attach(queue: &wgpu::Queue) -> Self {
            let lock = HOOK_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
            // SAFETY: `queue` is backed by Metal on macOS and the raw pointer is read only under the guard.
            let queue_ptr = unsafe { queue.as_hal::<wgpu_hal::api::Metal>() }
                .map(|hal_queue| {
                    std::ptr::from_ref(hal_queue.as_raw())
                        .cast::<AnyObject>()
                        .cast_mut()
                })
                .expect("Metal backend queue");
            // SAFETY: `queue_ptr` refers to the caller's live Objective-C `MTLCommandQueue`.
            let cls = unsafe { (*queue_ptr).class() };
            let unret_method = cls
                .instance_method(sel!(commandBufferWithUnretainedReferences))
                .expect("commandBufferWithUnretainedReferences method");
            let ret_method = cls
                .instance_method(sel!(commandBuffer))
                .expect("commandBuffer method");
            // SAFETY: `HOOK_LOCK` serializes installation; original `Imp` values publish before swapping and restore on drop.
            unsafe {
                ORIG_UNRET.store(
                    unret_method.implementation() as *mut std::ffi::c_void,
                    Ordering::Release,
                );
                ORIG_RET.store(
                    ret_method.implementation() as *mut std::ffi::c_void,
                    Ordering::Release,
                );
                let _: Imp = unret_method
                    .set_implementation(std::mem::transmute::<FactoryFn, Imp>(count_unret));
                let _: Imp =
                    ret_method.set_implementation(std::mem::transmute::<FactoryFn, Imp>(count_ret));
            }
            CREATED.store(0, Ordering::Release);
            TARGET_QUEUE.store(queue_ptr, Ordering::Release);
            Self {
                _lock: lock,
                unret_method,
                ret_method,
            }
        }

        pub(crate) fn count(&self) -> usize {
            CREATED.load(Ordering::Acquire)
        }
    }

    impl Drop for QueueCounter {
        fn drop(&mut self) {
            TARGET_QUEUE.store(std::ptr::null_mut(), Ordering::Release);
            // SAFETY: restores the original `Imp` pointers captured in `attach` under `HOOK_LOCK`.
            unsafe {
                let unret: Imp = std::mem::transmute(ORIG_UNRET.load(Ordering::Acquire));
                let ret: Imp = std::mem::transmute(ORIG_RET.load(Ordering::Acquire));
                let _: Imp = (*self.unret_method).set_implementation(unret);
                let _: Imp = (*self.ret_method).set_implementation(ret);
            }
        }
    }
}

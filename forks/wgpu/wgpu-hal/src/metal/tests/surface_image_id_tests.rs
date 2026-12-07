use alloc::vec::Vec;
use std::collections::HashSet;

use objc2_core_foundation::CGSize;
use objc2_metal::{MTLCommandBuffer as _, MTLCommandQueue as _, MTLPurgeableState, MTLResource as _};
use objc2_quartz_core::CAMetalLayer;

use crate::metal::{Device, Fence, Instance, Queue, Surface};
use crate::{
    Adapter as _, CommandEncoder as _, Device as _, DynSurfaceTexture as _, Instance as _,
    InstanceDescriptor, Queue as _, Surface as _,
};

fn metal_surface_fixture() -> (Device, Queue, Fence, Surface) {
    let instance = unsafe {
        Instance::init(&InstanceDescriptor {
            name: "surface-image-id-test",
            flags: wgt::InstanceFlags::empty(),
            memory_budget_thresholds: Default::default(),
            backend_options: Default::default(),
            telemetry: None,
            display: None,
        })
    }
    .expect("Metal instance should initialize");

    let exposed = unsafe { instance.enumerate_adapters(None) }
        .into_iter()
        .next()
        .expect("Metal host should expose an adapter");

    let open = unsafe {
        exposed.adapter.open(
            wgt::Features::empty(),
            &wgt::Limits::default(),
            &wgt::MemoryHints::default(),
        )
    }
    .expect("Metal device should open");

    let fence = unsafe { open.device.create_fence() }.expect("Metal fence should create");
    let layer = CAMetalLayer::new();
    let surface = Surface::new(layer);

    let config = crate::SurfaceConfiguration {
        maximum_frame_latency: 2,
        present_mode: wgt::PresentMode::Fifo,
        composite_alpha_mode: wgt::CompositeAlphaMode::Opaque,
        format: wgt::TextureFormat::Bgra8Unorm,
        extent: wgt::Extent3d {
            width: 64,
            height: 64,
            depth_or_array_layers: 1,
        },
        usage: wgt::TextureUses::COLOR_TARGET | wgt::TextureUses::COPY_SRC,
        view_formats: Vec::new(),
        color_space: wgt::SurfaceColorSpace::Srgb,
        keep_presented: true,
    };
    unsafe { surface.configure(&open.device, &config) }.expect("Metal surface should configure");
    (open.device, open.queue, fence, surface)
}

#[test]
fn reclaimed_back_buffers_get_fresh_image_ids() {
    let (device, queue, fence, surface) = metal_surface_fixture();

    let mut before_reclaim = HashSet::new();
    let mut saw_reuse = false;
    for _ in 0..6 {
        objc2::rc::autoreleasepool(|_| {
            let acquired = unsafe { surface.acquire_texture(None, &fence) }
                .expect("initial drawable acquisition should succeed");
            let id = acquired
                .texture
                .image_id()
                .expect("Metal drawable should carry an image_id");
            if !before_reclaim.insert(id) {
                saw_reuse = true;
            }
            unsafe { queue.present(&surface, acquired.texture, &[]) }.expect("present should succeed");
        });
    }
    assert!(
        saw_reuse,
        "cycling a CAMetalLayer pool should reuse a live non-volatile drawable ID"
    );

    // Wait for presented drawables to finish so CoreAnimation can drop every
    // slot, then acquire all 3 slots at a different drawableSize and restore
    // 64x64 without reconfiguring the wgpu surface so CAMetalLayer deallocates
    // and recreates every IOSurface-backed drawable in the pool.
    let mut encoder = unsafe {
        device.create_command_encoder(&crate::CommandEncoderDescriptor {
            label: Some("reclaim-drain"),
            queue: &queue,
        })
    }
    .expect("Metal encoder should create");
    unsafe {
        encoder
            .begin_encoding(Some("reclaim-drain"))
            .expect("begin encoding");
        let cmd = encoder.end_encoding().expect("end encoding");
        queue
            .submit(&[&cmd], &[], (&fence, 1))
            .expect("submit drain");
        device
            .wait(&fence, 1, Some(std::time::Duration::from_secs(5)))
            .expect("wait drain");
    }
    drop(encoder);

    {
        let layer = surface.render_layer().lock();
        layer.setDrawableSize(CGSize::new(66.0, 64.0));
        // Present 3 drawables at 66x64 so CAMetalLayer cycles through its
        // entire 3-slot pool (including the front buffer) and deallocates
        // every prior 64x64 MTLTexture and IOSurface.
        for _ in 0..3 {
            objc2::rc::autoreleasepool(|_| {
                let drawable = layer.nextDrawable().expect("66x64 drawable");
                let cb = queue
                    .shared
                    .raw
                    .commandBuffer()
                    .expect("command buffer");
                cb.presentDrawable(objc2::runtime::ProtocolObject::from_ref(&*drawable));
                cb.commit();
                cb.waitUntilCompleted();
            });
        }
        layer.setDrawableSize(CGSize::new(64.0, 64.0));
    }

    for _ in 0..3 {
        objc2::rc::autoreleasepool(|_| {
            let acquired = unsafe { surface.acquire_texture(None, &fence) }
                .expect("post-reclaim drawable acquisition should succeed");
            let id = acquired
                .texture
                .image_id()
                .expect("recreated Metal drawable should carry an image_id");
            assert!(
                !before_reclaim.contains(&id),
                "recreated back-buffer must not alias a pre-reclaim image_id ({id})"
            );
            unsafe { queue.present(&surface, acquired.texture, &[]) }.expect("present should succeed");
        });
    }

    unsafe {
        surface.unconfigure(&device);
        device.destroy_fence(fence);
    }
}

#[test]
fn purged_or_volatile_drawable_gets_fresh_image_id() {
    let (device, queue, fence, surface) = metal_surface_fixture();

    let first = unsafe { surface.acquire_texture(None, &fence) }
        .expect("first drawable acquisition should succeed");
    let first_id = first
        .texture
        .image_id()
        .expect("Metal drawable should carry an image_id");

    // Simulate OS purging the underlying storage while keeping the MTLTexture
    // object alive in the layer pool.
    let _ = first
        .texture
        .texture
        .raw
        .setPurgeableState(MTLPurgeableState::Empty);
    unsafe { queue.present(&surface, first.texture, &[]) }.expect("present should succeed");

    let mut saw_empty = false;
    for _ in 0..4 {
        let next = unsafe { surface.acquire_texture(None, &fence) }
            .expect("acquisition after purge should succeed");
        let state = next
            .texture
            .texture
            .raw
            .setPurgeableState(MTLPurgeableState::KeepCurrent);
        let id = next
            .texture
            .image_id()
            .expect("Metal drawable should carry an image_id");
        if state == MTLPurgeableState::Empty {
            saw_empty = true;
            assert_ne!(
                id, first_id,
                "a purged (Empty) drawable must never reuse its prior image_id"
            );
            // Restore NonVolatile: the first NonVolatile acquisition after being
            // Empty must still get a fresh ID before stabilizing on reuse.
            let _ = next
                .texture
                .texture
                .raw
                .setPurgeableState(MTLPurgeableState::NonVolatile);
            unsafe { queue.present(&surface, next.texture, &[]) }.expect("present should succeed");

            for _ in 0..4 {
                let again = unsafe { surface.acquire_texture(None, &fence) }
                    .expect("acquisition after NonVolatile restore should succeed");
                let again_id = again.texture.image_id().unwrap();
                assert_ne!(
                    again_id, first_id,
                    "restored drawable must not alias its pre-purge image_id"
                );
                assert_ne!(
                    again_id, id,
                    "restored drawable must not alias the Empty acquisition's image_id"
                );
                unsafe { queue.present(&surface, again.texture, &[]) }.expect("present should succeed");
            }
            break;
        }
        unsafe { queue.present(&surface, next.texture, &[]) }.expect("present should succeed");
    }
    assert!(saw_empty, "test should re-acquire the drawable marked Empty");

    unsafe {
        surface.unconfigure(&device);
        device.destroy_fence(fence);
    }
}

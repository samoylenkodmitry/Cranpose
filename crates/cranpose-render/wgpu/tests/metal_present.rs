use objc2::rc::autoreleasepool;

use crate::{
    metal_kept_surface::{MetalSurfaceFixture, acquire_ready},
    support,
};

const WIDTH: u32 = 64;
const HEIGHT: u32 = 64;
const RED_BGRA: [u8; 4] = [0, 0, 255, 255];
const GREEN_BGRA: [u8; 4] = [0, 255, 0, 255];
const RED_CLEAR: wgpu::Color = wgpu::Color {
    r: 1.0,
    g: 0.0,
    b: 0.0,
    a: 1.0,
};

fn fill_solid_bgra(pixel: [u8; 4]) -> Vec<u8> {
    pixel
        .iter()
        .copied()
        .cycle()
        .take((WIDTH * HEIGHT * 4) as usize)
        .collect()
}

fn clear_surface_frame(
    fixture: &MetalSurfaceFixture,
    frame: &wgpu::SurfaceTexture,
    color: wgpu::Color,
) {
    let view = frame
        .texture
        .create_view(&wgpu::TextureViewDescriptor::default());
    cranpose_render_wgpu::clear_to_background(&fixture.device, &fixture.queue, &view, color);
}

#[test]
fn metal_present_flushes_pending_write_texture_without_later_submit() {
    let _lock = support::gpu_test_lock();
    let fixture = MetalSurfaceFixture::new();
    let payload = fill_solid_bgra(GREEN_BGRA);

    // Initialize and seed the drawable with red so `needs_clear` is false and
    // an unflushed `write_texture` leaves stale red pixels behind.
    let presented = autoreleasepool(|_| {
        let frame = acquire_ready(&fixture.surface);
        let handle = MetalSurfaceFixture::retain_texture(&frame.texture);
        clear_surface_frame(&fixture, &frame, RED_CLEAR);
        fixture.queue.write_texture(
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
        fixture.queue.present(frame);
        handle
    });

    assert_eq!(
        fixture.read_pixel_direct(&presented),
        GREEN_BGRA,
        "queue.write_texture to a surface texture must flush during Metal present before any later wgpu submit"
    );
}

#[test]
fn metal_present_clears_untouched_uninitialized_surface_without_later_submit() {
    let _lock = support::gpu_test_lock();
    let fixture = MetalSurfaceFixture::new();
    fixture.surface.keep_presented_images(false);

    // Paint every drawable in the swapchain ring red so a recycled acquisition
    // carries non-zero contents while wgpu marks it uninitialized.
    for _ in 0..4 {
        autoreleasepool(|_| {
            let frame = acquire_ready(&fixture.surface);
            clear_surface_frame(&fixture, &frame, RED_CLEAR);
            fixture.queue.present(frame);
        });
    }

    let mut checked_recycled_red = false;
    for _ in 0..8 {
        let (started_red, presented) = autoreleasepool(|_| {
            let frame = acquire_ready(&fixture.surface);
            let handle = MetalSurfaceFixture::retain_texture(&frame.texture);
            let before = fixture.read_pixel_direct(&handle);
            fixture.queue.present(frame);
            (before == RED_BGRA, handle)
        });
        assert_eq!(
            fixture.read_pixel_direct(&presented),
            [0, 0, 0, 0],
            "untouched uninitialized Metal surface texture must clear during present before any later wgpu submit"
        );
        if started_red {
            checked_recycled_red = true;
            break;
        }
    }
    assert!(
        checked_recycled_red,
        "expected CoreAnimation to recycle at least one pre-painted red drawable"
    );
}

#[test]
fn metal_present_preserves_rendered_frame_without_later_submit() {
    let _lock = support::gpu_test_lock();
    let fixture = MetalSurfaceFixture::new();
    let clear = wgpu::Color {
        r: 40.0 / 255.0,
        g: 120.0 / 255.0,
        b: 210.0 / 255.0,
        a: 1.0,
    };

    let presented = autoreleasepool(|_| {
        let frame = acquire_ready(&fixture.surface);
        let handle = MetalSurfaceFixture::retain_texture(&frame.texture);
        clear_surface_frame(&fixture, &frame, clear);
        fixture.queue.present(frame);
        handle
    });

    assert_eq!(
        fixture.read_pixel_direct(&presented),
        [210, 120, 40, 255],
        "rendered Metal surface frame must preserve its pixels without the empty transition submit"
    );
}

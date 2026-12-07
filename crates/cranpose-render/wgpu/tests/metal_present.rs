use objc2::rc::autoreleasepool;

use crate::{
    metal_kept_surface::{MetalSurfaceFixture, acquire_ready},
    support,
};

const WIDTH: u32 = 64;
const HEIGHT: u32 = 64;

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

// A headset's GLES session hands the app GL texture names that the runtime keeps. The test makes
// the session's kind of context on Mesa's display without a window system (`EGL_PLATFORM` names
// it) and imports a texture of that context as a headset's swapchain image is imported.
#![expect(
    unsafe_code,
    reason = "reads the GL name of a texture through wgpu's GL backend"
)]

use super::GlContext;

// One row of 64 pixels fills a row of a copy to a buffer, which needs no padding.
const WIDTH: u32 = 64;
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

#[test]
fn a_gles_swapchain_image_imports_as_a_texture_that_draws_into_the_image() {
    let gl = GlContext::new().expect("this test needs EGL with GLES 3");
    let gpu = gl.gpu().expect("a wgpu device on the context");
    let usage = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC;
    // The runtime's image: a texture of the context, which keeps it.
    let image = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("runtime image"),
        size: wgpu::Extent3d {
            width: WIDTH,
            height: 1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        texture_binding_view_dimension: None,
        format: FORMAT,
        usage,
        view_formats: &[],
    });
    let wrapped = GlContext::wrap_image(&gpu.device, gl_name(&image), (WIDTH, 1), FORMAT, usage)
        .expect("the image imports");

    let mut encoder = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    let view = wrapped.create_view(&wgpu::TextureViewDescriptor::default());
    drop(encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: &view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color::RED),
                store: wgpu::StoreOp::Store,
            },
        })],
        ..Default::default()
    }));
    let staging = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("readback"),
        size: u64::from(WIDTH * 4),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    // The runtime reads its own image, which shows what the app drew into the imported one.
    encoder.copy_texture_to_buffer(
        image.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &staging,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(WIDTH * 4),
                rows_per_image: Some(1),
            },
        },
        image.size(),
    );
    gpu.queue.submit([encoder.finish()]);
    staging
        .slice(..)
        .map_async(wgpu::MapMode::Read, |mapped| mapped.expect("map"));
    gpu.device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("poll");
    let bytes = staging.slice(..).get_mapped_range().expect("mapped range");
    let (pixels, _) = bytes.as_chunks::<4>();
    assert!(
        pixels.iter().all(|pixel| *pixel == [255, 0, 0, 255]),
        "{:?}",
        &pixels[..2]
    );
}

// The GL name of `texture`, a texture of a GL device.
fn gl_name(texture: &wgpu::Texture) -> u32 {
    // SAFETY: the guard lives only while this function reads the name.
    let hal = unsafe { texture.as_hal::<wgpu::hal::api::Gles>() }.expect("a GL texture");
    match &hal.inner {
        wgpu::hal::gles::TextureInner::Texture { raw, .. } => raw.0.get(),
        _ => panic!("a texture without a GL texture name"),
    }
}

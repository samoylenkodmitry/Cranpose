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
fn a_gles_swapchain_image_imports_as_a_texture_that_writes_into_the_image() {
    let gl = GlContext::new().expect("this test needs EGL with GLES 3");
    let gpu = gl.gpu().expect("a wgpu device on the context");
    let usage = wgpu::TextureUsages::RENDER_ATTACHMENT
        | wgpu::TextureUsages::COPY_SRC
        | wgpu::TextureUsages::COPY_DST;
    // The runtime's image: a texture of the context, which keeps it.
    let image = gpu.device.create_texture(&cranpose::texture_2d_descriptor(
        Some("runtime image"),
        (WIDTH, 1),
        FORMAT,
        usage,
    ));
    let wrapped = GlContext::wrap_image(&gpu.device, gl_name(&image), (WIDTH, 1), FORMAT, usage)
        .expect("the image imports");
    let layout = wgpu::TexelCopyBufferLayout {
        offset: 0,
        bytes_per_row: Some(WIDTH * 4),
        rows_per_image: Some(1),
    };
    // The runtime's image holds a frame of its own, so wgpu does not clear it before it is read.
    let black = vec![0; (WIDTH * 4) as usize];
    gpu.queue
        .write_texture(image.as_image_copy(), &black, layout, image.size());
    let red = [255, 0, 0, 255].repeat(WIDTH as usize);
    gpu.queue
        .write_texture(wrapped.as_image_copy(), &red, layout, wrapped.size());

    let mut encoder = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    let staging = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("readback"),
        size: u64::from(WIDTH * 4),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    // The runtime reads its own image, which shows what the app wrote into the imported one.
    encoder.copy_texture_to_buffer(
        image.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &staging,
            layout,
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

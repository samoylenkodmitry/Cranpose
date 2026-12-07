/// The descriptor of a two-dimensional texture of `size` with one mip level,
/// one sample and no other view formats, the shape of the render targets,
/// atlases and uploaded images that Cranpose and its hosts make.
pub fn texture_2d_descriptor(
    label: Option<&str>,
    (width, height): (u32, u32),
    format: wgpu::TextureFormat,
    usage: wgpu::TextureUsages,
) -> wgpu::TextureDescriptor<'_> {
    wgpu::TextureDescriptor {
        label,
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        texture_binding_view_dimension: None,
        format,
        usage,
        view_formats: &[],
    }
}

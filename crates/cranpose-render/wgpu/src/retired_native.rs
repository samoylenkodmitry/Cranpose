//! `retired.rs` where a drop frees the memory once the GPU is done with it.

#[inline]
pub(crate) fn retire_buffer(buffer: wgpu::Buffer) {
    drop(buffer);
}

#[inline]
pub(crate) fn destroy() {}

#[derive(Clone)]
pub(crate) struct TextureOwner;

impl TextureOwner {
    #[inline]
    pub(crate) fn of(_texture: &wgpu::Texture) -> Self {
        Self
    }

    #[inline]
    pub(crate) fn none() -> Self {
        Self
    }
}

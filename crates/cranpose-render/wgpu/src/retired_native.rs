//! `retired.rs` where a drop frees the memory once the GPU is done with it.

#[inline]
pub(crate) fn retire_buffer(buffer: wgpu::Buffer) {
    drop(buffer);
}

#[inline]
pub(crate) fn destroy() {}

#[derive(Clone)]
pub(crate) struct Owner;

impl Owner {
    #[inline]
    pub(crate) fn of_texture(_texture: &wgpu::Texture) -> Self {
        Self
    }

    #[inline]
    pub(crate) fn of_buffer(_buffer: &wgpu::Buffer) -> Self {
        Self
    }

    #[inline]
    pub(crate) fn none() -> Self {
        Self
    }
}

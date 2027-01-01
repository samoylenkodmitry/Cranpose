use std::ops::Deref;

use crate::retired::Owner;

// A GPU object with the owner of the texture or buffer that it reads. The drop
// of the owner's last clone gives that texture or buffer up.
#[derive(Clone)]
pub(crate) struct Owned<T> {
    object: T,
    owner: Owner,
}

impl Owned<wgpu::TextureView> {
    // The whole view of `texture`, which the renderer made.
    pub(crate) fn view_of(texture: &wgpu::Texture) -> Self {
        Self {
            object: texture.create_view(&wgpu::TextureViewDescriptor::default()),
            owner: Owner::of_texture(texture),
        }
    }
}

impl Owned<wgpu::Buffer> {
    pub(crate) fn buffer(buffer: wgpu::Buffer) -> Self {
        Self {
            owner: Owner::of_buffer(&buffer),
            object: buffer,
        }
    }
}

impl<T> Owned<T> {
    // `reader`, which reads what this object owns, such as a bind group.
    pub(crate) fn shared_with<R>(&self, reader: R) -> Owned<R> {
        Owned {
            object: reader,
            owner: self.owner.clone(),
        }
    }
}

impl<T> Deref for Owned<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.object
    }
}

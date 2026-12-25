//! The buffers and textures that the renderer drew from for the last time. On
//! WebGPU a browser keeps the memory of a dropped one until it collects garbage,
//! which can take minutes on a page that makes few objects, so a page destroys
//! them once the frame is submitted. `retired_native.rs` stands in for this
//! module where a drop frees the memory. The tests of the crate run this one, so
//! a frame that reads a retired one fails there.

use std::sync::Arc;

pub(crate) enum Retired {
    Buffer(wgpu::Buffer),
    Texture(wgpu::Texture),
}

impl Retired {
    // `destroy` of wgpu itself would bring the one of WebGL into the page.
    // WebGL frees what is dropped.
    #[cfg(target_arch = "wasm32")]
    fn destroy(self) {
        match self {
            Self::Buffer(buffer) => {
                if let Some(buffer) = buffer.as_webgpu() {
                    buffer.destroy();
                }
            }
            Self::Texture(texture) => {
                if let Some(texture) = texture.as_webgpu() {
                    texture.destroy();
                }
            }
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn destroy(self) {
        match self {
            Self::Buffer(buffer) => buffer.destroy(),
            Self::Texture(texture) => texture.destroy(),
        }
    }

    fn retire(self) {
        crate::thread_state::with(|state| state.retired.borrow_mut().push(self));
    }
}

pub(crate) fn retire_buffer(buffer: wgpu::Buffer) {
    Retired::Buffer(buffer).retire();
}

// Destroys what was retired. To call after a submit: a submit that reads a
// destroyed buffer or texture fails.
pub(crate) fn destroy() {
    crate::thread_state::with(|state| {
        let mut retired = state.retired.borrow_mut();
        retired.drain(..).for_each(Retired::destroy);
    });
}

// Holds a texture made by the renderer. The drop of its last clone retires the
// texture.
#[derive(Clone)]
pub(crate) struct TextureOwner {
    _texture: Option<Arc<OwnedTexture>>,
}

impl TextureOwner {
    pub(crate) fn of(texture: &wgpu::Texture) -> Self {
        Self {
            _texture: Some(Arc::new(OwnedTexture(texture.clone()))),
        }
    }

    // The owner of a texture that the renderer did not make and never retires.
    pub(crate) fn none() -> Self {
        Self { _texture: None }
    }
}

struct OwnedTexture(wgpu::Texture);

impl Drop for OwnedTexture {
    fn drop(&mut self) {
        Retired::Texture(self.0.clone()).retire();
    }
}

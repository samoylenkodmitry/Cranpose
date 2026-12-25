//! The buffers and textures that the renderer drew from for the last time. On
//! WebGPU a browser keeps the memory of a dropped one until it collects garbage,
//! which can take minutes on a page that makes few objects, so a page destroys
//! them once the frame is submitted. `retired_native.rs` stands in for this
//! module where a drop frees the memory. The tests of the crate run this one, so
//! a frame that reads a retired one fails there.

use std::sync::Arc;

#[derive(Clone)]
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

// Holds a texture or a buffer made by the renderer. The drop of its last clone
// retires it.
#[derive(Clone)]
pub(crate) struct Owner {
    _object: Option<Arc<OwnedObject>>,
}

impl Owner {
    pub(crate) fn of_texture(texture: &wgpu::Texture) -> Self {
        Self::of(Retired::Texture(texture.clone()))
    }

    pub(crate) fn of_buffer(buffer: &wgpu::Buffer) -> Self {
        Self::of(Retired::Buffer(buffer.clone()))
    }

    // The owner of a texture that the renderer did not make and never retires.
    pub(crate) fn none() -> Self {
        Self { _object: None }
    }

    fn of(object: Retired) -> Self {
        Self {
            _object: Some(Arc::new(OwnedObject(object))),
        }
    }
}

struct OwnedObject(Retired);

impl Drop for OwnedObject {
    fn drop(&mut self) {
        self.0.clone().retire();
    }
}

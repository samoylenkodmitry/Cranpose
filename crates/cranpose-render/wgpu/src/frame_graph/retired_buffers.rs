// The buffers that the frame drew from for the last time. On WebGPU a browser
// keeps the memory of a dropped buffer until it collects garbage, which can
// take minutes on a page that makes few objects, so a page destroys them once
// the frame is submitted. Everywhere else a drop frees the buffer when the GPU
// is done with it.
#[derive(Default)]
pub(crate) struct RetiredBuffers {
    #[cfg(any(all(target_arch = "wasm32", target_os = "unknown"), test))]
    buffers: Vec<wgpu::Buffer>,
}

impl RetiredBuffers {
    #[inline]
    pub(crate) fn retire(&mut self, buffer: wgpu::Buffer) {
        #[cfg(any(all(target_arch = "wasm32", target_os = "unknown"), test))]
        self.buffers.push(buffer);
        #[cfg(not(any(all(target_arch = "wasm32", target_os = "unknown"), test)))]
        drop(buffer);
    }

    // To call after the submit: a submit that reads a destroyed buffer fails.
    #[inline]
    pub(crate) fn destroy(&mut self) {
        #[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
        for buffer in self.buffers.drain(..) {
            // `wgpu::Buffer::destroy` brings the one of WebGL into the page.
            if let Some(buffer) = buffer.as_webgpu() {
                buffer.destroy();
            }
        }
        #[cfg(all(test, not(target_arch = "wasm32")))]
        for buffer in self.buffers.drain(..) {
            buffer.destroy();
        }
    }
}

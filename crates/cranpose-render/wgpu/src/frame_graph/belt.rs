// A staging belt that gives its chunks up when it is dropped. The belt of wgpu
// keeps them to itself, so this one notes each chunk that it hands out.
pub(super) struct Belt {
    belt: wgpu::util::StagingBelt,
    #[cfg(any(all(target_arch = "wasm32", target_os = "unknown"), test))]
    chunks: Vec<crate::owned::Owned<wgpu::Buffer>>,
}

impl Belt {
    pub(super) fn new(device: &wgpu::Device, chunk_bytes: u64) -> Self {
        Self {
            belt: wgpu::util::StagingBelt::new(device.clone(), chunk_bytes),
            #[cfg(any(all(target_arch = "wasm32", target_os = "unknown"), test))]
            chunks: Vec::new(),
        }
    }

    pub(super) fn allocate(
        &mut self,
        size: wgpu::BufferSize,
        alignment: wgpu::BufferSize,
    ) -> wgpu::BufferSlice<'_> {
        let slice = self.belt.allocate(size, alignment);
        #[cfg(any(all(target_arch = "wasm32", target_os = "unknown"), test))]
        if !self.chunks.iter().any(|chunk| **chunk == *slice.buffer()) {
            self.chunks
                .push(crate::owned::Owned::buffer(slice.buffer().clone()));
        }
        slice
    }

    pub(super) fn finish(&mut self) {
        self.belt.finish();
    }

    pub(super) fn recall(&mut self) {
        self.belt.recall();
    }
}

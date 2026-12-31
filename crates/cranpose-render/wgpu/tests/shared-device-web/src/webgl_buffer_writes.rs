use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use wasm_bindgen::prelude::*;

use crate::webgl_errors::{create_wgsl_pipeline, errors_while, text, webgl_device};

const WORDS: usize = 4;
const BYTES: u64 = 16;

// The bytes that queued writes left in buffers of a WebGL device, on their way
// back to the page.
#[wasm_bindgen]
pub struct BufferWrites {
    device: wgpu::Device,
    // A command encoder needs the queue to be alive.
    queue: wgpu::Queue,
    pictures: Vec<wgpu::Buffer>,
    mapped: Arc<AtomicUsize>,
    refused: Vec<String>,
}

#[wasm_bindgen]
impl BufferWrites {
    // The words of the buffers in the order of the cases, then the errors of the
    // writes that take none, or nothing while the device still copies.
    pub fn words(&self) -> Option<Vec<String>> {
        let _status = self.device.poll(wgpu::PollType::Poll);
        if self.mapped.load(Ordering::Relaxed) < self.pictures.len() {
            return None;
        }
        let mut words: Vec<String> = self.pictures.iter().filter_map(words_of).collect();
        words.extend(self.refused.iter().cloned());
        Some(words)
    }

    // Copies `buffer` as the next submit finds it, for `words`.
    fn keep(&mut self, buffer: &wgpu::Buffer) {
        let picture = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: BYTES,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut encoder = self.device.create_command_encoder(&Default::default());
        encoder.copy_buffer_to_buffer(buffer, 0, &picture, 0, BYTES);
        self.queue.submit([encoder.finish()]);
        let mapped = Arc::clone(&self.mapped);
        picture
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                if result.is_ok() {
                    mapped.fetch_add(1, Ordering::Relaxed);
                }
            });
        self.pictures.push(picture);
    }

    fn texture(&self, usage: wgpu::TextureUsages) -> wgpu::Texture {
        self.device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width: WORDS as u32,
                ..Default::default()
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            texture_binding_view_dimension: None,
            usage,
            view_formats: &[],
        })
    }

    fn through_texture(&mut self) {
        let from = self.buffer(false);
        let to = self.buffer(false);
        self.write(&from, 0, &[31, 32, 33, 34]);
        let texture = self.texture(wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST);
        let mut encoder = self.device.create_command_encoder(&Default::default());
        encoder.clear_buffer(&from, 4, Some(8));
        encoder.transition_resources(
            std::iter::once(wgpu::BufferTransition {
                buffer: &from,
                state: wgpu::BufferUses::COPY_SRC,
            }),
            std::iter::empty(),
        );
        encoder.copy_buffer_to_texture(
            wgpu::TexelCopyBufferInfo {
                buffer: &from,
                layout: Default::default(),
            },
            texture.as_image_copy(),
            texture.size(),
        );
        encoder.copy_texture_to_buffer(
            texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &to,
                layout: Default::default(),
            },
            texture.size(),
        );
        self.queue.submit([encoder.finish()]);
        self.keep(&to);
    }

    fn draw(&self, draw: impl FnOnce(&mut wgpu::RenderPass<'_>)) {
        let texture = self.texture(wgpu::TextureUsages::RENDER_ATTACHMENT);
        let view = texture.create_view(&Default::default());
        let mut encoder = self.device.create_command_encoder(&Default::default());
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: Default::default(),
            })],
            ..Default::default()
        });
        draw(&mut pass);
        drop(pass);
        self.queue.submit([encoder.finish()]);
    }

    fn buffer(&self, mapped_at_creation: bool) -> wgpu::Buffer {
        self.device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: BYTES,
            usage: wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation,
        })
    }

    fn write(&self, buffer: &wgpu::Buffer, word: u64, words: &[u32]) {
        self.queue.write_buffer(buffer, word * 4, &bytes_of(words));
    }

    // Writes `words` at `word` where the device takes no write.
    fn refuse(&mut self, buffer: &wgpu::Buffer, word: u64, words: &[u32]) {
        let errors = errors_while(&self.device, || self.write(buffer, word, words));
        self.refused.push(text(&errors));
    }

    fn reject_command(&mut self, record: impl FnOnce(&mut wgpu::CommandEncoder)) {
        let errors = errors_while(&self.device, || {
            let mut encoder = self.device.create_command_encoder(&Default::default());
            record(&mut encoder);
            encoder.finish()
        });
        self.refused.push(text(&errors));
    }

    fn reject_clear_and_resolve(&mut self) {
        let texture = self.texture(wgpu::TextureUsages::COPY_DST);
        self.reject_command(|encoder| encoder.clear_texture(&texture, &Default::default()));
        let queries = self.device.create_query_set(&wgpu::QuerySetDescriptor {
            label: None,
            ty: wgpu::QueryType::Occlusion,
            count: 1,
        });
        let destination = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: BYTES,
            usage: wgpu::BufferUsages::QUERY_RESOLVE,
            mapped_at_creation: false,
        });
        self.reject_command(|encoder| encoder.resolve_query_set(&queries, 0..1, &destination, 4));
    }
}

fn bytes_of(words: &[u32]) -> Vec<u8> {
    words.iter().flat_map(|word| word.to_ne_bytes()).collect()
}

fn words_of(picture: &wgpu::Buffer) -> Option<String> {
    let bytes = picture.slice(..).get_mapped_range().ok()?;
    let words = bytes.chunks_exact(4).map(|word| {
        let word = word.try_into().map(u32::from_ne_bytes);
        word.map_or_else(|error| error.to_string(), |word| word.to_string())
    });
    Some(words.collect::<Vec<_>>().join(" "))
}

// Writes buffers of a WebGL device of the page's own in the orders in which an
// app may: the same range before each of two submits, then a part of it; a part
// of a new buffer; over a copy that still waits for the submit; into a buffer
// while it is mapped and after; into one that is freed before the submit; past
// the end of one; into an index buffer; and into both kinds of buffer before each
// of ten submits that draw, of which the first has another one behind it.
#[wasm_bindgen]
pub async fn webgl_buffer_writes(
    canvas: wgpu::web_sys::HtmlCanvasElement,
) -> Result<BufferWrites, JsValue> {
    console_error_panic_hook::set_once();
    let (device, queue) = webgl_device(canvas)
        .await
        .map_err(|error| JsValue::from_str(&error.to_string()))?;
    let mut writes = BufferWrites {
        device,
        queue,
        pictures: Vec::new(),
        mapped: Arc::default(),
        refused: Vec::new(),
    };

    let twice = writes.buffer(false);
    writes.write(&twice, 0, &[1; WORDS]);
    writes.keep(&twice);
    writes.write(&twice, 0, &[2; WORDS]);
    writes.keep(&twice);
    writes.write(&twice, 1, &[3]);
    writes.keep(&twice);

    let new = writes.buffer(false);
    writes.write(&new, 1, &[4, 5]);
    writes.keep(&new);

    let waits = writes.buffer(false);
    if let Some(size) = wgpu::BufferSize::new(BYTES)
        && let Some(mut copy) = writes.queue.write_buffer_with(&waits, 0, size)
    {
        copy.copy_from_slice(&bytes_of(&[6; WORDS]));
    }
    writes.write(&waits, 1, &[7]);
    writes.keep(&waits);

    let mapped = writes.buffer(true);
    writes.refuse(&mapped, 0, &[8; WORDS]);
    if let Ok(mut bytes) = mapped.slice(..).get_mapped_range_mut() {
        bytes.copy_from_slice(&bytes_of(&[9; WORDS]));
    }
    mapped.unmap();
    writes.write(&mapped, 1, &[10]);
    writes.keep(&mapped);

    let freed = writes.buffer(false);
    writes.write(&freed, 0, &[11; WORDS]);
    freed.destroy();
    writes.refuse(&freed, 0, &[12; WORDS]);
    let after = writes.buffer(false);
    writes.write(&after, 0, &[13; WORDS]);
    writes.keep(&after);

    let end = writes.buffer(false);
    writes.refuse(&end, 3, &[14, 14]);
    writes.keep(&end);

    // The browser says so when an index buffer is written as another one is. No
    // copy reads it back.
    let indices = writes.device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: BYTES,
        usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    writes.write(&indices, 0, &[15; WORDS]);

    writes.through_texture();
    let drawn = writes.buffer(false);
    wgpu::enable_wgsl_on_gl();
    let pipeline = create_wgsl_pipeline(&writes.device, "a draw");
    let mut bundle =
        writes
            .device
            .create_render_bundle_encoder(&wgpu::RenderBundleEncoderDescriptor {
                color_formats: &[Some(wgpu::TextureFormat::Rgba8Unorm)],
                sample_count: 1,
                ..Default::default()
            });
    bundle.set_pipeline(&pipeline);
    bundle.draw(0..3, 0..1);
    let bundle = bundle.finish(&Default::default());
    for round in 0..10 {
        writes.write(&drawn, u64::from(round % 4), &[16 + round]);
        writes.write(&indices, u64::from(round % 4), &[16 + round]);
        writes.draw(|pass| {
            pass.set_pipeline(&pipeline);
            pass.draw(0..3, 0..1);
        });
        if round == 0 {
            writes.draw(|pass| pass.execute_bundles([&bundle]));
        }
    }
    writes.keep(&drawn);
    writes.reject_clear_and_resolve();
    Ok(writes)
}

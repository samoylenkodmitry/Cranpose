use alloc::{borrow::Cow, vec, vec::Vec};
use core::sync::atomic::Ordering;

use crate::{
    command::{ClearError, RenderPassColorAttachment, RenderPassDescriptor},
    device::{
        queue::{QueueSubmitError, QueueWriteError},
        DeviceError, HostMap,
    },
    global::Global,
    id,
    resource::{BufferMapOperation, TextureViewDescriptor},
};

const TEX_SIDE: u32 = 4;
const ROW_BYTES: u32 = 256;
const READBACK_SIZE: u64 = (ROW_BYTES * TEX_SIDE) as u64;
const POISON: u8 = 0xA5;

static ZERO_BUFFER_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

struct FailZeroBufferGuard;

impl FailZeroBufferGuard {
    fn install() -> Self {
        super::FAIL_ZERO_BUFFER_ALLOC.store(true, Ordering::Release);
        Self
    }
}

impl Drop for FailZeroBufferGuard {
    fn drop(&mut self) {
        super::FAIL_ZERO_BUFFER_ALLOC.store(false, Ordering::Release);
    }
}

struct TestDevice {
    global: Global,
    device: id::DeviceId,
    queue: id::QueueId,
}

impl TestDevice {
    fn open() -> Option<Self> {
        let backends = wgt::Backends::PRIMARY | wgt::Backends::GL;
        let desc = wgt::InstanceDescriptor {
            backends,
            ..wgt::InstanceDescriptor::new_without_display_handle()
        };
        let global = Global::new("zero-buffer-oom-test", desc, None);
        let adapter = global
            .request_adapter(&wgt::RequestAdapterOptions::default(), backends, None)
            .ok()?;
        let (device, queue) = global
            .adapter_request_device(adapter, &wgt::DeviceDescriptor::default(), None, None)
            .ok()?;
        Some(Self {
            global,
            device,
            queue,
        })
    }

    fn create_texture(
        &self,
        label: &'static str,
        format: wgt::TextureFormat,
        usage: wgt::TextureUsages,
    ) -> id::TextureId {
        let (texture, err) = self.global.device_create_texture(
            self.device,
            &wgt::TextureDescriptor {
                label: Some(Cow::Borrowed(label)),
                size: wgt::Extent3d {
                    width: TEX_SIDE,
                    height: TEX_SIDE,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgt::TextureDimension::D2,
                format,
                usage,
                view_formats: Vec::new(),
            },
            None,
        );
        assert!(err.is_none(), "create_texture {label}: {err:?}");
        texture
    }

    fn create_filled_buffer(
        &self,
        label: &'static str,
        size: u64,
        usage: wgt::BufferUsages,
        fill: &[u8],
    ) -> id::BufferId {
        let (buffer, err) = self.global.device_create_buffer(
            self.device,
            &wgt::BufferDescriptor {
                label: Some(Cow::Borrowed(label)),
                size,
                usage,
                mapped_at_creation: true,
            },
            None,
        );
        assert!(err.is_none(), "create_buffer {label}: {err:?}");
        let (ptr, len) = self
            .global
            .buffer_get_mapped_range(buffer, 0, Some(size))
            .expect("mapped_at_creation range");
        assert_eq!(len, size);
        unsafe {
            core::slice::from_raw_parts_mut(ptr.as_ptr(), len as usize).copy_from_slice(fill);
        }
        self.global.buffer_unmap(buffer).expect("unmap buffer");
        buffer
    }

    fn create_poisoned_readback(&self, label: &'static str, size: u64) -> id::BufferId {
        let fill = vec![POISON; size as usize];
        self.create_filled_buffer(
            label,
            size,
            wgt::BufferUsages::COPY_DST | wgt::BufferUsages::MAP_READ,
            &fill,
        )
    }

    fn new_encoder(&self) -> id::CommandEncoderId {
        let (encoder, err) = self.global.device_create_command_encoder(
            self.device,
            &wgt::CommandEncoderDescriptor::default(),
            None,
        );
        assert!(err.is_none(), "create_command_encoder: {err:?}");
        encoder
    }

    fn finish(&self, encoder: id::CommandEncoderId) -> id::CommandBufferId {
        let (cmd, err) = self.global.command_encoder_finish(
            encoder,
            &wgt::CommandBufferDescriptor::default(),
            None,
        );
        assert!(err.is_none(), "command_encoder_finish: {err:?}");
        cmd
    }

    fn encode_copy_tex_to_buf(
        &self,
        encoder: id::CommandEncoderId,
        texture: id::TextureId,
        buffer: id::BufferId,
    ) {
        self.global
            .command_encoder_copy_texture_to_buffer(
                encoder,
                &wgt::TexelCopyTextureInfo {
                    texture,
                    mip_level: 0,
                    origin: wgt::Origin3d::ZERO,
                    aspect: wgt::TextureAspect::All,
                },
                &wgt::TexelCopyBufferInfo {
                    buffer,
                    layout: wgt::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(ROW_BYTES),
                        rows_per_image: Some(TEX_SIDE),
                    },
                },
                &wgt::Extent3d {
                    width: TEX_SIDE,
                    height: TEX_SIDE,
                    depth_or_array_layers: 1,
                },
            )
            .expect("copy_texture_to_buffer");
    }

    fn encode_full_buf_to_tex(
        &self,
        encoder: id::CommandEncoderId,
        buffer: id::BufferId,
        texture: id::TextureId,
    ) {
        self.global
            .command_encoder_copy_buffer_to_texture(
                encoder,
                &wgt::TexelCopyBufferInfo {
                    buffer,
                    layout: wgt::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(ROW_BYTES),
                        rows_per_image: Some(TEX_SIDE),
                    },
                },
                &wgt::TexelCopyTextureInfo {
                    texture,
                    mip_level: 0,
                    origin: wgt::Origin3d::ZERO,
                    aspect: wgt::TextureAspect::All,
                },
                &wgt::Extent3d {
                    width: TEX_SIDE,
                    height: TEX_SIDE,
                    depth_or_array_layers: 1,
                },
            )
            .expect("copy_buffer_to_texture");
    }

    // Paints solid magenta into `texture` (`StoreOp::Store`) and then touches
    // it with `LoadOp::Load` + `StoreOp::Discard` so wgpu resets its init
    // tracker to uninitialized while backing VRAM retains non-zero pixels.
    fn paint_magenta_then_discard(&self, texture: id::TextureId) {
        let (view, err) = self.global.texture_create_view(
            texture,
            &TextureViewDescriptor::default(),
            None,
        );
        assert!(err.is_none(), "texture_create_view: {err:?}");
        let encoder = self.new_encoder();
        let (mut store_pass, err) = self.global.command_encoder_begin_render_pass(
            encoder,
            &RenderPassDescriptor {
                label: Some(Cow::Borrowed("paint-magenta")),
                color_attachments: Cow::Borrowed(&[Some(RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    load_op: wgt::LoadOp::Clear(wgt::Color {
                        r: 1.0,
                        g: 0.0,
                        b: 1.0,
                        a: 1.0,
                    }),
                    store_op: wgt::StoreOp::Store,
                })]),
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            },
        );
        assert!(err.is_none(), "begin paint-magenta pass: {err:?}");
        self.global
            .render_pass_end(&mut store_pass)
            .expect("end paint-magenta pass");
        let (mut discard_pass, err) = self.global.command_encoder_begin_render_pass(
            encoder,
            &RenderPassDescriptor {
                label: Some(Cow::Borrowed("discard-magenta")),
                color_attachments: Cow::Borrowed(&[Some(RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    load_op: wgt::LoadOp::Load,
                    store_op: wgt::StoreOp::Discard,
                })]),
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            },
        );
        assert!(err.is_none(), "begin discard-magenta pass: {err:?}");
        self.global
            .render_pass_end(&mut discard_pass)
            .expect("end discard-magenta pass");
        let cmd = self.finish(encoder);
        self.global
            .queue_submit(self.queue, &[cmd])
            .expect("submit magenta paint and discard");
    }

    fn read_buffer(&self, buffer: id::BufferId, size: u64) -> Vec<u8> {
        self.global
            .buffer_map_async(
                buffer,
                0,
                Some(size),
                BufferMapOperation {
                    host: HostMap::Read,
                    callback: None,
                },
            )
            .expect("buffer_map_async");
        self.global
            .device_poll(self.device, wgt::PollType::wait_indefinitely())
            .expect("device_poll");
        let (ptr, len) = self
            .global
            .buffer_get_mapped_range(buffer, 0, Some(size))
            .expect("buffer_get_mapped_range");
        assert_eq!(len, size);
        let bytes = unsafe { core::slice::from_raw_parts(ptr.as_ptr(), len as usize).to_vec() };
        self.global.buffer_unmap(buffer).expect("buffer_unmap");
        bytes
    }

    fn read_texels(&self, texture: id::TextureId, label: &'static str) -> Vec<[u8; 4]> {
        let rb = self.create_poisoned_readback(label, READBACK_SIZE);
        let encoder = self.new_encoder();
        self.encode_copy_tex_to_buf(encoder, texture, rb);
        let cmd = self.finish(encoder);
        self.global
            .queue_submit(self.queue, &[cmd])
            .expect("submit texture readback");
        let raw = self.read_buffer(rb, READBACK_SIZE);
        let mut texels = Vec::with_capacity((TEX_SIDE * TEX_SIDE) as usize);
        for row in 0..TEX_SIDE as usize {
            let base = row * ROW_BYTES as usize;
            for col in 0..TEX_SIDE as usize {
                let offset = base + col * 4;
                texels.push([
                    raw[offset],
                    raw[offset + 1],
                    raw[offset + 2],
                    raw[offset + 3],
                ]);
            }
        }
        texels
    }

    fn assert_copy_fails_oom(&self, texture: id::TextureId, msg: &str) {
        let rb = self.create_poisoned_readback("oom-probe", READBACK_SIZE);
        let encoder = self.new_encoder();
        self.encode_copy_tex_to_buf(encoder, texture, rb);
        let cmd = self.finish(encoder);
        let err = self.global.queue_submit(self.queue, &[cmd]).expect_err(msg);
        assert!(
            matches!(err.1, QueueSubmitError::Queue(DeviceError::OutOfMemory)),
            "{msg}: expected OutOfMemory, got {:?}",
            err.1
        );
    }
}

fn fill_rgba_rows(texel: [u8; 4]) -> Vec<u8> {
    let mut data = vec![0u8; READBACK_SIZE as usize];
    for row in 0..TEX_SIDE as usize {
        let base = row * ROW_BYTES as usize;
        for col in 0..TEX_SIDE as usize {
            data[base + col * 4..base + col * 4 + 4].copy_from_slice(&texel);
        }
    }
    data
}

#[test]
fn single_cmd_zero_buffer_oom_preserves_earlier_resources_and_clears_pixels_on_retry() {
    let _lock = ZERO_BUFFER_TEST_LOCK.lock().unwrap();
    let Some(ctx) = TestDevice::open() else {
        return;
    };

    let tex_discarded = ctx.create_texture(
        "discarded-magenta",
        wgt::TextureFormat::Rgba8Unorm,
        wgt::TextureUsages::RENDER_ATTACHMENT | wgt::TextureUsages::COPY_SRC,
    );
    ctx.paint_magenta_then_discard(tex_discarded);

    let tex_implicit = ctx.create_texture(
        "implicit-snorm",
        wgt::TextureFormat::Rgba8Snorm,
        wgt::TextureUsages::COPY_DST | wgt::TextureUsages::COPY_SRC,
    );
    let tex_buf_copy = ctx.create_texture(
        "uninit-snorm",
        wgt::TextureFormat::Rgba8Snorm,
        wgt::TextureUsages::COPY_SRC | wgt::TextureUsages::TEXTURE_BINDING,
    );
    let (buf_uninit, err) = ctx.global.device_create_buffer(
        ctx.device,
        &wgt::BufferDescriptor {
            label: Some(Cow::Borrowed("uninit-buf")),
            size: 256,
            usage: wgt::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        },
        None,
    );
    assert!(err.is_none(), "create uninit-buf: {err:?}");
    let upload = ctx.create_filled_buffer(
        "upload-7f",
        READBACK_SIZE,
        wgt::BufferUsages::COPY_SRC,
        &fill_rgba_rows([0x7F, 0x22, 0x33, 0x7F]),
    );
    let scratch_a = ctx.create_poisoned_readback("scratch-a", READBACK_SIZE);
    let scratch_b = ctx.create_poisoned_readback("scratch-b", READBACK_SIZE);
    let scratch_buf = ctx.create_poisoned_readback("scratch-buf", 256);

    let guard = FailZeroBufferGuard::install();
    let encoder = ctx.new_encoder();
    ctx.global
        .command_encoder_copy_buffer_to_buffer(encoder, buf_uninit, 0, scratch_buf, 0, Some(256))
        .expect("copy_buffer_to_buffer");
    ctx.encode_copy_tex_to_buf(encoder, tex_discarded, scratch_a);
    ctx.encode_full_buf_to_tex(encoder, upload, tex_implicit);
    ctx.encode_copy_tex_to_buf(encoder, tex_buf_copy, scratch_b);
    let failed_cmd = ctx.finish(encoder);
    let err = ctx
        .global
        .queue_submit(ctx.queue, &[failed_cmd])
        .expect_err("zero_buffer OOM must fail submission");
    assert!(
        matches!(err.1, QueueSubmitError::Queue(DeviceError::OutOfMemory)),
        "expected OutOfMemory, got {:?}",
        err.1
    );

    // Earlier implicit-init texture and failing texture must still require clearing.
    ctx.assert_copy_fails_oom(
        tex_implicit,
        "earlier implicitly initialized texture must stay uninitialized after OOM",
    );
    ctx.assert_copy_fails_oom(
        tex_buf_copy,
        "failing BufferCopy texture must stay uninitialized after OOM",
    );
    drop(guard);

    let zero_texels = vec![[0u8; 4]; (TEX_SIDE * TEX_SIDE) as usize];
    assert_eq!(
        ctx.read_texels(tex_discarded, "rb-discarded"),
        zero_texels,
        "discarded magenta texture must clear to zero on retry after OOM"
    );
    assert_eq!(
        ctx.read_texels(tex_implicit, "rb-implicit"),
        zero_texels,
        "earlier implicit-init texture must clear to zero on retry after OOM"
    );
    assert_eq!(
        ctx.read_texels(tex_buf_copy, "rb-buf-copy"),
        zero_texels,
        "BufferCopy texture must clear to zero on retry after OOM"
    );
    let buf_rb = ctx.create_poisoned_readback("rb-uninit-buf", 256);
    let encoder = ctx.new_encoder();
    ctx.global
        .command_encoder_copy_buffer_to_buffer(encoder, buf_uninit, 0, buf_rb, 0, Some(256))
        .expect("copy uninit-buf");
    let cmd = ctx.finish(encoder);
    ctx.global
        .queue_submit(ctx.queue, &[cmd])
        .expect("submit uninit-buf readback");
    assert!(
        ctx.read_buffer(buf_rb, 256).iter().all(|&b| b == 0),
        "earlier uninitialized buffer must clear to zero on retry after OOM"
    );
}

#[test]
fn multi_cmd_zero_buffer_oom_preserves_first_cmd_resources_and_clears_on_retry() {
    let _lock = ZERO_BUFFER_TEST_LOCK.lock().unwrap();
    let Some(ctx) = TestDevice::open() else {
        return;
    };

    let tex_discarded = ctx.create_texture(
        "cmd1-discarded",
        wgt::TextureFormat::Rgba8Unorm,
        wgt::TextureUsages::RENDER_ATTACHMENT | wgt::TextureUsages::COPY_SRC,
    );
    ctx.paint_magenta_then_discard(tex_discarded);
    let tex_implicit = ctx.create_texture(
        "cmd1-implicit",
        wgt::TextureFormat::Rgba8Snorm,
        wgt::TextureUsages::COPY_DST | wgt::TextureUsages::COPY_SRC,
    );
    let tex_cmd2 = ctx.create_texture(
        "cmd2-snorm",
        wgt::TextureFormat::Rgba8Snorm,
        wgt::TextureUsages::COPY_SRC | wgt::TextureUsages::TEXTURE_BINDING,
    );
    let upload = ctx.create_filled_buffer(
        "cmd1-upload",
        READBACK_SIZE,
        wgt::BufferUsages::COPY_SRC,
        &fill_rgba_rows([0x66, 0x55, 0x44, 0x7F]),
    );
    let scratch_1 = ctx.create_poisoned_readback("cmd1-scratch", READBACK_SIZE);
    let scratch_2 = ctx.create_poisoned_readback("cmd2-scratch", READBACK_SIZE);

    let guard = FailZeroBufferGuard::install();
    let enc1 = ctx.new_encoder();
    ctx.encode_copy_tex_to_buf(enc1, tex_discarded, scratch_1);
    ctx.encode_full_buf_to_tex(enc1, upload, tex_implicit);
    let cmd1 = ctx.finish(enc1);

    let enc2 = ctx.new_encoder();
    ctx.encode_copy_tex_to_buf(enc2, tex_cmd2, scratch_2);
    let cmd2 = ctx.finish(enc2);

    let err = ctx
        .global
        .queue_submit(ctx.queue, &[cmd1, cmd2])
        .expect_err("OOM in second command buffer must fail whole submit");
    assert!(
        matches!(err.1, QueueSubmitError::Queue(DeviceError::OutOfMemory)),
        "expected OutOfMemory, got {:?}",
        err.1
    );
    ctx.assert_copy_fails_oom(
        tex_implicit,
        "first command buffer texture must remain uninitialized after second command buffer OOM",
    );
    drop(guard);

    let zero_texels = vec![[0u8; 4]; (TEX_SIDE * TEX_SIDE) as usize];
    assert_eq!(ctx.read_texels(tex_discarded, "rb-cmd1-disc"), zero_texels);
    assert_eq!(ctx.read_texels(tex_implicit, "rb-cmd1-imp"), zero_texels);
    assert_eq!(ctx.read_texels(tex_cmd2, "rb-cmd2"), zero_texels);
}

#[test]
fn partial_write_texture_zero_buffer_oom_keeps_uninit_and_zeroes_untouched_texels_on_retry() {
    let _lock = ZERO_BUFFER_TEST_LOCK.lock().unwrap();
    let Some(ctx) = TestDevice::open() else {
        return;
    };

    let texture = ctx.create_texture(
        "partial-snorm",
        wgt::TextureFormat::Rgba8Snorm,
        wgt::TextureUsages::COPY_DST | wgt::TextureUsages::COPY_SRC,
    );
    let written = [0x7F, 0x11, 0x22, 0x7F];
    let patch: Vec<u8> = [written; 4].into_iter().flatten().collect();
    let dest = wgt::TexelCopyTextureInfo {
        texture,
        mip_level: 0,
        origin: wgt::Origin3d::ZERO,
        aspect: wgt::TextureAspect::All,
    };
    let layout = wgt::TexelCopyBufferLayout {
        offset: 0,
        bytes_per_row: Some(8),
        rows_per_image: Some(2),
    };
    let patch_size = wgt::Extent3d {
        width: 2,
        height: 2,
        depth_or_array_layers: 1,
    };

    let guard = FailZeroBufferGuard::install();
    for attempt in 1..=2 {
        let err = ctx
            .global
            .queue_write_texture(ctx.queue, &dest, &patch, &layout, &patch_size)
            .expect_err("partial write_texture must fail with OOM while zero_buffer fails");
        assert!(
            matches!(
                err,
                QueueWriteError::MemoryInitFailure(ClearError::Device(DeviceError::OutOfMemory))
            ),
            "attempt {attempt}: expected OutOfMemory, got {err:?}"
        );
    }
    drop(guard);

    ctx.global
        .queue_write_texture(ctx.queue, &dest, &patch, &layout, &patch_size)
        .expect("partial write_texture retry must succeed once zero_buffer allocates");

    let texels = ctx.read_texels(texture, "rb-partial");
    for row in 0..TEX_SIDE as usize {
        for col in 0..TEX_SIDE as usize {
            let expected = if row < 2 && col < 2 {
                written
            } else {
                [0, 0, 0, 0]
            };
            assert_eq!(
                texels[row * TEX_SIDE as usize + col],
                expected,
                "texel ({col}, {row}) mismatch after partial write retry"
            );
        }
    }
}

#[test]
fn full_upload_before_read_in_same_submit_does_not_allocate_zero_buffer() {
    let _lock = ZERO_BUFFER_TEST_LOCK.lock().unwrap();
    let Some(ctx) = TestDevice::open() else {
        return;
    };

    let expected = [0x55, 0x66, 0x77, 0x44];
    let texture = ctx.create_texture(
        "full-upload-snorm",
        wgt::TextureFormat::Rgba8Snorm,
        wgt::TextureUsages::COPY_DST | wgt::TextureUsages::COPY_SRC,
    );
    let upload = ctx.create_filled_buffer(
        "full-upload-src",
        READBACK_SIZE,
        wgt::BufferUsages::COPY_SRC,
        &fill_rgba_rows(expected),
    );
    let readback = ctx.create_poisoned_readback("full-upload-rb", READBACK_SIZE);

    let _guard = FailZeroBufferGuard::install();
    let encoder = ctx.new_encoder();
    ctx.encode_full_buf_to_tex(encoder, upload, texture);
    ctx.encode_copy_tex_to_buf(encoder, texture, readback);
    let cmd = ctx.finish(encoder);
    ctx.global
        .queue_submit(ctx.queue, &[cmd])
        .expect("full overwrite before read must not require zero_buffer");

    let raw = ctx.read_buffer(readback, READBACK_SIZE);
    for row in 0..TEX_SIDE as usize {
        let base = row * ROW_BYTES as usize;
        for col in 0..TEX_SIDE as usize {
            assert_eq!(&raw[base + col * 4..base + col * 4 + 4], &expected);
        }
    }
}

fn fill_rgba_volume(texel: [u8; 4], depth: u32) -> Vec<u8> {
    let slice = fill_rgba_rows(texel);
    let mut out = Vec::with_capacity(slice.len() * depth as usize);
    for _ in 0..depth {
        out.extend_from_slice(&slice);
    }
    out
}

fn encode_discard_3d_slice0(
    ctx: &TestDevice,
    encoder: id::CommandEncoderId,
    view: id::TextureViewId,
    load_op: wgt::LoadOp<wgt::Color>,
) {
    let (mut pass, err) = ctx.global.command_encoder_begin_render_pass(
        encoder,
        &RenderPassDescriptor {
            label: Some(Cow::Borrowed("discard-3d-slice0")),
            color_attachments: Cow::Borrowed(&[Some(RenderPassColorAttachment {
                view,
                depth_slice: Some(0),
                resolve_target: None,
                load_op,
                store_op: wgt::StoreOp::Discard,
            })]),
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        },
    );
    assert!(err.is_none(), "begin_render_pass 3d: {err:?}");
    ctx.global
        .render_pass_end(&mut pass)
        .expect("render_pass_end 3d");
}

fn copy_volume_extent(depth: u32) -> wgt::Extent3d {
    wgt::Extent3d {
        width: TEX_SIDE,
        height: TEX_SIDE,
        depth_or_array_layers: depth,
    }
}

#[test]
fn multi_cmd_write_then_discard_3d_texture_oom_clears_pixels_on_retry() {
    let _lock = ZERO_BUFFER_TEST_LOCK.lock().unwrap();
    let Some(ctx) = TestDevice::open() else {
        return;
    };

    const DEPTH: u32 = 2;
    let vol_bytes = READBACK_SIZE * u64::from(DEPTH);
    let (tex_3d, err) = ctx.global.device_create_texture(
        ctx.device,
        &wgt::TextureDescriptor {
            label: Some(Cow::Borrowed("discarded-3d")),
            size: copy_volume_extent(DEPTH),
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgt::TextureDimension::D3,
            format: wgt::TextureFormat::Rgba8Unorm,
            usage: wgt::TextureUsages::RENDER_ATTACHMENT
                | wgt::TextureUsages::COPY_DST
                | wgt::TextureUsages::COPY_SRC,
            view_formats: Vec::new(),
        },
        None,
    );
    assert!(err.is_none(), "create 3d texture: {err:?}");
    let (view_3d, err) =
        ctx.global
            .texture_create_view(tex_3d, &TextureViewDescriptor::default(), None);
    assert!(err.is_none(), "create 3d view: {err:?}");

    let magenta_src = ctx.create_filled_buffer(
        "magenta-3d-src",
        vol_bytes,
        wgt::BufferUsages::COPY_SRC,
        &fill_rgba_volume([255, 0, 255, 255], DEPTH),
    );
    let green_src = ctx.create_filled_buffer(
        "green-3d-src",
        vol_bytes,
        wgt::BufferUsages::COPY_SRC,
        &fill_rgba_volume([0, 255, 0, 255], DEPTH),
    );
    let scratch = ctx.create_poisoned_readback("3d-oom-scratch", vol_bytes);
    let readback = ctx.create_poisoned_readback("3d-retry-readback", vol_bytes);
    let layout = wgt::TexelCopyBufferLayout {
        offset: 0,
        bytes_per_row: Some(ROW_BYTES),
        rows_per_image: Some(TEX_SIDE),
    };
    let tex_info = wgt::TexelCopyTextureInfo {
        texture: tex_3d,
        mip_level: 0,
        origin: wgt::Origin3d::ZERO,
        aspect: wgt::TextureAspect::All,
    };
    let extent = copy_volume_extent(DEPTH);

    // Seed both slices with magenta and discard only slice 0. Slice 1 keeps
    // untouched magenta bytes in VRAM while wgpu resets the 3D mip tracker to
    // uninitialized, and the full upload never allocates `zero_buffer`.
    let guard = FailZeroBufferGuard::install();
    let seed_enc = ctx.new_encoder();
    ctx.global
        .command_encoder_copy_buffer_to_texture(
            seed_enc,
            &wgt::TexelCopyBufferInfo {
                buffer: magenta_src,
                layout,
            },
            &tex_info,
            &extent,
        )
        .expect("seed copy_buffer_to_texture 3d");
    encode_discard_3d_slice0(&ctx, seed_enc, view_3d, wgt::LoadOp::Load);
    let seed_cmd = ctx.finish(seed_enc);
    ctx.global
        .queue_submit(ctx.queue, &[seed_cmd])
        .expect("seeding 3d texture via full upload must not allocate zero_buffer");

    // Command buffer 1 writes then discards the 3D texture; command buffer 2
    // reads it in the same submission. Preflight must honor the discard.
    let enc1 = ctx.new_encoder();
    ctx.global
        .command_encoder_copy_buffer_to_texture(
            enc1,
            &wgt::TexelCopyBufferInfo {
                buffer: green_src,
                layout,
            },
            &tex_info,
            &extent,
        )
        .expect("cmd1 copy_buffer_to_texture 3d");
    encode_discard_3d_slice0(
        &ctx,
        enc1,
        view_3d,
        wgt::LoadOp::Clear(wgt::Color {
            r: 0.0,
            g: 1.0,
            b: 0.0,
            a: 1.0,
        }),
    );
    let cmd1 = ctx.finish(enc1);

    let enc2 = ctx.new_encoder();
    ctx.global
        .command_encoder_copy_texture_to_buffer(
            enc2,
            &tex_info,
            &wgt::TexelCopyBufferInfo {
                buffer: scratch,
                layout,
            },
            &extent,
        )
        .expect("cmd2 copy_texture_to_buffer 3d");
    let cmd2 = ctx.finish(enc2);

    let err = ctx
        .global
        .queue_submit(ctx.queue, &[cmd1, cmd2])
        .expect_err("write+discard followed by read across cmdbufs must fail under OOM");
    assert!(
        matches!(err.1, QueueSubmitError::Queue(DeviceError::OutOfMemory)),
        "expected OutOfMemory, got {:?}",
        err.1
    );

    drop(guard);
    let verify_enc = ctx.new_encoder();
    ctx.global
        .command_encoder_copy_texture_to_buffer(
            verify_enc,
            &tex_info,
            &wgt::TexelCopyBufferInfo {
                buffer: readback,
                layout,
            },
            &extent,
        )
        .expect("verify copy_texture_to_buffer 3d");
    let verify_cmd = ctx.finish(verify_enc);
    ctx.global
        .queue_submit(ctx.queue, &[verify_cmd])
        .expect("retry read after OOM must succeed and zero-clear 3d texture");

    let raw = ctx.read_buffer(readback, vol_bytes);
    for slice in 0..DEPTH as usize {
        for row in 0..TEX_SIDE as usize {
            let base = slice * READBACK_SIZE as usize + row * ROW_BYTES as usize;
            for col in 0..TEX_SIDE as usize {
                let got = &raw[base + col * 4..base + col * 4 + 4];
                assert_eq!(
                    got,
                    &[0, 0, 0, 0],
                    "3d texel ({col}, {row}, {slice}) was not zero-cleared after OOM retry (got {got:?})"
                );
            }
        }
    }
}

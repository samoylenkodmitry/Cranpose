use alloc::{borrow::Cow, vec::Vec};
use core::sync::atomic::Ordering;

use crate::{
    device::{queue::QueueSubmitError, DeviceError},
    global::Global,
};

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

#[test]
fn lazy_zero_buffer_oom_returns_device_error_and_recovers_on_retry() {
    let desc = wgt::InstanceDescriptor {
        backends: wgt::Backends::NOOP,
        backend_options: wgt::BackendOptions {
            noop: wgt::NoopBackendOptions::enabled(),
            ..Default::default()
        },
        ..wgt::InstanceDescriptor::new_without_display_handle()
    };
    let global = Global::new("zero-buffer-oom-test", desc, None);
    let adapter = global
        .request_adapter(
            &wgt::RequestAdapterOptions::default(),
            wgt::Backends::NOOP,
            None,
        )
        .expect("noop adapter");
    let (device, queue) = global
        .adapter_request_device(adapter, &wgt::DeviceDescriptor::default(), None, None)
        .expect("noop device");

    let (texture, err) = global.device_create_texture(
        device,
        &wgt::TextureDescriptor {
            label: Some(Cow::Borrowed("uninit-non-renderable")),
            size: wgt::Extent3d {
                width: 4,
                height: 4,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgt::TextureDimension::D2,
            format: wgt::TextureFormat::Rgba8Snorm,
            usage: wgt::TextureUsages::COPY_SRC | wgt::TextureUsages::TEXTURE_BINDING,
            view_formats: Vec::new(),
        },
        None,
    );
    assert!(err.is_none(), "create_texture error: {err:?}");

    let (buffer, err) = global.device_create_buffer(
        device,
        &wgt::BufferDescriptor {
            label: Some(Cow::Borrowed("readback")),
            size: 256 * 4,
            usage: wgt::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        },
        None,
    );
    assert!(err.is_none(), "create_buffer error: {err:?}");

    let record_copy = || {
        let (encoder, err) = global.device_create_command_encoder(
            device,
            &wgt::CommandEncoderDescriptor::default(),
            None,
        );
        assert!(err.is_none(), "create_command_encoder error: {err:?}");
        global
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
                        bytes_per_row: Some(256),
                        rows_per_image: Some(4),
                    },
                },
                &wgt::Extent3d {
                    width: 4,
                    height: 4,
                    depth_or_array_layers: 1,
                },
            )
            .expect("encode copy_texture_to_buffer");
        let (cmd_buf, err) =
            global.command_encoder_finish(encoder, &wgt::CommandBufferDescriptor::default(), None);
        assert!(err.is_none(), "finish error: {err:?}");
        cmd_buf
    };

    let guard = FailZeroBufferGuard::install();
    let failed_cmd = record_copy();
    let submit_err = global
        .queue_submit(queue, &[failed_cmd])
        .expect_err("lazy zero_buffer OOM must return an error instead of panicking");
    assert!(
        matches!(submit_err.1, QueueSubmitError::Queue(DeviceError::OutOfMemory)),
        "expected QueueSubmitError::Queue(DeviceError::OutOfMemory), got {:?}",
        submit_err.1
    );
    drop(guard);

    let retry_cmd = record_copy();
    global
        .queue_submit(queue, &[retry_cmd])
        .expect("subsequent submit must allocate zero_buffer and succeed after transient OOM");
}

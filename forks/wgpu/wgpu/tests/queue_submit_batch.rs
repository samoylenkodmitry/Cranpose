//! A submission whose batch holds one invalid command buffer fails as a
//! whole, before it changes any state: wgpu reports the error of the invalid
//! buffer, the valid buffer beside it does not run (the noop backend runs
//! buffer commands on the buffers' memory), the failure loses no device, and
//! the queue takes the next submission as before. The invalid buffer either
//! uses a buffer destroyed after it was recorded or comes from an encoder
//! that failed.

use std::future::Future;
use std::pin::pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::task::{Context, Poll, Waker};

fn ready<T>(future: impl Future<Output = T>) -> T {
    match pin!(future).poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(value) => value,
        Poll::Pending => panic!("the noop backend answers at once"),
    }
}

/// A noop device and its queue, and whether the device was lost.
fn noop_device() -> (wgpu::Device, wgpu::Queue, Arc<AtomicBool>) {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::NOOP,
        backend_options: wgpu::BackendOptions {
            noop: wgpu::NoopBackendOptions::enabled(),
            ..Default::default()
        },
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    let adapter = ready(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
        .expect("the noop backend has an adapter");
    let (device, queue) = ready(adapter.request_device(&wgpu::DeviceDescriptor::default()))
        .expect("the noop device opens");
    let lost = Arc::new(AtomicBool::new(false));
    let seen = Arc::clone(&lost);
    device.set_device_lost_callback(move |_, _| seen.store(true, Ordering::SeqCst));
    (device, queue, lost)
}

const SIZE: u64 = 256;
const PATTERN: u8 = 0xAB;

fn buffer(device: &wgpu::Device, usage: wgpu::BufferUsages) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("batch buffer"),
        size: SIZE,
        usage,
        mapped_at_creation: false,
    })
}

/// A readable buffer that holds `PATTERN` in every byte.
fn patterned(device: &wgpu::Device) -> wgpu::Buffer {
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("patterned buffer"),
        size: SIZE,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: true,
    });
    buffer
        .slice(..)
        .get_mapped_range_mut()
        .expect("the buffer is mapped at creation")
        .copy_from_slice(&[PATTERN; SIZE as usize]);
    buffer.unmap();
    buffer
}

/// The bytes `buffer` holds once the queue's work is done.
fn contents(device: &wgpu::Device, buffer: &wgpu::Buffer) -> Vec<u8> {
    let slice = buffer.slice(..);
    slice.map_async(wgpu::MapMode::Read, |mapped| mapped.expect("the buffer maps"));
    device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("the noop queue finishes");
    let bytes = slice
        .get_mapped_range()
        .expect("the buffer is mapped")
        .to_vec();
    buffer.unmap();
    bytes
}

/// A command buffer that clears `target`.
fn clearing(device: &wgpu::Device, target: &wgpu::Buffer) -> wgpu::CommandBuffer {
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    encoder.clear_buffer(target, 0, None);
    encoder.finish()
}

/// A command buffer that copies from a buffer destroyed after it recorded.
fn using_a_destroyed_buffer(device: &wgpu::Device) -> wgpu::CommandBuffer {
    let source = buffer(device, wgpu::BufferUsages::COPY_SRC);
    let target = buffer(device, wgpu::BufferUsages::COPY_DST);
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    encoder.copy_buffer_to_buffer(&source, 0, &target, 0, SIZE);
    let commands = encoder.finish();
    source.destroy();
    commands
}

/// A command buffer whose encoder failed: a copy of a size that is no
/// multiple of four. Its own error is caught here.
fn from_a_failed_encoder(device: &wgpu::Device) -> wgpu::CommandBuffer {
    let source = buffer(device, wgpu::BufferUsages::COPY_SRC);
    let target = buffer(device, wgpu::BufferUsages::COPY_DST);
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    encoder.copy_buffer_to_buffer(&source, 0, &target, 0, 3);
    let commands = encoder.finish();
    let recorded = ready(scope.pop());
    assert!(recorded.is_some(), "the copy of 3 bytes fails its encoder");
    commands
}

/// The validation errors that submitting `batch` reports.
fn submit(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    batch: impl IntoIterator<Item = wgpu::CommandBuffer>,
) -> Option<String> {
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    queue.submit(batch);
    ready(scope.pop()).map(|error| error.to_string())
}

fn assert_the_batch_fails_whole(
    invalid: fn(&wgpu::Device) -> wgpu::CommandBuffer,
    invalid_first: bool,
    expected: &str,
) {
    let (device, queue, lost) = noop_device();
    let target = patterned(&device);
    let valid = clearing(&device, &target);
    let invalid = invalid(&device);
    let batch = if invalid_first {
        [invalid, valid]
    } else {
        [valid, invalid]
    };
    let error = submit(&device, &queue, batch).expect("the batch fails");
    assert!(
        error.contains(expected),
        "the batch reports the invalid buffer's error: {error}"
    );
    assert!(
        !lost.load(Ordering::SeqCst),
        "a batch that fails its validation loses no device"
    );
    assert!(
        contents(&device, &target).iter().all(|&byte| byte == PATTERN),
        "the valid buffer of the failed batch does not run"
    );
    assert_eq!(
        submit(&device, &queue, [clearing(&device, &target)]),
        None,
        "the queue takes the next submission"
    );
    assert!(
        contents(&device, &target).iter().all(|&byte| byte == 0),
        "the next submission runs"
    );
    assert!(!lost.load(Ordering::SeqCst));
}

const DESTROYED: &str = "has been destroyed";
const FAILED_ENCODER: &str = "Copy size 3 does not respect `COPY_BUFFER_ALIGNMENT`";

#[test]
fn a_buffer_using_a_destroyed_buffer_after_a_valid_one_fails_the_batch_whole() {
    assert_the_batch_fails_whole(using_a_destroyed_buffer, false, DESTROYED);
}

#[test]
fn a_buffer_using_a_destroyed_buffer_before_a_valid_one_fails_the_batch_whole() {
    assert_the_batch_fails_whole(using_a_destroyed_buffer, true, DESTROYED);
}

#[test]
fn a_buffer_of_a_failed_encoder_after_a_valid_one_fails_the_batch_whole() {
    assert_the_batch_fails_whole(from_a_failed_encoder, false, FAILED_ENCODER);
}

#[test]
fn a_buffer_of_a_failed_encoder_before_a_valid_one_fails_the_batch_whole() {
    assert_the_batch_fails_whole(from_a_failed_encoder, true, FAILED_ENCODER);
}

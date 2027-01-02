//! A submission whose batch holds one invalid command buffer fails as a
//! whole, before it changes any state: wgpu reports the error of the invalid
//! buffer, the valid buffer beside it does not run (the noop backend runs
//! buffer commands on the buffers' memory), the failure loses no device, and
//! the queue takes the next submission as before. The invalid buffer either
//! uses a buffer destroyed after it was recorded or comes from an encoder
//! that failed. Every buffer of the failed batch is submitted: submitted
//! again, it reports so and does not run. The same buffer twice in one batch
//! fails the batch the same way. An encoder that takes the commands of another
//! runs them ahead of its own, in one buffer, and fails with an encoder that
//! failed.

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

fn filled(device: &wgpu::Device, value: u8) -> wgpu::Buffer {
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("filled buffer"),
        size: SIZE,
        usage: wgpu::BufferUsages::MAP_WRITE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: true,
    });
    buffer
        .slice(..)
        .get_mapped_range_mut()
        .expect("the buffer is mapped at creation")
        .copy_from_slice(&[value; SIZE as usize]);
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

#[test]
fn canceled_read_reports_an_error_and_allows_the_next_read() {
    let (device, _queue, lost) = noop_device();
    let target = patterned(&device);
    let (sender, result) = std::sync::mpsc::channel();
    target.slice(..).map_async(wgpu::MapMode::Read, move |mapped| {
        sender.send(mapped).unwrap();
    });
    target.unmap();
    device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("the noop queue finishes");
    assert!(result.try_recv().expect("canceled read must finish").is_err());
    assert_eq!(contents(&device, &target), [PATTERN; SIZE as usize]);
    assert!(!lost.load(Ordering::SeqCst));
}

#[test]
fn a_canceled_batch_waits_for_its_other_reads_and_can_be_reused() {
    let (device, _queue, lost) = noop_device();
    let first = patterned(&device);
    let second = patterned(&device);
    let mut batch = wgpu::BufferMapBatch::default();
    for target in [&first, &second] {
        target.slice(..).map_async_batched(wgpu::MapMode::Read, batch.clone());
    }
    first.unmap();
    assert!(batch.take_result().is_none());
    let mut duplicate = wgpu::BufferMapBatch::default();
    second.slice(..).map_async_batched(wgpu::MapMode::Read, duplicate.clone());
    assert!(duplicate.take_result().unwrap().is_err());
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    assert!(batch.take_result().unwrap().is_err());
    assert_eq!(&*second.slice(..).get_mapped_range().unwrap(), &[PATTERN; SIZE as usize]);
    second.unmap();
    first.slice(..).map_async_batched(wgpu::MapMode::Read, batch.clone());
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    batch.take_result().unwrap().unwrap();
    assert_eq!(&*first.slice(..).get_mapped_range().unwrap(), &[PATTERN; SIZE as usize]);
    first.unmap();
    assert!(!lost.load(Ordering::SeqCst));
}

#[test]
fn interleaved_reads_keep_the_bytes_of_each_submission_and_idle_buffer() {
    let (device, queue, lost) = noop_device();
    let targets: Vec<_> = (0..24).map(|_| patterned(&device)).collect();
    for round in 0..3_u8 {
        for batch in [0, 1] {
            let mut encoder = device.create_command_encoder(&Default::default());
            for index in (batch..targets.len()).step_by(3) {
                let source = filled(&device, round + index as u8);
                encoder.copy_buffer_to_buffer(&source, 0, &targets[index], 0, SIZE);
            }
            queue.submit([encoder.finish()]);
        }
        for target in targets.iter().rev() {
            target
                .slice(..)
                .map_async(wgpu::MapMode::Read, |mapped| mapped.expect("read"));
        }
        device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("both batches finish");
        for (index, target) in targets.iter().enumerate() {
            let expected = if index % 3 == 2 {
                PATTERN
            } else {
                round + index as u8
            };
            assert_eq!(
                &*target.slice(..).get_mapped_range().expect("mapped"),
                &[expected; SIZE as usize]
            );
            target.unmap();
        }
    }
    assert!(!lost.load(Ordering::SeqCst));
}

#[test]
fn a_canceled_staging_map_leaves_the_next_upload_writable() {
    let (device, queue, lost) = noop_device();
    let target = patterned(&device);
    let mut belt = wgpu::util::StagingBelt::new(device.clone(), SIZE);
    let size = wgpu::BufferSize::new(SIZE).unwrap();
    enum Cancel {
        Recall,
        OnSubmit,
        Encoder,
    }
    for (cancel, byte) in [(Cancel::Recall, 0x71), (Cancel::OnSubmit, 0x72), (Cancel::Encoder, 0x73)] {
        let mut encoder = device.create_command_encoder(&Default::default());
        let staging = belt.allocate(size, size).buffer().clone();
        encoder.copy_buffer_to_buffer(&staging, 0, &target, 0, SIZE);
        match cancel {
            Cancel::Recall => {
                belt.finish();
                queue.submit([encoder.finish()]);
                belt.recall();
                staging.unmap();
            }
            Cancel::OnSubmit => {
                belt.finish_and_recall_on_submit(&encoder);
                queue.submit([encoder.finish()]);
                staging.unmap();
            }
            Cancel::Encoder => {
                belt.finish_and_recall_on_submit(&encoder);
                drop(encoder);
            }
        }
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();

        let mut encoder = device.create_command_encoder(&Default::default());
        belt.write_buffer(&mut encoder, &target, 0, size)
            .copy_from_slice(&[byte; SIZE as usize]);
        belt.finish();
        queue.submit([encoder.finish()]);
        belt.recall();
        assert_eq!(contents(&device, &target), [byte; SIZE as usize]);
    }
    assert!(!lost.load(Ordering::SeqCst));
}

#[test]
fn repeated_uploads_preserve_every_byte_across_both_recall_paths() {
    let (device, queue, lost) = noop_device();
    let target = patterned(&device);
    let idle = patterned(&device);
    let mut belt = wgpu::util::StagingBelt::new(device.clone(), 16);
    for frame in 0..4_u8 {
        let mut encoder = device.create_command_encoder(&Default::default());
        let mut expected = [0; SIZE as usize];
        for (index, piece) in expected.chunks_exact_mut(8).enumerate() {
            piece.fill(frame * 32 + index as u8);
            belt.write_buffer(
                &mut encoder,
                &target,
                (index * 8) as u64,
                wgpu::BufferSize::new(8).unwrap(),
            )
            .copy_from_slice(piece);
        }
        if frame % 2 == 0 {
            belt.finish();
            queue.submit([encoder.finish()]);
            // This read is ready before any of the pending writes return.
            idle.slice(..).map_async(wgpu::MapMode::Read, |mapped| {
                mapped.expect("the unsubmitted buffer maps")
            });
            belt.recall();
        } else {
            belt.finish_and_recall_on_submit(&encoder);
            queue.submit([encoder.finish()]);
        }
        assert_eq!(contents(&device, &target), expected);
        if frame % 2 == 0 {
            assert_eq!(
                &*idle.slice(..).get_mapped_range().expect("the read completes"),
                &[PATTERN; SIZE as usize]
            );
            idle.unmap();
        }
        belt.discard_free_chunks();
    }
    assert!(!lost.load(Ordering::SeqCst));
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

/// A second handle of the wgpu-core command buffer behind `commands`:
/// submitting it submits `commands` again.
fn again(commands: &wgpu::CommandBuffer) -> wgpu::CommandBuffer {
    wgpu::CommandBuffer::from_core(commands.as_core().expect("the noop backend runs on wgpu-core"))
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

const SUBMITTED: &str = "This command buffer has already been submitted";

/// Submits `batch`, which clears `target` if it runs, and checks that it
/// fails with `expected`, runs none of it and loses no device.
fn assert_fails_without_running(
    (device, queue, lost): &(wgpu::Device, wgpu::Queue, Arc<AtomicBool>),
    target: &wgpu::Buffer,
    batch: impl IntoIterator<Item = wgpu::CommandBuffer>,
    expected: &str,
) {
    let error = submit(device, queue, batch).expect("the batch fails");
    assert!(error.contains(expected), "the batch reports `{expected}`: {error}");
    assert!(
        !lost.load(Ordering::SeqCst),
        "a batch that fails its validation loses no device"
    );
    assert!(
        contents(device, target).iter().all(|&byte| byte == PATTERN),
        "no buffer of the failed batch runs"
    );
}

/// Checks that the queue takes the next submission and runs it.
fn assert_the_queue_goes_on(
    (device, queue, lost): &(wgpu::Device, wgpu::Queue, Arc<AtomicBool>),
    target: &wgpu::Buffer,
) {
    assert_eq!(
        submit(device, queue, [clearing(device, target)]),
        None,
        "the queue takes the next submission"
    );
    assert!(
        contents(device, target).iter().all(|&byte| byte == 0),
        "the next submission runs"
    );
    assert!(!lost.load(Ordering::SeqCst));
}

fn assert_the_batch_fails_whole(
    invalid: fn(&wgpu::Device) -> wgpu::CommandBuffer,
    invalid_first: bool,
    expected: &str,
) {
    let noop = noop_device();
    let device = &noop.0;
    let target = patterned(device);
    let valid = clearing(device, &target);
    let invalid = invalid(device);
    let resubmitted = [again(&valid), again(&invalid)];
    let batch = if invalid_first {
        [invalid, valid]
    } else {
        [valid, invalid]
    };
    assert_fails_without_running(&noop, &target, batch, expected);
    for commands in resubmitted {
        assert_fails_without_running(&noop, &target, [commands], SUBMITTED);
    }
    assert_the_queue_goes_on(&noop, &target);
}

const DESTROYED: &str = "has been destroyed";
const FAILED_ENCODER: &str = "Copy size 3 does not respect `COPY_BUFFER_ALIGNMENT`";

#[test]
fn submission_validates_replaced_bind_groups_after_repeated_bindings() {
    let noop = noop_device();
    let device = &noop.0;
    let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: None,
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: true,
                min_binding_size: None,
            },
            count: None,
        }],
    });
    let group = |uniform: &wgpu::Buffer| {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: uniform,
                    offset: 0,
                    size: wgpu::BufferSize::new(16),
                }),
            }],
        })
    };
    let repeated = group(&device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: SIZE * 2,
        usage: wgpu::BufferUsages::UNIFORM,
        mapped_at_creation: false,
    }));
    let replaced = buffer(device, wgpu::BufferUsages::UNIFORM);
    let once = group(&replaced);
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_compute_pass(&Default::default());
        for _ in 0..12 {
            pass.set_bind_group(0, &repeated, &[0]);
            pass.set_bind_group(0, &repeated, &[SIZE as u32]);
        }
        pass.set_bind_group(0, &once, &[0]);
        pass.set_bind_group(0, &repeated, &[0]);
    }
    let commands = encoder.finish();
    replaced.destroy();
    let target = patterned(device);
    assert_fails_without_running(&noop, &target, [clearing(device, &target), commands], DESTROYED);
    assert_the_queue_goes_on(&noop, &target);

    let other = group(&buffer(device, wgpu::BufferUsages::UNIFORM));
    for middle in [&repeated, &other] {
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_bind_group(0, &repeated, &[0]);
            pass.set_bind_group(0, middle, &[0]);
            pass.set_bind_group(0, &repeated, &[1]);
        }
        drop(encoder.finish());
        assert!(ready(scope.pop()).is_some(), "the repeated offset is misaligned");
    }
}

#[test]
fn the_same_buffer_twice_in_a_batch_fails_the_batch_whole() {
    let noop = noop_device();
    let target = patterned(&noop.0);
    let commands = clearing(&noop.0, &target);
    let twice = again(&commands);
    assert_fails_without_running(&noop, &target, [commands, twice], SUBMITTED);
    assert_the_queue_goes_on(&noop, &target);
}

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

#[test]
fn the_commands_an_encoder_takes_run_ahead_of_its_own() {
    let (device, queue, _) = noop_device();
    let [first, last] = [(); 2].map(|()| patterned(&device));
    let passed_on = buffer(&device, wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST);
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    encoder.copy_buffer_to_buffer(&passed_on, 0, &last, 0, SIZE);
    encoder.clear_buffer(&first, 0, None);
    let mut ahead = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    ahead.clear_buffer(&passed_on, 0, None);
    ahead.copy_buffer_to_buffer(&passed_on, 0, &last, 0, SIZE);
    let source = filled(&device, 1);
    ahead.copy_buffer_to_buffer(&source, 0, &passed_on, 0, SIZE);
    assert!(encoder.record_first(ahead).is_none(), "wgpu-core merges the encoders");
    assert_eq!(submit(&device, &queue, [encoder.finish()]), None);
    assert_eq!(contents(&device, &last), [1; SIZE as usize]);
    assert_eq!(contents(&device, &first), [0; SIZE as usize]);
}

#[test]
fn an_encoder_runs_the_commands_it_takes_later_ahead_of_those_it_took() {
    const STEP: u64 = 4;
    let (device, queue, _) = noop_device();
    let target = patterned(&device);
    // The step writes its number over all but the places of the steps before
    // it, so each place shows the last step that ran there.
    let step = |number: u8| {
        let source = filled(&device, number);
        let start = u64::from(number) * STEP;
        let mut encoder =
            device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        encoder.copy_buffer_to_buffer(&source, 0, &target, start, SIZE - start);
        encoder
    };
    let mut taker = step(3);
    let mut ahead = step(2);
    assert!(ahead.record_first(step(1)).is_none());
    assert!(taker.record_first(ahead).is_none());
    assert!(taker.record_first(step(0)).is_none());
    assert_eq!(submit(&device, &queue, [taker.finish()]), None);
    let shown = contents(&device, &target);
    let expected: [u8; SIZE as usize] =
        core::array::from_fn(|place| u8::try_from(place / STEP as usize).unwrap_or(3).min(3));
    assert_eq!(shown, expected);
}

#[test]
fn an_encoder_that_takes_the_commands_of_a_failed_one_fails() {
    let noop = noop_device();
    let device = &noop.0;
    let target = patterned(device);
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    encoder.clear_buffer(&target, 0, None);
    let mut failed = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    let source = buffer(device, wgpu::BufferUsages::COPY_SRC);
    failed.copy_buffer_to_buffer(&source, 0, &target, 0, 3);
    drop(encoder.record_first(failed));
    let commands = encoder.finish();
    assert!(ready(scope.pop()).is_some(), "the encoder reports the failed copy");
    assert_fails_without_running(&noop, &target, [commands], FAILED_ENCODER);
    assert_the_queue_goes_on(&noop, &target);
}

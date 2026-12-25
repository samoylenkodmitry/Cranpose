use super::*;

#[test]
fn discarded_copies_and_reused_staging_keep_destination_offsets() {
    let (_lock, device, queue) = super::super::upload_test_device();
    let destination = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 16,
        usage: wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 16,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut uploads = BufferUploads::default();
    let mut expected = [0u8; 16];
    for frame in 1..=24u8 {
        let mut abandoned = device.create_command_encoder(&Default::default());
        uploads.write(&device, Some(&mut abandoned), &destination, 0, &[255; 4]);
        drop(abandoned);
        uploads.reset();

        let mut encoder = device.create_command_encoder(&Default::default());
        let offset = 4 + usize::from(frame % 3) * 4;
        expected[offset..offset + 4].fill(frame);
        uploads.write(
            &device,
            Some(&mut encoder),
            &destination,
            offset as u64,
            &[frame; 4],
        );
        encoder.copy_buffer_to_buffer(&destination, 0, &readback, 0, 16);
        uploads.finish();
        let submission = queue.submit([encoder.finish()]);
        uploads.recall();
        assert_eq!(
            super::super::read_uploaded_bytes(&device, &readback, submission),
            expected
        );
        uploads.reset();
    }
}

#[test]
fn a_write_longer_than_a_staging_chunk_lands_whole_at_its_offset() {
    const OFFSET: usize = 8;
    const LEN: usize = 2 * STAGING_CHUNK_BYTES as usize + 1_000;
    let (_lock, device, queue) = super::super::upload_test_device();
    let size = (OFFSET + LEN) as u64;
    let destination = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size,
        usage: wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let bytes: Vec<u8> = (0..LEN).map(|index| (index % 251) as u8).collect();
    let mut uploads = BufferUploads::default();
    let mut encoder = device.create_command_encoder(&Default::default());
    let written = uploads.write(
        &device,
        Some(&mut encoder),
        &destination,
        OFFSET as u64,
        &bytes,
    );
    encoder.copy_buffer_to_buffer(&destination, 0, &readback, 0, size);
    uploads.finish();
    let submission = queue.submit([encoder.finish()]);
    uploads.recall();
    assert_eq!(written, LEN as u64);
    let read = super::super::read_uploaded_bytes(&device, &readback, submission);
    assert_eq!(&read[..OFFSET], &[0; OFFSET]);
    assert!(
        read[OFFSET..] == bytes[..],
        "every piece of the write lands at its place"
    );
}

#[test]
fn queued_writes_land_in_order_across_frames_and_buffers() {
    let (_lock, device, queue) = super::super::upload_test_device();
    let buffer = |size: u64, usage: wgpu::BufferUsages| {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size,
            usage,
            mapped_at_creation: false,
        })
    };
    let copy = wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST;
    let read = wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST;
    let first = buffer(32, copy);
    let second = buffer(16, copy);
    let readback = [buffer(32, read), buffer(16, read)];
    let mut uploads = BufferUploads::default();
    uploads.batch_queued(Some(device.clone()));
    let mut expected = ([0u8; 32], [0u8; 16]);
    for (frame, words) in (1..).zip([3_001, 90_000, 400_000, 70_000, 800_000, 4]) {
        let large: Vec<u8> = (0..=250_u8)
            .cycle()
            .map(|byte| byte ^ frame)
            .take(4 * words)
            .collect();
        let scratch = buffer(large.len() as u64, copy);
        let scratch_read = buffer(large.len() as u64, read);
        queue.write_before_passes(&mut uploads, &first, 0, &[frame; 8]);
        queue.write_before_passes(&mut uploads, &first, 8, &[frame + 100; 4]);
        queue.write_before_passes(&mut uploads, &second, 4, &[frame; 8]);
        let half = large.len() / 8 * 4;
        queue.write_before_passes(&mut uploads, &scratch, 0, &large[..half]);
        queue.write_before_passes(&mut uploads, &first, 4, &[frame + 50; 8]);
        queue.write_before_passes(&mut uploads, &second, 0, &[]);
        queue.write_before_passes(&mut uploads, &scratch, half as u64, &large[half..]);
        expected.0[..4].fill(frame);
        expected.0[4..12].fill(frame + 50);
        expected.1[4..12].fill(frame);
        uploads.flush_queued(&queue);
        let mut encoder = uploads
            .take_before_passes()
            .expect("queued writes copy ahead of the passes");
        encoder.copy_buffer_to_buffer(&first, 0, &readback[0], 0, 32);
        encoder.copy_buffer_to_buffer(&second, 0, &readback[1], 0, 16);
        encoder.copy_buffer_to_buffer(&scratch, 0, &scratch_read, 0, large.len() as u64);
        let submission = queue.submit([encoder.finish()]);
        assert!(
            super::super::read_uploaded_bytes(&device, &scratch_read, submission.clone()) == large,
            "frame {frame}: a large buffer's halves land at their places"
        );
        assert_eq!(
            super::super::read_uploaded_bytes(&device, &readback[0], submission.clone()),
            expected.0
        );
        assert_eq!(
            super::super::read_uploaded_bytes(&device, &readback[1], submission),
            expected.1
        );
        uploads.recall();
        uploads.reset();
    }
}

#[test]
fn a_write_too_large_for_a_block_keeps_its_turn() {
    const LARGE: usize = 5 * 1024 * 1024;
    const SMALL: usize = 64 * 1024;
    let (_lock, device, queue) = super::super::upload_test_device();
    let buffer = |usage: wgpu::BufferUsages| {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: LARGE as u64,
            usage,
            mapped_at_creation: false,
        })
    };
    let copy = wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST;
    let destination = buffer(copy);
    let other = buffer(copy);
    let readback = buffer(wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST);
    let mut uploads = BufferUploads::default();
    uploads.batch_queued(Some(device.clone()));
    // Small writes: whether each goes to the large write's buffer, and where.
    type Writes = &'static [(bool, usize)];
    // The writes of a frame before and after the large one. The fourth frame's
    // outgrow the block that they start in.
    let turns: [(Writes, Writes); 4] = [
        (&[], &[(true, SMALL)]),
        (&[(false, 0)], &[]),
        (&[(true, SMALL), (false, 0)], &[(true, 0)]),
        (
            &[
                (true, SMALL),
                (false, 0),
                (false, SMALL),
                (false, 0),
                (false, SMALL),
            ],
            &[],
        ),
    ];
    for (frame, (before, after)) in (1..).zip(turns) {
        let mut expected = vec![frame; LARGE];
        let small = |uploads: &mut BufferUploads, (same, at): (bool, usize), byte: u8| {
            let into = if same { &destination } else { &other };
            queue.write_before_passes(uploads, into, at as u64, &vec![byte; SMALL]);
        };
        for write in before {
            small(&mut uploads, *write, frame + 100);
        }
        queue.write_before_passes(&mut uploads, &destination, 0, &expected);
        for write in after {
            small(&mut uploads, *write, frame + 200);
            expected[write.1..][..SMALL].fill(frame + 200);
        }
        uploads.flush_queued(&queue);
        let mut encoder = uploads.take_before_passes().unwrap_or_else(|| {
            device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default())
        });
        encoder.copy_buffer_to_buffer(&destination, 0, &readback, 0, LARGE as u64);
        let submission = queue.submit([encoder.finish()]);
        uploads.recall();
        assert!(
            super::super::read_uploaded_bytes(&device, &readback, submission) == expected,
            "frame {frame}: each write of the frame lands in its turn"
        );
        uploads.reset();
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn bulk_upload_lands_whole_across_consecutive_and_isolated_frames() {
    const OFFSET: usize = 256;
    const LARGE_OFFSET_LEN: usize = BULK_UPLOAD_BYTES + 1_024;
    const TOTAL_LEN: usize = OFFSET + LARGE_OFFSET_LEN;
    let (_lock, device, queue) = super::super::upload_test_device();
    let size = TOTAL_LEN as u64;
    let destination = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size,
        usage: wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut uploads = BufferUploads::default();
    let mut expected = vec![0u8; TOTAL_LEN];
    // Frame 0: isolated bulk write. Frames 1-2: consecutive large writes fall
    // back to the belt. Frame 3: small write resets the window so Frame 4
    // takes the bulk path again.
    let frames = [
        (0usize, BULK_UPLOAD_BYTES),
        (OFFSET, LARGE_OFFSET_LEN),
        (0usize, BULK_UPLOAD_BYTES),
        (0usize, 16usize),
        (OFFSET, LARGE_OFFSET_LEN),
    ];
    for (frame, (offset, len)) in frames.into_iter().enumerate() {
        let bytes: Vec<u8> = (0..len)
            .map(|i| u8::try_from((i * 31 + frame * 17 + offset) % 251).expect("pattern fits u8"))
            .collect();
        let mut encoder = device.create_command_encoder(&Default::default());
        let written = uploads.write(
            &device,
            Some(&mut encoder),
            &destination,
            offset as u64,
            &bytes,
        );
        encoder.copy_buffer_to_buffer(&destination, 0, &readback, 0, size);
        uploads.finish();
        let submission = queue.submit([encoder.finish()]);
        uploads.recall();
        uploads.reset();
        crate::retired::destroy();
        assert_eq!(written, len as u64);
        expected[offset..offset + len].copy_from_slice(&bytes);
        let read = super::super::read_uploaded_bytes(&device, &readback, submission);
        assert!(
            read == expected,
            "frame {frame}: upload of {len} bytes at offset {offset} lands whole"
        );
    }
}

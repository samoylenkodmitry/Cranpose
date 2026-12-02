use std::time::{Duration, Instant};

use crate::{
    Adapter as _, CommandEncoder as _, Device as _, Instance as _, InstanceDescriptor, Queue as _,
};

#[test]
fn completed_command_buffer_releases_from_fence_without_next_submit() {
    let instance = unsafe {
        super::Instance::init(&InstanceDescriptor {
            name: "fence-release-test",
            flags: wgt::InstanceFlags::empty(),
            memory_budget_thresholds: Default::default(),
            backend_options: Default::default(),
            telemetry: None,
            display: None,
        })
    }
    .expect("Metal instance should initialize");

    let exposed = unsafe { instance.enumerate_adapters(None) }
        .into_iter()
        .next()
        .expect("Metal host should expose an adapter");

    let open = unsafe {
        exposed.adapter.open(
            wgt::Features::empty(),
            &wgt::Limits::default(),
            &wgt::MemoryHints::default(),
        )
    }
    .expect("Metal device should open");

    let fence = unsafe { open.device.create_fence() }.expect("Metal fence should create");
    let mut encoder = unsafe {
        open.device
            .create_command_encoder(&crate::CommandEncoderDescriptor {
                label: Some("fence-release-encoder"),
                queue: &open.queue,
            })
    }
    .expect("Metal command encoder should create");

    unsafe {
        encoder
            .begin_encoding(Some("fence-release-cb"))
            .expect("Metal command buffer should begin");
        let cmd_buf = encoder
            .end_encoding()
            .expect("Metal command buffer should end");
        open.queue
            .submit(&[&cmd_buf], &[], (&fence, 1))
            .expect("Metal submit should succeed");
        drop(cmd_buf);

        let done = open
            .device
            .wait(&fence, 1, Some(Duration::from_secs(5)))
            .expect("Metal fence wait should succeed");
        assert!(done, "submitted Metal command buffer should complete");
    }

    // `wait` wakes immediately after the completion handler writes `sync` and
    // notifies the condvar; the handler drains `pending_command_buffers` on the
    // very next line without any further submit.
    let deadline = Instant::now() + Duration::from_secs(2);
    while !fence.pending_command_buffers.read().is_empty() && Instant::now() < deadline {
        std::thread::yield_now();
    }
    assert!(
        fence.pending_command_buffers.read().is_empty(),
        "completed command buffer should not remain retained in Fence::pending_command_buffers until the next submit"
    );

    drop(encoder);
    unsafe {
        open.device.destroy_fence(fence);
    }
}

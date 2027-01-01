//! Hands a recorded frame to the GPU: the parts of its heavy draws first,
//! each in a submit of its own, then the rest.

use std::sync::Arc;

use web_time::Instant;

use super::{
    frame_graph_pass_telemetry_threshold_ms,
    pass_timing::{PassTimer, tool_label},
    take_render_pass_labels, take_upload_write_calls,
};
use crate::draw_cost::DrawClock;

// The parts of a frame that end before its last submit, in their order.
#[derive(Default)]
pub(super) struct FrameCuts(Vec<(wgpu::CommandBuffer, Arc<DrawClock>)>);

impl FrameCuts {
    // Ends the submit that `encoder` records into with a part of the draw
    // that `clock` times.
    pub(super) fn cut(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        clock: &Arc<DrawClock>,
    ) {
        let next = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: tool_label(Some("Frame after a heavy draw's part")),
        });
        let part = std::mem::replace(encoder, next).finish();
        self.0.push((part, Arc::clone(clock)));
    }

    pub(super) fn count(&self) -> u32 {
        u32::try_from(self.0.len()).unwrap_or(u32::MAX)
    }
}

// What a frame handed to the GPU.
pub(super) struct SubmittedFrame {
    pub(super) submission: Option<wgpu::SubmissionIndex>,
    // The buffer writes that it carried.
    pub(super) upload_writes: u32,
    pub(super) submit_count: u32,
    pub(super) command_buffers: u32,
}

// Submits the frame: what `before_passes` copies, the parts that `cuts`
// holds and `encoder`. The copies share the command buffer of the passes: one
// more costs the driver a pool, a begin and an end each frame.
pub(super) fn submit_frame(
    queue: &wgpu::Queue,
    mut before_passes: Option<wgpu::CommandEncoder>,
    (cuts, mut encoder): (FrameCuts, wgpu::CommandEncoder),
    pass_timer: Option<&PassTimer>,
) -> SubmittedFrame {
    let submit_count = 1 + cuts.count();
    let mut command_buffers = submit_count;
    for (part, clock) in cuts.0 {
        let copies = before_passes.take().map(wgpu::CommandEncoder::finish);
        command_buffers += u32::from(copies.is_some());
        queue.submit(copies.into_iter().chain(std::iter::once(part)));
        clock.submitted(queue);
    }
    let before_passes = before_passes.and_then(|copies| encoder.record_first(copies));
    command_buffers += u32::from(before_passes.is_some());
    let (submission, upload_writes) = submit_with_timing(queue, encoder, before_passes);
    if let Some(timer) = pass_timer {
        timer.frame_submitted(queue);
    }
    SubmittedFrame {
        submission,
        upload_writes,
        submit_count,
        command_buffers,
    }
}

pub(super) fn submit(
    queue: &wgpu::Queue,
    encoder: wgpu::CommandEncoder,
    before_passes: Option<wgpu::CommandEncoder>,
) -> (Option<wgpu::SubmissionIndex>, u32) {
    let submission = queue.submit(
        before_passes
            .map(wgpu::CommandEncoder::finish)
            .into_iter()
            .chain(std::iter::once(encoder.finish())),
    );
    (submission, take_upload_write_calls())
}

fn submit_with_timing(
    queue: &wgpu::Queue,
    encoder: wgpu::CommandEncoder,
    before_passes: Option<wgpu::CommandEncoder>,
) -> (Option<wgpu::SubmissionIndex>, u32) {
    let Some(threshold_ms) = frame_graph_pass_telemetry_threshold_ms() else {
        return submit(queue, encoder, before_passes);
    };
    let finish_start = Instant::now();
    let before_passes = before_passes.map(wgpu::CommandEncoder::finish);
    let command_buffer = encoder.finish();
    let submit_start = Instant::now();
    let submission = queue.submit(
        before_passes
            .into_iter()
            .chain(std::iter::once(command_buffer)),
    );
    let submit_end = Instant::now();

    let finish_ms = submit_start.duration_since(finish_start).as_secs_f64() * 1000.0;
    let submit_ms = submit_end.duration_since(submit_start).as_secs_f64() * 1000.0;
    let upload_writes = take_upload_write_calls();
    let pass_labels = take_render_pass_labels();
    if finish_ms + submit_ms >= threshold_ms {
        let pass_total: u32 = pass_labels.iter().map(|(_, count)| count).sum();
        let split = pass_labels
            .iter()
            .map(|(label, count)| format!("[{label}]={count}"))
            .collect::<Vec<_>>()
            .join(" ");
        log::warn!(
            "[wgpu-render-stage:submit] finish_ms={finish_ms:.3} submit_ms={submit_ms:.3} \
             upload_writes={upload_writes} passes={pass_total} {split}"
        );
    }
    (submission, upload_writes)
}

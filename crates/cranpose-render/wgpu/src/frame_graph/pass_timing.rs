use std::{
    cell::{Cell, RefCell},
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
    },
};

use super::submit::submit;

const QUERY_CAPACITY: u32 = 512;

const READBACK_SLOTS: usize = 4;

const SLOT_FREE: u8 = 0;
const SLOT_PENDING: u8 = 1;
const SLOT_MAPPED: u8 = 2;
const SLOT_FAILED: u8 = 3;
const SLOT_RECORDING: u8 = 4;
const SLOT_READY: u8 = 5;
const SLOT_RESOLVING: u8 = 6;

const PRINT_CADENCE_FRAMES: u64 = 60;

/// One label's aggregate inside the current print window.
#[derive(Clone, Debug, PartialEq)]
pub struct GpuPassTimingEntry {
    /// The label the passes were recorded under.
    pub label: String,
    /// GPU time the label's passes took in the window, in milliseconds.
    pub total_ms: f64,
    /// How many passes carried the label in the window.
    pub passes: u64,
}

/// GPU time by pass label, aggregated since the last `[GPU-PASS]` print.
/// Check the invalid and dropped counters before comparing workloads; rejected
/// frames contribute neither time nor passes to this report.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GpuPassTimingReport {
    /// Submitted frames accounted in this window, including frames whose passes
    /// were untimed (such as clear-only frames rendered straight to a surface).
    pub frames: u32,
    /// Frames rejected because their timestamps were incomplete or invalid.
    pub invalid_frames: u32,
    /// Frames omitted because no query slot was free or a readback failed.
    pub dropped_frames: u64,
    /// Passes omitted because the frame exceeded the query budget.
    pub dropped_passes: u64,
    /// Total GPU span — earliest pass begin to latest pass end, summed over
    /// the window's frames. Per-label times are stage-boundary occupancy
    /// windows that overlap on pipelined GPUs and can sum past the frame;
    /// this span is the frame-level wall number they cannot give.
    pub span_ms: f64,
    /// Entries sorted by descending GPU time.
    pub entries: Vec<GpuPassTimingEntry>,
}

#[derive(Clone, Copy, Default)]
struct LabelTotal {
    nanoseconds: u64,
    passes: u64,
}

struct ReadbackSlot {
    query_set: wgpu::QuerySet,
    buffer: wgpu::Buffer,
    state: Arc<AtomicU8>,
    passes: RefCell<Vec<(u16, u32)>>,
    incomplete: Cell<bool>,
    // The newest tick the slot's last frame read; None when its readback
    // was dropped. A sample of the next frame at or below it was not taken:
    // Metal leaves the sample of a stage that did not run as the last frame
    // left it, and resets no query.
    newest_tick: Cell<Option<u64>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FrameSlot {
    Idle,
    Untimed,
    Recording(usize),
    Dropped,
}

// The timer of a frame graph's passes, while the diagnostic switch asks for
// one.
#[derive(Default)]
pub(super) struct PassTiming(Option<PassTimer>);

impl PassTiming {
    pub(super) fn for_device(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        Self(PassTimer::for_device(device, queue))
    }

    // A build without the switches never has a timer. The compiler cannot
    // tell from the field, so the constant tells it, and the timer's code
    // leaves such a build.
    pub(super) fn timer(&self) -> Option<&PassTimer> {
        if cranpose_core::Diagnostics::BUILT_IN {
            self.0.as_ref()
        } else {
            None
        }
    }
}

pub(crate) struct PassTimer {
    frame_slot: Cell<FrameSlot>,
    resolve_buffer: wgpu::Buffer,
    period_ns: f32,
    cursor: Cell<u32>,
    labels: RefCell<Vec<String>>,
    totals: RefCell<Vec<LabelTotal>>,
    slots: Vec<ReadbackSlot>,
    frame_index: Cell<u64>,
    frames_harvested: Cell<u32>,
    invalid_frames: Cell<u32>,
    span_nanoseconds: Cell<u64>,
    dropped_passes: Cell<u64>,
    dropped_frames: Cell<u64>,
}

impl PassTimer {
    #[expect(clippy::print_stderr, reason = "explains why no timings come")]
    fn for_device(device: &wgpu::Device, queue: &wgpu::Queue) -> Option<Self> {
        if !cranpose_core::DIAGNOSTICS.gpu_pass_timing.flag() {
            return None;
        }
        if !device.features().contains(wgpu::Features::TIMESTAMP_QUERY) {
            eprintln!(
                "[GPU-PASS] CRANPOSE_GPU_PASS_TIMING is set but the adapter lacks TIMESTAMP_QUERY; passes will not be timed"
            );
            return None;
        }
        let buffer_size = u64::from(QUERY_CAPACITY) * u64::from(wgpu::QUERY_SIZE);
        let resolve_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Pass Timing Resolve Buffer"),
            size: buffer_size,
            usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let slots = (0..READBACK_SLOTS)
            .map(|_| ReadbackSlot {
                query_set: device.create_query_set(&wgpu::QuerySetDescriptor {
                    label: Some("Pass Timing Query Set"),
                    ty: wgpu::QueryType::Timestamp,
                    count: QUERY_CAPACITY,
                }),
                buffer: device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("Pass Timing Readback Buffer"),
                    size: buffer_size,
                    usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                    mapped_at_creation: false,
                }),
                state: Arc::new(AtomicU8::new(SLOT_FREE)),
                passes: RefCell::new(Vec::new()),
                incomplete: Cell::new(false),
                newest_tick: Cell::new(Some(0)),
            })
            .collect();
        Some(Self {
            frame_slot: Cell::new(FrameSlot::Idle),
            resolve_buffer,
            period_ns: queue.get_timestamp_period(),
            cursor: Cell::new(0),
            labels: RefCell::new(Vec::new()),
            totals: RefCell::new(Vec::new()),
            slots,
            frame_index: Cell::new(0),
            frames_harvested: Cell::new(0),
            invalid_frames: Cell::new(0),
            span_nanoseconds: Cell::new(0),
            dropped_passes: Cell::new(0),
            dropped_frames: Cell::new(0),
        })
    }

    pub(crate) fn query_set(&self) -> &wgpu::QuerySet {
        let FrameSlot::Recording(slot_index) = self.frame_slot.get() else {
            unreachable!("timed pass has a query slot");
        };
        &self.slots[slot_index].query_set
    }

    pub(crate) fn note_untimed_pass(&self) {
        if self.frame_slot.get() == FrameSlot::Idle {
            self.frame_slot.set(FrameSlot::Untimed);
        }
    }

    pub(crate) fn begin_pass(&self, label: &str) -> Option<(u32, u32)> {
        let slot_index = match self.frame_slot.get() {
            FrameSlot::Idle | FrameSlot::Untimed => {
                let Some(slot_index) = self
                    .slots
                    .iter()
                    .position(|slot| slot.state.load(Ordering::Acquire) == SLOT_FREE)
                else {
                    self.dropped_frames.set(self.dropped_frames.get() + 1);
                    self.frame_slot.set(FrameSlot::Dropped);
                    return None;
                };
                self.frame_slot.set(FrameSlot::Recording(slot_index));
                self.slots[slot_index]
                    .state
                    .store(SLOT_RECORDING, Ordering::Release);
                self.slots[slot_index].incomplete.set(false);
                slot_index
            }
            FrameSlot::Recording(slot_index) => slot_index,
            FrameSlot::Dropped => return None,
        };
        let begin = self.cursor.get();
        if begin + 2 > QUERY_CAPACITY {
            self.dropped_passes.set(self.dropped_passes.get() + 1);
            self.slots[slot_index].incomplete.set(true);
            return None;
        }
        self.cursor.set(begin + 2);
        let label_id = self.intern(label);
        self.slots[slot_index]
            .passes
            .borrow_mut()
            .push((label_id, begin));
        Some((begin, begin + 1))
    }

    fn intern(&self, label: &str) -> u16 {
        let mut labels = self.labels.borrow_mut();
        if let Some(id) = labels.iter().position(|known| known == label) {
            return id as u16;
        }
        labels.push(label.to_string());
        self.totals.borrow_mut().push(LabelTotal::default());
        (labels.len() - 1) as u16
    }

    // Ends a frame of timed passes: reads the timings the GPU wrote and
    // resolves the ones it finished. It runs only when pass timing was
    // asked for, so it stays out of the code of every frame.
    #[cold]
    #[inline(never)]
    pub(crate) fn end_frame(&self, device: &wgpu::Device, queue: &wgpu::Queue) {
        let _ = device.poll(wgpu::PollType::Poll);
        self.harvest_completed();
        if self.has_completed_queries() {
            let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Pass Timing Resolve Encoder"),
            });
            self.resolve_completed_queries(&mut encoder);
            submit(queue, encoder, None);
            self.map_resolved_queries();
        }
        self.finish_frame();
    }

    fn harvest_completed(&self) {
        for slot in &self.slots {
            match slot.state.load(Ordering::Acquire) {
                SLOT_MAPPED => {
                    match slot.buffer.slice(..).get_mapped_range() {
                        Ok(mapped) => self.harvest_frame(slot, &mapped),
                        Err(error) => {
                            log::debug!("pass timings could not be read: {error}");
                            self.dropped_frames.set(self.dropped_frames.get() + 1);
                            slot.newest_tick.set(None);
                        }
                    }
                    slot.buffer.unmap();
                    slot.passes.borrow_mut().clear();
                    slot.state.store(SLOT_FREE, Ordering::Release);
                }
                SLOT_FAILED => {
                    self.dropped_frames.set(self.dropped_frames.get() + 1);
                    slot.newest_tick.set(None);
                    slot.passes.borrow_mut().clear();
                    slot.state.store(SLOT_FREE, Ordering::Release);
                }
                _ => {}
            }
        }
    }

    fn harvest_frame(&self, slot: &ReadbackSlot, mapped: &[u8]) {
        let floor = slot.newest_tick.get();
        let (span, rejected) = {
            let passes = slot.passes.borrow();
            let span = match floor {
                Some(floor) if !slot.incomplete.get() => accumulate_frame(
                    &mut self.totals.borrow_mut(),
                    &passes,
                    mapped,
                    floor,
                    self.period_ns,
                ),
                _ => None,
            };
            slot.newest_tick.set(newest_tick(&passes, mapped));
            // The first rejected frame of a print window says why.
            let first = self.invalid_frames.get() == 0;
            let rejected = (span.is_none() && first && !slot.incomplete.get())
                .then(|| rejected_ticks(&self.labels.borrow(), &passes, mapped));
            (span, rejected)
        };
        let Some(span) = span else {
            self.invalid_frames.set(self.invalid_frames.get() + 1);
            if let Some(rejected) = rejected {
                log::warn!(
                    "[GPU-PASS] a frame's timestamps were rejected, the slot's last frame read up to {floor:?}: {rejected}"
                );
            }
            return;
        };
        self.span_nanoseconds
            .set(self.span_nanoseconds.get().saturating_add(span));
        self.frames_harvested.set(self.frames_harvested.get() + 1);
    }

    pub(crate) fn frame_submitted(&self, queue: &wgpu::Queue) {
        match self.frame_slot.get() {
            FrameSlot::Recording(slot_index) => {
                let slot = &self.slots[slot_index];
                slot.state.store(SLOT_PENDING, Ordering::Release);
                let state = Arc::clone(&slot.state);
                queue.on_submitted_work_done(move || state.store(SLOT_READY, Ordering::Release));
            }
            FrameSlot::Untimed => {
                self.frame_slot.set(FrameSlot::Idle);
                self.frames_harvested.set(self.frames_harvested.get() + 1);
            }
            FrameSlot::Idle | FrameSlot::Dropped => {}
        }
    }

    fn has_completed_queries(&self) -> bool {
        self.slots
            .iter()
            .any(|slot| slot.state.load(Ordering::Acquire) == SLOT_READY)
    }

    fn resolve_completed_queries(&self, encoder: &mut wgpu::CommandEncoder) {
        for slot in &self.slots {
            if slot.state.load(Ordering::Acquire) != SLOT_READY {
                continue;
            }
            let used = slot
                .passes
                .borrow()
                .last()
                .expect("submitted timed passes")
                .1
                + 2;
            encoder.resolve_query_set(&slot.query_set, 0..used, &self.resolve_buffer, 0);
            encoder.copy_buffer_to_buffer(
                &self.resolve_buffer,
                0,
                &slot.buffer,
                0,
                u64::from(used) * u64::from(wgpu::QUERY_SIZE),
            );
            slot.state.store(SLOT_RESOLVING, Ordering::Release);
        }
    }

    fn map_resolved_queries(&self) {
        for slot in &self.slots {
            if slot.state.load(Ordering::Acquire) != SLOT_RESOLVING {
                continue;
            }
            slot.state.store(SLOT_PENDING, Ordering::Release);
            let state = Arc::clone(&slot.state);
            slot.buffer
                .slice(..)
                .map_async(wgpu::MapMode::Read, move |result| {
                    let outcome = if result.is_ok() {
                        SLOT_MAPPED
                    } else {
                        SLOT_FAILED
                    };
                    state.store(outcome, Ordering::Release);
                });
        }
    }

    fn finish_frame(&self) {
        if let FrameSlot::Recording(slot_index) = self.frame_slot.replace(FrameSlot::Idle) {
            let slot = &self.slots[slot_index];
            if slot.state.load(Ordering::Acquire) == SLOT_RECORDING {
                slot.passes.borrow_mut().clear();
                slot.state.store(SLOT_FREE, Ordering::Release);
            }
        }
        self.cursor.set(0);
        let frame = self.frame_index.get() + 1;
        self.frame_index.set(frame);
        if frame.is_multiple_of(PRINT_CADENCE_FRAMES) {
            self.print_and_reset_window(frame);
        }
    }

    pub(crate) fn report(&self) -> GpuPassTimingReport {
        let labels = self.labels.borrow();
        let totals = self.totals.borrow();
        let mut entries: Vec<GpuPassTimingEntry> = labels
            .iter()
            .zip(totals.iter())
            .filter(|(_, total)| total.passes > 0)
            .map(|(label, total)| GpuPassTimingEntry {
                label: label.clone(),
                total_ms: total.nanoseconds as f64 / 1_000_000.0,
                passes: total.passes,
            })
            .collect();
        cranpose_ui_graphics::shared_sort::sort_by(&mut entries, |a, b| {
            b.total_ms.total_cmp(&a.total_ms)
        });
        GpuPassTimingReport {
            frames: self.frames_harvested.get(),
            invalid_frames: self.invalid_frames.get(),
            dropped_frames: self.dropped_frames.get(),
            dropped_passes: self.dropped_passes.get(),
            span_ms: self.span_nanoseconds.get() as f64 / 1_000_000.0,
            entries,
        }
    }

    #[expect(clippy::print_stderr, reason = "pass timings print when requested")]
    fn print_and_reset_window(&self, frame: u64) {
        let report = self.report();
        if report.frames > 0 || report.invalid_frames > 0 || report.dropped_frames > 0 {
            let frames = f64::from(report.frames.max(1));
            let total_ms: f64 = report.entries.iter().map(|entry| entry.total_ms).sum();
            let mut line = format!(
                "[GPU-PASS f#{frame}] frames={} span={:.2}ms/frame occupancy={:.2}ms/frame invalid_frames={}",
                report.frames,
                report.span_ms / frames,
                total_ms / frames,
                report.invalid_frames,
            );
            for entry in &report.entries {
                line.push_str(&format!(
                    " | {} {:.2}ms x{:.1}",
                    entry.label,
                    entry.total_ms / frames,
                    entry.passes as f64 / frames,
                ));
            }
            if self.dropped_passes.get() > 0 || self.dropped_frames.get() > 0 {
                line.push_str(&format!(
                    " | dropped: passes={} frames={}",
                    self.dropped_passes.get(),
                    self.dropped_frames.get(),
                ));
            }
            eprintln!("{line}");
        }
        for total in self.totals.borrow_mut().iter_mut() {
            *total = LabelTotal::default();
        }
        self.frames_harvested.set(0);
        self.invalid_frames.set(0);
        self.span_nanoseconds.set(0);
        self.dropped_passes.set(0);
        self.dropped_frames.set(0);
    }
}

// The name under which a GPU tool lists a pass or an encoder of a frame. A
// release build leaves it out: `wgpu` copies the name twice for each pass, and
// an Apple GPU and a browser make a string of their own from it.
pub(crate) fn tool_label(name: Option<&str>) -> Option<&str> {
    name.filter(|_| cfg!(debug_assertions))
}

pub(crate) fn begin_timed_render_pass<'encoder>(
    pass_timer: Option<&PassTimer>,
    encoder: &'encoder mut wgpu::CommandEncoder,
    descriptor: &wgpu::RenderPassDescriptor<'_>,
) -> wgpu::RenderPass<'encoder> {
    crate::frame_graph::note_render_pass(descriptor);
    let timing = pass_timer.and_then(|timer| {
        timer
            .begin_pass(descriptor.label.unwrap_or("<unlabeled pass>"))
            .map(|(begin, end)| (timer, begin, end))
    });
    let timestamp_writes = timing.map(|(timer, begin, end)| wgpu::RenderPassTimestampWrites {
        query_set: timer.query_set(),
        beginning_of_pass_write_index: Some(begin),
        end_of_pass_write_index: Some(end),
    });
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: tool_label(descriptor.label),
        timestamp_writes,
        ..descriptor.clone()
    })
}

// Records a load/clear-only render pass without timestamp writes: Metal does
// not sample stage-boundary timestamps on a pass with zero draws, which would
// leave the query slot untaken and reject the entire frame's GPU timings.
pub(crate) fn record_empty_render_pass(
    pass_timer: Option<&PassTimer>,
    encoder: &mut wgpu::CommandEncoder,
    descriptor: &wgpu::RenderPassDescriptor<'_>,
) {
    crate::frame_graph::note_render_pass(descriptor);
    if let Some(timer) = pass_timer {
        timer.note_untimed_pass();
    }
    drop(encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: tool_label(descriptor.label),
        timestamp_writes: None,
        ..descriptor.clone()
    }));
}

pub(crate) fn color_attachment(
    view: &wgpu::TextureView,
    load_op: wgpu::LoadOp<wgpu::Color>,
) -> wgpu::RenderPassColorAttachment<'_> {
    wgpu::RenderPassColorAttachment {
        view,
        resolve_target: None,
        depth_slice: None,
        ops: wgpu::Operations {
            load: load_op,
            store: wgpu::StoreOp::Store,
        },
    }
}

pub(crate) fn frame_graph_pass_telemetry_threshold_ms() -> Option<f64> {
    cranpose_core::DIAGNOSTICS
        .wgpu_render_stage_telemetry_ms
        .threshold_ms()
}

#[cold]
#[inline(never)]
// The pass label extended with its first color target's size, so passes on
// the full-screen target rank apart from the same pass on a small layer.
pub(super) fn sized_label(descriptor: &wgpu::RenderPassDescriptor<'_>) -> String {
    let label = descriptor.label.unwrap_or("<unlabeled>");
    match descriptor
        .color_attachments
        .first()
        .and_then(|attachment| attachment.as_ref())
    {
        Some(attachment) => {
            let texture = attachment.view.texture();
            let load = match attachment.ops.load {
                wgpu::LoadOp::Load => "load",
                wgpu::LoadOp::Clear(_) => "clear",
                wgpu::LoadOp::DontCare(_) => "dontcare",
            };
            format!("{label} {}x{} {load}", texture.width(), texture.height())
        }
        None => label.to_owned(),
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn log_frame_graph_pass_timing(
    start: web_time::Instant,
    threshold_ms: f64,
    label: Option<&'static str>,
) {
    let total_ms = start.elapsed().as_secs_f64() * 1000.0;
    if total_ms < threshold_ms {
        return;
    }
    log::warn!(
        "[wgpu-render-stage:frame-graph-pass] total_ms={total_ms:.2} label={}",
        label.unwrap_or("<unnamed>")
    );
}

fn tick(mapped: &[u8], index: u32) -> Option<u64> {
    let offset = index as usize * 8;
    let bytes = mapped.get(offset..offset + 8)?;
    Some(u64::from_le_bytes(bytes.try_into().expect("8-byte slice")))
}

// Each pass's label and raw ticks: u64::MAX is a sample the GPU failed to
// take, and 0 or a tick at or below the slot's last frame one it never took.
fn rejected_ticks(labels: &[String], passes: &[(u16, u32)], mapped: &[u8]) -> String {
    passes
        .iter()
        .map(|&(label_id, begin_index)| {
            format!(
                "{} {:?}..{:?}",
                labels
                    .get(usize::from(label_id))
                    .map_or("?", String::as_str),
                tick(mapped, begin_index),
                tick(mapped, begin_index + 1)
            )
        })
        .collect::<Vec<_>>()
        .join(", ")
}

// The newest tick the GPU took in a frame.
fn newest_tick(passes: &[(u16, u32)], mapped: &[u8]) -> Option<u64> {
    passes
        .iter()
        .flat_map(|&(_, begin_index)| [begin_index, begin_index + 1])
        .filter_map(|index| tick(mapped, index))
        .filter(|&value| value != u64::MAX)
        .max()
}

// A frame's span, its passes' times added to `totals`; None when a sample
// is missing, was not taken (at or below `floor`) or failed.
fn accumulate_frame(
    totals: &mut [LabelTotal],
    passes: &[(u16, u32)],
    mapped: &[u8],
    floor: u64,
    period_ns: f32,
) -> Option<u64> {
    let read_tick = |index: u32| -> Option<u64> {
        tick(mapped, index).filter(|&value| value > floor && value != u64::MAX)
    };
    let mut first_begin = u64::MAX;
    let mut last_end = 0u64;
    for &(label_id, begin_index) in passes {
        totals.get(usize::from(label_id))?;
        let (begin, end) = (read_tick(begin_index)?, read_tick(begin_index + 1)?);
        if end < begin {
            return None;
        }
        first_begin = first_begin.min(begin);
        last_end = last_end.max(end);
    }
    if passes.is_empty() {
        return None;
    }
    for &(label_id, begin_index) in passes {
        let total = &mut totals[usize::from(label_id)];
        let begin = read_tick(begin_index).expect("validated timestamp");
        let end = read_tick(begin_index + 1).expect("validated timestamp");
        total.nanoseconds = total
            .nanoseconds
            .saturating_add(((end - begin) as f64 * f64::from(period_ns)) as u64);
        total.passes += 1;
    }
    Some(((last_end - first_begin) as f64 * f64::from(period_ns)) as u64)
}

#[cfg(test)]
#[path = "tests/pass_timing_tests.rs"]
mod tests;

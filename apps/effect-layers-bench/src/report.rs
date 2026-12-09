use std::{collections::BTreeSet, fmt::Write};

pub const DEFAULT_SPAN_SECS: u32 = 10;

pub struct LaunchMetadata {
    pub platform: String,
    pub start: String,
    pub adapter: String,
    pub backend: String,
    pub width: u32,
    pub height: u32,
    pub density: f32,
    pub layers: usize,
    pub shader_variants: usize,
    pub rest_frames: usize,
    pub span_secs: u32,
    pub pid: u32,
}

pub struct FootprintSnapshot {
    pub resting_bytes: Option<u64>,
    pub kernel_peak_bytes: Option<u64>,
    pub source: &'static str,
    pub gpu_resting_override: Option<u64>,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct FrameSample {
    pub pass_count: u32,
    pub layer_cache_misses: u32,
    pub layer_cache_hits: u32,
    pub pipelines_created: u64,
    pub retained_texture_bytes: u64,
    pub transient_texture_bytes: u64,
    pub layer_cache_bytes: u64,
    pub layer_cache_size: u32,
    pub offscreen_pool_bytes: u64,
    pub gpu_allocated_bytes: u64,
    pub wasm_memory_bytes: u64,
}

#[derive(Default)]
pub struct MemorySummary {
    pub gpu_peak_bytes: u64,
    pub gpu_resting_bytes: u64,
    pub wasm_peak_bytes: u64,
    pub wasm_resting_bytes: u64,
    pub peak_retained_texture_bytes: u64,
    pub resting_retained_texture_bytes: u64,
    pub peak_transient_texture_bytes: u64,
    pub resting_transient_texture_bytes: u64,
    pub layer_cache_bytes: u64,
    pub layer_cache_size: u32,
    pub offscreen_pool_bytes: u64,
}

impl MemorySummary {
    fn record(&mut self, sample: &FrameSample) {
        self.gpu_peak_bytes = self.gpu_peak_bytes.max(sample.gpu_allocated_bytes);
        self.gpu_resting_bytes = sample.gpu_allocated_bytes;
        self.wasm_peak_bytes = self.wasm_peak_bytes.max(sample.wasm_memory_bytes);
        self.wasm_resting_bytes = sample.wasm_memory_bytes;
        self.peak_retained_texture_bytes = self
            .peak_retained_texture_bytes
            .max(sample.retained_texture_bytes);
        self.resting_retained_texture_bytes = sample.retained_texture_bytes;
        self.peak_transient_texture_bytes = self
            .peak_transient_texture_bytes
            .max(sample.transient_texture_bytes);
        self.resting_transient_texture_bytes = sample.transient_texture_bytes;
        self.layer_cache_bytes = sample.layer_cache_bytes;
        self.layer_cache_size = sample.layer_cache_size;
        self.offscreen_pool_bytes = sample.offscreen_pool_bytes;
    }
}

pub struct LaunchTracker {
    pub first_frame_passes: Vec<u32>,
    pub resting_trace_start: Option<usize>,
    pub resting_frame_count: u64,
    pub resting_idle_polls: u64,
    pub total_frames: u64,
    pub idle_polls: u64,
    pub fps_by_second: Vec<u32>,
    pub first_frame_ms: Option<u64>,
    pub launch_duration_ms: Option<u64>,
    pub peak_passes: u32,
    pub resting_passes: u32,
    pub settled_frame: Option<usize>,
    pub post_settled_frames: u64,
    pub post_settled_cached_frames: u64,
    pub post_settled_layer_cache_hits: u64,
    pub last_frame_layer_cache_hits: u32,
    pub total_layer_cache_misses: u64,
    pub total_layer_cache_hits: u64,
    pub pipelines_created: u64,
    pub memory: MemorySummary,
    rest_trace_limit: usize,
    peak_footprint_seen: Option<u64>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FramePhase {
    Settling,
    Resting,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StepOutcome {
    Presented,
    IdlePoll,
    Cancelled,
}

impl LaunchTracker {
    pub fn new(span_secs: u32, rest_trace_limit: usize) -> Self {
        Self {
            first_frame_passes: Vec::with_capacity(64),
            resting_trace_start: None,
            resting_frame_count: 0,
            resting_idle_polls: 0,
            total_frames: 0,
            idle_polls: 0,
            fps_by_second: vec![0; span_secs as usize],
            first_frame_ms: None,
            launch_duration_ms: None,
            peak_passes: 0,
            resting_passes: 0,
            settled_frame: None,
            post_settled_frames: 0,
            post_settled_cached_frames: 0,
            post_settled_layer_cache_hits: 0,
            last_frame_layer_cache_hits: 0,
            total_layer_cache_misses: 0,
            total_layer_cache_hits: 0,
            pipelines_created: 0,
            memory: MemorySummary::default(),
            rest_trace_limit,
            peak_footprint_seen: None,
        }
    }

    pub fn resting_checks(&self) -> u64 {
        self.resting_frame_count
            .saturating_add(self.resting_idle_polls)
    }

    pub fn note_footprint_sample(&mut self, bytes: u64) {
        self.peak_footprint_seen = Some(self.peak_footprint_seen.map_or(bytes, |p| p.max(bytes)));
    }

    pub fn record(
        &mut self,
        sample: &FrameSample,
        phase: FramePhase,
        outcome: StepOutcome,
        elapsed_ms: u64,
    ) {
        match outcome {
            StepOutcome::Presented => {
                let bucket = (elapsed_ms / 1000) as usize;
                if let Some(slot) = self.fps_by_second.get_mut(bucket) {
                    *slot = slot.saturating_add(1);
                }
                if self.first_frame_ms.is_none() {
                    self.first_frame_ms = Some(elapsed_ms);
                }
                self.total_frames = self.total_frames.saturating_add(1);
            }
            StepOutcome::IdlePoll | StepOutcome::Cancelled => {
                self.idle_polls = self.idle_polls.saturating_add(1);
            }
        }
        match (phase, outcome) {
            (FramePhase::Settling, StepOutcome::Presented) => {
                self.first_frame_passes.push(sample.pass_count);
            }
            (FramePhase::Settling, StepOutcome::IdlePoll | StepOutcome::Cancelled)
            | (FramePhase::Resting, StepOutcome::Cancelled) => {}
            (FramePhase::Resting, StepOutcome::Presented) => {
                if self.resting_trace_start.is_none() {
                    self.resting_trace_start = Some(self.first_frame_passes.len());
                }
                if self.resting_checks() < self.rest_trace_limit as u64 {
                    self.first_frame_passes.push(sample.pass_count);
                }
                self.resting_frame_count = self.resting_frame_count.saturating_add(1);
                self.resting_passes = self.resting_passes.max(sample.pass_count);
            }
            (FramePhase::Resting, StepOutcome::IdlePoll) => {
                if self.resting_trace_start.is_none() {
                    self.resting_trace_start = Some(self.first_frame_passes.len());
                }
                if self.resting_checks() < self.rest_trace_limit as u64 {
                    self.first_frame_passes.push(0);
                }
                self.resting_idle_polls = self.resting_idle_polls.saturating_add(1);
            }
        }
        if outcome == StepOutcome::Presented {
            if self
                .settled_frame
                .is_some_and(|settled| self.total_frames > settled as u64 + 1)
            {
                self.post_settled_frames = self.post_settled_frames.saturating_add(1);
                if sample.layer_cache_hits > 0 {
                    self.post_settled_cached_frames =
                        self.post_settled_cached_frames.saturating_add(1);
                }
                self.post_settled_layer_cache_hits = self
                    .post_settled_layer_cache_hits
                    .saturating_add(u64::from(sample.layer_cache_hits));
            }
            self.last_frame_layer_cache_hits = sample.layer_cache_hits;
            self.peak_passes = self.peak_passes.max(sample.pass_count);
            self.total_layer_cache_misses = self
                .total_layer_cache_misses
                .saturating_add(u64::from(sample.layer_cache_misses));
            self.total_layer_cache_hits = self
                .total_layer_cache_hits
                .saturating_add(u64::from(sample.layer_cache_hits));
            self.pipelines_created = self.pipelines_created.max(sample.pipelines_created);
        }
        self.memory.record(sample);
    }

    pub fn mark_settled_candidate(&mut self, frame_index: usize, elapsed_ms: u64) {
        if self.settled_frame.is_none() {
            self.settled_frame = Some(frame_index);
            self.launch_duration_ms = Some(elapsed_ms.max(1));
        }
    }

    pub fn clear_settled_candidate(&mut self) {
        self.settled_frame = None;
        self.launch_duration_ms = None;
        self.post_settled_frames = 0;
        self.post_settled_cached_frames = 0;
        self.post_settled_layer_cache_hits = 0;
    }

    pub fn finish(
        mut self,
        meta: LaunchMetadata,
        span_elapsed_ms: u64,
        footprint: &FootprintSnapshot,
        distinct_sample_colors: Option<usize>,
    ) -> LaunchReport {
        let peak_footprint_bytes = match (
            footprint.kernel_peak_bytes,
            self.peak_footprint_seen,
            footprint.resting_bytes,
        ) {
            (None, None, None) => None,
            (a, b, c) => Some(a.unwrap_or(0).max(b.unwrap_or(0)).max(c.unwrap_or(0))),
        };
        if let Some(gpu_resting) = footprint.gpu_resting_override {
            self.memory.gpu_resting_bytes = gpu_resting;
        }
        self.memory.gpu_peak_bytes = self
            .memory
            .gpu_peak_bytes
            .max(self.memory.gpu_resting_bytes);
        let first_frame_ms = self.first_frame_ms.unwrap_or(0);
        let launch_duration_ms = self.launch_duration_ms.unwrap_or(0).max(first_frame_ms);
        LaunchReport {
            meta,
            frame0_passes: self.first_frame_passes.first().copied().unwrap_or(0),
            resting_trace_start: self
                .resting_trace_start
                .unwrap_or(self.first_frame_passes.len()),
            resting_frame_count: self.resting_frame_count,
            resting_idle_polls: self.resting_idle_polls,
            total_frames: self.total_frames,
            idle_polls: self.idle_polls,
            span_elapsed_ms,
            first_frame_ms,
            launch_duration_ms,
            fps_by_second: self.fps_by_second,
            first_frame_passes: self.first_frame_passes,
            peak_passes: self.peak_passes,
            resting_passes: self.resting_passes,
            settled_frame: self.settled_frame.unwrap_or(0),
            post_settled_frames: self.post_settled_frames,
            post_settled_cached_frames: self.post_settled_cached_frames,
            post_settled_layer_cache_hits: self.post_settled_layer_cache_hits,
            last_frame_layer_cache_hits: self.last_frame_layer_cache_hits,
            total_layer_cache_misses: self.total_layer_cache_misses,
            total_layer_cache_hits: self.total_layer_cache_hits,
            pipelines_created: self.pipelines_created,
            peak_footprint_bytes,
            resting_footprint_bytes: footprint.resting_bytes,
            footprint_source: footprint.source.to_owned(),
            memory: self.memory,
            distinct_sample_colors,
        }
    }
}

pub struct LaunchReport {
    pub meta: LaunchMetadata,
    pub first_frame_passes: Vec<u32>,
    pub resting_trace_start: usize,
    pub resting_frame_count: u64,
    pub resting_idle_polls: u64,
    pub total_frames: u64,
    pub idle_polls: u64,
    pub span_elapsed_ms: u64,
    pub first_frame_ms: u64,
    pub launch_duration_ms: u64,
    pub fps_by_second: Vec<u32>,
    pub frame0_passes: u32,
    pub peak_passes: u32,
    pub resting_passes: u32,
    pub settled_frame: usize,
    pub post_settled_frames: u64,
    pub post_settled_cached_frames: u64,
    pub post_settled_layer_cache_hits: u64,
    pub last_frame_layer_cache_hits: u32,
    pub total_layer_cache_misses: u64,
    pub total_layer_cache_hits: u64,
    pub pipelines_created: u64,
    pub peak_footprint_bytes: Option<u64>,
    pub resting_footprint_bytes: Option<u64>,
    pub footprint_source: String,
    pub memory: MemorySummary,
    pub distinct_sample_colors: Option<usize>,
}

impl LaunchReport {
    pub fn to_json_line(&self) -> String {
        let mut out = String::with_capacity(768);
        self.write_json(&mut out)
            .expect("formatting JSON into String cannot fail");
        out
    }

    fn write_json(&self, out: &mut String) -> std::fmt::Result {
        out.push_str("{\"benchmark\":\"effect_layers_launch\"");
        push_str(out, "platform", &self.meta.platform)?;
        push_str(out, "start", &self.meta.start)?;
        push_str(out, "adapter", &self.meta.adapter)?;
        push_str(out, "backend", &self.meta.backend)?;
        write!(
            out,
            ",\"width\":{},\"height\":{},\"density\":{:.2},\"layers\":{},\"shader_variants\":{},\
             \"rest_frames\":{},\"span_secs\":{},\"span_elapsed_ms\":{},\"first_frame_ms\":{},\
             \"launch_duration_ms\":{},\"total_frames\":{},\"idle_polls\":{},\"resting_trace_start\":{},\
             \"resting_frame_count\":{},\"resting_idle_polls\":{},\"pid\":{}",
            self.meta.width,
            self.meta.height,
            self.meta.density,
            self.meta.layers,
            self.meta.shader_variants,
            self.meta.rest_frames,
            self.meta.span_secs,
            self.span_elapsed_ms,
            self.first_frame_ms,
            self.launch_duration_ms,
            self.total_frames,
            self.idle_polls,
            self.resting_trace_start,
            self.resting_frame_count,
            self.resting_idle_polls,
            self.meta.pid,
        )?;
        push_u32_array(out, "fps_by_second", &self.fps_by_second)?;
        push_u32_array(out, "first_frame_passes", &self.first_frame_passes)?;
        write!(
            out,
            ",\"frame0_passes\":{},\"peak_passes\":{},\"resting_passes\":{},\"settled_frame\":{},\
             \"post_settled_frames\":{},\"post_settled_cached_frames\":{},\"post_settled_layer_cache_hits\":{},\"last_frame_layer_cache_hits\":{},\
             \"total_layer_cache_misses\":{},\"total_layer_cache_hits\":{},\"pipelines_created\":{}",
            self.frame0_passes,
            self.peak_passes,
            self.resting_passes,
            self.settled_frame,
            self.post_settled_frames,
            self.post_settled_cached_frames,
            self.post_settled_layer_cache_hits,
            self.last_frame_layer_cache_hits,
            self.total_layer_cache_misses,
            self.total_layer_cache_hits,
            self.pipelines_created,
        )?;
        push_opt_u64(out, "peak_footprint_bytes", self.peak_footprint_bytes)?;
        push_opt_u64(out, "resting_footprint_bytes", self.resting_footprint_bytes)?;
        push_str(out, "footprint_source", &self.footprint_source)?;
        let mem = &self.memory;
        write!(
            out,
            ",\"gpu_peak_bytes\":{},\"gpu_resting_bytes\":{},\"wasm_peak_bytes\":{},\"wasm_resting_bytes\":{},\
             \"peak_retained_texture_bytes\":{},\"resting_retained_texture_bytes\":{},\
             \"peak_transient_texture_bytes\":{},\"resting_transient_texture_bytes\":{},\
             \"layer_cache_bytes\":{},\"layer_cache_size\":{},\"offscreen_pool_bytes\":{}",
            mem.gpu_peak_bytes,
            mem.gpu_resting_bytes,
            mem.wasm_peak_bytes,
            mem.wasm_resting_bytes,
            mem.peak_retained_texture_bytes,
            mem.resting_retained_texture_bytes,
            mem.peak_transient_texture_bytes,
            mem.resting_transient_texture_bytes,
            mem.layer_cache_bytes,
            mem.layer_cache_size,
            mem.offscreen_pool_bytes,
        )?;
        push_opt_u64(
            out,
            "distinct_sample_colors",
            self.distinct_sample_colors.map(|n| n as u64),
        )?;
        out.push('}');
        Ok(())
    }
}

fn push_u32_array(out: &mut String, key: &str, values: &[u32]) -> std::fmt::Result {
    write!(out, ",\"{key}\":[")?;
    for (i, value) in values.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        write!(out, "{value}")?;
    }
    out.push(']');
    Ok(())
}

fn push_opt_u64(out: &mut String, key: &str, value: Option<u64>) -> std::fmt::Result {
    match value {
        Some(v) => write!(out, ",\"{key}\":{v}"),
        None => write!(out, ",\"{key}\":null"),
    }
}

fn push_str(out: &mut String, key: &str, value: &str) -> std::fmt::Result {
    write!(out, ",\"{key}\":\"")?;
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => write!(out, "\\u{:04x}", c as u32)?,
            c => out.push(c),
        }
    }
    out.push('"');
    Ok(())
}

pub fn elapsed_ms_u64(elapsed: std::time::Duration) -> u64 {
    u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
}

pub fn proc_status_footprint() -> Option<(u64, u64)> {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        let text = std::fs::read_to_string("/proc/self/status").ok()?;
        let mut rss = None;
        let mut hwm = None;
        for line in text.lines() {
            if let Some(rest) = line.strip_prefix("VmRSS:") {
                rss = parse_kb_field(rest);
            } else if let Some(rest) = line.strip_prefix("VmHWM:") {
                hwm = parse_kb_field(rest);
            }
        }
        let rss = rss?;
        let hwm = hwm.unwrap_or(rss).max(rss);
        Some((rss, hwm))
    }
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    {
        None
    }
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn parse_kb_field(rest: &str) -> Option<u64> {
    rest.split_whitespace()
        .next()?
        .parse::<u64>()
        .ok()?
        .checked_mul(1024)
}

pub fn distinct_rgba_samples(pixels: &[u8], width: u32, height: u32, stride_bytes: usize) -> usize {
    let mut colors = BTreeSet::new();
    let step_x = (width as usize / 24).max(1);
    let step_y = (height as usize / 24).max(1);
    let mut y = 0usize;
    while y < height as usize {
        let row_offset = y.saturating_mul(stride_bytes);
        let mut x = 0usize;
        while x < width as usize {
            let at = row_offset + x * 4;
            if let Some(chunk) = pixels.get(at..at + 4) {
                colors.insert([chunk[0], chunk[1], chunk[2], chunk[3]]);
            }
            x += step_x;
        }
        y += step_y;
    }
    colors.len()
}

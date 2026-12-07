use std::{collections::BTreeSet, fmt::Write};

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
    pub pid: u32,
}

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
    pub peak_passes: u32,
    pub resting_passes: u32,
    pub settled_frame: Option<usize>,
    pub total_layer_cache_misses: u64,
    pub total_layer_cache_hits: u64,
    pub pipelines_created: u64,
    pub memory: MemorySummary,
    peak_footprint_seen: Option<u64>,
}

impl Default for LaunchTracker {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FramePhase {
    Settling,
    Resting,
}

impl LaunchTracker {
    pub fn new() -> Self {
        Self {
            first_frame_passes: Vec::with_capacity(24),
            peak_passes: 0,
            resting_passes: 0,
            settled_frame: None,
            total_layer_cache_misses: 0,
            total_layer_cache_hits: 0,
            pipelines_created: 0,
            memory: MemorySummary::default(),
            peak_footprint_seen: None,
        }
    }

    pub fn note_footprint_sample(&mut self, bytes: u64) {
        self.peak_footprint_seen = Some(self.peak_footprint_seen.map_or(bytes, |p| p.max(bytes)));
    }

    pub fn record(&mut self, sample: FrameSample, phase: FramePhase) {
        self.first_frame_passes.push(sample.pass_count);
        self.peak_passes = self.peak_passes.max(sample.pass_count);
        if phase == FramePhase::Resting {
            self.resting_passes = self.resting_passes.max(sample.pass_count);
        }
        self.total_layer_cache_misses = self
            .total_layer_cache_misses
            .saturating_add(u64::from(sample.layer_cache_misses));
        self.total_layer_cache_hits = self
            .total_layer_cache_hits
            .saturating_add(u64::from(sample.layer_cache_hits));
        self.pipelines_created = self.pipelines_created.max(sample.pipelines_created);
        self.memory.record(&sample);
    }

    pub fn finish(
        mut self,
        meta: LaunchMetadata,
        resting_footprint_bytes: Option<u64>,
        kernel_peak_footprint_bytes: Option<u64>,
        footprint_source: &'static str,
        gpu_resting_override: Option<u64>,
    ) -> LaunchReport {
        let peak_footprint_bytes = match (
            kernel_peak_footprint_bytes,
            self.peak_footprint_seen,
            resting_footprint_bytes,
        ) {
            (None, None, None) => None,
            (a, b, c) => Some(a.unwrap_or(0).max(b.unwrap_or(0)).max(c.unwrap_or(0))),
        };
        if let Some(gpu_resting) = gpu_resting_override {
            self.memory.gpu_resting_bytes = gpu_resting;
        }
        self.memory.gpu_peak_bytes = self
            .memory
            .gpu_peak_bytes
            .max(self.memory.gpu_resting_bytes);
        LaunchReport {
            meta,
            frame0_passes: self.first_frame_passes.first().copied().unwrap_or(0),
            first_frame_passes: self.first_frame_passes,
            peak_passes: self.peak_passes,
            resting_passes: self.resting_passes,
            settled_frame: self.settled_frame.unwrap_or(0),
            total_layer_cache_misses: self.total_layer_cache_misses,
            total_layer_cache_hits: self.total_layer_cache_hits,
            pipelines_created: self.pipelines_created,
            peak_footprint_bytes,
            resting_footprint_bytes,
            footprint_source: footprint_source.to_owned(),
            memory: self.memory,
            distinct_sample_colors: None,
        }
    }
}

pub struct LaunchReport {
    pub meta: LaunchMetadata,
    pub first_frame_passes: Vec<u32>,
    pub frame0_passes: u32,
    pub peak_passes: u32,
    pub resting_passes: u32,
    pub settled_frame: usize,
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
        let mut out = String::with_capacity(512);
        out.push_str("{\"benchmark\":\"effect_layers_launch\"");
        push_str(&mut out, "platform", &self.meta.platform);
        push_str(&mut out, "start", &self.meta.start);
        push_str(&mut out, "adapter", &self.meta.adapter);
        push_str(&mut out, "backend", &self.meta.backend);
        let _ = write!(
            out,
            ",\"width\":{},\"height\":{},\"density\":{:.2},\"layers\":{},\"shader_variants\":{},\"rest_frames\":{},\"pid\":{}",
            self.meta.width,
            self.meta.height,
            self.meta.density,
            self.meta.layers,
            self.meta.shader_variants,
            self.meta.rest_frames,
            self.meta.pid,
        );
        out.push_str(",\"first_frame_passes\":[");
        for (i, passes) in self.first_frame_passes.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            let _ = write!(out, "{passes}");
        }
        let _ = write!(
            out,
            "],\"frame0_passes\":{},\"peak_passes\":{},\"resting_passes\":{},\"settled_frame\":{},\
             \"total_layer_cache_misses\":{},\"total_layer_cache_hits\":{},\"pipelines_created\":{}",
            self.frame0_passes,
            self.peak_passes,
            self.resting_passes,
            self.settled_frame,
            self.total_layer_cache_misses,
            self.total_layer_cache_hits,
            self.pipelines_created,
        );
        push_opt_u64(&mut out, "peak_footprint_bytes", self.peak_footprint_bytes);
        push_opt_u64(
            &mut out,
            "resting_footprint_bytes",
            self.resting_footprint_bytes,
        );
        push_str(&mut out, "footprint_source", &self.footprint_source);
        let mem = &self.memory;
        let _ = write!(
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
        );
        push_opt_u64(
            &mut out,
            "distinct_sample_colors",
            self.distinct_sample_colors.map(|n| n as u64),
        );
        out.push('}');
        out
    }
}

fn push_opt_u64(out: &mut String, key: &str, value: Option<u64>) {
    match value {
        Some(v) => {
            let _ = write!(out, ",\"{key}\":{v}");
        }
        None => {
            let _ = write!(out, ",\"{key}\":null");
        }
    }
}

fn push_str(out: &mut String, key: &str, value: &str) {
    let _ = write!(out, ",\"{key}\":\"");
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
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

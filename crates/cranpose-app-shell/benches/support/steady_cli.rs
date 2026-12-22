use std::time::Instant;

#[path = "ledger_alloc.rs"]
mod ledger_alloc;

pub(crate) use ledger_alloc::{LEDGER, LedgerRegion, PhaseCalls};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum OutputFormat {
    Json,
    SteadyLedger,
}

pub(crate) struct SteadyCliConfig {
    pub(crate) warmup: usize,
    pub(crate) frames: usize,
    pub(crate) output: OutputFormat,
}

impl SteadyCliConfig {
    pub(crate) fn from_args(default_warmup: usize, default_frames: usize) -> Self {
        let mut warmup = default_warmup;
        let mut frames = default_frames;
        let mut output = OutputFormat::Json;
        for arg in std::env::args().skip(1) {
            if arg == "--steady-ledger" {
                output = OutputFormat::SteadyLedger;
            } else if let Some(value) = arg.strip_prefix("--warmup=") {
                warmup = value.parse().expect("valid --warmup=<usize>");
            } else if let Some(value) = arg.strip_prefix("--frames=") {
                frames = value.parse().expect("valid --frames=<usize>");
            }
        }
        Self {
            warmup,
            frames,
            output,
        }
    }
}

pub(crate) fn time_steady<R>(f: impl FnOnce() -> R) -> (R, PhaseCalls, u128) {
    let region = LedgerRegion::new();
    let started_at = Instant::now();
    let value = f();
    let elapsed_ns = started_at.elapsed().as_nanos();
    let calls = region.change();
    (value, calls, elapsed_ns)
}

#[allow(
    clippy::print_stdout,
    reason = "a benchmark prints its measurements and steady-ledger phase markers"
)]
pub(crate) fn print_steady_report(
    benchmark: &str,
    config: &SteadyCliConfig,
    started: &PhaseCalls,
    steady: &PhaseCalls,
    elapsed_ns: u128,
) {
    match config.output {
        OutputFormat::SteadyLedger => {
            let held = LEDGER.stats();
            let live_bytes = held.bytes_allocated as i128 - held.bytes_deallocated as i128;
            println!(
                "steady_frames warmup={} frames={} start_malloc={} start_realloc={} \
                 start_free={} start_realloc_kept={} nodes=0 malloc={} realloc={} free={} \
                 realloc_kept={} live_bytes={live_bytes}",
                config.warmup,
                config.frames,
                started.stats.allocations,
                started.stats.reallocations,
                started.stats.deallocations,
                started.realloc_kept,
                steady.stats.allocations,
                steady.stats.reallocations,
                steady.stats.deallocations,
                steady.realloc_kept,
            );
        }
        OutputFormat::Json => {
            let ns_per_frame = if config.frames > 0 {
                elapsed_ns / config.frames as u128
            } else {
                0
            };
            println!(
                "{{\"benchmark\":\"{benchmark}\",\"frames\":{},\"allocations\":{},\"bytes_allocated\":{},\"elapsed_ns\":{elapsed_ns},\"ns_per_frame\":{ns_per_frame}}}",
                config.frames, steady.stats.allocations, steady.stats.bytes_allocated,
            );
        }
    }
}

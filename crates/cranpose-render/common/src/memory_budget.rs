//! Shared retained texture memory budget rule across GPU and sprite renderers.

const PROCESS_LIMIT_DIVISOR: u64 = 8;

const MAX_RETAINED_TEXTURE_BUDGET_BYTES: u64 = 256 * 1024 * 1024;

/// Returns one-eighth of a process memory limit in bytes, capped at 256 MiB.
pub const fn retained_texture_budget_bytes(limit_bytes: u64) -> u64 {
    let share = limit_bytes / PROCESS_LIMIT_DIVISOR;
    if share > MAX_RETAINED_TEXTURE_BUDGET_BYTES {
        MAX_RETAINED_TEXTURE_BUDGET_BYTES
    } else {
        share
    }
}

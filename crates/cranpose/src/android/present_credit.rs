pub(crate) struct PresentedFrame {
    pub(crate) started_at: std::time::Instant,
    pub(crate) finished_at: std::time::Instant,
    pub(crate) work_ns: Option<i64>,
}

impl PresentedFrame {
    pub(crate) fn sync_now(started_at: Option<std::time::Instant>, work_ns: Option<i64>) -> Self {
        let finished_at = std::time::Instant::now();
        Self {
            started_at: started_at.unwrap_or(finished_at),
            finished_at,
            work_ns,
        }
    }

    pub(crate) fn from_drained(
        now: std::time::Instant,
        now_ns: i64,
        started_ns: i64,
        presented_ns: i64,
        work_ns: Option<i64>,
    ) -> Self {
        let instant_at = |ts: i64| {
            u64::try_from(now_ns.saturating_sub(ts))
                .ok()
                .filter(|&age| ts > 0 && age > 0)
                .and_then(|age| now.checked_sub(std::time::Duration::from_nanos(age)))
                .unwrap_or(now)
        };
        let finished_at = instant_at(presented_ns);
        let started_at = if started_ns > 0 {
            instant_at(started_ns).min(finished_at)
        } else {
            finished_at
        };
        Self {
            started_at,
            finished_at,
            work_ns,
        }
    }
}

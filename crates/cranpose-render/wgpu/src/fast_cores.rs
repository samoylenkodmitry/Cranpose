/// Restricts the calling thread to the fast-capacity CPUs, when the
/// machine has distinguishable ones. `role` names the thread in the log
/// line so an A/B trace shows who pinned where.
pub fn pin_current_thread_to_fast_cores(role: &str) {
    imp::pin(role);
}

// Lets the calling thread run on every CPU. A thread starts with the CPUs of
// its creator, and the creators here run on the fast ones alone.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn use_every_core() {
    imp::use_every_core();
}

// How a background thread shares a CPU with the threads that make frames.
// Android boosts all threads of the app in front, and a thread starts with the
// priority of its creator.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FramePriority {
    // As one of them: a frame waits for its work.
    Equal,
    // Behind them: frames go on without its work.
    Behind,
}

#[cfg(not(target_arch = "wasm32"))]
impl FramePriority {
    pub(crate) fn apply_to_current_thread(self) {
        imp::set_priority(self);
    }
}

// The priority of a thread whose jobs differ in it. A system that keeps a
// thread behind the frames once it went there gets no change: a frame may wait
// for a later job.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) struct JobPriority {
    may_return: bool,
    last: Option<FramePriority>,
}

#[cfg(not(target_arch = "wasm32"))]
impl JobPriority {
    pub(crate) fn of_current_thread() -> Self {
        Self {
            may_return: imp::may_return_from_behind_frames(),
            last: None,
        }
    }

    pub(crate) fn change_to(&mut self, needed: FramePriority) {
        if self.may_return && self.last != Some(needed) {
            needed.apply_to_current_thread();
            if self.last.replace(needed).is_some() {
                imp::set_priority_of_helpers(needed);
            }
        }
    }
}

/// The calling thread's id in the OS scheduler, where scheduler hints
/// name threads by one.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn current_thread_id() -> Option<i32> {
    imp::thread_id()
}

#[cfg(any(target_os = "android", target_os = "linux"))]
mod imp {
    use std::{path::Path, sync::LazyLock};

    // The CPUs that are not among the slowest, for a machine that has some:
    // read once, since the system's files name the same capacities as long as
    // it runs.
    static FAST_CPUS: LazyLock<Option<Vec<usize>>> =
        LazyLock::new(|| fast_cpus(&read_cpu_capacities(Path::new("/sys/devices/system/cpu"))));

    pub(super) fn pin(role: &str) {
        if cranpose_core::DIAGNOSTICS.core_pin.parse::<u8>() == Some(0) {
            log::info!("[core-pin] {role}: disabled by CRANPOSE_CORE_PIN=0");
            return;
        }
        let Some(fast) = &*FAST_CPUS else {
            log::debug!("[core-pin] {role}: symmetric or unpublished topology, not pinning");
            return;
        };
        match run_on(fast.iter().copied()) {
            Ok(()) => log::info!("[core-pin] {role}: eligible cpus {fast:?}"),
            Err(error) => log::warn!("[core-pin] {role}: sched_setaffinity failed: {error}"),
        }
    }

    // By how much the nice value of a thread behind frames lies above that of
    // the process's first thread, whose value the threads that make frames
    // share. Next to one of them it gets a tenth of a CPU.
    const NICE_BEHIND_FRAMES: i32 = 10;

    pub(super) fn use_every_core() {
        // The system leaves out of the set the CPUs that it does not have.
        if FAST_CPUS.is_some()
            && let Err(error) = run_on(0..rustix::thread::CpuSet::MAX_CPU)
        {
            log::warn!("[core-pin] background thread: sched_setaffinity failed: {error}");
        }
    }

    // Android lets an app raise the priority of a thread again. Elsewhere on
    // Linux the limit for this mostly does not.
    pub(super) fn may_return_from_behind_frames() -> bool {
        let limit = rustix::process::getrlimit(rustix::process::Resource::Nice).current;
        frames_nice().is_ok_and(|nice| {
            limit.is_none_or(|limit| 20 - i64::try_from(limit).unwrap_or(40) <= i64::from(nice))
        })
    }

    // Linux keeps a priority for each thread. The process's id names its first
    // thread.
    fn frames_nice() -> rustix::io::Result<i32> {
        rustix::process::getpriority_process(Some(rustix::process::getpid()))
    }

    // Android gives the threads of the app in front -10 and leaves those of the
    // compositor at 0, so a thread behind frames goes behind 0 as well.
    fn nice_of(priority: super::FramePriority) -> rustix::io::Result<i32> {
        let frames = frames_nice()?;
        Ok(match priority {
            super::FramePriority::Equal => frames,
            super::FramePriority::Behind => frames.max(0) + NICE_BEHIND_FRAMES,
        })
    }

    pub(super) fn set_priority(priority: super::FramePriority) {
        let set =
            nice_of(priority).and_then(|nice| rustix::process::setpriority_process(None, nice));
        if let Err(error) = set {
            log::debug!("[core-pin] background thread: setpriority failed: {error}");
        }
    }

    // A driver compiles on threads that it starts from the calling one. They
    // take over its priority, and its name when they get none of their own.
    pub(super) fn set_priority_of_helpers(priority: super::FramePriority) {
        let own = rustix::thread::gettid();
        let name = |id: &str| std::fs::read(format!("/proc/self/task/{id}/comm"));
        let (Ok(nice), Ok(own_name), Ok(threads)) = (
            nice_of(priority),
            name(&own.as_raw_nonzero().to_string()),
            std::fs::read_dir("/proc/self/task"),
        ) else {
            return;
        };
        for thread in threads.flatten() {
            let id = thread.file_name();
            let Some(id) = id.to_str() else { continue };
            let pid = id.parse().ok().and_then(rustix::process::Pid::from_raw);
            if let Some(pid) = pid.filter(|&pid| pid != own)
                && name(id).is_ok_and(|name| name == own_name)
                && let Err(error) = rustix::process::setpriority_process(Some(pid), nice)
            {
                log::debug!("[core-pin] driver thread: setpriority failed: {error}");
            }
        }
    }

    // Restricts the calling thread to `cpus`, of which it leaves out those
    // that a `CpuSet` cannot name.
    fn run_on(cpus: impl Iterator<Item = usize>) -> rustix::io::Result<()> {
        let mut set = rustix::thread::CpuSet::new();
        for cpu in cpus.filter(|&cpu| cpu < rustix::thread::CpuSet::MAX_CPU) {
            set.set(cpu);
        }
        rustix::thread::sched_setaffinity(None, &set)
    }

    pub(super) fn thread_id() -> Option<i32> {
        Some(rustix::thread::gettid().as_raw_nonzero().get())
    }

    pub(super) fn read_cpu_capacities(base: &Path) -> Vec<(usize, u64)> {
        let mut capacities = Vec::new();
        let Ok(entries) = std::fs::read_dir(base) else {
            return capacities;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(index) = name
                .to_str()
                .and_then(|name| name.strip_prefix("cpu"))
                .and_then(|digits| digits.parse::<usize>().ok())
            else {
                continue;
            };
            let Ok(text) = std::fs::read_to_string(entry.path().join("cpu_capacity")) else {
                continue;
            };
            let Ok(capacity) = text.trim().parse::<u64>() else {
                continue;
            };
            capacities.push((index, capacity));
        }
        capacities.sort_unstable();
        capacities
    }

    pub(super) fn fast_cpus(capacities: &[(usize, u64)]) -> Option<Vec<usize>> {
        let min = capacities.iter().map(|&(_, capacity)| capacity).min()?;
        let max = capacities.iter().map(|&(_, capacity)| capacity).max()?;
        if min == max {
            return None;
        }
        let fast: Vec<usize> = capacities
            .iter()
            .filter(|&&(_, capacity)| capacity > min)
            .map(|&(index, _)| index)
            .collect();
        (fast.len() >= 2).then_some(fast)
    }
}

#[cfg(not(any(target_os = "android", target_os = "linux")))]
mod imp {
    pub(super) fn pin(_role: &str) {}

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn use_every_core() {}

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn set_priority(_priority: super::FramePriority) {}

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn set_priority_of_helpers(_priority: super::FramePriority) {}

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn may_return_from_behind_frames() -> bool {
        false
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn thread_id() -> Option<i32> {
        None
    }
}

#[cfg(all(test, any(target_os = "android", target_os = "linux")))]
#[path = "tests/fast_cores_tests.rs"]
mod tests;

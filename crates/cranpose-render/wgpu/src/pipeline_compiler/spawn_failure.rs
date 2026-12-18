use std::sync::{
    Arc, Mutex, PoisonError,
    atomic::{AtomicU64, Ordering},
};

static FAIL_WORKER_SPAWNS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

struct SpawnFailureHook {
    id: u64,
    only_thread: Option<std::thread::ThreadId>,
    rejected: Arc<AtomicU64>,
}

static NEXT_FAILURE_HOOK_ID: AtomicU64 = AtomicU64::new(1);

static SPAWN_FAILURE_HOOKS: Mutex<Vec<SpawnFailureHook>> = Mutex::new(Vec::new());

/// Forces background compiler and cache-persistence thread creation to fail
/// while held, returning `WouldBlock` so integration tests can verify recovery
/// and render-thread non-spawning through public renderer entry points.
pub struct WorkerSpawnFailureGuard {
    id: u64,
    rejected: Arc<AtomicU64>,
}

impl WorkerSpawnFailureGuard {
    /// Installs a process-wide spawn failure override until this guard is dropped.
    pub fn install() -> Self {
        Self::install_scoped(None)
    }

    /// Installs a spawn failure override limited to the calling thread until
    /// this guard is dropped, leaving background workers unaffected.
    pub fn install_on_current_thread() -> Self {
        Self::install_scoped(Some(std::thread::current().id()))
    }

    /// How many thread creation attempts this guard intercepted.
    pub fn rejected_spawns(&self) -> u64 {
        self.rejected.load(Ordering::Acquire)
    }

    fn install_scoped(only_thread: Option<std::thread::ThreadId>) -> Self {
        let id = NEXT_FAILURE_HOOK_ID.fetch_add(1, Ordering::Relaxed);
        let rejected = Arc::new(AtomicU64::new(0));
        let mut hooks = SPAWN_FAILURE_HOOKS
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        hooks.push(SpawnFailureHook {
            id,
            only_thread,
            rejected: Arc::clone(&rejected),
        });
        drop(hooks);
        FAIL_WORKER_SPAWNS.fetch_add(1, Ordering::AcqRel);
        Self { id, rejected }
    }
}

impl Drop for WorkerSpawnFailureGuard {
    fn drop(&mut self) {
        FAIL_WORKER_SPAWNS.fetch_sub(1, Ordering::AcqRel);
        let mut hooks = SPAWN_FAILURE_HOOKS
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        hooks.retain(|hook| hook.id != self.id);
    }
}

pub(super) fn should_fail_spawn() -> bool {
    if FAIL_WORKER_SPAWNS.load(Ordering::Acquire) == 0 {
        return false;
    }
    let current = std::thread::current().id();
    let hooks = SPAWN_FAILURE_HOOKS
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let mut blocked = false;
    for hook in hooks.iter() {
        if hook.only_thread.is_none_or(|thread| thread == current) {
            hook.rejected.fetch_add(1, Ordering::AcqRel);
            blocked = true;
        }
    }
    drop(hooks);
    blocked
}

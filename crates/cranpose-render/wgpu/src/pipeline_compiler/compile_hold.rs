use std::sync::{Condvar, Mutex, PoisonError};

// The holds installed, and how many background builds waited on one.
static HOLDS: (Mutex<(u32, u64)>, Condvar) = (Mutex::new((0, 0)), Condvar::new());

/// Holds every background pipeline build that starts while it is held until
/// it is dropped, so integration tests can let a renderer go while its
/// compiler is inside a build.
pub struct CompileHoldGuard {
    held_at_install: u64,
}

impl CompileHoldGuard {
    /// Installs a process-wide hold until this guard is dropped.
    pub fn install() -> Self {
        let (state, _) = &HOLDS;
        let mut state = state.lock().unwrap_or_else(PoisonError::into_inner);
        state.0 += 1;
        Self {
            held_at_install: state.1,
        }
    }

    /// How many background builds waited on a hold since this guard was
    /// installed.
    pub fn held_builds(&self) -> u64 {
        let (state, _) = &HOLDS;
        state.lock().unwrap_or_else(PoisonError::into_inner).1 - self.held_at_install
    }
}

impl Drop for CompileHoldGuard {
    fn drop(&mut self) {
        let (state, released) = &HOLDS;
        state.lock().unwrap_or_else(PoisonError::into_inner).0 -= 1;
        released.notify_all();
    }
}

// Waits, on a background compiler thread about to build, while a hold is
// installed.
pub(super) fn wait() {
    let (state, released) = &HOLDS;
    let mut counted = false;
    drop(
        released
            .wait_while(
                state.lock().unwrap_or_else(PoisonError::into_inner),
                |(holds, held)| {
                    if *holds > 0 && !counted {
                        *held += 1;
                        counted = true;
                    }
                    *holds > 0
                },
            )
            .unwrap_or_else(PoisonError::into_inner),
    );
}

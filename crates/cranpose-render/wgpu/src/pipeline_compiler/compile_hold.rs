use std::sync::{Condvar, Mutex, PoisonError};

// Which background builds a hold stops.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HeldBuilds {
    Every,
    Shapes,
}

#[derive(Clone, Copy)]
struct Hold {
    // the holds installed
    installed: u32,
    // how many background builds waited on one
    waited: u64,
}

const NO_HOLD: Hold = Hold {
    installed: 0,
    waited: 0,
};

// The holds of each `HeldBuilds`.
static HOLDS: (Mutex<[Hold; 2]>, Condvar) = (Mutex::new([NO_HOLD; 2]), Condvar::new());

/// Holds background pipeline builds that start while it is held until it is
/// dropped, so integration tests can let a renderer go while its compiler is
/// inside a build, or draw frames between two landings.
pub struct CompileHoldGuard {
    builds: HeldBuilds,
    waited_at_install: u64,
}

impl CompileHoldGuard {
    /// Installs a process-wide hold of every build until this guard is
    /// dropped.
    pub fn install() -> Self {
        Self::hold(HeldBuilds::Every)
    }

    /// Installs a process-wide hold of the shape pipelines' builds until
    /// this guard is dropped; the others build.
    pub fn install_for_shapes() -> Self {
        Self::hold(HeldBuilds::Shapes)
    }

    fn hold(builds: HeldBuilds) -> Self {
        let (holds, _) = &HOLDS;
        let mut holds = holds.lock().unwrap_or_else(PoisonError::into_inner);
        let hold = &mut holds[builds as usize];
        hold.installed += 1;
        Self {
            builds,
            waited_at_install: hold.waited,
        }
    }

    /// How many background builds waited on such a hold since this guard was
    /// installed.
    pub fn held_builds(&self) -> u64 {
        let (holds, _) = &HOLDS;
        holds.lock().unwrap_or_else(PoisonError::into_inner)[self.builds as usize].waited
            - self.waited_at_install
    }
}

impl Drop for CompileHoldGuard {
    fn drop(&mut self) {
        let (holds, released) = &HOLDS;
        holds.lock().unwrap_or_else(PoisonError::into_inner)[self.builds as usize].installed -= 1;
        released.notify_all();
    }
}

// Waits, on a background compiler thread about to run one of `builds`, while
// a hold of them is installed.
pub(crate) fn wait(builds: HeldBuilds) {
    let (holds, released) = &HOLDS;
    let mut counted = false;
    drop(
        released
            .wait_while(
                holds.lock().unwrap_or_else(PoisonError::into_inner),
                |holds| {
                    let hold = &mut holds[builds as usize];
                    let held = hold.installed > 0;
                    if held && !counted {
                        hold.waited += 1;
                        counted = true;
                    }
                    held
                },
            )
            .unwrap_or_else(PoisonError::into_inner),
    );
}

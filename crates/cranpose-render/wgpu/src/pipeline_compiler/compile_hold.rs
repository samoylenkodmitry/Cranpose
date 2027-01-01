use std::sync::{Condvar, Mutex, PoisonError};

/// Where a [`CompileHoldGuard`] holds a background build or a frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompileHoldPoint {
    /// Before the build of a pipeline.
    Build,
    /// Inside the fold of a shader stage, which other builds may wait for.
    Fold,
    /// After a build counts as done, before the scene that waits for it may
    /// draw with it.
    Landing,
    /// Before the build of a shape pipeline.
    Shape,
    /// In a frame, after it left a draw out whose pipeline compiles.
    LeftOut,
    /// In a frame that stood in for pipelines, before it waits for them.
    FrameEnd,
}

struct Gate {
    state: Mutex<GateState>,
    released: Condvar,
}

struct GateState {
    guards: u32,
    // How many more threads the gate stops.
    places: usize,
    // How many times a thread stopped since the process started.
    held: u64,
}

impl Gate {
    const fn new() -> Self {
        Self {
            state: Mutex::new(GateState {
                guards: 0,
                places: 0,
                held: 0,
            }),
            released: Condvar::new(),
        }
    }
}

static BUILDS: Gate = Gate::new();
static FOLDS: Gate = Gate::new();
static LANDINGS: Gate = Gate::new();
static SHAPES: Gate = Gate::new();
static LEFT_OUTS: Gate = Gate::new();
static FRAME_ENDS: Gate = Gate::new();

impl CompileHoldPoint {
    fn gate(self) -> &'static Gate {
        match self {
            Self::Build => &BUILDS,
            Self::Fold => &FOLDS,
            Self::Landing => &LANDINGS,
            Self::Shape => &SHAPES,
            Self::LeftOut => &LEFT_OUTS,
            Self::FrameEnd => &FRAME_ENDS,
        }
    }

    // Waits, on a thread at this point, while a guard holds it.
    pub(crate) fn wait(self) {
        let gate = self.gate();
        let mut stopped = false;
        drop(
            gate.released
                .wait_while(
                    gate.state.lock().unwrap_or_else(PoisonError::into_inner),
                    |state| {
                        if !stopped && state.guards > 0 && state.places > 0 {
                            state.places -= 1;
                            state.held += 1;
                            stopped = true;
                        }
                        stopped && state.guards > 0
                    },
                )
                .unwrap_or_else(PoisonError::into_inner),
        );
    }
}

/// Holds background builds until it is dropped, so integration tests can let
/// a renderer go while its compiler is inside a build.
pub struct CompileHoldGuard {
    gate: &'static Gate,
    held_at_install: u64,
}

impl CompileHoldGuard {
    /// Holds every background pipeline build that starts until this guard is
    /// dropped.
    pub fn install() -> Self {
        Self::install_at(CompileHoldPoint::Build, usize::MAX)
    }

    /// Holds the next `threads` threads that reach `point` until
    /// this guard is dropped, and lets every other one pass.
    pub fn install_at(point: CompileHoldPoint, threads: usize) -> Self {
        let gate = point.gate();
        let mut state = gate.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.guards += 1;
        state.places = threads;
        Self {
            gate,
            held_at_install: state.held,
        }
    }

    /// How many builds or frames waited on a hold since this guard was
    /// installed.
    pub fn held_builds(&self) -> u64 {
        let state = &self.gate.state;
        state.lock().unwrap_or_else(PoisonError::into_inner).held - self.held_at_install
    }
}

impl Drop for CompileHoldGuard {
    fn drop(&mut self) {
        let state = &self.gate.state;
        state.lock().unwrap_or_else(PoisonError::into_inner).guards -= 1;
        self.gate.released.notify_all();
    }
}

//! Dispatches OpenXR haptic feedback on a coalescing background worker thread so synchronous
//! runtime IPC bursts cannot block the frame submission and pose sampling loop.

use std::{
    sync::{Arc, Condvar, Mutex, PoisonError},
    thread::{self, JoinHandle},
};

use openxr as xr;

use super::graphics::Api;
use crate::{Hand, haptics::HapticCommand};

#[derive(Default)]
struct HapticQueue {
    pending: [Option<HapticCommand>; 2],
    closed: bool,
}

#[derive(Default)]
struct HapticState {
    queue: Mutex<HapticQueue>,
    wake: Condvar,
}

// Single-slot per-hand dispatcher owned by `Controllers`, which drops before `XrSession`.
pub(crate) struct HapticWorker {
    shared: Arc<HapticState>,
    handle: Option<JoinHandle<()>>,
}

impl HapticWorker {
    pub(crate) fn new(
        session: xr::Session<Api>,
        actions: [xr::Action<xr::Haptic>; 2],
    ) -> Result<Self, String> {
        let shared = Arc::new(HapticState::default());
        let worker_state = Arc::clone(&shared);
        let handle = thread::Builder::new()
            .name(String::from("xr-haptics"))
            .spawn(move || run_loop(&session, &actions, &worker_state))
            .map_err(|error| format!("OpenXR haptic thread: {error}"))?;
        Ok(Self {
            shared,
            handle: Some(handle),
        })
    }

    pub(crate) fn enqueue(&self, commands: [Option<HapticCommand>; 2]) {
        let mut queue = self
            .shared
            .queue
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        for (slot, command) in queue.pending.iter_mut().zip(commands) {
            if command.is_some() {
                *slot = command;
            }
        }
        drop(queue);
        self.shared.wake.notify_one();
    }
}

impl Drop for HapticWorker {
    fn drop(&mut self) {
        let mut queue = self
            .shared
            .queue
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        queue.closed = true;
        drop(queue);
        self.shared.wake.notify_one();
        if let Some(handle) = self.handle.take()
            && handle.join().is_err()
        {
            log::warn!("cranpose xr: haptic worker panicked");
        }
    }
}

fn run_loop(
    session: &xr::Session<Api>,
    actions: &[xr::Action<xr::Haptic>; 2],
    shared: &HapticState,
) {
    loop {
        let batch = {
            let mut queue = shared.queue.lock().unwrap_or_else(PoisonError::into_inner);
            while !queue.closed && queue.pending.iter().all(Option::is_none) {
                queue = shared
                    .wake
                    .wait(queue)
                    .unwrap_or_else(PoisonError::into_inner);
            }
            if queue.closed {
                return;
            }
            std::mem::take(&mut queue.pending)
        };
        for ((action, command), side) in actions.iter().zip(batch).zip(Hand::BOTH) {
            let Some(command) = command else {
                continue;
            };
            if let Err(error) = apply_command(session, action, command) {
                log::debug!("cranpose xr: haptics of the {side:?} hand: {error}");
            }
        }
    }
}

fn apply_command(
    session: &xr::Session<Api>,
    action: &xr::Action<xr::Haptic>,
    command: HapticCommand,
) -> Result<(), xr::sys::Result> {
    match command {
        HapticCommand::Vibrate(vibration) => action.apply_feedback(
            session,
            xr::Path::NULL,
            &xr::HapticVibration::new()
                .amplitude(vibration.amplitude())
                .frequency(vibration.frequency().unwrap_or(0.0))
                .duration(xr::Duration::from_nanos(
                    i64::try_from(vibration.duration().as_nanos()).unwrap_or(i64::MAX),
                )),
        ),
        HapticCommand::Stop => action.stop_feedback(session, xr::Path::NULL),
    }
}

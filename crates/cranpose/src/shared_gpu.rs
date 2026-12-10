// Process-wide owner for a shared native GPU context and pinned pipeline cache,
// recreated only after device loss (or a change of backend key).

use std::sync::{Arc, Condvar, Mutex, PoisonError, Weak};

use cranpose_render_wgpu::pipeline_disk_cache::{DeviceCacheHandle, retain_device_cache};

use crate::GpuContext;

type InitWaiter = Arc<(Mutex<bool>, Condvar)>;

struct OwnedGpu<K> {
    key: K,
    context: GpuContext,
    _cache: DeviceCacheHandle,
}

enum SlotState<K> {
    Empty,
    Initializing(InitWaiter),
    Ready(OwnedGpu<K>),
}

/// Owns one shared [`GpuContext`] and pinned device pipeline cache for the process.
pub struct ProcessGpuOwner<K: Copy + Eq + Send + 'static> {
    state: Mutex<SlotState<K>>,
}

struct InitGuard<K: Copy + Eq + Send + 'static> {
    owner: &'static ProcessGpuOwner<K>,
    waiter: InitWaiter,
    completed: bool,
}

impl<K: Copy + Eq + Send + 'static> Drop for InitGuard<K> {
    fn drop(&mut self) {
        if !self.completed {
            let mut state = self
                .owner
                .state
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if matches!(&*state, SlotState::Initializing(active) if Arc::ptr_eq(active, &self.waiter))
            {
                *state = SlotState::Empty;
            }
        }
        let (lock, cvar) = &*self.waiter;
        let mut done = lock.lock().unwrap_or_else(PoisonError::into_inner);
        *done = true;
        drop(done);
        cvar.notify_all();
    }
}

impl<K: Copy + Eq + Send + 'static> Default for ProcessGpuOwner<K> {
    fn default() -> Self {
        Self::new()
    }
}

impl<K: Copy + Eq + Send + 'static> ProcessGpuOwner<K> {
    /// Creates an empty owner ready for lazy initialization.
    pub const fn new() -> Self {
        Self {
            state: Mutex::new(SlotState::Empty),
        }
    }

    /// Returns the live shared context for `key`, or runs `create` once for concurrent callers.
    pub fn acquire<S, E>(
        &'static self,
        key: K,
        create: impl FnOnce() -> Result<(GpuContext, S), E>,
    ) -> Result<(GpuContext, Option<S>), E> {
        let waiter = loop {
            let mut stale = None;
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            match &*state {
                SlotState::Ready(owned) if owned.key == key && owned.context.device.is_valid() => {
                    return Ok((owned.context.clone(), None));
                }
                SlotState::Initializing(active) => {
                    let active = Arc::clone(active);
                    drop(state);
                    let (lock, cvar) = &*active;
                    let mut done = lock.lock().unwrap_or_else(PoisonError::into_inner);
                    while !*done {
                        done = cvar.wait(done).unwrap_or_else(PoisonError::into_inner);
                    }
                    drop(done);
                    continue;
                }
                SlotState::Empty | SlotState::Ready(_) => {
                    let waiter: InitWaiter = Arc::new((Mutex::new(false), Condvar::new()));
                    let previous = std::mem::replace(
                        &mut *state,
                        SlotState::Initializing(Arc::clone(&waiter)),
                    );
                    if let SlotState::Ready(owned) = previous {
                        stale = Some(owned);
                    }
                    drop(state);
                    drop(stale);
                    break waiter;
                }
            }
        };
        let mut guard = InitGuard {
            owner: self,
            waiter,
            completed: false,
        };
        let (context, extra) = create()?;
        let weak_device = Arc::downgrade(&context.device);
        let cache = retain_device_cache(&context.device, move || {
            self.invalidate_weak(&weak_device);
        });
        let next = if context.device.is_valid() {
            SlotState::Ready(OwnedGpu {
                key,
                context: context.clone(),
                _cache: cache,
            })
        } else {
            SlotState::Empty
        };
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        *state = next;
        guard.completed = true;
        drop(state);
        drop(guard);
        Ok((context, Some(extra)))
    }

    /// Drops the stored context when it still holds `lost`.
    pub fn invalidate(&self, lost: &Arc<wgpu::Device>) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let matches =
            matches!(&*state, SlotState::Ready(owned) if Arc::ptr_eq(&owned.context.device, lost));
        let removed = matches.then(|| std::mem::replace(&mut *state, SlotState::Empty));
        drop(state);
        drop(removed);
    }

    fn invalidate_weak(&self, lost: &Weak<wgpu::Device>) {
        if let Some(device) = lost.upgrade() {
            self.invalidate(&device);
        }
    }
}

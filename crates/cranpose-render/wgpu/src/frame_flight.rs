// Event-driven bound on presented GPU frames in flight.
//
// On Apple Metal, `MTLCommandBuffer` completion handlers decrement the live
// count directly from Metal's completion queue and invoke the host's wake
// callback when a deferred frame may start, without sleeps, blocking waits or
// extra threads. Other backends keep a zero-sized pass-through.

#[cfg(any(target_os = "macos", target_os = "ios"))]
mod imp {
    use std::{
        num::NonZeroU32,
        sync::{
            Arc,
            atomic::{AtomicBool, AtomicU32, Ordering},
        },
    };

    const WAKE_BIT: u32 = 1 << 31;
    const COUNT_MASK: u32 = WAKE_BIT - 1;

    struct FlightState {
        // Low 31 bits hold live presented frames; bit 31 records that the host
        // deferred a frame waiting for the count to drop below `limit`.
        state: AtomicU32,
        detached: AtomicBool,
        limit: u32,
        on_ready: Arc<dyn Fn() + Send + Sync>,
    }

    impl FlightState {
        fn new(limit: NonZeroU32, on_ready: Arc<dyn Fn() + Send + Sync>) -> Self {
            Self {
                state: AtomicU32::new(0),
                detached: AtomicBool::new(false),
                limit: limit.get().min(COUNT_MASK),
                on_ready,
            }
        }

        fn can_present(&self) -> bool {
            let mut current = self.state.load(Ordering::Acquire);
            loop {
                let count = current & COUNT_MASK;
                if count < self.limit {
                    if current & WAKE_BIT == 0 {
                        return true;
                    }
                    match self.state.compare_exchange_weak(
                        current,
                        count,
                        Ordering::AcqRel,
                        Ordering::Acquire,
                    ) {
                        Ok(_) => return true,
                        Err(observed) => current = observed,
                    }
                } else {
                    if current & WAKE_BIT != 0 {
                        return false;
                    }
                    match self.state.compare_exchange_weak(
                        current,
                        current | WAKE_BIT,
                        Ordering::AcqRel,
                        Ordering::Acquire,
                    ) {
                        Ok(_) => return false,
                        Err(observed) => current = observed,
                    }
                }
            }
        }

        fn is_waiting(&self) -> bool {
            self.state.load(Ordering::Acquire) & WAKE_BIT != 0
        }

        fn begin(&self) {
            let mut current = self.state.load(Ordering::Acquire);
            loop {
                let count = current & COUNT_MASK;
                let next_count = count.saturating_add(1).min(COUNT_MASK);
                let next = (current & WAKE_BIT) | next_count;
                match self.state.compare_exchange_weak(
                    current,
                    next,
                    Ordering::AcqRel,
                    Ordering::Acquire,
                ) {
                    Ok(_) => return,
                    Err(observed) => current = observed,
                }
            }
        }

        fn complete(&self) {
            let mut current = self.state.load(Ordering::Acquire);
            loop {
                let count = current & COUNT_MASK;
                let next_count = count.saturating_sub(1);
                let wake_armed = current & WAKE_BIT != 0;
                let should_wake = wake_armed && next_count < self.limit;
                let next = if should_wake {
                    next_count
                } else {
                    next_count | (current & WAKE_BIT)
                };
                match self.state.compare_exchange_weak(
                    current,
                    next,
                    Ordering::AcqRel,
                    Ordering::Acquire,
                ) {
                    Ok(_) => {
                        if should_wake && !self.detached.load(Ordering::Acquire) {
                            (self.on_ready)();
                        }
                        return;
                    }
                    Err(observed) => current = observed,
                }
            }
        }

        fn detach(&self) {
            self.detached.store(true, Ordering::Release);
        }
    }

    struct BoundFlight {
        limit: NonZeroU32,
        on_ready: Arc<dyn Fn() + Send + Sync>,
        active: Arc<FlightState>,
        on_complete: Arc<dyn Fn() + Send + Sync>,
    }

    impl BoundFlight {
        fn new(limit: NonZeroU32, on_ready: Arc<dyn Fn() + Send + Sync>) -> Self {
            let active = Arc::new(FlightState::new(limit, Arc::clone(&on_ready)));
            let on_complete: Arc<dyn Fn() + Send + Sync> = {
                let active = Arc::clone(&active);
                Arc::new(move || active.complete())
            };
            Self {
                limit,
                on_ready,
                active,
                on_complete,
            }
        }
    }

    #[derive(Default)]
    pub(crate) struct FrameFlight {
        bound: Option<BoundFlight>,
    }

    impl FrameFlight {
        pub(crate) fn new() -> Self {
            Self { bound: None }
        }

        pub(crate) fn set_bound(
            &mut self,
            limit: NonZeroU32,
            on_ready: impl Fn() + Send + Sync + 'static,
        ) {
            self.detach_live();
            self.bound = Some(BoundFlight::new(limit, Arc::new(on_ready)));
        }

        pub(crate) fn clear_bound(&mut self) {
            self.detach_live();
            self.bound = None;
        }

        pub(crate) fn detach_live(&self) {
            if let Some(bound) = &self.bound {
                bound.active.detach();
            }
        }

        pub(crate) fn reset_for_new_device(&mut self) {
            if let Some(previous) = self.bound.take() {
                previous.active.detach();
                self.bound = Some(BoundFlight::new(previous.limit, previous.on_ready));
            }
        }

        #[inline]
        pub(crate) fn can_present(&self) -> bool {
            self.bound
                .as_ref()
                .is_none_or(|bound| bound.active.can_present())
        }

        #[inline]
        pub(crate) fn is_waiting(&self) -> bool {
            self.bound
                .as_ref()
                .is_some_and(|bound| bound.active.is_waiting())
        }

        pub(crate) fn present(&self, queue: &wgpu::Queue, frame: wgpu::SurfaceTexture) {
            if let Some(bound) = &self.bound {
                queue.present_with_completion(
                    frame,
                    || bound.active.begin(),
                    Arc::clone(&bound.on_complete),
                );
                return;
            }
            queue.present(frame);
        }
    }

    impl Drop for FrameFlight {
        fn drop(&mut self) {
            self.detach_live();
        }
    }
}

#[cfg(not(any(target_os = "macos", target_os = "ios")))]
mod imp {
    #[cfg(not(target_arch = "wasm32"))]
    use std::num::NonZeroU32;

    #[derive(Default)]
    pub(crate) struct FrameFlight;

    impl FrameFlight {
        pub(crate) fn new() -> Self {
            Self
        }

        #[cfg(not(target_arch = "wasm32"))]
        pub(crate) fn set_bound(
            &mut self,
            _limit: NonZeroU32,
            _on_ready: impl Fn() + Send + Sync + 'static,
        ) {
        }

        #[cfg(not(target_arch = "wasm32"))]
        pub(crate) fn clear_bound(&mut self) {}

        pub(crate) fn detach_live(&self) {}

        pub(crate) fn reset_for_new_device(&mut self) {}

        #[cfg(not(target_arch = "wasm32"))]
        #[inline]
        pub(crate) fn can_present(&self) -> bool {
            true
        }

        #[cfg(not(target_arch = "wasm32"))]
        #[inline]
        pub(crate) fn is_waiting(&self) -> bool {
            false
        }

        #[inline]
        pub(crate) fn present(&self, queue: &wgpu::Queue, frame: wgpu::SurfaceTexture) {
            queue.present(frame);
        }
    }
}

pub(crate) use imp::FrameFlight;

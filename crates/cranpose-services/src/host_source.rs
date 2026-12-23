use cranpose_core::{MutableState, RuntimeHandle, current_runtime_handle};

use crate::{
    host::{LifecycleEvent, LifecycleObserver, current_lifecycle_state, observe_lifecycle},
    thread_state::{LazySlot, ServiceThreadState},
};

// A value of the host that compositions read as a state.
pub(crate) struct HostValue<T> {
    // One source for each runtime of the thread that read the value.
    pub(crate) sources: fn(&ServiceThreadState) -> &LazySlot,
    pub(crate) read: fn() -> T,
    // The value after a move of the host's lifecycle, or `None` when the move
    // does not change it.
    pub(crate) after: fn(LifecycleEvent) -> Option<T>,
}

// A host value as a state that the compositions of one runtime read, with the
// registration that moves it. A runtime gets its source when a composition of
// it first reads the value, so an app that never reads it keeps no state and
// no registration.
struct HostSource<T: Clone + 'static> {
    runtime: RuntimeHandle,
    state: MutableState<T>,
    _observer: LifecycleObserver,
}

impl<T: Copy + PartialEq + Send + 'static> HostSource<T> {
    fn new(runtime: RuntimeHandle, value: &HostValue<T>) -> Self {
        let from = current_lifecycle_state();
        let state = MutableState::with_runtime((value.read)(), runtime.clone());
        let after = value.after;
        // The host moves its lifecycle from any thread. The state moves on the
        // thread of its runtime: a host that moves it from another thread has
        // the runtime's dispatcher post the change.
        #[cfg(not(target_arch = "wasm32"))]
        let observer = {
            let dispatcher = runtime.dispatcher();
            let owner = std::thread::current().id();
            observe_lifecycle(move |event| {
                let Some(to) = after(event) else {
                    return;
                };
                if std::thread::current().id() == owner {
                    publish(state, to);
                } else {
                    dispatcher.post(move || publish(state, to));
                }
            })
        };
        #[cfg(target_arch = "wasm32")]
        let observer = observe_lifecycle(move |event| {
            if let Some(to) = after(event) {
                publish(state, to);
            }
        });
        // A move between the first read and the registration.
        let to = current_lifecycle_state();
        if from != to
            && let Some(moved) = after(LifecycleEvent { from, to })
        {
            publish(state, moved);
        }
        Self {
            runtime,
            state,
            _observer: observer,
        }
    }
}

// A runtime that is gone leaves its state released, and its observer stays
// until the thread reads the value in another runtime.
fn publish<T: Clone + PartialEq + 'static>(state: MutableState<T>, to: T) {
    if state.try_value().is_some_and(|current| current != to) {
        state.set(to);
    }
}

impl<T: Copy + PartialEq + Send + 'static> HostValue<T> {
    // The value as the composition now running reads it: the scope that reads
    // it composes again on each change. A read outside any runtime gets the
    // value of the moment.
    pub(crate) fn observed(&self) -> T {
        let Some(runtime) = current_runtime_handle() else {
            return (self.read)();
        };
        let state = crate::thread_state::with(|thread| {
            (self.sources)(thread).with_mut::<Vec<HostSource<T>>, _>(|sources| {
                if let Some(source) = sources
                    .iter()
                    .find(|source| source.runtime.id() == runtime.id())
                {
                    return source.state;
                }
                // A runtime that is gone leaves its source behind until the
                // next runtime of this thread reads the value.
                sources.retain(|source| source.state.is_alive());
                let source = HostSource::new(runtime, self);
                let state = source.state;
                sources.push(source);
                state
            })
        });
        state.get()
    }

    // Reads the host again for the runtimes of this thread that read the value
    // before, and not at all when none did.
    pub(crate) fn refresh(&self) {
        let states: Vec<_> = crate::thread_state::with(|thread| {
            (self.sources)(thread)
                .with::<Vec<HostSource<T>>, _>(|sources| {
                    sources.iter().map(|source| source.state).collect()
                })
                .unwrap_or_default()
        });
        if states.is_empty() {
            return;
        }
        let value = (self.read)();
        for state in states {
            publish(state, value);
        }
    }
}

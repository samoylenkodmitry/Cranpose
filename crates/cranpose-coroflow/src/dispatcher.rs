use coroflow::{ConfinedDispatcher, Dispatch, Dispatchers, Runnable, SystemClock, TestScheduler};
use cranpose_core::{CompositionLocalProvider, current_runtime_handle, try_with_composer};

use crate::locals::local_test_dispatcher;

/// Runs new coroutine scopes in `content` on a [`TestScheduler`].
///
/// Wrap the test composition before it creates its view models and collectors.
/// The scheduler drives coroutine work and timers. The UI runtime still drives
/// layout and draw frames. Existing scopes keep their original dispatcher.
/// The nearest provider supplies the dispatcher. The global main dispatcher stays unchanged.
#[track_caller]
pub fn ProvideTestScheduler(scheduler: &TestScheduler, content: impl FnOnce()) {
    let dispatcher = scheduler.main_dispatcher();
    CompositionLocalProvider(
        [local_test_dispatcher().provides(Some(dispatcher))],
        content,
    );
}

#[cfg(not(target_arch = "wasm32"))]
struct UiExecutor {
    dispatcher: cranpose_core::UiDispatcher,
}

#[cfg(not(target_arch = "wasm32"))]
impl Dispatch for UiExecutor {
    fn dispatch(&self, runnable: Runnable) {
        self.dispatcher.post(move || runnable.run());
    }
}

#[cfg(target_arch = "wasm32")]
struct UiExecutor;

#[cfg(target_arch = "wasm32")]
impl Dispatch for UiExecutor {
    fn dispatch(&self, runnable: Runnable) {
        match current_runtime_handle() {
            Some(runtime) => runtime.post_ui(move || runnable.run()),
            None => log::error!(
                "cranpose-coroflow: the page's runtime is gone; a coroutine step was dropped"
            ),
        }
    }
}

/// The main-thread dispatcher of the Cranpose runtime on this thread —
/// Android's `Dispatchers.Main`.
///
/// Coroutine steps are posted to the runtime's UI queue, which wakes the frame
/// loop, so a value published from a background pool reaches the UI on the
/// next frame. In the browser, where there is one thread and one runtime per
/// page, steps go to the page's runtime. Returns `None` when this thread has
/// no runtime.
///
/// Inside [`ProvideTestScheduler`] this returns the scoped test dispatcher.
/// Otherwise it also becomes coroflow's [`Dispatchers::main`], so background code can
/// switch to it with `with_context`, and coroflow code running in Cranpose's
/// own `LaunchedEffect` or UI tasks launches onto it.
pub fn main_dispatcher() -> Option<ConfinedDispatcher> {
    if let Some(dispatcher) = try_with_composer(|composer| {
        composer.read_static_composition_local(&local_test_dispatcher())
    })
    .flatten()
    {
        return Some(dispatcher);
    }
    let runtime = current_runtime_handle()?;
    #[cfg(not(target_arch = "wasm32"))]
    let executor = UiExecutor {
        dispatcher: runtime.dispatcher(),
    };
    #[cfg(target_arch = "wasm32")]
    let executor = {
        drop(runtime);
        UiExecutor
    };
    let dispatcher = ConfinedDispatcher::for_current_thread(executor, SystemClock::shared());
    Dispatchers::set_main(&dispatcher);
    Some(dispatcher)
}

pub(crate) fn require_main_dispatcher(caller: &str) -> ConfinedDispatcher {
    main_dispatcher()
        .unwrap_or_else(|| panic!("{caller} requires an active Cranpose runtime on this thread"))
}

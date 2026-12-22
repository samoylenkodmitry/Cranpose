use std::{
    future::Future,
    num::NonZeroUsize,
    pin::Pin,
    sync::OnceLock,
    task::{Context, Poll},
    time::Duration,
};

use crate::runtime::{TaskHandle, current_runtime_handle};

#[cfg(all(
    not(any(
        target_arch = "wasm32",
        target_os = "zkvm",
        all(target_os = "hermit", target_vendor = "cranos")
    )),
    debug_assertions
))]
mod misuse;
#[cfg(not(any(
    target_arch = "wasm32",
    target_os = "zkvm",
    all(target_os = "hermit", target_vendor = "cranos")
)))]
mod native;

/// Failure to admit or complete blocking work.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum BlockingError {
    /// An immediate `try_submit` found a full queue. The closure has not run.
    #[error("the blocking executor is at capacity")]
    Saturated,
    /// The executor stopped accepting work and discarded its waiting jobs.
    #[error("the blocking executor is shut down")]
    Shutdown,
    /// No worker could be started. The closure has not run.
    #[error("a blocking worker could not start")]
    WorkerUnavailable,
    /// The closure unwound. With panic=abort, a panic still ends the process.
    #[error("blocking work panicked")]
    Panicked,
    /// This target has no supported executor for blocking closures.
    #[error("blocking work is unsupported on this target")]
    Unsupported,
    /// A UI callback was requested without a live composition runtime.
    #[error("a blocking UI callback needs a live runtime")]
    NoRuntime,
}

/// Bounds for a native blocking executor. Running closures cannot be interrupted.
#[derive(Clone, Copy, Debug)]
pub struct BlockingExecutorConfig {
    /// Maximum concurrent worker threads, created only when work needs them.
    pub max_threads: NonZeroUsize,
    /// Maximum waiting jobs, in addition to jobs already running.
    pub max_queued: NonZeroUsize,
    /// How long an idle worker remains available. Zero retires it immediately.
    pub idle_timeout: Duration,
}

impl Default for BlockingExecutorConfig {
    fn default() -> Self {
        let max_threads = std::thread::available_parallelism().unwrap_or(NonZeroUsize::MIN);
        Self {
            max_threads,
            max_queued: max_threads.saturating_mul(NonZeroUsize::new(4).expect("nonzero")),
            idle_timeout: Duration::from_secs(30),
        }
    }
}

/// A bounded, lazily started executor for synchronous work.
///
/// Clones share one pool. Dropping the last executor or calling `shutdown`
/// rejects new submissions and fails waiting jobs; running jobs may finish.
/// The default limits use one thread per available CPU core and four waiting
/// jobs per CPU (`BlockingExecutorConfig::default`).
///
/// A sleep (`std::thread::sleep`), lock wait, or channel receive inside a job
/// holds a worker thread and delays every other caller of the pool. Use
/// [`delay`](crate::delay), [`runAfter`](crate::runAfter), or an animation
/// delay for timers, and place long-running or blocking-wait work on its own
/// `BlockingExecutor` or dedicated thread.
///
/// In debug builds, the executor logs a warning once per call site when a job
/// runs longer than 1 s or waits longer than 100 ms while all worker threads
/// are busy (naming the call sites holding the threads). Release builds omit
/// these checks.
///
/// Web submissions return `Unsupported` without executing the closure.
#[derive(Clone)]
pub struct BlockingExecutor {
    #[cfg(not(any(
        target_arch = "wasm32",
        target_os = "zkvm",
        all(target_os = "hermit", target_vendor = "cranos")
    )))]
    inner: std::sync::Arc<native::Executor>,
}

impl Default for BlockingExecutor {
    fn default() -> Self {
        Self::new(BlockingExecutorConfig::default())
    }
}

impl BlockingExecutor {
    /// Creates an executor without starting threads or reserving queue storage.
    pub fn new(config: BlockingExecutorConfig) -> Self {
        #[cfg(not(any(
            target_arch = "wasm32",
            target_os = "zkvm",
            all(target_os = "hermit", target_vendor = "cranos")
        )))]
        {
            Self {
                inner: std::sync::Arc::new(native::Executor::new(config)),
            }
        }
        #[cfg(any(
            target_arch = "wasm32",
            target_os = "zkvm",
            all(target_os = "hermit", target_vendor = "cranos")
        ))]
        {
            let _ = config;
            Self {}
        }
    }

    /// Admits work without waiting for capacity, or returns `Saturated`.
    ///
    /// The returned future owns the job: dropping it removes waiting work and
    /// releases its captures. A job already taken by a worker may finish.
    #[cfg_attr(debug_assertions, track_caller)]
    pub fn try_submit<T, F>(&self, work: F) -> Result<BlockingTask<T>, BlockingError>
    where
        T: Send + 'static,
        F: FnOnce() -> T + Send + 'static,
    {
        #[cfg(not(any(
            target_arch = "wasm32",
            target_os = "zkvm",
            all(target_os = "hermit", target_vendor = "cranos")
        )))]
        {
            self.inner
                .try_submit(work)
                .map(|inner| BlockingTask { inner })
        }
        #[cfg(any(
            target_arch = "wasm32",
            target_os = "zkvm",
            all(target_os = "hermit", target_vendor = "cranos")
        ))]
        {
            let _ = work;
            Err(BlockingError::Unsupported)
        }
    }

    /// Waits asynchronously for queue capacity, then runs work and returns its result.
    ///
    /// A full queue suspends this future without blocking its polling thread or
    /// returning `Saturated`. Dropping the future cancels admission or queued work.
    /// Each suspended caller retains its closure until admission or cancellation;
    /// applications should bound the number of concurrent producer tasks.
    #[cfg_attr(debug_assertions, track_caller)]
    #[allow(
        clippy::manual_async_fn,
        reason = "captures #[track_caller] synchronously on native debug builds"
    )]
    pub fn submit<T, F>(&self, work: F) -> impl Future<Output = Result<T, BlockingError>> + '_
    where
        T: Send + 'static,
        F: FnOnce() -> T + Send + 'static,
    {
        #[cfg(not(any(
            target_arch = "wasm32",
            target_os = "zkvm",
            all(target_os = "hermit", target_vendor = "cranos")
        )))]
        let pending = self.inner.submit(work);
        async move {
            #[cfg(not(any(
                target_arch = "wasm32",
                target_os = "zkvm",
                all(target_os = "hermit", target_vendor = "cranos")
            )))]
            {
                let inner = pending.await?;
                BlockingTask { inner }.await
            }
            #[cfg(any(
                target_arch = "wasm32",
                target_os = "zkvm",
                all(target_os = "hermit", target_vendor = "cranos")
            ))]
            {
                let _ = work;
                Err(BlockingError::Unsupported)
            }
        }
    }

    /// Stops admission and resolves waiting jobs with `Shutdown`.
    /// Does not wait for or interrupt running closures.
    pub fn shutdown(&self) {
        #[cfg(not(any(
            target_arch = "wasm32",
            target_os = "zkvm",
            all(target_os = "hermit", target_vendor = "cranos")
        )))]
        self.inner.shutdown();
    }
}

/// Completion of an admitted job. Dropping it cancels work still waiting to run.
#[must_use = "dropping the task cancels waiting work"]
pub struct BlockingTask<T> {
    #[cfg(not(any(
        target_arch = "wasm32",
        target_os = "zkvm",
        all(target_os = "hermit", target_vendor = "cranos")
    )))]
    inner: native::Pending<T>,
    #[cfg(any(
        target_arch = "wasm32",
        target_os = "zkvm",
        all(target_os = "hermit", target_vendor = "cranos")
    ))]
    marker: std::marker::PhantomData<fn() -> T>,
}

impl<T> Future for BlockingTask<T> {
    type Output = Result<T, BlockingError>;

    fn poll(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Self::Output> {
        #[cfg(not(any(
            target_arch = "wasm32",
            target_os = "zkvm",
            all(target_os = "hermit", target_vendor = "cranos")
        )))]
        {
            self.get_mut().inner.poll(context)
        }
        #[cfg(any(
            target_arch = "wasm32",
            target_os = "zkvm",
            all(target_os = "hermit", target_vendor = "cranos")
        ))]
        {
            let _ = (self, context);
            Poll::Ready(Err(BlockingError::Unsupported))
        }
    }
}

fn shared_executor() -> &'static BlockingExecutor {
    static EXECUTOR: OnceLock<BlockingExecutor> = OnceLock::new();
    EXECUTOR.get_or_init(BlockingExecutor::default)
}

/// Work [`withBlocking`] and [`launchBlocking`] run off the UI thread: a
/// closure, or a [`WorkerJob`](crate::WorkerJob) with its input.
///
/// A closure runs on the shared executor's threads. A browser page has no
/// such thread and a closure cannot cross to a Web Worker, so a closure
/// returns `Unsupported` there. A worker job's call runs on every platform:
/// on the executor's threads, and in a Web Worker in a browser.
pub trait BlockingWork<T>: 'static {
    #[doc(hidden)]
    #[cfg_attr(debug_assertions, track_caller)]
    fn run_blocking(self) -> impl Future<Output = Result<T, BlockingError>>;
}

impl<T, F> BlockingWork<T> for F
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    #[cfg_attr(debug_assertions, track_caller)]
    fn run_blocking(self) -> impl Future<Output = Result<T, BlockingError>> {
        shared_executor().submit(self)
    }
}

impl<J: crate::WorkerJob> BlockingWork<J::Output> for crate::WorkerCall<J> {
    #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
    #[cfg_attr(debug_assertions, track_caller)]
    fn run_blocking(self) -> impl Future<Output = Result<J::Output, BlockingError>> {
        shared_executor().submit(move || J::run(self.input))
    }

    #[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
    #[cfg_attr(debug_assertions, track_caller)]
    #[allow(
        clippy::manual_async_fn,
        reason = "trait method carries #[track_caller] in debug builds"
    )]
    fn run_blocking(self) -> impl Future<Output = Result<J::Output, BlockingError>> {
        async move {
            use crate::WorkerData;
            crate::worker_pool::run(J::NAME, self.input.into_bytes())
                .await
                .map(J::Output::from_bytes)
        }
    }
}

/// Runs synchronous work off the UI thread when first polled: a closure, or
/// a worker job's call.
///
/// Work runs on the shared pool, which has one thread per CPU core
/// (`BlockingExecutorConfig::default`). A sleep (`std::thread::sleep`), lock
/// wait, or channel receive inside a job holds a thread and delays every other
/// caller of the pool. Use [`delay`](crate::delay), [`runAfter`](crate::runAfter),
/// or an animation delay for timers, and put long-running or waiting work in
/// its own [`BlockingExecutor`] or its own thread.
///
/// A full queue suspends this future until capacity is available, keeping the UI
/// thread free. Shutdown and unwinding panics are reported as errors. Dropping
/// the future releases its captures and cancels work not yet started. Running
/// work cannot be interrupted. Bound concurrent callers to bound the memory
/// retained by their suspended futures.
///
/// In debug builds, the pool warns once per call site when a job runs longer
/// than 1 s or waits longer than 100 ms while all threads are busy. Release
/// builds omit these checks.
///
/// On Web a closure returns `Unsupported` without running, and a worker job's
/// call runs in a Web Worker.
#[expect(non_snake_case, reason = "names follow Compose's casing")]
#[cfg_attr(debug_assertions, track_caller)]
pub fn withBlocking<T>(
    work: impl BlockingWork<T>,
) -> impl Future<Output = Result<T, BlockingError>> {
    work.run_blocking()
}

/// Starts blocking work and delivers its result on the current runtime's UI
/// thread. A full queue waits asynchronously inside the runtime-owned task.
/// Execution errors are delivered to `on_ui`; only a missing runtime is returned
/// immediately without invoking the callback.
///
/// Work runs on the shared pool, which has one thread per CPU core
/// (`BlockingExecutorConfig::default`). A sleep (`std::thread::sleep`), lock
/// wait, or channel receive inside `work` holds a thread and delays every other
/// caller of the pool. Use [`delay`](crate::delay), [`runAfter`](crate::runAfter),
/// or an animation delay for timers, and put long-running or waiting work in
/// its own [`BlockingExecutor`] or its own thread.
///
/// The runtime owns the returned task until completion. Calling its `cancel`
/// method, or dropping the runtime, cancels waiting work and the callback.
/// For screen ownership, prefer `rememberCoroutineScope().launch` with
/// `withBlocking`. Without a live runtime this returns `NoRuntime`.
///
/// In debug builds, the pool warns once per call site when a job runs longer
/// than 1 s or waits longer than 100 ms while all threads are busy. Release
/// builds omit these checks.
#[expect(non_snake_case, reason = "names follow Compose's casing")]
#[cfg_attr(debug_assertions, track_caller)]
pub fn launchBlocking<T: 'static>(
    work: impl BlockingWork<T>,
    on_ui: impl FnOnce(Result<T, BlockingError>) + 'static,
) -> Result<TaskHandle, BlockingError> {
    let runtime = current_runtime_handle().ok_or(BlockingError::NoRuntime)?;
    let pending = withBlocking(work);
    runtime
        .spawn_ui(async move { on_ui(pending.await) })
        .ok_or(BlockingError::NoRuntime)
}

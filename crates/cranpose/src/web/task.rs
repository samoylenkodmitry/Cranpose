use std::pin::Pin;

// `js_sys` compiles the code of a spawned future twice: for its own queue of
// tasks and for a page that runs on JSPI. Boxed futures are one type, so the
// code of a task goes into the module once.
pub(super) fn spawn(task: impl Future<Output = ()> + 'static) {
    spawn_boxed(Box::pin(task));
}

fn spawn_boxed(task: Pin<Box<dyn Future<Output = ()>>>) {
    wasm_bindgen_futures::spawn_local(task);
}

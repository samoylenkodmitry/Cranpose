//! Integration of Compose scopes with virtual coroutine time.

mod support;

use std::{cell::Cell, rc::Rc, time::Duration};

use coroflow::{FlowExt, MutableStateFlow, TestScheduler, delay};
use cranpose_core::Key;
use cranpose_coroflow::{
    CollectFlow, ProvideTestScheduler, ViewModelStoreOwner, rememberCoroutineScope, viewModel,
};
use support::composition;

const QUIET: Duration = Duration::from_secs(1);

#[test]
fn debounced_flow_delivers_only_the_latest_value_and_cancels_on_disposal() {
    let scheduler = Rc::new(TestScheduler::new());
    let mut ui = composition();
    let input = MutableStateFlow::new(1);
    let flow = input.as_state_flow();
    let received = Rc::new(Cell::new(None));
    let record = Rc::clone(&received);
    let time = Rc::clone(&scheduler);
    ui.render(Key(1), move || {
        ProvideTestScheduler(&time, || {
            let record = Rc::clone(&record);
            CollectFlow((), flow.clone().debounce(QUIET), move |value| {
                record.set(Some(value));
            });
        });
    })
    .expect("render");
    scheduler.advance_time_by(QUIET / 2);
    input.set(2);
    scheduler.advance_time_by(QUIET / 2);
    assert_eq!(received.get(), None);
    scheduler.advance_time_by(QUIET / 2);
    assert_eq!(received.get(), Some(2));
    input.set(3);
    scheduler.run_current();
    ui.render(Key(1), || {}).expect("dispose");
    scheduler.advance_until_idle();
    assert_eq!(received.get(), Some(2));
}

#[test]
fn nested_providers_keep_their_own_view_model_and_remembered_scope_time() {
    let outer = Rc::new(TestScheduler::new());
    let inner = Rc::new(TestScheduler::new());
    let mut ui = composition();
    let in_model = Rc::new(Cell::new(false));
    let in_scope = Rc::new(Cell::new(false));
    let (first, second) = (Rc::clone(&outer), Rc::clone(&inner));
    let (model_ran, scope_ran) = (Rc::clone(&in_model), Rc::clone(&in_scope));
    ui.render(Key(1), move || {
        let (model_ran, scope_ran) = (Rc::clone(&model_ran), Rc::clone(&scope_ran));
        ProvideTestScheduler(&first, || {
            ProvideTestScheduler(&second, || {
                ViewModelStoreOwner(|| {
                    viewModel((), |scope| {
                        scope.launch(async move {
                            delay(QUIET).await;
                            model_ran.set(true);
                        });
                        scope
                    });
                });
            });
            rememberCoroutineScope().get().launch(async move {
                delay(QUIET).await;
                scope_ran.set(true);
            });
        });
    })
    .expect("render");
    outer.advance_until_idle();
    assert!(in_scope.get());
    assert!(!in_model.get());
    inner.advance_until_idle();
    assert!(in_model.get());
}

# cranpose-coroflow

`cranpose-coroflow` connects [`coroflow`](https://docs.rs/coroflow/latest/coroflow/)
to Cranpose compositions. The crate provides main-thread dispatch, view-model
stores, lifecycle-aware collection, saved state, and flow observation.

Depend directly on `cranpose-coroflow` when a Cranpose app needs a view model,
a screen-scoped coroutine, or a flow collected as UI state. Plain async work
and streams use `coroflow` directly. The feature set is empty.

## View-model store

`ViewModelStore` keeps each model under a key and type. `NavHost` gives each
back-stack entry its own store; `ViewModelStoreOwner` gives another UI subtree
the same lifetime behavior.

```rust
use cranpose_coroflow::ViewModelStore;

struct SearchModel {
    query: String,
}

let store = ViewModelStore::default();
store.put("search", SearchModel {
    query: String::from("cranpose"),
});

let query = store
    .get::<_, SearchModel>(&"search")
    .map(|model| model.query == "cranpose");
assert_eq!(query, Some(true));
```

`viewModel(key, factory)` reads the nearest store from a composition and gives
the model a `coroflow::MainScope`. `SavedStateHandle` stores displayable values
through the Cranpose preferences service. `StateFlowCollect` and `FlowCollect`
expose flow values as Cranpose state.

Saved-state handles using the same namespace and preferences backend share one
value per key. `get`, `set`, and `get_mutable_state_flow` return a `Result`;
requesting a live key with a different Rust type returns `SavedStateError`.
Changing a returned flow or calling `set` updates every observer of that key.
Persistence happens at the next lifecycle or explicit `run_durable_saves` boundary,
without depending on recomposition. Keep a handle alive until that save completes;
keeping only a flow does not retain its persistence registration.

`SavedStateHandle::current()`, called in a view model's factory, gives the
handle of the saveable scope being composed. In a `NavHost` that is the
back-stack entry's: two visits of one route keep their keys apart, a restored
back stack brings the values back, and a popped entry's values are removed at
the next save boundary. An entry of an in-memory back stack keeps them only in
memory.

## Virtual time in UI tests

`ProvideTestScheduler(&scheduler, content)` gives new coroutine scopes in
`content` the main dispatcher of a `coroflow::TestScheduler`. A test can call
`scheduler.run_current()` to process pending work at the current time.
`scheduler.advance_until_idle()` runs finite flows through their pending timers.
`scheduler.advance_time_by(duration)` advances a bounded interval for repeating
work. The UI still needs a frame after a coroutine changes visible state.

## Android API map

| Android API | Cranpose API |
|---|---|
| `Dispatchers.Main`, `viewModelScope` | `main_dispatcher`, `coroflow::Dispatchers::main` |
| `viewModel(key) { }` | `viewModel`, `Handle` |
| `ViewModelStore`, store owner | `ViewModelStore`, `ProvideViewModelStore`, `ViewModelStoreOwner` |
| `LifecycleStartEffect`, `LifecycleResumeEffect` | `LifecycleStartEffect`, `LifecycleResumeEffect` |
| `SavedStateHandle` | `SavedStateHandle` |
| `StateFlow.collectAsState()` | `StateFlowCollect::collectAsState` |
| `Flow.collectAsState(initial)` | `FlowCollect::collectAsState` |
| `repeatOnLifecycle`, `flowWithLifecycle` | `repeat_on_lifecycle`, `LifecycleFlowExt::flow_with_lifecycle` |

- [API reference on docs.rs](https://docs.rs/cranpose-coroflow/latest/cranpose_coroflow/)
- [Source on GitHub](https://github.com/samoylenkodmitry/cranpose/tree/main/crates/cranpose-coroflow)

use std::{hash::Hash, rc::Rc};

use crate::{
    Key, composer_context,
    observed_derivation::observed_derived_state,
    owned::Owned,
    runtime,
    state::{
        Compute, DerivedState, MutableState, OwnedMutableState, SnapshotStateList,
        SnapshotStateMap, State, StructuralEqual,
    },
};

/// Returns the value `init` made on the first composition at this call site. Later compositions
/// return the same value until the call site leaves the composition. Compose's `remember`.
#[track_caller]
pub fn remember<T: 'static>(init: impl FnOnce() -> T) -> Owned<T> {
    let source = crate::caller_location_key();
    composer_context::with_composer(|composer| composer.remember_at(source, init))
}

/// Like [`remember`], but recomputes whenever `key` changes.
///
/// A plain `remember` is keyed only by composition position: when a slot is
/// reused with different inputs (a list row that changes identity, an icon
/// whose path prop changes), the stale value survives. `rememberKeyed`
/// stores the key beside the value and re-runs `init` on mismatch — the JC
/// `remember(key1) { ... }` contract.
#[expect(non_snake_case, reason = "names follow Compose's casing")]
#[track_caller]
pub fn rememberKeyed<K, T>(key: K, init: impl FnOnce(&K) -> T) -> T
where
    K: PartialEq + 'static,
    T: Clone + 'static,
{
    let slot = remember(|| std::cell::RefCell::new(None::<(K, T)>));
    slot.with(|cell| {
        let mut stored = cell.borrow_mut();
        match &*stored {
            Some((stored_key, value)) if *stored_key == key => value.clone(),
            _ => {
                let value = init(&key);
                *stored = Some((key, value.clone()));
                value
            }
        }
    })
}

/// Returns a [`MutableState`] that always holds the latest value.
///
/// The state **reference** is stable across recompositions; only the **value** updates.
/// This allows closures to capture a stable reference while reading fresh values.
///
/// # Use Case
/// Use when a `remember`ed closure needs to read a value that changes each recomposition
/// without recreating the closure itself.
///
/// # Example
/// ```rust,ignore
/// let config = build_config(); // Rebuilt each recomposition
/// let config_state = rememberUpdatedState(config);
///
/// // This closure is created once, reads latest config via state
/// let callback = remember(|| {
///     let cfg = config_state;
///     Rc::new(move || do_something(&cfg.value()))
/// }).with(|c| c.clone());
/// ```
///
/// # JC Equivalent
/// ```kotlin
/// @Composable
/// fun <T> rememberUpdatedState(newValue: T): State<T> =
///     remember { mutableStateOf(newValue) }.apply { value = newValue }
/// ```
#[expect(non_snake_case, reason = "names follow Compose's casing")]
#[track_caller]
pub fn rememberUpdatedState<T: Clone + 'static>(value: T) -> MutableState<T> {
    let source = crate::caller_location_key();
    composer_context::with_composer(|composer| {
        let runtime = composer.runtime_handle();
        let state = composer.remember_at(source, || {
            OwnedMutableState::with_runtime(value.clone(), runtime)
        });
        state.with(|s| {
            s.set(value);
            s.handle()
        })
    })
}

/// Creates a new `MutableState` initialized with the given value.
///
/// `MutableState` is a cheap copyable observable handle. Reads are tracked by the
/// current composer or snapshot, and writes trigger recomposition of scopes that
/// read it.
///
/// Writing a value equal to the one already there is not a change, so it does
/// not recompose anything -- Jetpack Compose's `structuralEqualityPolicy()`,
/// which is its default too. Use [`mutableStateOfNeverEqual`] for a value that
/// cannot be compared, or one whose every write must count.
///
/// # When to use
/// Use `mutableStateOf` when:
/// 1.  You are creating state properties inside a struct or class (not a composable function).
/// 2.  You are implementing a custom state management solution.
///
/// **Inside a `#[composable]` function this must sit inside a `remember`**,
/// either [`rememberMutableStateOf`] for a single state or [`remember`] around
/// the struct that holds several. Called straight from a composable body it
/// makes a new state every pass and loses the value, exactly as in Kotlin.
///
/// # Example
///
/// ```rust,ignore
/// struct MyViewModel {
///     name: MutableState<String>,
/// }
///
/// impl MyViewModel {
///     fn new() -> Self {
///         Self {
///             name: mutableStateOf(String::from("Alice")),
///         }
///     }
/// }
///
/// #[composable]
/// fn rememberMyViewModel() -> MyViewModel {
///     remember(MyViewModel::new).with(|model| model.clone())
/// }
/// ```
///
/// A state made while a [`remember`] is building its value belongs to that
/// slot and is released with it, which is what lets the struct above be
/// remembered whole. Made anywhere else it is owned by the runtime and lives
/// as long as the runtime does; to tie that to a Rust owner instead, store an
/// [`OwnedMutableState`] or call [`MutableState::retain`] on the handle.
#[expect(non_snake_case, reason = "names follow Compose's casing")]
pub fn mutableStateOf<T: Clone + PartialEq + 'static>(initial: T) -> MutableState<T> {
    current_runtime("mutableStateOf")
        .alloc_persistent_state_with_policy(initial, Rc::new(StructuralEqual))
}

/// Like [`mutableStateOf`], for a value that cannot be compared or whose every
/// write must count as a change.
///
/// This is Jetpack Compose's `neverEqualPolicy()`, and the non-remembered form
/// of [`rememberMutableStateOfNeverEqual`].
#[expect(non_snake_case, reason = "names follow Compose's casing")]
pub fn mutableStateOfNeverEqual<T: Clone + 'static>(initial: T) -> MutableState<T> {
    current_runtime("mutableStateOfNeverEqual").alloc_persistent_state(initial)
}

/// Creates an [`OwnedMutableState`] holding `initial`, which is released when its owner is dropped.
/// Writing an equal value is not a change. Panics without an active runtime.
#[expect(non_snake_case, reason = "names follow Compose's casing")]
pub fn ownedMutableStateOf<T: Clone + PartialEq + 'static>(initial: T) -> OwnedMutableState<T> {
    OwnedMutableState::with_runtime_structural_eq(initial, current_runtime("ownedMutableStateOf"))
}

/// Like [`ownedMutableStateOf`], for a value that cannot be compared.
#[expect(non_snake_case, reason = "names follow Compose's casing")]
pub fn ownedMutableStateOfNeverEqual<T: Clone + 'static>(initial: T) -> OwnedMutableState<T> {
    OwnedMutableState::with_runtime(initial, current_runtime("ownedMutableStateOfNeverEqual"))
}

pub(crate) fn current_runtime(what: &str) -> runtime::RuntimeHandle {
    composer_context::try_with_composer(super::composer::Composer::runtime_handle)
        .or_else(runtime::current_runtime_handle)
        .unwrap_or_else(|| {
            panic!(
                "{what} requires an active runtime. Create state inside a composition or after a Runtime is created."
            )
        })
}

/// Like [`mutableStateOf`] but returns `None` if no runtime is available.
///
/// Use this when you want to lazily initialize reactive state and gracefully
/// handle the case where the runtime isn't yet available.
#[expect(non_snake_case, reason = "names follow Compose's casing")]
pub fn try_mutableStateOf<T: Clone + PartialEq + 'static>(initial: T) -> Option<MutableState<T>> {
    let runtime = composer_context::try_with_composer(super::composer::Composer::runtime_handle)
        .or_else(runtime::current_runtime_handle)?;
    Some(runtime.alloc_persistent_state_with_policy(initial, Rc::new(StructuralEqual)))
}

/// Creates a snapshot-aware list holding `values`. Must be called during composition. Compose's
/// `mutableStateListOf`.
#[expect(non_snake_case, reason = "names follow Compose's casing")]
pub fn mutableStateListOf<T, I>(values: I) -> SnapshotStateList<T>
where
    T: Clone + 'static,
    I: IntoIterator<Item = T>,
{
    composer_context::with_composer(move |composer| composer.mutable_state_list_of(values))
}

/// Creates an empty snapshot-aware list. Must be called during composition.
#[expect(non_snake_case, reason = "names follow Compose's casing")]
pub fn mutableStateList<T: Clone + 'static>() -> SnapshotStateList<T> {
    mutableStateListOf(std::iter::empty::<T>())
}

/// Creates a snapshot-aware map holding `pairs`. Must be called during composition. Compose's
/// `mutableStateMapOf`.
#[expect(non_snake_case, reason = "names follow Compose's casing")]
pub fn mutableStateMapOf<K, V, I>(pairs: I) -> SnapshotStateMap<K, V>
where
    K: Clone + Eq + Hash + 'static,
    V: Clone + 'static,
    I: IntoIterator<Item = (K, V)>,
{
    composer_context::with_composer(move |composer| composer.mutable_state_map_of(pairs))
}

/// Creates an empty snapshot-aware map. Must be called during composition.
#[expect(non_snake_case, reason = "names follow Compose's casing")]
pub fn mutableStateMap<K, V>() -> SnapshotStateMap<K, V>
where
    K: Clone + Eq + Hash + 'static,
    V: Clone + 'static,
{
    mutableStateMapOf(std::iter::empty::<(K, V)>())
}

/// A composable hook that creates and remembers a `MutableState`.
///
/// This is the primary way to define local state in a composable function.
/// It combines `remember` and `mutableStateOf`.
///
/// # Arguments
///
/// * `init` - A closure that provides the initial value. This is only called once
///   when the composable enters the composition.
///
/// # Example
///
/// ```rust,ignore
/// #[composable]
/// fn Counter() {
///     // "count" persists across recompositions.
///     // If we used mutableStateOf directly, it would reset to 0 every frame.
///     let count = rememberMutableStateOf(|| 0);
///
///     Button(
///         Modifier::empty(),
///         ButtonSpec::default(),
///         move || count.set(count.value() + 1),
///         || Text(format!("Count: {}", count.value()))
///     );
/// }
/// ```
#[expect(non_snake_case, reason = "names follow Compose's casing")]
#[track_caller]
pub fn rememberMutableStateOf<T: Clone + PartialEq + 'static>(
    init: impl FnOnce() -> T,
) -> MutableState<T> {
    let source = crate::caller_location_key();
    composer_context::with_composer(|composer| {
        let runtime = composer.runtime_handle();
        composer
            .remember_at(source, || {
                OwnedMutableState::with_runtime_structural_eq(init(), runtime)
            })
            .with(OwnedMutableState::handle)
    })
}

/// Like [`rememberMutableStateOf`], for a value that cannot be compared or whose every write must
/// count as a change.
#[expect(non_snake_case, reason = "names follow Compose's casing")]
#[track_caller]
pub fn rememberMutableStateOfNeverEqual<T: Clone + 'static>(
    init: impl FnOnce() -> T,
) -> MutableState<T> {
    let source = crate::caller_location_key();
    composer_context::with_composer(|composer| {
        let runtime = composer.runtime_handle();
        composer
            .remember_at(source, || OwnedMutableState::with_runtime(init(), runtime))
            .with(OwnedMutableState::handle)
    })
}

/// A state computed from other states, as in Kotlin.
///
/// `compute` runs in a scope of its own: the states it reads subscribe that
/// scope, not the composable reading the result, and a change to them runs
/// `compute` again without recomposing anyone. The readers recompose only
/// when the result differs from the last one. A composable that reads
/// `derivedStateOf(|| index_under(offset.get()))` as an offset animates
/// recomposes once per new index rather than once per frame.
///
/// A read between a write to a state `compute` read and the next
/// recomposition, as in an event handler or an effect, runs `compute` first
/// and sees the new result.
///
/// Called in a composable's body, it remembers its state, whose next run
/// takes the closure of the latest composition. Called while a [`remember`]
/// is building its value, or outside a composition as in a view model, it
/// makes a state with the owner that a [`mutableStateOf`] in its place has.
#[expect(non_snake_case, reason = "names follow Compose's casing")]
#[track_caller]
pub fn derivedStateOf<T: 'static + Clone + PartialEq>(
    compute: impl Fn() -> T + 'static,
) -> State<T> {
    derive_state(crate::caller_location_key(), &mut Some(compute))
}

fn derive_state<T: 'static + Clone + PartialEq>(
    source: Key,
    compute: &mut dyn Compute<T>,
) -> State<T> {
    let composer = if runtime::building_owned_value() {
        None
    } else {
        composer_context::current_composer()
    };
    let Some(composer) = composer else {
        return observed_derived_state(&current_runtime("derivedStateOf"), compute.share());
    };
    composer.with_group(source, |composer| {
        let derivation = composer.current_recompose_scope();
        let marked_now = derivation
            .as_ref()
            .is_some_and(|scope| !scope.is_derivation());
        if let Some(scope) = derivation.as_ref().filter(|_| marked_now) {
            scope.mark_derivation();
            // A read subscribes the innermost scope with a callback: the
            // first derivation's reads would subscribe the reader.
            composer.set_recompose_fn(|_| {});
        }
        let runtime = composer.runtime_handle();
        let (state, rerun) = composer
            .remember_at(source, || None::<DerivedState<T>>)
            .update(|slot| {
                let (derived, fresh) = match slot.take() {
                    // The value stays and the derivation keeps the states
                    // it read; the next change runs the new closure, which
                    // can hold values the old one did not.
                    Some(derived) if restarted_for(composer, &derived) => {
                        derived.set_compute(compute);
                        if let Some(scope) = &derivation {
                            scope.keep_reads();
                        }
                        (derived, false)
                    }
                    Some(derived) => {
                        derived.set_compute(compute);
                        derived.recompute();
                        (derived, false)
                    }
                    None => (
                        DerivedState::new(runtime, compute.share(), derivation.as_ref()),
                        true,
                    ),
                };
                let state = derived.state();
                // A scope keeps the callback its first composition gave
                // it. A new scope, which holds only the placeholder set
                // above, gets the rerun even for a kept derived state.
                let rerun = (fresh
                    || marked_now
                    || derivation
                        .as_ref()
                        .is_some_and(|scope| !scope.has_recompose_callback()))
                .then(|| derived.rerun());
                *slot = Some(derived);
                (state, rerun)
            });
        if let Some(rerun) = rerun {
            composer.set_recompose_callback(rerun);
        }
        state
    })
}

// Whether the scope whose body runs again from its own invalidation runs
// only because `derived` took a new value. The bodies it runs see the
// inputs they saw before, and the closure the owner passes derives what the
// one before did: the value stays.
fn restarted_for<T: Clone + PartialEq + 'static>(
    composer: &crate::Composer,
    derived: &DerivedState<T>,
) -> bool {
    composer
        .restarted_scope()
        .is_some_and(|scope| scope.invalidated_only_by_state(derived.state_id()))
}

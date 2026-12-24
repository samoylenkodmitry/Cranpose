#[cfg(not(target_arch = "wasm32"))]
use std::collections::BTreeSet;
use std::{cell::Cell, sync::Arc, time::Duration};

use cranpose_core::{Composition, MemoryApplier, MutableState, location_key};
#[cfg(not(target_arch = "wasm32"))]
use cranpose_services::FilePreferences;
use cranpose_services::{
    DurableSaveOutcome, MemoryPreferences, PreferencesError, PreferencesRef, PreferencesStore,
    ProvideSaveableScope, SaveableScope, SaveableStorage, Saver, rememberSaveable,
    run_durable_saves, set_platform_preferences,
};

use super::composition_support::serial;

#[derive(Default)]
struct FallibleStore {
    memory: MemoryPreferences,
    fail: std::sync::atomic::AtomicBool,
    writes: std::sync::atomic::AtomicUsize,
}

impl PreferencesStore for FallibleStore {
    fn get(&self, key: &str) -> Option<String> {
        self.memory.get(key)
    }
    fn set(&self, key: &str, value: &str) -> Result<(), PreferencesError> {
        self.writes
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if self.fail.load(std::sync::atomic::Ordering::SeqCst) {
            Err(PreferencesError::Io("injected write failure".into()))
        } else {
            self.memory.set(key, value)
        }
    }
    fn remove(&self, key: &str) -> Result<(), PreferencesError> {
        if self.fail.load(std::sync::atomic::Ordering::SeqCst) {
            Err(PreferencesError::Io("injected remove failure".into()))
        } else {
            self.memory.remove(key)
        }
    }
    fn clear(&self) -> Result<(), PreferencesError> {
        self.memory.clear()
    }
    fn keys(&self) -> Vec<String> {
        self.memory.keys()
    }
}

#[test]
fn failed_save_retries_the_latest_value_without_recomposition() {
    use std::sync::atomic::Ordering;
    let _guard = serial();
    let store = Arc::new(FallibleStore::default());
    set_platform_preferences(Arc::<FallibleStore>::clone(&store));
    let mut composition = Composition::new(MemoryApplier::new());
    let slot = Cell::new(None);
    compose(&mut composition, &slot);
    compose(&mut composition, &slot);
    assert_eq!(
        store.writes.load(Ordering::SeqCst),
        0,
        "composing must not perform writes"
    );
    slot.get().expect("counter").set(2);
    store.fail.store(true, Ordering::SeqCst);
    assert_eq!(
        run_durable_saves(Duration::from_secs(5)),
        DurableSaveOutcome::Failed
    );
    assert!(store.get("counter").is_none());
    slot.get().expect("counter").set(3);
    store.fail.store(false, Ordering::SeqCst);
    assert_eq!(
        run_durable_saves(Duration::from_secs(5)),
        DurableSaveOutcome::Completed
    );
    assert_eq!(store.get("counter").as_deref(), Some("3"));
    drop(composition);
    assert_eq!(
        run_durable_saves(Duration::from_secs(5)),
        DurableSaveOutcome::Nothing
    );
}

#[test]
fn a_forgotten_scope_restores_nothing_and_its_values_go_once_a_save_completes() {
    use std::sync::atomic::Ordering;
    let _guard = serial();
    let store = Arc::new(FallibleStore::default());
    set_platform_preferences(Arc::<FallibleStore>::clone(&store));
    let mut composition = Composition::new(MemoryApplier::new());
    let scope = std::cell::RefCell::new(None);
    composition
        .render(location_key(file!(), line!(), column!()), || {
            scope.replace(Some(SaveableScope::current().child("entry")));
        })
        .expect("compose");
    let entry = scope.take().expect("scope");
    let registration = entry.register("count", || Some("4".to_owned()));
    assert_eq!(
        run_durable_saves(Duration::from_secs(5)),
        DurableSaveOutcome::Completed
    );
    drop(registration);
    assert_eq!(entry.restore("count").as_deref(), Some("4"));
    entry.forget();
    assert_eq!(entry.restore("count"), None, "before the store drops it");
    store.fail.store(true, Ordering::SeqCst);
    assert_eq!(
        run_durable_saves(Duration::from_secs(5)),
        DurableSaveOutcome::Failed
    );
    assert_eq!(entry.restore("count"), None, "after a failed save");
    store.fail.store(false, Ordering::SeqCst);
    assert_eq!(
        run_durable_saves(Duration::from_secs(5)),
        DurableSaveOutcome::Completed
    );
    assert!(store.keys().is_empty());
    assert_eq!(
        run_durable_saves(Duration::from_secs(5)),
        DurableSaveOutcome::Nothing
    );
}

#[test]
fn timed_out_saves_do_not_overlap_or_queue_obsolete_runs() {
    use std::sync::{Mutex, mpsc};

    use cranpose_services::register_durable_save;
    let _guard = serial();
    let (started, entered) = mpsc::channel();
    let (release, blocked) = mpsc::channel();
    let blocked = Mutex::new(blocked);
    let registration = register_durable_save(move || {
        started.send(()).expect("notify caller");
        blocked
            .lock()
            .expect("gate")
            .recv()
            .expect("release first save");
        Ok(())
    });
    assert_eq!(
        run_durable_saves(Duration::from_millis(30)),
        DurableSaveOutcome::TimedOut
    );
    entered
        .recv_timeout(Duration::from_secs(5))
        .expect("first save started");
    assert_eq!(
        run_durable_saves(Duration::ZERO),
        DurableSaveOutcome::TimedOut
    );
    drop(registration);
    release.send(()).expect("release save");
    assert_eq!(
        run_durable_saves(Duration::from_secs(5)),
        DurableSaveOutcome::Nothing
    );
    assert!(
        entered.try_recv().is_err(),
        "the second call must not start another save"
    );
}

#[test]
fn a_failed_or_panicking_callback_does_not_skip_other_saves_or_poison_later_runs() {
    use cranpose_services::{DurableSaveError, register_durable_save};
    let _guard = serial();
    let fail = register_durable_save(|| Err(DurableSaveError::Storage("injected".into())));
    let panic = register_durable_save(|| panic!("injected callback panic"));
    let store = Arc::new(MemoryPreferences::new());
    let written = Arc::clone(&store);
    let success = register_durable_save(move || {
        written.set("saved", "yes")?;
        Ok(())
    });
    assert_eq!(
        run_durable_saves(Duration::from_secs(5)),
        DurableSaveOutcome::Failed
    );
    assert_eq!(store.get("saved").as_deref(), Some("yes"));
    drop((fail, panic));
    assert_eq!(
        run_durable_saves(Duration::from_secs(5)),
        DurableSaveOutcome::Completed
    );
    drop(success);
}

fn compose(composition: &mut Composition<MemoryApplier>, slot: &Cell<Option<MutableState<u32>>>) {
    composition
        .render(location_key(file!(), line!(), column!()), || {
            slot.set(Some(rememberSaveable(
                "counter",
                SaveableStorage::Scope,
                Saver::of_display(),
                || 1,
            )));
        })
        .expect("compose saved counter");
}

#[test]
fn save_before_another_frame_restores_the_latest_value() {
    let _guard = serial();
    let store = Arc::new(MemoryPreferences::new());
    set_platform_preferences(Arc::<MemoryPreferences>::clone(&store));
    let mut composition = Composition::new(MemoryApplier::new());
    let slot = Cell::new(None);
    compose(&mut composition, &slot);
    slot.get().expect("counter").set(2);
    run_durable_saves(Duration::from_secs(5));
    assert_eq!(store.get("counter").as_deref(), Some("2"));
    drop(composition);
    let mut replacement = Composition::new(MemoryApplier::new());
    compose(&mut replacement, &slot);
    assert_eq!(slot.get().expect("restored counter").get(), 2);
}

#[test]
fn pause_lifecycle_runs_registered_durable_saves() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use cranpose_services::{LifecycleState, dispatch_lifecycle_state, register_durable_save};

    let _guard = serial();
    let runs = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&runs);
    let registration = register_durable_save(move || {
        counter.fetch_add(1, Ordering::SeqCst);
        Ok(())
    });
    dispatch_lifecycle_state(LifecycleState::Resumed);
    dispatch_lifecycle_state(LifecycleState::Paused);
    assert_eq!(runs.load(Ordering::SeqCst), 1);
    drop(registration);
}

#[cfg(not(target_arch = "wasm32"))]
fn section_set_saver() -> Saver<BTreeSet<String>> {
    Saver::list(
        |sections: &BTreeSet<String>| sections.iter().cloned().collect(),
        |items| Some(items.iter().cloned().collect()),
    )
}

#[test]
fn explicit_storage_overrides_scope_between_in_memory_preferences_and_custom_store() {
    let _guard = serial();
    let platform = Arc::new(MemoryPreferences::new());
    set_platform_preferences(Arc::<MemoryPreferences>::clone(&platform));
    let custom: PreferencesRef = Arc::new(MemoryPreferences::new());
    let custom_for_compose = Arc::clone(&custom);

    let in_memory_slot = Cell::new(None);
    let prefs_slot = Cell::new(None);
    let custom_slot = Cell::new(None);

    let mut composition = Composition::new(MemoryApplier::new());
    composition
        .render(location_key(file!(), line!(), column!()), || {
            let mem_scope = SaveableScope::current().in_memory();
            ProvideSaveableScope(mem_scope, || {
                in_memory_slot.set(Some(rememberSaveable(
                    "same_key",
                    SaveableStorage::Scope,
                    Saver::of_display(),
                    || 10_u32,
                )));
                prefs_slot.set(Some(rememberSaveable(
                    "same_key",
                    SaveableStorage::Preferences,
                    Saver::of_display(),
                    || 20_u32,
                )));
                custom_slot.set(Some(rememberSaveable(
                    "same_key",
                    SaveableStorage::Store(Arc::clone(&custom_for_compose)),
                    Saver::of_display(),
                    || 30_u32,
                )));
            });
        })
        .expect("compose explicit storages");

    in_memory_slot.get().expect("in memory").set(11);
    prefs_slot.get().expect("preferences").set(22);
    custom_slot.get().expect("custom").set(33);

    assert_eq!(
        run_durable_saves(Duration::from_secs(5)),
        DurableSaveOutcome::Completed
    );
    assert_eq!(platform.get("same_key").as_deref(), Some("22"));
    assert_eq!(custom.get("same_key").as_deref(), Some("33"));

    drop(composition);

    let mut replacement = Composition::new(MemoryApplier::new());
    let restored_in_memory = Cell::new(None);
    let restored_prefs = Cell::new(None);
    let restored_custom = Cell::new(None);
    let custom_for_restore = Arc::clone(&custom);
    replacement
        .render(location_key(file!(), line!(), column!()), || {
            let mem_scope = SaveableScope::current().in_memory();
            ProvideSaveableScope(mem_scope, || {
                restored_in_memory.set(Some(rememberSaveable(
                    "same_key",
                    SaveableStorage::Scope,
                    Saver::of_display(),
                    || 10_u32,
                )));
                restored_prefs.set(Some(rememberSaveable(
                    "same_key",
                    SaveableStorage::Preferences,
                    Saver::of_display(),
                    || 20_u32,
                )));
                restored_custom.set(Some(rememberSaveable(
                    "same_key",
                    SaveableStorage::Store(Arc::clone(&custom_for_restore)),
                    Saver::of_display(),
                    || 30_u32,
                )));
            });
        })
        .expect("restore explicit storages");

    assert_eq!(restored_in_memory.get().expect("in memory").get(), 11);
    assert_eq!(restored_prefs.get().expect("preferences").get(), 22);
    assert_eq!(restored_custom.get().expect("custom").get(), 33);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn file_backed_saveable_storage_restores_collapsed_sections_across_restart() {
    let _guard = serial();
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("ui_sections.prefs");

    {
        let store: PreferencesRef = Arc::new(FilePreferences::at_path(&path));
        let slot = Cell::new(None);
        let mut composition = Composition::new(MemoryApplier::new());
        composition
            .render(location_key(file!(), line!(), column!()), || {
                let state = rememberSaveable(
                    "library.collapsed_sections",
                    SaveableStorage::Store(Arc::clone(&store)),
                    section_set_saver(),
                    BTreeSet::new,
                );
                slot.set(Some(state));
            })
            .expect("initial section compose");
        let state = slot.get().expect("sections state");
        state.set(BTreeSet::from([
            "2026-11".to_string(),
            "2026-10".to_string(),
        ]));
        assert_eq!(
            run_durable_saves(Duration::from_secs(5)),
            DurableSaveOutcome::Completed
        );
    }

    // Open a brand new FilePreferences handle on the same file to simulate an
    // application restart.
    let reopened: PreferencesRef = Arc::new(FilePreferences::at_path(&path));
    let restored_slot = Cell::new(None);
    let mut restarted = Composition::new(MemoryApplier::new());
    restarted
        .render(location_key(file!(), line!(), column!()), || {
            let state = rememberSaveable(
                "library.collapsed_sections",
                SaveableStorage::Store(Arc::clone(&reopened)),
                section_set_saver(),
                BTreeSet::new,
            );
            restored_slot.set(Some(state));
        })
        .expect("restarted section compose");

    assert_eq!(
        restored_slot.get().expect("restored sections").get(),
        BTreeSet::from(["2026-10".to_string(), "2026-11".to_string()])
    );
}

#[test]
fn scope_with_storage_and_forget_keep_separate_stores_isolated() {
    let _guard = serial();
    let store_a: PreferencesRef = Arc::new(MemoryPreferences::new());
    let store_b: PreferencesRef = Arc::new(MemoryPreferences::new());

    let scope_a = Cell::new(None);
    let state_a = Cell::new(None);
    let state_b = Cell::new(None);

    let mut composition = Composition::new(MemoryApplier::new());
    composition
        .render(location_key(file!(), line!(), column!()), || {
            let a = SaveableScope::current()
                .child("tab")
                .with_storage(SaveableStorage::Store(Arc::clone(&store_a)));
            scope_a.set(Some(a.clone()));
            ProvideSaveableScope(a, || {
                state_a.set(Some(rememberSaveable(
                    "collapsed",
                    SaveableStorage::Scope,
                    Saver::of_display(),
                    || "a0".to_string(),
                )));
            });
            let b = SaveableScope::current()
                .child("tab")
                .with_storage(SaveableStorage::Store(Arc::clone(&store_b)));
            ProvideSaveableScope(b, || {
                state_b.set(Some(rememberSaveable(
                    "collapsed",
                    SaveableStorage::Scope,
                    Saver::of_display(),
                    || "b0".to_string(),
                )));
            });
        })
        .expect("compose isolated scopes");

    state_a.get().expect("state a").set("a1".to_string());
    state_b.get().expect("state b").set("b1".to_string());
    assert_eq!(
        run_durable_saves(Duration::from_secs(5)),
        DurableSaveOutcome::Completed
    );
    assert_eq!(store_a.get("tab/collapsed").as_deref(), Some("a1"));
    assert_eq!(store_b.get("tab/collapsed").as_deref(), Some("b1"));

    // Forgetting scope A must remove only store A's key and keep store B intact.
    scope_a.take().expect("scope a").forget();
    assert_eq!(
        run_durable_saves(Duration::from_secs(5)),
        DurableSaveOutcome::Completed
    );
    assert_eq!(store_a.get("tab/collapsed"), None);
    assert_eq!(store_b.get("tab/collapsed").as_deref(), Some("b1"));
}

#[test]
fn changing_key_or_storage_retires_previous_state_and_restores_target() {
    let _guard = serial();
    let store_a: PreferencesRef = Arc::new(MemoryPreferences::new());
    let store_b: PreferencesRef = Arc::new(MemoryPreferences::new());
    store_b.set("k", "99").expect("seed store b");

    let use_b = Cell::new(false);
    let slot = Cell::new(None);
    let mut composition = Composition::new(MemoryApplier::new());
    let render = |composition: &mut Composition<MemoryApplier>, pick_b: bool| {
        use_b.set(pick_b);
        let storage = if pick_b {
            SaveableStorage::Store(Arc::clone(&store_b))
        } else {
            SaveableStorage::Store(Arc::clone(&store_a))
        };
        composition
            .render(location_key(file!(), line!(), column!()), || {
                slot.set(Some(rememberSaveable(
                    "k",
                    storage.clone(),
                    Saver::of_display(),
                    || 1_u32,
                )));
            })
            .expect("render switched storage");
    };

    render(&mut composition, false);
    slot.get().expect("store a state").set(7);

    // Switch storage to store_b: store_a's 7 retires and store_b's 99 restores.
    render(&mut composition, true);
    assert_eq!(slot.get().expect("store b state").get(), 99);

    // Switch back to store_a before flushing: retired value 7 is restored.
    render(&mut composition, false);
    assert_eq!(slot.get().expect("restored store a state").get(), 7);
    assert_eq!(
        run_durable_saves(Duration::from_secs(5)),
        DurableSaveOutcome::Completed
    );
    assert_eq!(store_a.get("k").as_deref(), Some("7"));
    assert_eq!(store_b.get("k").as_deref(), Some("99"));
}

#[test]
fn a_scope_that_comes_to_save_elsewhere_retires_the_state_and_restores_the_target() {
    let _guard = serial();
    let store_a: PreferencesRef = Arc::new(MemoryPreferences::new());
    let store_b: PreferencesRef = Arc::new(MemoryPreferences::new());
    store_b.set("tab/k", "99").expect("seed store b");

    let slot = Cell::new(None::<MutableState<u32>>);
    let mut composition = Composition::new(MemoryApplier::new());
    let mut render = |around: SaveableStorage, own: SaveableStorage| {
        composition
            .render(location_key(file!(), line!(), column!()), || {
                let scope = SaveableScope::current()
                    .child("tab")
                    .with_storage(around.clone());
                ProvideSaveableScope(scope, || {
                    slot.set(Some(rememberSaveable(
                        "k",
                        own.clone(),
                        Saver::of_display(),
                        || 1_u32,
                    )));
                });
            })
            .expect("render in the scope");
        slot.get().expect("the state")
    };
    let in_a = SaveableStorage::Store(Arc::clone(&store_a));
    let in_b = SaveableStorage::Store(Arc::clone(&store_b));

    render(in_a.clone(), SaveableStorage::Scope).set(7);
    let state = render(in_b.clone(), SaveableStorage::Scope);
    assert_eq!(state.get(), 99);
    state.set(100);
    // The storage the call names is the one its scope has.
    assert_eq!(render(in_b.clone(), in_b).get(), 100);
    let state = render(SaveableStorage::InMemory, SaveableStorage::Scope);
    assert_eq!(state.get(), 1);
    state.set(5);
    assert_eq!(
        run_durable_saves(Duration::from_secs(5)),
        DurableSaveOutcome::Completed
    );
    assert_eq!(store_a.get("tab/k").as_deref(), Some("7"));
    assert_eq!(store_b.get("tab/k").as_deref(), Some("100"));
    assert_eq!(render(in_a, SaveableStorage::Scope).get(), 7);
}

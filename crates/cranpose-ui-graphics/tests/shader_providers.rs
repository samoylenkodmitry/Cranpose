// A provider of precompiled shaders is application code: it may use the
// registry that asks it.

use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};

use cranpose_ui_graphics::{
    PrecompiledShader,
    runtime_shader_registry::{
        lookup_registered_precompiled, register_runtime_precompiled_provider,
    },
};

static LATE_PROVIDER_ASKED: AtomicBool = AtomicBool::new(false);

fn registers_another(_source: u64, _overrides: u64) -> Option<PrecompiledShader> {
    register_runtime_precompiled_provider(late);
    None
}

fn late(_source: u64, _overrides: u64) -> Option<PrecompiledShader> {
    LATE_PROVIDER_ASKED.store(true, Ordering::Relaxed);
    None
}

#[test]
fn a_provider_may_register_another_while_it_is_asked() {
    register_runtime_precompiled_provider(registers_another);
    let (answered, answer) = mpsc::channel();
    let _lookup =
        thread::spawn(move || answered.send(lookup_registered_precompiled(1, 2).is_some()));
    let found = answer
        .recv_timeout(Duration::from_secs(20))
        .expect("the lookup waits for its own lock");
    assert!(!found, "no provider holds the variant");
    assert!(
        LATE_PROVIDER_ASKED.load(Ordering::Relaxed),
        "the lookup asks the provider that came in during it"
    );
}

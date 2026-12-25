use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::Arc,
};

use cranpose_core::{
    Composition, DefaultScheduler, MemoryApplier, MutableState, Runtime, location_key,
    mutableStateOf, remember,
};
use cranpose_ui::composable;

use super::{GpuContext, GpuContextSlot, gpu_context, provide_gpu_context_slot};

fn headless_gpu_context() -> Option<GpuContext> {
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = wgpu::Backends::all();
    let instance = wgpu::Instance::new(desc);
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::LowPower,
        ..Default::default()
    }))
    .ok()?;
    let (device, queue) =
        pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).ok()?;
    Some(GpuContext {
        instance,
        adapter,
        device: Arc::new(device),
        queue: Arc::new(queue),
    })
}

#[composable]
fn RememberedFirstReader(
    initial: MutableState<bool>,
    later: MutableState<bool>,
    seen: Rc<RefCell<Vec<Option<GpuContext>>>>,
) {
    if initial.get() {
        let captured = remember(gpu_context);
        assert!(
            captured.with(Option::is_some),
            "remembered initial read should observe the GPU context"
        );
    }
    if later.get() {
        seen.borrow_mut().push(gpu_context());
    }
}

#[test]
fn first_read_inside_remember_survives_unmount_and_updates_on_replacement() {
    let Some(first) = headless_gpu_context() else {
        return;
    };
    let Some(second) = headless_gpu_context() else {
        return;
    };
    assert_ne!(first, second);

    let slot = GpuContextSlot::replaceable(Some(first.clone()));
    let runtime = Runtime::new(Arc::new(DefaultScheduler));
    let mut composition = Composition::with_runtime(MemoryApplier::new(), runtime);
    let key = location_key(file!(), line!(), column!());

    let show_remembered: Rc<Cell<Option<MutableState<bool>>>> = Rc::new(Cell::new(None));
    let show_reader: Rc<Cell<Option<MutableState<bool>>>> = Rc::new(Cell::new(None));
    let reader_seen: Rc<RefCell<Vec<Option<GpuContext>>>> = Rc::new(RefCell::new(Vec::new()));

    let remembered_state = Rc::clone(&show_remembered);
    let reader_state = Rc::clone(&show_reader);
    let seen_out = Rc::clone(&reader_seen);
    let mut root = provide_gpu_context_slot(slot.clone(), move || {
        let initial = remember(|| mutableStateOf(true)).with(|s| *s);
        let later = remember(|| mutableStateOf(false)).with(|s| *s);
        remembered_state.set(Some(initial));
        reader_state.set(Some(later));
        RememberedFirstReader(initial, later, Rc::clone(&seen_out));
    });

    composition.render(key, &mut root).expect("initial render");
    assert!(reader_seen.borrow().is_empty());

    // Unmount the branch whose `remember` performed the very first read of `gpu_context()`.
    show_remembered.get().expect("initial toggle").set(false);
    assert!(
        composition
            .process_invalid_scopes()
            .expect("unmount recompose"),
        "unmounting the remembered reader should recompose"
    );

    // A later reader must neither panic nor lose the shared GPU context.
    show_reader.get().expect("reader toggle").set(true);
    assert!(
        composition
            .process_invalid_scopes()
            .expect("mount reader recompose"),
        "mounting the later reader should recompose"
    );
    assert_eq!(reader_seen.borrow().as_slice(), &[Some(first.clone())]);

    // Replacing the device must still recompose the later reader with the new context.
    assert!(slot.set(second.clone()));
    assert!(
        composition
            .process_invalid_scopes()
            .expect("replacement recompose"),
        "replacing the GPU context must recompose the later reader"
    );
    assert_eq!(
        reader_seen.borrow().as_slice(),
        &[Some(first), Some(second)]
    );
}

#[composable]
fn Reader(seen: Rc<RefCell<Vec<Option<GpuContext>>>>) {
    seen.borrow_mut().push(gpu_context());
}

// Composes a reader of `slot`, has the host set `gpu` in it and returns what
// the reader saw and whether the host heard that a device was replaced.
fn read_then_set(slot: &GpuContextSlot, gpu: &GpuContext) -> (Vec<Option<GpuContext>>, bool) {
    let runtime = Runtime::new(Arc::new(DefaultScheduler));
    let mut composition = Composition::with_runtime(MemoryApplier::new(), runtime);
    let seen = Rc::new(RefCell::new(Vec::new()));
    let reader_seen = Rc::clone(&seen);
    let mut root = provide_gpu_context_slot(slot.clone(), move || Reader(Rc::clone(&reader_seen)));
    let key = location_key(file!(), line!(), column!());
    composition.render(key, &mut root).expect("initial render");
    let replaced = slot.set(gpu.clone());
    composition
        .process_invalid_scopes()
        .expect("recompose after the host set its device");
    let seen = seen.borrow().clone();
    (seen, replaced)
}

#[test]
fn a_composition_ahead_of_the_host_waits_for_the_device_that_opens() {
    let Some(gpu) = headless_gpu_context() else {
        return;
    };
    let opened = gpu.clone();
    let slot = GpuContextSlot::opening(move || Some(opened.clone()));
    assert_eq!(
        read_then_set(&slot, &gpu),
        (vec![Some(gpu.clone())], false),
        "the reader sees the device at once and composes once"
    );

    let slot = GpuContextSlot::opening(|| None);
    assert_eq!(
        read_then_set(&slot, &gpu),
        (vec![None, Some(gpu)], false),
        "a device that opens later reaches the reader, and nothing was replaced"
    );
}

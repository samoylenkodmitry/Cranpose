use alloc::sync::Arc;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

use objc2_quartz_core::CAMetalLayer;

use crate::metal::{Device, Fence, Instance, Queue, Surface};
use crate::{Adapter as _, Device as _, Instance as _, InstanceDescriptor, Queue as _, Surface as _};

fn open_metal() -> (Device, Queue, Fence, Surface) {
    let instance = unsafe {
        Instance::init(&InstanceDescriptor {
            name: "present-completion-test",
            flags: wgt::InstanceFlags::empty(),
            memory_budget_thresholds: Default::default(),
            backend_options: Default::default(),
            telemetry: None,
            display: None,
        })
    }
    .expect("Metal instance");
    let exposed = unsafe { instance.enumerate_adapters(None) }
        .into_iter()
        .next()
        .expect("Metal adapter");
    let open = unsafe {
        exposed.adapter.open(
            wgt::Features::empty(),
            &wgt::Limits::default(),
            &wgt::MemoryHints::default(),
        )
    }
    .expect("Metal device");
    let fence = unsafe { open.device.create_fence() }.expect("Metal fence");
    let surface = Surface::new(CAMetalLayer::new());
    let config = crate::SurfaceConfiguration {
        maximum_frame_latency: 1,
        present_mode: wgt::PresentMode::Fifo,
        composite_alpha_mode: wgt::CompositeAlphaMode::Opaque,
        format: wgt::TextureFormat::Bgra8Unorm,
        extent: wgt::Extent3d {
            width: 16,
            height: 16,
            depth_or_array_layers: 1,
        },
        usage: wgt::TextureUses::COLOR_TARGET,
        view_formats: Vec::new(),
        color_space: wgt::SurfaceColorSpace::Srgb,
        keep_presented: false,
    };
    unsafe { surface.configure(&open.device, &config) }.expect("Metal surface configure");
    (open.device, open.queue, fence, surface)
}

#[test]
fn canceled_present_completion_runs_once_outside_lock() {
    let (_device, queue, _fence, _surface) = open_metal();
    let queue = Arc::new(queue);
    let hits = Arc::new(AtomicUsize::new(0));
    let nested_hits = Arc::new(AtomicUsize::new(0));
    let nested_id = Arc::new(Mutex::new(None));

    let q_cb = Arc::clone(&queue);
    let h_cb = Arc::clone(&hits);
    let nh_cb = Arc::clone(&nested_hits);
    let nid_cb = Arc::clone(&nested_id);
    let id = queue.stage_present_completion(Arc::new(move || {
        h_cb.fetch_add(1, Ordering::AcqRel);
        // Re-entering `stage_present_completion` proves no queue lock is held.
        let nh = Arc::clone(&nh_cb);
        let id2 = q_cb.stage_present_completion(Arc::new(move || {
            nh.fetch_add(1, Ordering::AcqRel);
        }));
        *nid_cb.lock().expect("nested id") = Some(id2);
    }));

    queue.cancel_present_completion(id);
    assert_eq!(hits.load(Ordering::Acquire), 1);
    queue.cancel_present_completion(id);
    assert_eq!(hits.load(Ordering::Acquire), 1);

    let id2 = nested_id
        .lock()
        .expect("nested id")
        .expect("nested callback staged");
    queue.cancel_present_completion(id2);
    assert_eq!(nested_hits.load(Ordering::Acquire), 1);
}

#[test]
fn committed_present_completion_fires_once_and_cancel_is_noop() {
    let (_device, queue, fence, surface) = open_metal();
    let hits = Arc::new(AtomicUsize::new(0));
    let done = Arc::new((Mutex::new(false), Condvar::new()));

    let h_cb = Arc::clone(&hits);
    let d_cb = Arc::clone(&done);
    objc2::rc::autoreleasepool(|_| {
        let acquired = unsafe { surface.acquire_texture(None, &fence) }.expect("acquire drawable");
        let id = queue.stage_present_completion(Arc::new(move || {
            h_cb.fetch_add(1, Ordering::AcqRel);
            *d_cb.0.lock().expect("done lock") = true;
            d_cb.1.notify_all();
        }));
        unsafe { queue.present(&surface, acquired.texture) }.expect("Metal present");
        queue.cancel_present_completion(id);
    });

    let deadline = Instant::now() + Duration::from_secs(5);
    let mut guard = done.0.lock().expect("done lock");
    while !*guard {
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            break;
        };
        let (next, res) = done.1.wait_timeout(guard, remaining).expect("condvar wait");
        guard = next;
        if res.timed_out() {
            break;
        }
    }
    assert!(*guard, "Metal present completion handler should fire");
    assert_eq!(hits.load(Ordering::Acquire), 1);
}

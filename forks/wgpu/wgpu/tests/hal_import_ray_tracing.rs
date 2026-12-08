//! A device imported from wgpu-hal has the ray tracing features it is opened
//! with only in a build with the `ray-tracing` feature, as a requested device
//! has. The noop backend offers every feature.

use std::future::Future;
use std::pin::pin;
use std::task::{Context, Poll, Waker};

use wgpu::hal::Adapter as _;

fn ready<T>(future: impl Future<Output = T>) -> T {
    match pin!(future).poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(value) => value,
        Poll::Pending => panic!("the noop backend answers at once"),
    }
}

fn noop_adapter() -> wgpu::Adapter {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::NOOP,
        backend_options: wgpu::BackendOptions {
            noop: wgpu::NoopBackendOptions::enabled(),
            ..Default::default()
        },
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    ready(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
        .expect("the noop backend has an adapter")
}

// The features whose use records ray tracing commands.
fn ray_tracing_features() -> wgpu::Features {
    wgpu::Features::EXPERIMENTAL_RAY_QUERY
        | wgpu::Features::EXPERIMENTAL_RAY_TRACING_PIPELINES
        | wgpu::Features::EXPERIMENTAL_RAY_TRACING_PIPELINES_INDIRECT
        | wgpu::Features::EXPERIMENTAL_RAY_TRACING_INVOCATION_REORDER
        | wgpu::Features::EXPERIMENTAL_RAY_HIT_VERTEX_RETURN
        | wgpu::Features::ACCELERATION_STRUCTURE_BINDING_ARRAY
        | wgpu::Features::EXTENDED_ACCELERATION_STRUCTURE_VERTEX_FORMATS
}

fn assert_ray_tracing_only_with_the_feature(features: wgpu::Features, holder: &str) {
    for feature in ray_tracing_features().iter() {
        assert_eq!(
            features.contains(feature),
            cfg!(feature = "ray-tracing"),
            "{holder} and {feature:?}"
        );
    }
}

#[test]
fn a_hal_import_has_ray_tracing_features_only_in_a_ray_tracing_build() {
    let ray_tracing = ray_tracing_features();
    let adapter = noop_adapter();
    assert_ray_tracing_only_with_the_feature(adapter.features(), "the adapter");

    // SAFETY: the hal device is opened from this adapter with the features
    // and limits the descriptor names.
    let (device, _queue) = unsafe {
        let open = adapter
            .as_hal::<wgpu::hal::api::Noop>()
            .expect("a noop adapter")
            .open(
                ray_tracing,
                &wgpu::Limits::default(),
                &wgpu::MemoryHints::default(),
            )
            .expect("the noop device opens");
        adapter.create_device_from_hal(
            open,
            &wgpu::DeviceDescriptor {
                required_features: ray_tracing,
                experimental_features: wgpu::ExperimentalFeatures::enabled(),
                ..Default::default()
            },
        )
    }
    .expect("the noop device imports");
    assert_ray_tracing_only_with_the_feature(device.features(), "the imported device");
}

//! A device imported from wgpu-hal has the ray tracing features it is opened
//! with only in a build with the `ray-tracing` feature, as a requested device
//! has. The noop backend offers every feature. A device without them refuses the
//! commands of ray tracing in both builds.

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

// The error with which a device without ray tracing features refuses what
// `record` puts into an encoder.
fn refusal(record: impl FnOnce(&mut wgpu::CommandEncoder)) -> String {
    let (device, _queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    record(&mut encoder);
    drop(encoder.finish());
    ready(scope.pop())
        .expect("the device has no ray tracing")
        .to_string()
}

#[test]
fn a_device_without_ray_tracing_names_the_feature_that_a_command_needs() {
    // A build takes either feature: a ray tracing build names the last it tried.
    let build = refusal(|encoder| encoder.build_acceleration_structures(None, None));
    assert!(build.contains("EXPERIMENTAL_RAY_"), "{build}");

    let pass = refusal(|encoder| {
        drop(encoder.begin_ray_tracing_pass(&wgpu::RayTracingPassDescriptor { label: None }));
    });
    assert!(
        pass.contains("EXPERIMENTAL_RAY_TRACING_PIPELINES"),
        "{pass}"
    );
}

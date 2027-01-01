//! What `{:?}` prints for an error that an app or a driver log shows. A release
//! build prints the name of the variant, its text and the same of each cause. A
//! build with debug assertions prints the fields.

use std::future::Future;
use std::pin::pin;
use std::task::{Context, Poll, Waker};

fn device() -> wgpu::Device {
    wgpu::Device::noop(&wgpu::DeviceDescriptor::default()).0
}

/// The validation error that `call` raises on a noop device.
fn refused(call: impl FnOnce(&wgpu::Device)) -> wgpu::Error {
    let device = device();
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    call(&device);
    match pin!(scope.pop()).poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(error) => error.expect("a validation error"),
        Poll::Pending => panic!("the noop backend answers at once"),
    }
}

fn assert_prints(error: &wgpu::Error, release: &str, debug: &str) {
    let expected = if cfg!(debug_assertions) { debug } else { release };
    let printed = format!("{error:?}");
    assert!(printed.contains(expected), "{expected}\nis not in\n{printed}");
}

#[test]
fn a_shader_that_does_not_validate_tells_where_and_why() {
    let error = refused(|device| {
        let _ = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("glow"),
            source: wgpu::ShaderSource::Wgsl("@vertex fn place() {}".into()),
        });
    });
    assert!(error.to_string().contains("Shader 'glow' validation error"), "{error}");
    assert_prints(
        &error,
        "EntryPoint(Entry point place at Vertex is invalid): \
         MissingVertexOutputPosition(Vertex shaders must return a `@builtin(position)` output value)",
        "EntryPoint { stage: Vertex, name: \"place\", source: MissingVertexOutputPosition }",
    );
}

#[test]
fn a_call_that_wgpu_refuses_tells_the_value_and_the_limit() {
    let error = refused(|device| {
        let _ = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("atlas"),
            size: wgpu::Extent3d {
                width: 1 << 20,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
    });
    let limit = wgpu::Limits::default().max_texture_dimension_2d;
    let text = format!("Dimension X value 1048576 exceeds the limit of {limit}");
    assert!(error.to_string().contains(&text), "{error}");
    assert_prints(
        &error,
        &format!("InvalidDimension({text})"),
        &format!("InvalidDimension(LimitExceeded {{ dim: X, given: 1048576, limit: {limit} }})"),
    );
}

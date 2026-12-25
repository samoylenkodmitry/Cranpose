use super::*;

#[test]
fn a_depth_target_stays_until_the_frame_that_draws_against_it_is_submitted() {
    let (_lock, device, queue) = crate::frame_graph::upload_test_device();
    let draws_against = |views: &[&wgpu::TextureView]| {
        crate::frame_graph::checked_submit::takes(&device, &queue, |encoder| {
            for view in views {
                encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view,
                        depth_ops: Some(wgpu::Operations {
                            load: wgpu::LoadOp::Clear(1.0),
                            store: wgpu::StoreOp::Discard,
                        }),
                        stencil_ops: Some(wgpu::Operations {
                            load: wgpu::LoadOp::Clear(0),
                            store: wgpu::StoreOp::Discard,
                        }),
                    }),
                    ..Default::default()
                });
            }
        })
    };
    let mut targets = DepthTargets::default();
    // One more size than the targets keep, as a window that is resized asks for.
    let sizes: Vec<_> = (64..)
        .take(KEPT_SCENE_TARGETS + 1)
        .map(|width| (width, 64))
        .collect();
    let views: Vec<_> = sizes
        .iter()
        .map(|&size| targets.scene(&device, size).0)
        .collect();
    assert!(
        draws_against(&views.iter().collect::<Vec<_>>()),
        "the frame draws against each size"
    );
    crate::retired::destroy();
    assert!(!draws_against(&[&views[0]]), "the oldest size left");
    for &size in &sizes[1..] {
        let (kept, _) = targets.scene(&device, size);
        assert!(draws_against(&[&kept]), "{size:?} is kept");
    }
}

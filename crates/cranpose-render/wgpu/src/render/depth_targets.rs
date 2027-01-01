use super::{DEPTH_FORMAT, damage_plan::FrameDamagePlan};
use crate::{
    frame_graph::{FrameCommandRecorder, submit_nothing::submit_pass},
    idle_pool::IdlePool,
    owned::Owned,
    scene_pass::SCENE_DEPTH_FORMAT,
};

const KEPT_INTERIOR_TARGETS: usize = 4;

const KEPT_SCENE_TARGETS: usize = 2;

const KEPT_PLACEHOLDERS: usize = 2;

// The depth and stencil view provided by the host for the current frame, and whether a pass of the
// frame has stored into it.
struct HostedSceneDepth {
    size: (u32, u32),
    view: wgpu::TextureView,
    written: bool,
}

// The transient depth buffers passes draw against, by target size.
#[derive(Default)]
pub(crate) struct DepthTargets {
    // For passes that lay opaque interiors down first, dropped once no
    // frame has used them for `crate::idle_pool::IDLE_FRAMES`.
    interior: IdlePool<((u32, u32), Owned<wgpu::TextureView>)>,
    // The depth and stencil targets scenes' passes drew against, dropped alike.
    scene: IdlePool<((u32, u32), Owned<wgpu::TextureView>)>,
    // The depth and stencil a host gave for the frame that draws now, whose scenes draw against it
    // and leave their depth in it.
    hosted_scene: Option<HostedSceneDepth>,
    // The colour attachments of the passes that only write depth, by size and format.
    placeholders: IdlePool<((u32, u32), wgpu::TextureFormat, Owned<wgpu::TextureView>)>,
}

impl DepthTargets {
    // The depth buffer for an interior pass into a target of `size`,
    // created on first use; the few sizes recent frames used are kept.
    pub(crate) fn interior(
        &mut self,
        device: &wgpu::Device,
        size: (u32, u32),
    ) -> wgpu::TextureView {
        let view = match self.interior.take(|(kept, _)| *kept == size) {
            Some((_, view)) => view,
            None => transient_attachment(device, ("Opaque interior depth", DEPTH_FORMAT, 1), size),
        };
        self.interior
            .put((size, view.clone()), KEPT_INTERIOR_TARGETS, u64::MAX, |_| 0);
        wgpu::TextureView::clone(&view)
    }

    // Has the scenes of the next frame draw against `depth`, a view of `size` that the host owns,
    // so that the host reads the depth they leave. `None` goes back to targets of the renderer's
    // own, which the passes drop.
    pub(crate) fn host_scene(&mut self, hosted: Option<((u32, u32), wgpu::TextureView)>) {
        self.hosted_scene = hosted.map(|(size, view)| HostedSceneDepth {
            size,
            view,
            written: false,
        });
    }

    // The plan of a frame that draws `plan`, drawn whole while the host gave a depth. A scene's pass
    // clears the whole depth and writes it only where the frame draws. The host's view may hold the
    // depth of any frame, as the images of a swapchain do.
    pub(super) fn host_plan(
        &self,
        plan: FrameDamagePlan,
        pool: &mut crate::frame::DamageRectsPool,
    ) -> FrameDamagePlan {
        if self.hosted_scene.is_some() {
            plan.whole(pool)
        } else {
            plan
        }
    }

    // The depth and stencil a scene's pass draws against at `size`, and whether the pass keeps its
    // depth: the host's view when it has the size, else a target of the renderer's own, kept for
    // the next frames of the same size.
    pub(crate) fn scene(
        &mut self,
        device: &wgpu::Device,
        size: (u32, u32),
    ) -> (wgpu::TextureView, bool) {
        if let Some(hosted) = &self.hosted_scene
            && hosted.size == size
        {
            return (hosted.view.clone(), true);
        }
        let view = match self.scene.take(|(kept, _)| *kept == size) {
            Some((_, view)) => view,
            None => transient_attachment(
                device,
                ("Scene depth and stencil", SCENE_DEPTH_FORMAT, 1),
                size,
            ),
        };
        self.scene
            .put((size, view.clone()), KEPT_SCENE_TARGETS, u64::MAX, |_| 0);
        (wgpu::TextureView::clone(&view), false)
    }

    // Whether the host gave a depth view of `size` for the frame that draws now.
    pub(crate) fn has_host(&self, size: (u32, u32)) -> bool {
        self.hosted_scene
            .as_ref()
            .is_some_and(|hosted| hosted.size == size)
    }

    // The view that the host gave for the frame that draws now, if it has `size`.
    pub(crate) fn host(&self, size: (u32, u32)) -> Option<wgpu::TextureView> {
        self.hosted_scene
            .as_ref()
            .filter(|hosted| hosted.size == size)
            .map(|hosted| hosted.view.clone())
    }

    // Records that a scene pass of the current frame stored into the host's depth view.
    pub(crate) fn note_host_written(&mut self) {
        if let Some(hosted) = &mut self.hosted_scene {
            hosted.written = true;
        }
    }

    // Clears the host's depth view of `size` to the far plane and marks it written.
    pub(crate) fn clear_host(
        &mut self,
        recorder: &mut impl FrameCommandRecorder,
        size: (u32, u32),
    ) {
        let Some(hosted) = &mut self.hosted_scene else {
            return;
        };
        if hosted.size != size {
            return;
        }
        clear_scene_depth(recorder, &hosted.view);
        hosted.written = true;
    }

    // Clears the host's depth view to the far plane when no scene pass of the frame stored into it.
    pub(crate) fn clear_unwritten_host(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        let Some(hosted) = &mut self.hosted_scene else {
            return;
        };
        if hosted.written {
            return;
        }
        submit_pass(
            (device, queue),
            &clear_scene_depth_descriptor(&hosted.view),
            |_| {},
        );
        hosted.written = true;
    }

    // A colour target of `format` and `size` for a pass that writes only depth: a scene pipeline
    // has a colour target even where it writes no colour. The pass clears it and drops it, so a
    // tiled GPU keeps it in tile memory.
    pub(crate) fn placeholder(
        &mut self,
        device: &wgpu::Device,
        size: (u32, u32),
        format: wgpu::TextureFormat,
    ) -> wgpu::TextureView {
        let view = match self
            .placeholders
            .take(|(kept, kept_format, _)| *kept == size && *kept_format == format)
        {
            Some((_, _, view)) => view,
            None => transient_attachment(device, ("Scene depth pass colour", format, 1), size),
        };
        self.placeholders.put(
            (size, format, view.clone()),
            KEPT_PLACEHOLDERS,
            u64::MAX,
            |_| 0,
        );
        wgpu::TextureView::clone(&view)
    }

    pub(crate) fn end_frame(&mut self) {
        self.interior.end_frame();
        self.scene.end_frame();
        self.placeholders.end_frame();
    }

    pub(super) fn clear(&mut self) {
        self.interior.clear();
        self.scene.clear();
        self.placeholders.clear();
    }
}

fn clear_scene_depth_descriptor(depth: &wgpu::TextureView) -> wgpu::RenderPassDescriptor<'_> {
    wgpu::RenderPassDescriptor {
        label: Some("Scene Host Depth"),
        color_attachments: &[],
        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
            view: depth,
            depth_ops: Some(wgpu::Operations {
                load: wgpu::LoadOp::Clear(1.0),
                store: wgpu::StoreOp::Store,
            }),
            stencil_ops: Some(wgpu::Operations {
                load: wgpu::LoadOp::Clear(0),
                store: wgpu::StoreOp::Discard,
            }),
        }),
        ..Default::default()
    }
}

// A pass that clears `depth` to the far plane and stores it, with no colour attachment.
fn clear_scene_depth(recorder: &mut impl FrameCommandRecorder, depth: &wgpu::TextureView) {
    recorder.record_empty_render_pass(&clear_scene_depth_descriptor(depth));
    recorder.record_pass();
}

// A target of `format`, `samples` deep and of `size`, a pass draws into and
// drops, which a tiled GPU keeps in its tile memory.
pub(super) fn transient_attachment(
    device: &wgpu::Device,
    (label, format, samples): (&'static str, wgpu::TextureFormat, u32),
    size: (u32, u32),
) -> Owned<wgpu::TextureView> {
    Owned::view_of(&device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: size.0,
            height: size.1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: samples,
        dimension: wgpu::TextureDimension::D2,
        texture_binding_view_dimension: None,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TRANSIENT_ATTACHMENT,
        view_formats: &[],
    }))
}

#[cfg(test)]
#[path = "tests/depth_targets_tests.rs"]
mod tests;

use std::sync::Arc;

use cranpose_render_common::scene_store::SceneVersion;

use crate::{
    collect::ChildLayer,
    fill_budget::FreshFillLimit,
    frame::{Damage, OwnedRects, PacketDamage, SharedRects},
    scene::{BackdropLayer, DrawOp, EffectLayer, ImageDraw, RunDraw, ShadowDraw, TextDraw},
    scenes::{FrameScenes, LayerIndex, SceneView},
    target_state::{DrawnKind, TargetDrawn},
};

pub(crate) const MAX_FRAMES_IN_FLIGHT: usize = 2;

/// Why the present stage refused a packet without drawing it. Each reason
/// names the expectation the packet no longer matches; the frame is not an
/// error, its scene travels back through `RenderReturns` for recycling.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CancelReason {
    /// The packet was built against a different `GpuRenderer` instance.
    RendererEpoch,
    /// The packet was built against a different surface configuration.
    SurfaceEpoch,
    /// The packet was lowered for a different surface size.
    Viewport,
    /// The present stage had no usable surface to draw the packet on: the
    /// surface was dropped, or acquire failed past its one reconfigure
    /// retry. Producer state (epochs, viewport) still matched, only the
    /// swapchain was missing.
    SurfaceUnavailable,
    /// The device reported an uncaptured error (validation/OOM/internal)
    /// since the previous frame: nothing of this packet is encoded on the
    /// suspect device. One cancel per poisoning; the gate clears as it
    /// fires, so the next packet renders (see `DeviceErrorSentry`).
    DeviceError,
    /// The device reported its loss: nothing is encoded on it until the
    /// renderer moves to a new device.
    DeviceLost,
    /// The packet holds the draws of a part of the window, and the image it
    /// went into needs more: the next packet holds every draw.
    NeedsWhole,
    /// The asynchronous browser submit-validation queue is full: this frame
    /// was deferred unsubmitted until an in-flight slot settles.
    SubmitQueueFull,
    /// The GPU still reads the upload buffers of so many earlier frames that
    /// this frame would make new ones: it was deferred unencoded. Frames that
    /// nothing paces, drawn into textures faster than the GPU finishes them,
    /// meet it; a surface's acquire paces its frames before.
    UploadsBehind,
}

/// What the present stage did with a packet. `NotRun` is the `Default` so a
/// draw that never happened can never be reported `Presented`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[must_use = "a frame that was not presented left its image as it was"]
pub enum PresentOutcome {
    /// No packet was consumed (the default of an untouched returns value).
    #[default]
    NotRun,
    /// The packet was drawn and presented.
    Presented,
    /// The packet drew what the surface showed: no image, draw or present.
    Unchanged,
    /// The packet was refused before any encoding; the scene returned whole.
    Cancelled(CancelReason),
}

pub(crate) struct FramePacket {
    pub(crate) frame_id: u64,
    pub(crate) viewport: (u32, u32),
    pub(crate) renderer_epoch: u64,
    pub(crate) surface_epoch: u64,
    pub(crate) root_scale: f32,
    // The scenes the frame draws: the root's layers and the overlays'.
    pub(crate) scenes: FrameScenes,
    pub(crate) root: LayerIndex,
    pub(crate) overlay: Option<LayerIndex>,
    pub(crate) transparent_background: bool,
    // The generation of the debug toggles at the build. The present side
    // compares frames by the value the producer culled by, so a toggle
    // flipped before the draw refuses no packet.
    pub(crate) debug_toggles: u64,
    // Whether a pointer was held on the app's controls for this frame.
    pub(crate) pointer_held: bool,
    pub(crate) fresh_fill_limit: Option<FreshFillLimit>,
    pub(crate) memory_budget: crate::GpuMemoryBudget,
    // The scene update the packet was collected from: a frame drawn from the
    // update the frame before drew shows nothing new of the app's.
    pub(crate) scene_update: SceneVersion,
    // What the frame changes against the packet before it.
    pub(crate) damage: PacketDamage,
    // Whether the frame was one to skip working out what it changes, while
    // frames keep changing most of the window.
    pub(crate) skipped: bool,
    // The window rects the packet holds every draw within; `None` when it
    // holds every draw of the scene.
    pub(crate) culled: Option<SharedRects>,
    // The pipeline landing count the producer culled `culled` by: the present
    // side caps its frame-start landing count here so a pipeline landing while
    // a culled packet is in flight leaves the landing for the next frame
    // instead of refusing the packet.
    pub(crate) culled_landings: Option<u64>,
}

impl FramePacket {
    pub(crate) fn clear_color(&self) -> wgpu::Color {
        crate::render::frame_clear_color(self.transparent_background)
    }

    // How the packet's scene moved since the frame that drew `drawn`, the
    // scene update before.
    pub(crate) fn scene_motion(&self, drawn: Option<SceneVersion>) -> SceneMotion {
        if self.pointer_held {
            SceneMotion::Held
        } else if drawn == Some(self.scene_update) {
            SceneMotion::Still
        } else {
            SceneMotion::Moving
        }
    }

    // The root's scene.
    pub(crate) fn root(&self) -> SceneView<'_> {
        self.scenes.view(self.root)
    }

    // The overlays' scene, when an overlay shows.
    pub(crate) fn overlay(&self) -> Option<SceneView<'_>> {
        self.overlay.map(|overlay| self.scenes.view(overlay))
    }

    // Whether a backdrop of the packet reads the page beneath it.
    pub(crate) fn reads_page(&self) -> bool {
        self.root().contains_backdrop() || self.overlay().is_some_and(SceneView::contains_backdrop)
    }

    // Whether any layer, overlay, or shadow draw in the packet renders text.
    pub(crate) fn contains_text(&self) -> bool {
        layer_contains_text(self.root()) || self.overlay().is_some_and(layer_contains_text)
    }
}

fn layer_contains_text(layer: SceneView<'_>) -> bool {
    !layer.texts().is_empty()
        || layer
            .shadow_draws()
            .iter()
            .any(|shadow| !shadow.texts.is_empty())
        || layer
            .children()
            .iter()
            .any(|child| layer_contains_text(layer.content(child)))
}

// How a frame's scene moved since the frame before, which on WebGL decides
// whether a paced build runs at its end (see `PipelineCompiler::paced`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SceneMotion {
    // The frame draws the scene update the frame before drew, with no
    // pointer held.
    Still,
    // The scene changed, with no pointer held.
    Moving,
    // A pointer is held on the app's controls and does not rest.
    Held,
}

/// Present-stage timestamps for one consumed packet, in nanoseconds on the
/// clock the producer injected at runtime start (`0` = stage did not run or
/// no clock was injected). Carried back in `RenderReturns` so the
/// producer's frame telemetry keeps recording acquire/render/present phases
/// after those stages move to the present thread. Plain integers so the
/// packet types stay clock-library-free on every target.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PresentTimings {
    /// When the present stage had acquired the surface texture.
    pub after_acquire_ns: i64,
    /// When the present stage had rendered the frame's draws.
    pub after_render_ns: i64,
    /// When the present stage had presented the frame to the surface.
    pub after_present_ns: i64,
}

impl RenderReturns {
    // What a target that keeps its frames returns for `packet` once it drew
    // the packet's damage over the frame before.
    pub(crate) fn drawn_in_place(packet: FramePacket) -> Self {
        let damage_kind = DrawnKind::of(&packet.damage.damage);
        let recycled_damage = match packet.damage.damage {
            Damage::Part(rects) => rects.into_arc(),
            Damage::Skipped | Damage::Full => None,
        };
        let recycled_culled = packet.culled.and_then(SharedRects::into_arc);
        Self {
            target: Some(TargetDrawn {
                damage: damage_kind,
                skipped: packet.skipped,
                knew_before: packet.damage.since.is_some(),
                own_sake: None,
            }),
            held: Some(HeldWindow {
                oldest: packet.frame_id,
                stand_ins: Damage::NONE,
                landings: None,
            }),
            scene: Some(packet.scenes),
            frame_id: packet.frame_id,
            recycled_damage,
            recycled_culled,
            ..Self::default()
        }
    }
}

// The oldest frame a window's targets hold, the parts of their frames drawn
// with stand-ins, and the landings counted when those were drawn, `None`
// when they were drawn at different counts: a window frame draws the
// damages since that frame and, after a landing, those parts again, or
// whole when a frame may show one anywhere.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct HeldWindow {
    pub(crate) oldest: u64,
    pub(crate) stand_ins: Damage,
    pub(crate) landings: Option<u64>,
}

#[derive(Default)]
pub(crate) struct RenderReturns {
    pub(crate) scene: Option<FrameScenes>,
    pub(crate) frame_id: u64,
    pub(crate) outcome: PresentOutcome,
    // How the frame went into a target that keeps its frames; `None` for a
    // frame drawn into a texture that keeps none.
    pub(crate) target: Option<TargetDrawn>,
    // The oldest packet the window's next frame finds in its target, and
    // the parts it draws again; `None` when a target holds none known.
    pub(crate) held: Option<HeldWindow>,
    // Displaced or returned producer `Arc<OwnedRects>` buffers sent back to
    // the producer's pool so steady frames never allocate.
    pub(crate) recycled_damage: Option<Arc<OwnedRects>>,
    pub(crate) recycled_culled: Option<Arc<OwnedRects>>,
    pub(crate) retained_catalog: Option<crate::retained_pass::RetainedCatalogUpdate>,
    pub(crate) retained_recompile: bool,
    pub(crate) retained_ready: Option<bool>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) timings: PresentTimings,
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) needs_background_start: bool,
}

const _: () = {
    const fn assert_send<T: Send>() {}
    assert_send::<FramePacket>();
    assert_send::<FrameScenes>();
    assert_send::<ChildLayer>();
    assert_send::<RunDraw>();
    assert_send::<ImageDraw>();
    assert_send::<TextDraw>();
    assert_send::<ShadowDraw>();
    assert_send::<DrawOp>();
    assert_send::<EffectLayer>();
    assert_send::<BackdropLayer>();
    assert_send::<RenderReturns>();
    assert_send::<CancelReason>();
    assert_send::<PresentOutcome>();
    assert_send::<PresentTimings>();
    assert_send::<crate::retained_pass::RetainedCatalogUpdate>();
};

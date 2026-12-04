use cranpose_core::{MemoryApplier, NodeId};
use cranpose_render_common::{Renderer, SceneUpdates, graph_scene::Scene, scene_store};
use cranpose_ui_graphics::Size;

#[cfg(feature = "renderer-wgpu")]
pub(crate) type WebRendererError = cranpose_render_wgpu::WgpuRendererError;
#[cfg(not(feature = "renderer-wgpu"))]
pub(crate) type WebRendererError = std::convert::Infallible;

// Single concrete renderer type for the web event loop so `AppShell`,
// accessibility, pointer, and text input monomorphize once even when both
// GPU (`WgpuRenderer`) and CPU (`PixelsRenderer`) backends are compiled in.
pub(crate) enum WebRenderer {
    #[cfg(feature = "renderer-wgpu")]
    Wgpu(Box<cranpose_render_wgpu::WgpuRenderer>),
    #[cfg(feature = "renderer-pixels")]
    Pixels(Box<cranpose_render_pixels::PixelsRenderer>),
}

macro_rules! delegate_renderer {
    ($self:expr, $renderer:ident => $body:expr) => {
        match $self {
            #[cfg(feature = "renderer-wgpu")]
            Self::Wgpu($renderer) => $body,
            #[cfg(feature = "renderer-pixels")]
            Self::Pixels($renderer) => $body,
        }
    };
}

macro_rules! delegate_fallible_renderer {
    ($self:expr, $renderer:ident => $body:expr) => {
        match $self {
            #[cfg(feature = "renderer-wgpu")]
            Self::Wgpu($renderer) => $body,
            #[cfg(feature = "renderer-pixels")]
            Self::Pixels($renderer) => {
                let Ok(()) = $body;
                Ok(())
            }
        }
    };
}

impl WebRenderer {
    #[cfg(feature = "renderer-wgpu")]
    pub(crate) fn wgpu(renderer: cranpose_render_wgpu::WgpuRenderer) -> Self {
        Self::Wgpu(Box::new(renderer))
    }

    #[cfg(feature = "renderer-pixels")]
    pub(crate) fn pixels(renderer: cranpose_render_pixels::PixelsRenderer) -> Self {
        Self::Pixels(Box::new(renderer))
    }

    #[cfg(feature = "renderer-wgpu")]
    pub(crate) fn pending_build_work(&self) -> Option<cranpose_render_wgpu::PendingBuildWork> {
        match self {
            Self::Wgpu(renderer) => Some(renderer.pending_build_work()),
            #[cfg(feature = "renderer-pixels")]
            Self::Pixels(_) => None,
        }
    }

    #[cfg(feature = "renderer-wgpu")]
    pub(crate) fn as_wgpu(&mut self) -> Option<&mut cranpose_render_wgpu::WgpuRenderer> {
        match self {
            Self::Wgpu(renderer) => Some(renderer),
            #[cfg(feature = "renderer-pixels")]
            Self::Pixels(_) => None,
        }
    }

    #[cfg(feature = "renderer-pixels")]
    pub(crate) fn as_pixels(&self) -> Option<&cranpose_render_pixels::PixelsRenderer> {
        match self {
            Self::Pixels(renderer) => Some(renderer),
            #[cfg(feature = "renderer-wgpu")]
            Self::Wgpu(_) => None,
        }
    }

    pub(crate) fn release_kept_copy(&mut self) {
        match self {
            #[cfg(feature = "renderer-wgpu")]
            Self::Wgpu(renderer) => renderer.release_kept_copy(),
            #[cfg(feature = "renderer-pixels")]
            Self::Pixels(_) => {}
        }
    }
}

impl Renderer for WebRenderer {
    type Scene = Scene;
    type Error = WebRendererError;

    fn attach_app_context_services(&mut self, app_context: &cranpose_ui::AppContext) {
        delegate_renderer!(self, r => r.attach_app_context_services(app_context));
    }

    fn trim(&mut self) {
        delegate_renderer!(self, r => r.trim());
    }

    fn apply_installed_fonts(&mut self, app_context: &cranpose_ui::AppContext) {
        delegate_renderer!(self, r => r.apply_installed_fonts(app_context));
    }

    fn set_root_scale(&mut self, scale: f32) {
        delegate_renderer!(self, r => r.set_root_scale(scale));
    }

    fn scene(&self) -> &Self::Scene {
        delegate_renderer!(self, r => r.scene())
    }

    fn scene_mut(&mut self) -> &mut Self::Scene {
        delegate_renderer!(self, r => r.scene_mut())
    }

    fn rebuild_scene_from_applier(
        &mut self,
        applier: &mut MemoryApplier,
        root: NodeId,
        viewport: Size,
    ) -> Result<(), Self::Error> {
        delegate_fallible_renderer!(self, r => r.rebuild_scene_from_applier(applier, root, viewport))
    }

    fn update_scene_from_applier(
        &mut self,
        applier: &mut MemoryApplier,
        root: NodeId,
        viewport: Size,
        updates: SceneUpdates<'_>,
    ) -> Result<(), Self::Error> {
        delegate_fallible_renderer!(self, r => r.update_scene_from_applier(applier, root, viewport, updates))
    }

    fn update_visual_scene_from_applier(
        &mut self,
        applier: &mut MemoryApplier,
        root: NodeId,
        viewport: Size,
        updates: SceneUpdates<'_>,
    ) -> Result<(), Self::Error> {
        delegate_fallible_renderer!(self, r => r.update_visual_scene_from_applier(applier, root, viewport, updates))
    }

    fn draw_dev_overlay(&mut self, overlay: &cranpose_ui::PreparedTextLayout, viewport: Size) {
        delegate_renderer!(self, r => r.draw_dev_overlay(overlay, viewport));
    }

    fn set_inspector_overlay(&mut self, overlay: Option<scene_store::OverlayLayer>) {
        delegate_renderer!(self, r => r.set_inspector_overlay(overlay));
    }

    fn note_held_still(&mut self) {
        delegate_renderer!(self, r => r.note_held_still());
    }

    fn note_pointer_held(&mut self) {
        delegate_renderer!(self, r => r.note_pointer_held());
    }

    fn build_while_idle(&mut self, budget: std::time::Duration) -> bool {
        delegate_renderer!(self, r => r.build_while_idle(budget))
    }

    fn step_moving_builds(&mut self, budget: std::time::Duration) -> bool {
        delegate_renderer!(self, r => r.step_moving_builds(budget))
    }

    fn needs_frame_warmup(&self) -> bool {
        delegate_renderer!(self, r => r.needs_frame_warmup())
    }

    fn frame_warmup_due_in(&self) -> Option<std::time::Duration> {
        delegate_renderer!(self, r => r.frame_warmup_due_in())
    }

    fn awaits_pipelines(&self) -> bool {
        delegate_renderer!(self, r => r.awaits_pipelines())
    }
}

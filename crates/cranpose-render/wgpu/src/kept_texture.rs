// Frames drawn one after another into one texture of the caller.

use crate::{
    WgpuRenderer, WgpuRendererError,
    frame::{ImageContent, PresentedImage},
    frame_packet::PresentOutcome,
};

#[expect(
    clippy::multiple_inherent_impl,
    reason = "the frames of a kept texture in their file"
)]
impl WgpuRenderer {
    /// Renders the scene into the whole of `texture` through `view`, as
    /// [`render`](Self::render) does, for a caller that draws its frames into
    /// one texture and lets nothing else write there. A frame draws only what
    /// changed since the one the texture holds. A texture that did not take
    /// the frame before is drawn whole.
    ///
    /// Create the texture with
    /// [`presentable_root_usages`](crate::presentable_root_usages) of all
    /// usages. With an 8-bit format that is not sRGB the frames then draw
    /// straight into it, with no target of the renderer's own and no output
    /// conversion pass.
    pub fn render_kept_texture(
        &mut self,
        texture: &wgpu::Texture,
        view: &wgpu::TextureView,
    ) -> Result<PresentOutcome, WgpuRendererError> {
        let kept = self.kept_texture.as_ref() == Some(texture);
        if !kept {
            self.note_surface_reconfigured();
            self.kept_texture = Some(texture.clone());
        }
        let image = ImageContent::Numbered(PresentedImage {
            index: 0,
            kept,
            images: 1,
        });
        let result = self.render_frame(texture, view, texture.width(), texture.height(), image);
        #[cfg(not(target_arch = "wasm32"))]
        self.service_pending_background_work();
        result
    }
}

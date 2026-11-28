// The transparent inputs of runtime shaders whose layers draw nothing
// themselves.

use std::rc::Rc;

use cranpose_core::collections::map::HashMap;

use super::GpuRenderer;
use crate::{frame_graph::FrameCommandRecorder, offscreen::OffscreenTarget};

const MAX_TRANSPARENT_SOURCES: usize = 16;

// How large a transparent input is: as large as its layer for a shader that
// asks its size, one texel for any other. Sampling a transparent input gives
// zero at any size, so its size is all a shader can tell of it.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum TransparentInput {
    Sized,
    Texel,
}

// The transparent inputs the renderer keeps, by layer size and kind.
pub(super) type TransparentSources = HashMap<(u32, u32, TransparentInput), Rc<OffscreenTarget>>;

#[expect(
    clippy::multiple_inherent_impl,
    reason = "transparent sources in their file"
)]
impl GpuRenderer {
    /// A texture that stays transparent: the input of a runtime shader whose
    /// layer of `width` by `height` draws nothing itself, so the shader needs
    /// no surface pass and reads the same empty content every frame.
    #[inline(never)]
    pub(crate) fn transparent_source<C: FrameCommandRecorder>(
        &mut self,
        recorder: &mut C,
        (width, height): (u32, u32),
        input: TransparentInput,
    ) -> Rc<OffscreenTarget> {
        if let Some(source) = self.transparent_sources.get(&(width, height, input)) {
            return Rc::clone(source);
        }
        if self.transparent_sources.len() >= MAX_TRANSPARENT_SOURCES {
            for (_, source) in self.transparent_sources.drain() {
                if let Ok(target) = Rc::try_unwrap(source) {
                    self.deferred_offscreen_releases
                        .push(target.standing_for(None));
                }
            }
        }
        let source = Rc::new(match input {
            TransparentInput::Sized => self.acquire_retained_surface(width, height),
            TransparentInput::Texel => self
                .acquire_retained_surface(1, 1)
                .standing_for(Some((width, height))),
        });
        self.clear_target(
            recorder,
            &source.view,
            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
        );
        self.transparent_sources
            .insert((width, height, input), Rc::clone(&source));
        source
    }
}

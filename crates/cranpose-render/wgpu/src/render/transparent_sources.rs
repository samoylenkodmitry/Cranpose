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

// The transparent inputs the renderer keeps.
#[derive(Default)]
pub(super) struct TransparentSources {
    // the one cleared texel that every texel input reads
    texel: Option<OffscreenTarget>,
    // the inputs by layer size and kind; a texel input shares `texel`
    by_size: HashMap<(u32, u32, TransparentInput), Rc<OffscreenTarget>>,
}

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
        let key = (width, height, input);
        if let Some(source) = self.transparent_sources.by_size.get(&key) {
            return Rc::clone(source);
        }
        if self.transparent_sources.by_size.len() >= MAX_TRANSPARENT_SOURCES {
            for ((_, _, input), source) in self.transparent_sources.by_size.drain() {
                // a texel input owns no texture of its own
                if input == TransparentInput::Sized
                    && let Ok(target) = Rc::try_unwrap(source)
                {
                    self.deferred_offscreen_releases.push(target);
                }
            }
        }
        let source = Rc::new(match input {
            TransparentInput::Sized => self.cleared_target(recorder, width, height),
            TransparentInput::Texel => {
                let texel = match self.transparent_sources.texel.take() {
                    Some(texel) => texel,
                    None => self.cleared_target(recorder, 1, 1),
                };
                let source = texel.standing_in_for((width, height));
                self.transparent_sources.texel = Some(texel);
                source
            }
        });
        self.transparent_sources
            .by_size
            .insert(key, Rc::clone(&source));
        source
    }

    fn cleared_target<C: FrameCommandRecorder>(
        &mut self,
        recorder: &mut C,
        width: u32,
        height: u32,
    ) -> OffscreenTarget {
        let target = self.acquire_retained_surface(width, height);
        self.clear_target(
            recorder,
            &target.view,
            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
        );
        target
    }
}

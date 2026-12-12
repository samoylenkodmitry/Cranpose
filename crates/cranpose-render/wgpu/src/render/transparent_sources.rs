// The transparent inputs of runtime shaders whose layers draw nothing
// themselves.

use std::rc::Rc;

use cranpose_core::collections::map::HashMap;
use cranpose_ui_graphics::Color;

use super::GpuRenderer;
use crate::{
    frame_graph::{FrameCommandRecorder, upload_texture},
    offscreen::OffscreenTarget,
};

const MAX_TRANSPARENT_SOURCES: usize = 16;
const MAX_SOLID_TEXELS: usize = 64;

// How large a transparent input is: as large as its layer for a shader that
// asks its size, one texel for any other. Sampling a transparent input gives
// zero at any size, so its size is all a shader can tell of it.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum TransparentInput {
    Sized,
    Texel,
}

// The transparent and solid-color texel sources the renderer keeps.
#[derive(Default)]
pub(super) struct TransparentSources {
    // the one cleared texel that every texel input reads
    texel: Option<OffscreenTarget>,
    // the inputs by layer size and kind; a texel input shares `texel`
    by_size: HashMap<(u32, u32, TransparentInput), Rc<OffscreenTarget>>,
    // 1x1 solid-color texels for shader placeholders, keyed by color bit pattern
    solid_texels: Vec<([u32; 4], Rc<OffscreenTarget>)>,
}

impl TransparentSources {
    // Drops full-sized cleared textures on hide or memory warning; 1x1 texels
    // stay tiny and cheap.
    pub(super) fn clear_sized(&mut self) {
        self.by_size
            .retain(|(_, _, input), _| *input != TransparentInput::Sized);
    }

    pub(super) fn commit_texel(&mut self, texel: OffscreenTarget) -> Option<OffscreenTarget> {
        self.texel.replace(texel)
    }

    pub(super) fn commit_solid_texel(
        &mut self,
        key: [u32; 4],
        texel: Rc<OffscreenTarget>,
        releases: &mut Vec<OffscreenTarget>,
    ) {
        if self.solid_texels.iter().any(|(cached, _)| *cached == key) {
            if let Ok(target) = Rc::try_unwrap(texel) {
                releases.push(target);
            }
            return;
        }
        if self.solid_texels.len() >= MAX_SOLID_TEXELS {
            for (_, evicted) in self.solid_texels.drain(..) {
                if let Ok(target) = Rc::try_unwrap(evicted) {
                    releases.push(target);
                }
            }
        }
        self.solid_texels.push((key, texel));
    }

    // Out of line: only a frame that stages a transparent source runs it.
    #[inline(never)]
    pub(super) fn commit_transparent_source(
        &mut self,
        key: (u32, u32, TransparentInput),
        source: Rc<OffscreenTarget>,
        releases: &mut Vec<OffscreenTarget>,
    ) {
        if self.by_size.contains_key(&key) {
            if key.2 == TransparentInput::Sized
                && let Ok(target) = Rc::try_unwrap(source)
            {
                releases.push(target);
            }
            return;
        }
        if self.by_size.len() >= MAX_TRANSPARENT_SOURCES {
            for ((_, _, input), evicted) in self.by_size.drain() {
                // a texel input owns no texture of its own
                if input == TransparentInput::Sized
                    && let Ok(target) = Rc::try_unwrap(evicted)
                {
                    releases.push(target);
                }
            }
        }
        self.by_size.insert(key, source);
    }
}

fn channel_u8(value: f32) -> u8 {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped to 0.0..=255.0 before rounding"
    )]
    let byte = (value.clamp(0.0, 1.0) * 255.0).round() as u8;
    byte
}

fn linear_to_srgb_u8(value: f32) -> u8 {
    let clamped = value.clamp(0.0, 1.0);
    let encoded = if clamped <= 0.003_130_8 {
        clamped * 12.92
    } else {
        1.055 * clamped.powf(1.0 / 2.4) - 0.055
    };
    channel_u8(encoded)
}

fn solid_texel_bytes(format: wgpu::TextureFormat, Color(r, g, b, a): Color) -> Option<[u8; 4]> {
    match format {
        wgpu::TextureFormat::Rgba8Unorm => {
            Some([channel_u8(r), channel_u8(g), channel_u8(b), channel_u8(a)])
        }
        wgpu::TextureFormat::Bgra8Unorm => {
            Some([channel_u8(b), channel_u8(g), channel_u8(r), channel_u8(a)])
        }
        wgpu::TextureFormat::Rgba8UnormSrgb => Some([
            linear_to_srgb_u8(r),
            linear_to_srgb_u8(g),
            linear_to_srgb_u8(b),
            channel_u8(a),
        ]),
        wgpu::TextureFormat::Bgra8UnormSrgb => Some([
            linear_to_srgb_u8(b),
            linear_to_srgb_u8(g),
            linear_to_srgb_u8(r),
            channel_u8(a),
        ]),
        _ => None,
    }
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "transparent sources in their file"
)]
impl GpuRenderer {
    // A cached 1x1 solid-color texture uploaded without opening a render pass
    // for standard 8-bit formats, avoiding one render pass per placeholder.
    pub(crate) fn solid_texel<C: FrameCommandRecorder>(
        &mut self,
        recorder: &mut C,
        color: Color,
    ) -> Rc<OffscreenTarget> {
        let Color(r, g, b, a) = color;
        let key = [r.to_bits(), g.to_bits(), b.to_bits(), a.to_bits()];
        if let Some(texel) = self.frame_txn.staged_solid_texel(key) {
            return texel;
        }
        if let Some((_, texel)) = self
            .transparent_sources
            .solid_texels
            .iter()
            .find(|(cached, _)| *cached == key)
        {
            return Rc::clone(texel);
        }
        let texel = Rc::new(self.filled_texel(recorder, color));
        self.frame_txn.stage_solid_texel(key, Rc::clone(&texel));
        texel
    }

    // A texture that stays transparent: the input of a runtime shader whose
    // layer of `width` by `height` draws nothing itself, so the shader needs
    // no surface pass and reads the same empty content every frame.
    #[inline(never)]
    pub(crate) fn transparent_source<C: FrameCommandRecorder>(
        &mut self,
        recorder: &mut C,
        (width, height): (u32, u32),
        input: TransparentInput,
    ) -> Rc<OffscreenTarget> {
        let key = (width, height, input);
        if let Some(source) = self.frame_txn.staged_transparent_source(key) {
            return source;
        }
        if let Some(source) = self.transparent_sources.by_size.get(&key) {
            return Rc::clone(source);
        }
        let source = Rc::new(match input {
            TransparentInput::Sized => self.cleared_target(recorder, width, height),
            TransparentInput::Texel => {
                if let Some(texel) = self
                    .transparent_sources
                    .texel
                    .as_ref()
                    .or_else(|| self.frame_txn.transparent_texel())
                {
                    texel.standing_in_for((width, height))
                } else {
                    let texel = self.filled_texel(recorder, Color::TRANSPARENT);
                    self.frame_txn
                        .stage_transparent_texel(texel)
                        .standing_in_for((width, height))
                }
            }
        });
        self.frame_txn
            .stage_transparent_source(key, Rc::clone(&source));
        source
    }

    fn filled_texel<C: FrameCommandRecorder>(
        &mut self,
        recorder: &mut C,
        color: Color,
    ) -> OffscreenTarget {
        let target = self.acquire_retained_surface(1, 1);
        if let Some(bytes) = solid_texel_bytes(target.format(), color) {
            let stats = upload_texture(
                &self.queue,
                target.texture().as_image_copy(),
                &bytes,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(4),
                    rows_per_image: Some(1),
                },
                wgpu::Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: 1,
                },
            );
            self.frame_stats.record_command_stats(stats);
        } else {
            let Color(r, g, b, a) = color;
            self.clear_target(
                recorder,
                &target.view,
                wgpu::LoadOp::Clear(wgpu::Color {
                    r: f64::from(r),
                    g: f64::from(g),
                    b: f64::from(b),
                    a: f64::from(a),
                }),
            );
        }
        target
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

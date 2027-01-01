// Where a frame renders, and what goes between there and the presentable
// image.

use std::rc::Rc;

use super::{FrameOutput, GpuRenderer, OutputMode};
use crate::{
    frame::{Held, ImageContent},
    frame_packet::FramePacket,
    frontend::PacketCoverage,
    offscreen::OffscreenTarget,
};

pub(super) struct CompositionTarget {
    pub(super) target: Rc<OffscreenTarget>,
    pub(super) output_bind_group: wgpu::BindGroup,
    // The frame the target's pixels show.
    pub(super) kept: Option<Held>,
}

// Where a frame renders: straight into the presentable image, or into the
// reusable composition target that then goes into the image.
pub(super) enum FrameRoot {
    // Straight into the presentable image `image`; copied into the
    // composition target `keep` too when that target is to keep the frame
    // for images that come cleared.
    Surface {
        image: Rc<OffscreenTarget>,
        keep: Option<CompositionTarget>,
    },
    // Into the composition target, which then goes into the image.
    Composition {
        composition: CompositionTarget,
        into_image: IntoImage,
    },
}

// How the composition target goes into the presentable image.
pub(super) enum IntoImage {
    // The output conversion draws it.
    Converted,
    // A whole copy into an image that comes cleared, whose frame the target
    // keeps.
    CopiedIntoCleared(Rc<OffscreenTarget>),
    // A whole copy, which gives the conversion's bytes, while the conversion
    // compiles.
    Copied(Rc<OffscreenTarget>),
    // Not at all: the conversion compiles and the image takes no copy, so it
    // shows the window's background as it did before the first frame.
    Background,
}

// What goes into the presentable image or out of it once the frame is
// drawn.
#[derive(Clone, Copy)]
pub(super) enum OutputStep<'a> {
    // Nothing: the frame rendered into the presentable image.
    None,
    // The window's background in the view, for a frame that waits for the
    // output conversion to land.
    Background {
        view: &'a wgpu::TextureView,
        color: wgpu::Color,
    },
    // The output conversion of `mode` into the view, from the bind group.
    Convert {
        view: &'a wgpu::TextureView,
        bind_group: &'a wgpu::BindGroup,
        mode: OutputMode,
    },
    // A whole copy, between the composition target and an image that
    // comes cleared.
    Copy {
        from: &'a OffscreenTarget,
        to: &'a OffscreenTarget,
    },
}

impl FrameRoot {
    pub(super) fn target(&self) -> &Rc<OffscreenTarget> {
        match self {
            Self::Surface { image, .. } => image,
            Self::Composition { composition, .. } => &composition.target,
        }
    }

    // What the frame ends with between its root and the presentable image.
    pub(super) fn output<'a>(
        &'a self,
        output_view: Option<&'a wgpu::TextureView>,
        screenshot_bind_group: Option<&'a wgpu::BindGroup>,
        background: wgpu::Color,
    ) -> OutputStep<'a> {
        match self {
            Self::Surface { keep: None, .. } => OutputStep::None,
            Self::Surface {
                image,
                keep: Some(keep),
            } => OutputStep::Copy {
                from: image,
                to: &keep.target,
            },
            Self::Composition {
                composition,
                into_image: IntoImage::CopiedIntoCleared(image) | IntoImage::Copied(image),
            } => OutputStep::Copy {
                from: &composition.target,
                to: image,
            },
            Self::Composition {
                into_image: IntoImage::Background,
                ..
            } => output_view.map_or(OutputStep::None, |view| OutputStep::Background {
                view,
                color: background,
            }),
            Self::Composition {
                composition,
                into_image: IntoImage::Converted,
            } => output_view.map_or(OutputStep::None, |view| match screenshot_bind_group {
                Some(bind_group) => OutputStep::Convert {
                    view,
                    bind_group,
                    mode: OutputMode::Screenshot,
                },
                None => OutputStep::Convert {
                    view,
                    bind_group: &composition.output_bind_group,
                    mode: OutputMode::Display,
                },
            }),
        }
    }

    // The composition target the frame drew into or copied into, which
    // the renderer keeps for the next frame.
    pub(super) fn into_composition(self) -> Option<CompositionTarget> {
        match self {
            Self::Surface { keep, .. } => keep,
            Self::Composition { composition, .. } => Some(composition),
        }
    }
}

// What a presentable image must allow to be the frame's root target:
// rendering, and the copies a capture and the opaque-prefix cache take of
// the page and put back.
const DIRECT_SURFACE_ROOT_USAGES: wgpu::TextureUsages = wgpu::TextureUsages::RENDER_ATTACHMENT
    .union(wgpu::TextureUsages::COPY_SRC)
    .union(wgpu::TextureUsages::COPY_DST);

/// The usages to ask of a presentable image: rendering, and whichever of
/// the copies and sampling the surface offers. Sampling lets a frame whose
/// backdrops read the page draw straight into the image too.
pub fn presentable_root_usages(supported: wgpu::TextureUsages) -> wgpu::TextureUsages {
    wgpu::TextureUsages::RENDER_ATTACHMENT
        | (supported & (DIRECT_SURFACE_ROOT_USAGES | wgpu::TextureUsages::TEXTURE_BINDING))
}

// Whether the presented image can be the frame's root target: a copy into it
// is the conversion, it can be copied as the page is, and it can be sampled
// when the frame `reads_page` through a backdrop.
fn surface_is_direct_root(
    view: &wgpu::TextureView,
    composition_format: wgpu::TextureFormat,
    viewport: (u32, u32),
    reads_page: bool,
) -> bool {
    let usage = view.texture().usage();
    copy_is_conversion(view, composition_format, viewport)
        && usage.contains(DIRECT_SURFACE_ROOT_USAGES)
        && (!reads_page || usage.contains(wgpu::TextureUsages::TEXTURE_BINDING))
}

// Whether a copy of the composition target into the image behind `view`, which
// is the viewport's size, gives the bytes of the 8-bit output conversion: the
// conversion is an identity through a view of the composition format, while an
// sRGB view encodes what is written through it.
fn copy_is_conversion(
    view: &wgpu::TextureView,
    composition_format: wgpu::TextureFormat,
    viewport: (u32, u32),
) -> bool {
    let texture = view.texture();
    view.format() == composition_format
        && texture.usage().contains(wgpu::TextureUsages::COPY_DST)
        && (texture.width(), texture.height()) == viewport
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "the frame's root in its file"
)]
impl GpuRenderer {
    // A partial packet needs earlier pixels in the image or in the
    // composition target. The synchronous presenter already has the image.
    pub(crate) fn packet_coverage(&self, image: ImageContent) -> PacketCoverage {
        match image {
            ImageContent::Untracked => PacketCoverage::Whole,
            ImageContent::Numbered(image) if image.holds_picture() => PacketCoverage::MayCull,
            _ if self.composition_target.len() == 0 => PacketCoverage::Whole,
            _ => PacketCoverage::MayCull,
        }
    }

    // Ends a frame that drew into `composition`, kept for the next ones, or
    // straight into its image. After `crate::idle_pool::IDLE_FRAMES` of the
    // latter the kept target goes.
    pub(super) fn keep_composition_target(&mut self, composition: Option<CompositionTarget>) {
        if let Some(composition) = composition {
            self.composition_target.put(composition, 1, u64::MAX, |_| 0);
        }
        self.composition_target.end_frame();
    }

    // Where the frame of `packet` renders, into `image` of the surface of
    // `surface_epoch`: straight into an image that can take it, unless the
    // image's pixels may not be known to the renderer and the composition
    // target keeps the frame for it; else into the composition target.
    pub(super) fn frame_root(
        &mut self,
        output: FrameOutput<'_>,
        viewport: (u32, u32),
        packet: &FramePacket,
        surface_epoch: u64,
    ) -> FrameRoot {
        if let ImageContent::Numbered(image) = output.image {
            self.damage
                .swapchain
                .begin((surface_epoch, image), &mut self.damage.pool);
        }
        if let (OutputMode::Display, Some(view), Some(texture)) =
            (output.mode, output.view, output.texture)
            && surface_is_direct_root(
                view,
                self.pipelines.composition_format,
                viewport,
                packet.reads_page(),
            )
        {
            let image = Rc::new(OffscreenTarget::from_surface(texture.clone(), view.clone()));
            if self.damage.cleared.copied {
                if self.copy_serves(output.image) {
                    return FrameRoot::Composition {
                        composition: self.take_composition_target(viewport.0, viewport.1),
                        into_image: IntoImage::CopiedIntoCleared(image),
                    };
                }
                // Every image of the swapchain holds a frame it follows:
                // frames draw straight into their images again.
                if matches!(output.image, ImageContent::Numbered(_)) {
                    self.release_kept_copy();
                }
            }
            return FrameRoot::Surface { image, keep: None };
        }
        FrameRoot::Composition {
            into_image: self.pick_into_image(output, viewport),
            composition: self.take_composition_target(viewport.0.max(1), viewport.1.max(1)),
        }
    }

    // How the composition target goes into the image of `output`. A frame of a
    // window never waits for the output conversion to compile. A caller reads
    // the image it hands in as soon as the draw returns and may never draw
    // again, so its frame is converted at any rate.
    fn pick_into_image(&self, output: FrameOutput<'_>, viewport: (u32, u32)) -> IntoImage {
        let (OutputMode::Display, Some(view), Some(texture)) =
            (output.mode, output.view, output.texture)
        else {
            return IntoImage::Converted;
        };
        let takes_copy = copy_is_conversion(view, self.pipelines.composition_format, viewport);
        let owed_now = output.image == ImageContent::Untracked && !takes_copy;
        if owed_now
            || self
                .output_converter
                .ready(&self.pipelines.recorder, &self.pipelines.compiler)
        {
            return IntoImage::Converted;
        }
        if takes_copy {
            return IntoImage::Copied(Rc::new(OffscreenTarget::from_surface(
                texture.clone(),
                view.clone(),
            )));
        }
        IntoImage::Background
    }

    // Builds the output conversion ahead of the first frame for a target
    // whose every frame goes through it: a GL window's buffer takes no copy,
    // and a view of another format than the composition's, an sRGB one too, is
    // never a frame's root.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn queue_output_conversion(&self) {
        if self.pipelines.adapter_backend == wgpu::Backend::Gl
            || self.output_converter.format() != self.pipelines.composition_format
        {
            self.output_converter.queue(&self.pipelines.compiler);
        }
    }

    // Whether a frame into an image of `content` takes the frame from the
    // composition target's copy while the target keeps one: an image that
    // comes cleared, or any image of a swapchain that may still hand out
    // one holding no frame, so the copy stays the frame presented last.
    fn copy_serves(&self, content: ImageContent) -> bool {
        match content {
            ImageContent::Cleared => true,
            ImageContent::Numbered(_) => {
                self.damage.swapchain.may_hand_out_unknown()
                    || self
                        .damage
                        .cleared
                        .catch_up_from
                        .is_some_and(|frame| self.damage.swapchain.holds_frame_before(frame))
            }
            ImageContent::Untracked => false,
        }
    }
}

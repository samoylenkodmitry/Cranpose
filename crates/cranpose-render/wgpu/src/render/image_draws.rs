use std::ops::Range;

use bytemuck::{Pod, Zeroable};
use cranpose_ui_graphics::{BlendMode, ColorFilter, ImageBitmap, ImageSampling, Point, Rect};

use super::{
    DrawSpace, FixedPipeline, FrameCommandRecorder, ImageTextures, PassDepth, TargetRect,
    blend_state_for_mode, confined_scissor, create_render_pipeline_logged,
    frame_uploads::FrameUploads, scissor_rect_for_layer,
};
use crate::{
    frame_graph::{BufferUpload, UploadAllocatorSpec},
    geometry::{
        SegmentTransform, axis_aligned_quad_rect, canonicalized_scaled_quad, scaled_quad,
        snap_delta_for_anchor, translate_quad,
    },
    idle_pool::FrameScratch,
    instant_triangles::InstantTexels,
    rect_to_quad,
    scene::ImageDraw,
    scissor::target_rect_union,
    shared_shader::SharedShader,
};

const IMAGE_PIPELINES: [[&str; 8]; 3] = [
    [
        "image/src-over",
        "image/src-over/depth",
        "image/src-over/alpha-mask",
        "image/src-over/alpha-mask/depth",
        "image/src-over/rounded",
        "image/src-over/rounded/depth",
        "image/src-over/alpha-mask/rounded",
        "image/src-over/alpha-mask/rounded/depth",
    ],
    [
        "image/src",
        "image/src/depth",
        "image/src/alpha-mask",
        "image/src/alpha-mask/depth",
        "image/src/rounded",
        "image/src/rounded/depth",
        "image/src/alpha-mask/rounded",
        "image/src/alpha-mask/rounded/depth",
    ],
    [
        "image/dst-out",
        "image/dst-out/depth",
        "image/dst-out/alpha-mask",
        "image/dst-out/alpha-mask/depth",
        "image/dst-out/rounded",
        "image/dst-out/rounded/depth",
        "image/dst-out/alpha-mask/rounded",
        "image/dst-out/alpha-mask/rounded/depth",
    ],
];

pub(super) fn new_image_pipelines(
    pipeline_cache: &crate::shader_cache::PipelineCacheTarget,
    format: wgpu::TextureFormat,
) -> [[FixedPipeline; 8]; 3] {
    IMAGE_PIPELINES.map(|group| group.map(|label| pipeline_cache.fixed_pipeline(format, label)))
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub(crate) struct DeviceRoundedClip {
    rect: [f32; 4],
    radius: f32,
}

impl DeviceRoundedClip {
    const ATTRIBS: [wgpu::VertexAttribute; 2] = wgpu::vertex_attr_array![
        4 => Float32x4,
        5 => Float32,
    ];

    fn desc() -> wgpu::VertexBufferLayout<'static> {
        wgpu::VertexBufferLayout {
            array_stride: size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &Self::ATTRIBS,
        }
    }

    fn of(image: &ImageDraw, root_scale: f32) -> Option<Self> {
        let rounding = image.rounding.filter(|_| image.clip.is_some())?;
        let device =
            crate::geometry::device_rect(rounding.rect, root_scale, image.snap_anchor.is_some());
        Some(Self {
            rect: [device.x, device.y, device.width, device.height],
            radius: rounding.radius * root_scale,
        })
    }
}

#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
pub(crate) struct Vertex {
    pub(crate) position: [f32; 2],
    pub(crate) color: [f32; 4],
    pub(crate) uv: [f32; 2],
    pub(crate) uv_bounds: [f32; 4],
}

impl Vertex {
    const ATTRIBS: [wgpu::VertexAttribute; 4] = wgpu::vertex_attr_array![
        0 => Float32x2,
        1 => Float32x4,
        2 => Float32x2,
        3 => Float32x4,
    ];

    pub(crate) fn desc() -> wgpu::VertexBufferLayout<'static> {
        wgpu::VertexBufferLayout {
            array_stride: size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &Self::ATTRIBS,
        }
    }
}

pub(super) fn create_image_pipeline(
    device: &wgpu::Device,
    cache: Option<&wgpu::PipelineCache>,
    surface_format: wgpu::TextureFormat,
    shader: &SharedShader,
    blend_mode: BlendMode,
    variant: ImageVariant,
) -> wgpu::RenderPipeline {
    let ImageVariant {
        depth,
        alpha_mask,
        rounded,
    } = variant;
    let (vertex_entry, fragment_entry) = match (alpha_mask, rounded) {
        (false, false) => ("image_vs_main", "image_fs_main"),
        (true, false) => ("image_vs_main", "image_mask_fs_main"),
        (false, true) => ("image_rounded_vs_main", "image_rounded_fs_main"),
        (true, true) => ("image_rounded_vs_main", "image_mask_rounded_fs_main"),
    };
    let stages = shader.stages((vertex_entry, fragment_entry), &[]);
    // A rounded image reads its clip beside each of its vertices.
    let buffers = [Some(Vertex::desc()), Some(DeviceRoundedClip::desc())];
    create_render_pipeline_logged(
        device,
        cache,
        format_args!(
            "image blend={blend_mode:?} depth={} alpha_mask={alpha_mask} rounded={rounded}",
            depth.is_on()
        ),
        wgpu::RenderPipelineDescriptor {
            label: Some("Image Pipeline"),
            layout: Some(shader.layout()),
            vertex: wgpu::VertexState {
                module: &stages.vertex,
                entry_point: Some(stages.vertex_entry.as_ref()),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: if rounded { &buffers } else { &buffers[..1] },
            },
            fragment: Some(wgpu::FragmentState {
                module: &stages.fragment,
                entry_point: Some(stages.fragment_entry.as_ref()),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: surface_format,
                    blend: Some(blend_state_for_mode(blend_mode)),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                strip_index_format: None,
                front_face: wgpu::FrontFace::Ccw,
                cull_mode: None,
                unclipped_depth: false,
                polygon_mode: wgpu::PolygonMode::Fill,
                conservative: false,
            },
            depth_stencil: depth.overlay_state(),
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        },
    )
}

// The image draws a pass collects.
#[derive(Default)]
pub(crate) struct ImageBatch {
    pub(crate) vertices: FrameScratch<Vertex>,
    // The rounded clip of each vertex, up to the last that has one.
    pub(crate) clips: FrameScratch<DeviceRoundedClip>,
    // The command that draws each quad.
    quads: FrameScratch<u32>,
    // The quads' triangles, those of one command side by side.
    pub(crate) indices: FrameScratch<u32>,
    pub(crate) cmds: FrameScratch<ImageDrawCmd>,
}

// Two triangles.
const QUAD_INDICES: u32 = 6;

// How many held commands an image looks back through for one of its texture.
const TEXTURES_BACK: usize = 16;

impl ImageBatch {
    pub(crate) fn clear(&mut self) {
        self.vertices.clear();
        self.clips.clear();
        self.quads.clear();
        self.indices.clear();
        self.cmds.clear();
    }

    pub(crate) fn end_frame(&mut self) {
        self.vertices.end_frame();
        self.clips.end_frame();
        self.quads.end_frame();
        self.indices.end_frame();
        self.cmds.end_frame();
    }

    // Appends the quad `device_quad` tinted by `color` and the command that
    // draws it.
    fn push_quad(
        &mut self,
        (device_quad, uv_rect): ([[f32; 2]; 4], &ImageUvRect),
        (color, clip): ([f32; 4], Option<DeviceRoundedClip>),
        (scissor, image): (TargetRect, ImageBinding),
    ) {
        if let Some(clip) = clip {
            let vertices = self.vertices.len();
            self.clips.resize(vertices, DeviceRoundedClip::zeroed());
            self.clips.extend_from_slice(&[clip; 4]);
        }
        let corners = [
            [uv_rect.min[0], uv_rect.min[1]],
            [uv_rect.max[0], uv_rect.min[1]],
            [uv_rect.min[0], uv_rect.max[1]],
            [uv_rect.max[0], uv_rect.max[1]],
        ];
        let vertex = |(position, uv)| Vertex {
            position,
            color,
            uv,
            uv_bounds: uv_rect.sample_bounds,
        };
        self.vertices
            .extend(device_quad.into_iter().zip(corners).map(vertex));
        let first_quad = self.quads.len() as u32;
        self.quads.push(self.cmds.len() as u32);
        self.cmds.push(ImageDrawCmd {
            first_quad,
            quads: 1,
            index_end: 0,
            scissor,
            image,
            rounded: clip.is_some(),
        });
    }

    // Lets a held command, one of those from `held` on, draw the quad
    // appended last as well, in place of the command appended with it. It
    // draws the same texture and neither scissor cuts a quad. The quad then
    // draws ahead of the commands after that one, so where there are any,
    // `clear` has to say that it covers no held image.
    pub(crate) fn join_held(&mut self, held: usize, clear: impl FnOnce() -> bool) {
        let Some((added, before)) = self.cmds.split_last_mut() else {
            return;
        };
        let oldest = held.max(before.len().saturating_sub(TEXTURES_BACK));
        let same = |cmd: &ImageDrawCmd| cmd.draws_with(added);
        let Some(at) = before[oldest..].iter().rposition(same) else {
            return;
        };
        let at = oldest + at;
        if !added.is_whole(&self.vertices)
            || !before[at].is_whole(&self.vertices)
            || at + 1 < before.len() && !clear()
        {
            return;
        }
        before[at].scissor = target_rect_union(before[at].scissor, added.scissor);
        before[at].quads += 1;
        self.quads[added.first_quad as usize] = at as u32;
        self.cmds.pop();
    }

    // Lays the triangles of the pass's quads by command.
    pub(crate) fn lay_indices(&mut self) {
        let mut end = 0;
        for cmd in self.cmds.iter_mut() {
            cmd.index_end = end;
            end += cmd.quads * QUAD_INDICES;
        }
        self.indices.resize(end as usize, 0);
        for (quad, cmd) in self.quads.iter().enumerate() {
            let cmd = &mut self.cmds[*cmd as usize];
            let vertex = quad as u32 * 4;
            let start = cmd.index_end as usize;
            cmd.index_end += QUAD_INDICES;
            self.indices[start..cmd.index_end as usize].copy_from_slice(&[
                vertex,
                vertex + 1,
                vertex + 2,
                vertex + 2,
                vertex + 1,
                vertex + 3,
            ]);
        }
    }

    pub(crate) fn push_image_draw(
        &mut self,
        image_draw: &ImageDraw,
        space: DrawSpace,
        (textures, upload): (&mut ImageTextures, &mut FrameUploads<'_>),
    ) -> Result<(), String> {
        let (viewport, root_scale) = (space.viewport, space.scale);
        let snap_delta = image_draw
            .snap_anchor
            .map_or_default(|anchor| snap_delta_for_anchor(anchor, root_scale));
        let rect = image_draw.rect.translate(snap_delta.x, snap_delta.y);
        if rect.width <= 0.0 || rect.height <= 0.0 || image_draw.alpha <= 0.0 {
            return Ok(());
        }

        let (mut tint, cpu_filter) =
            tint_for_image(image_draw.color_filter.as_ref(), image_draw.alpha);
        if tint[3] <= 0.0 {
            return Ok(());
        }

        let filtered_image = cpu_filter
            .map(|filter| apply_filter_to_bitmap(&image_draw.image, filter))
            .transpose()?;
        let prepared_image = filtered_image.as_ref().unwrap_or(&image_draw.image);
        if let cranpose_ui_graphics::ImagePixelFormat::Alpha8 { color } = prepared_image.format() {
            for (channel, value) in tint[..3].iter_mut().zip(color) {
                *channel *= value as f32 / 255.0;
            }
        }

        let geometry = resolve_image_geometry_with_delta(image_draw, root_scale, snap_delta);
        let Some(scissor) =
            scissor_rect_for_layer(geometry.rect, geometry.clip, root_scale, viewport)
        else {
            return Ok(());
        };

        let Some(uv_rect) = image_uv_rect(&image_draw.image, image_draw.src_rect) else {
            return Ok(());
        };
        let image = textures.binding(prepared_image, geometry.sampling, upload)?;
        let clip = DeviceRoundedClip::of(image_draw, root_scale);
        self.push_quad(
            (geometry.device_quad(root_scale), &uv_rect),
            (tint, clip),
            (scissor, image),
        );
        Ok(())
    }

    pub(super) fn push_bitmap(
        &mut self,
        image: &ImageBitmap,
        (rect, clip): (Rect, Option<Rect>),
        sampling: ImageSampling,
        space: DrawSpace,
        (textures, upload): (&mut ImageTextures, &mut FrameUploads<'_>),
    ) -> Result<(), String> {
        let (viewport, root_scale) = (space.viewport, space.scale);
        if rect.width <= 0.0 || rect.height <= 0.0 {
            return Ok(());
        }

        let (device_quad, scissor_rect) =
            if sampling == ImageSampling::Nearest && root_scale.is_finite() && root_scale > 0.0 {
                let left_px = (rect.x * root_scale).round();
                let top_px = (rect.y * root_scale).round();
                let width_px = (rect.width * root_scale).round().max(1.0);
                let height_px = (rect.height * root_scale).round().max(1.0);
                let snapped_rect = Rect {
                    x: left_px / root_scale,
                    y: top_px / root_scale,
                    width: width_px / root_scale,
                    height: height_px / root_scale,
                };
                let right_px = left_px + width_px;
                let bottom_px = top_px + height_px;
                (
                    [
                        [left_px, top_px],
                        [right_px, top_px],
                        [left_px, bottom_px],
                        [right_px, bottom_px],
                    ],
                    snapped_rect,
                )
            } else {
                (
                    rect_to_quad(rect).map(|[x, y]| [x * root_scale, y * root_scale]),
                    rect,
                )
            };

        let Some(scissor) = scissor_rect_for_layer(scissor_rect, clip, root_scale, viewport) else {
            return Ok(());
        };
        let Some(uv_rect) = image_uv_rect(image, None) else {
            return Ok(());
        };

        let image = textures.binding(image, sampling, upload)?;
        self.push_quad((device_quad, &uv_rect), ([1.0; 4], None), (scissor, image));
        Ok(())
    }
}

#[derive(Clone)]
pub(super) struct CachedImageTexture {
    pub(super) bind_groups: ImageBindGroups,
    pub(super) _texture: wgpu::Texture,
    pub(super) _owner: crate::retired::Owner,
    pub(super) _view: wgpu::TextureView,
    pub(super) bytes: usize,
    pub(super) last_used_frame: u64,
}

#[derive(Clone)]
pub(super) struct ImageBindGroups {
    pub(super) alpha_mask: bool,
    pub(super) nearest: wgpu::BindGroup,
    pub(super) linear: wgpu::BindGroup,
}

impl ImageBindGroups {
    pub(super) fn binding(&self, sampling: ImageSampling) -> ImageBinding {
        ImageBinding {
            bind_group: match sampling {
                ImageSampling::Nearest => self.nearest.clone(),
                ImageSampling::Linear => self.linear.clone(),
            },
            alpha_mask: self.alpha_mask,
        }
    }
}

/// What an image's draw binds: its texture's bind group for the draw's
/// sampling, which keeps the texture alive whatever the cache evicts before
/// the pass is drawn, and whether the texture is an alpha mask.
pub(crate) struct ImageBinding {
    pub(super) bind_group: wgpu::BindGroup,
    pub(super) alpha_mask: bool,
}

/// The image pipeline a draw takes: in a pass with depth or not, for an
/// alpha mask or a color image, and taking a rounded clip in place or not.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ImageVariant {
    pub(super) depth: PassDepth,
    pub(super) alpha_mask: bool,
    pub(super) rounded: bool,
}

impl ImageVariant {
    // How the instant pipeline reads the image while this variant compiles.
    pub(super) fn texels(self) -> InstantTexels {
        if self.alpha_mask {
            InstantTexels::Coverage
        } else {
            InstantTexels::Straight
        }
    }
}

pub(crate) struct ImageDrawCmd {
    first_quad: u32,
    quads: u32,
    // Where the command's triangles end once they are laid.
    index_end: u32,
    pub(super) scissor: TargetRect,
    pub(super) image: ImageBinding,
    // Whether its quads take the coverage of rounded clips in place.
    pub(super) rounded: bool,
}

impl ImageDrawCmd {
    // The indices of the command's triangles.
    pub(super) fn indices(&self) -> Range<u32> {
        self.index_end - self.quads * QUAD_INDICES..self.index_end
    }

    // Whether `other` draws with the same texture and pipeline.
    fn draws_with(&self, other: &Self) -> bool {
        self.image.bind_group == other.image.bind_group && self.rounded == other.rounded
    }

    // Whether the scissor cuts nothing off the command's first quad, and so
    // off none, as only such quads join a command.
    fn is_whole(&self, vertices: &[Vertex]) -> bool {
        let (left, top, width, height) = self.scissor;
        let across = left as f32..=(left + width) as f32;
        let down = top as f32..=(top + height) as f32;
        let first = self.first_quad as usize * 4;
        vertices[first..first + 4]
            .iter()
            .all(|Vertex { position, .. }| {
                across.contains(&position[0]) && down.contains(&position[1])
            })
    }

    /// Target pixels the draw can touch: its scissor.
    pub(crate) fn bounds(&self) -> TargetRect {
        self.scissor
    }
}

/// Moves image quads and the rounded clips of their vertices by `shift` (see
/// [`PlacementData::of`]) and keeps their commands within `slot`.
pub(crate) fn place_image_draws(
    (vertices, clips, cmds): (&mut [Vertex], &mut [DeviceRoundedClip], &mut [ImageDrawCmd]),
    [x, y]: [f32; 2],
    slot: TargetRect,
) {
    for vertex in vertices {
        vertex.position[0] += x;
        vertex.position[1] += y;
    }
    for clip in clips {
        clip.rect[0] += x;
        clip.rect[1] += y;
    }
    for cmd in cmds {
        cmd.scissor = confined_scissor(Some(cmd.scissor), slot);
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct ImageUvRect {
    pub(super) min: [f32; 2],
    pub(super) max: [f32; 2],
    pub(super) sample_bounds: [f32; 4],
}

/// A growable vertex buffer and index buffer pair.
/// One pass's image and shared glyph quads: the frame's vertex and index
/// uploads they were appended to.
pub(crate) struct ImageSlot {
    pub(super) vertices: BufferUpload,
    pub(super) indices: BufferUpload,
    /// The rounded clips the pass's images take in place, one for each vertex.
    pub(super) clips: Option<BufferUpload>,
}

impl ImageSlot {
    /// Uploads a pass's image and glyph quads into the frame's buffers.
    pub(crate) fn upload<C: FrameCommandRecorder>(
        recorder: &mut C,
        device: &wgpu::Device,
        vertices: &[Vertex],
        indices: &[u32],
        clips: &[DeviceRoundedClip],
    ) -> Self {
        Self {
            vertices: recorder.upload_buffer(
                image_vertex_spec(),
                device,
                bytemuck::cast_slice(vertices),
            ),
            indices: recorder.upload_buffer(
                image_index_spec(),
                device,
                bytemuck::cast_slice(indices),
            ),
            clips: (!clips.is_empty()).then(|| {
                recorder.upload_buffer(
                    UploadAllocatorSpec::vertex(
                        "Image Clip Buffer",
                        size_of::<DeviceRoundedClip>() as u64,
                    ),
                    device,
                    bytemuck::cast_slice(clips),
                )
            }),
        }
    }
}

pub(super) fn image_vertex_spec() -> UploadAllocatorSpec {
    UploadAllocatorSpec::vertex("Image Vertex Buffer", size_of::<Vertex>() as u64)
}

pub(super) fn image_index_spec() -> UploadAllocatorSpec {
    UploadAllocatorSpec::index("Image Index Buffer", size_of::<u32>() as u64)
}

pub(super) fn image_sampler_descriptor(
    sampling: ImageSampling,
) -> wgpu::SamplerDescriptor<'static> {
    let filter = match sampling {
        ImageSampling::Nearest => wgpu::FilterMode::Nearest,
        ImageSampling::Linear => wgpu::FilterMode::Linear,
    };
    wgpu::SamplerDescriptor {
        label: Some(match sampling {
            ImageSampling::Nearest => "Nearest Image Sampler",
            ImageSampling::Linear => "Linear Image Sampler",
        }),
        address_mode_u: wgpu::AddressMode::ClampToEdge,
        address_mode_v: wgpu::AddressMode::ClampToEdge,
        address_mode_w: wgpu::AddressMode::ClampToEdge,
        mag_filter: filter,
        min_filter: filter,
        mipmap_filter: wgpu::MipmapFilterMode::Nearest,
        ..Default::default()
    }
}

pub(super) fn tint_for_image(
    color_filter: Option<&ColorFilter>,
    alpha: f32,
) -> ([f32; 4], Option<&ColorFilter>) {
    let alpha = alpha.clamp(0.0, 1.0);
    match color_filter {
        Some(filter) if filter.supports_gpu_vertex_modulation() => {
            let Some(tint) = filter.gpu_vertex_tint() else {
                return ([1.0, 1.0, 1.0, alpha], Some(filter));
            };
            (
                [
                    tint[0].clamp(0.0, 1.0),
                    tint[1].clamp(0.0, 1.0),
                    tint[2].clamp(0.0, 1.0),
                    (tint[3] * alpha).clamp(0.0, 1.0),
                ],
                None,
            )
        }
        Some(filter) => ([1.0, 1.0, 1.0, alpha], Some(filter)),
        None => ([1.0, 1.0, 1.0, alpha], None),
    }
}

pub(super) fn image_uv_rect(image: &ImageBitmap, src_rect: Option<Rect>) -> Option<ImageUvRect> {
    let Some(src) = src_rect else {
        return Some(ImageUvRect {
            min: [0.0, 0.0],
            max: [1.0, 1.0],
            sample_bounds: [0.0, 0.0, 1.0, 1.0],
        });
    };

    let (u_min, u_max, u_bound_min, u_bound_max) =
        source_axis_uv(src.x, src.width, image.width() as f32)?;
    let (v_min, v_max, v_bound_min, v_bound_max) =
        source_axis_uv(src.y, src.height, image.height() as f32)?;

    Some(ImageUvRect {
        min: [u_min, v_min],
        max: [u_max, v_max],
        sample_bounds: [u_bound_min, v_bound_min, u_bound_max, v_bound_max],
    })
}

#[derive(Clone, Copy)]
pub(crate) struct ResolvedImageGeometry {
    pub(crate) rect: Rect,
    pub(crate) clip: Option<Rect>,
    pub(crate) sampling: ImageSampling,
    quad: [[f32; 2]; 4],
    snap_anchored: bool,
}

pub(crate) fn resolve_image_geometry(image: &ImageDraw, root_scale: f32) -> ResolvedImageGeometry {
    let snap_delta = image
        .snap_anchor
        .map_or_default(|anchor| snap_delta_for_anchor(anchor, root_scale));
    resolve_image_geometry_with_delta(image, root_scale, snap_delta)
}

pub(super) fn resolve_image_geometry_with_delta(
    image: &ImageDraw,
    root_scale: f32,
    snap_delta: Point,
) -> ResolvedImageGeometry {
    let mut rect = image.rect.translate(snap_delta.x, snap_delta.y);
    let mut quad = translate_quad(image.quad, snap_delta);
    snap_nearest_image_to_device_pixels(image.sampling, &mut rect, &mut quad, root_scale);
    ResolvedImageGeometry {
        rect,
        clip: image.clip,
        sampling: image.sampling,
        quad,
        snap_anchored: image.snap_anchor.is_some(),
    }
}

impl ResolvedImageGeometry {
    pub(crate) fn device_quad(self, root_scale: f32) -> [[f32; 2]; 4] {
        nearest_image_device_quad(self.sampling, self.quad, root_scale).unwrap_or_else(|| {
            if self.snap_anchored {
                canonicalized_scaled_quad(self.quad, root_scale)
            } else {
                scaled_quad(self.quad, root_scale)
            }
        })
    }
}

fn snap_nearest_image_to_device_pixels(
    sampling: ImageSampling,
    rect: &mut Rect,
    quad: &mut [[f32; 2]; 4],
    root_scale: f32,
) {
    if sampling != ImageSampling::Nearest || !root_scale.is_finite() || root_scale <= 0.0 {
        return;
    }

    let Some(quad_rect) = axis_aligned_quad_rect(*quad) else {
        return;
    };

    let left_px = (quad_rect.x * root_scale).round();
    let top_px = (quad_rect.y * root_scale).round();
    let width_px = (quad_rect.width * root_scale).round().max(1.0);
    let height_px = (quad_rect.height * root_scale).round().max(1.0);
    let snapped = Rect {
        x: left_px / root_scale,
        y: top_px / root_scale,
        width: width_px / root_scale,
        height: height_px / root_scale,
    };

    *rect = snapped;
    *quad = rect_to_quad(snapped);
}

fn nearest_image_device_quad(
    sampling: ImageSampling,
    quad: [[f32; 2]; 4],
    root_scale: f32,
) -> Option<[[f32; 2]; 4]> {
    if sampling != ImageSampling::Nearest || !root_scale.is_finite() || root_scale <= 0.0 {
        return None;
    }

    let rect = axis_aligned_quad_rect(quad)?;
    let left_px = (rect.x * root_scale).round();
    let top_px = (rect.y * root_scale).round();
    let width_px = (rect.width * root_scale).round().max(1.0);
    let height_px = (rect.height * root_scale).round().max(1.0);
    let right_px = left_px + width_px;
    let bottom_px = top_px + height_px;
    Some([
        [left_px, top_px],
        [right_px, top_px],
        [left_px, bottom_px],
        [right_px, bottom_px],
    ])
}

fn source_axis_uv(start: f32, extent: f32, image_extent: f32) -> Option<(f32, f32, f32, f32)> {
    if !start.is_finite()
        || !extent.is_finite()
        || !image_extent.is_finite()
        || extent == 0.0
        || image_extent <= 0.0
    {
        return None;
    }

    let end = start + extent;
    let edge_min = start.min(end).clamp(0.0, image_extent);
    let edge_max = start.max(end).clamp(0.0, image_extent);
    if edge_max <= edge_min {
        return None;
    }

    let center_min = edge_min + 0.5;
    let center_max = edge_max - 0.5;
    let (bound_min, bound_max) = if center_min <= center_max {
        (center_min, center_max)
    } else {
        let center = (edge_min + edge_max) * 0.5;
        (center, center)
    };

    Some((
        edge_min / image_extent,
        edge_max / image_extent,
        bound_min / image_extent,
        bound_max / image_extent,
    ))
}

pub(super) fn apply_filter_to_bitmap(
    image: &ImageBitmap,
    filter: &ColorFilter,
) -> Result<ImageBitmap, String> {
    let pixel_count = image.width() as usize * image.height() as usize;
    let mut filtered = Vec::with_capacity(pixel_count * 4);
    for index in 0..pixel_count {
        let pixel = image.rgba8_pixel(index);
        let rgba = [
            pixel[0] as f32 / 255.0,
            pixel[1] as f32 / 255.0,
            pixel[2] as f32 / 255.0,
            pixel[3] as f32 / 255.0,
        ];
        let out = filter.apply_rgba(rgba);
        filtered.push((out[0].clamp(0.0, 1.0) * 255.0).round() as u8);
        filtered.push((out[1].clamp(0.0, 1.0) * 255.0).round() as u8);
        filtered.push((out[2].clamp(0.0, 1.0) * 255.0).round() as u8);
        filtered.push((out[3].clamp(0.0, 1.0) * 255.0).round() as u8);
    }
    ImageBitmap::from_rgba8(image.width(), image.height(), filtered)
        .map_err(|error| format!("failed to build filtered bitmap: {error}"))
}

/// How a text raster samples its texels under a segment transform: as it
/// asks on the pixel grid, and filtered once a transform turns it off the
/// grid, where no texel lands on a pixel for nearest sampling to keep.
pub(super) fn sampling_under(
    sampling: ImageSampling,
    transform: SegmentTransform,
) -> ImageSampling {
    if transform.is_identity() {
        sampling
    } else {
        ImageSampling::Linear
    }
}

pub(super) fn create_image_samplers(device: &wgpu::Device) -> [wgpu::Sampler; 2] {
    [ImageSampling::Nearest, ImageSampling::Linear]
        .map(|mode| device.create_sampler(&image_sampler_descriptor(mode)))
}

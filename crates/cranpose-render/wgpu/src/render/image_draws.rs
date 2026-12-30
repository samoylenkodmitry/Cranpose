use std::ops::Range;

use bytemuck::{Pod, Zeroable};
use cranpose_ui_graphics::{
    BlendMode, ColorFilter, ImageBitmap, ImageSampling, Point, Rect, float::is_finite_positive,
};

use super::{
    DrawSpace, FixedPipeline, FrameCommandRecorder, ImageTextures, PassDepth, PassFrame,
    TargetRect, ViewportUniformParams, blend_state_for_mode, bounded_scissor, confined_scissor,
    create_render_pipeline_logged, frame_uploads::FrameUploads, scissor_rect_for_layer,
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
    // Each vertex of a rounded image reads the image's clip beside it.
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

// The image draws a pass collects: their quads' vertices and indices, their
// commands, and beside each vertex up to the last rounded image's its clip.
#[derive(Default)]
pub(crate) struct ImageBatch {
    pub(crate) vertices: FrameScratch<Vertex>,
    pub(crate) indices: FrameScratch<QuadIndices>,
    pub(crate) clips: FrameScratch<DeviceRoundedClip>,
    pub(crate) cmds: FrameScratch<ImageDrawCmd>,
}

impl ImageBatch {
    pub(crate) fn clear(&mut self) {
        self.vertices.clear();
        self.indices.clear();
        self.clips.clear();
        self.cmds.clear();
    }

    pub(crate) fn end_frame(&mut self) {
        self.vertices.end_frame();
        self.indices.end_frame();
        self.clips.end_frame();
        self.cmds.end_frame();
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
        let device_quad = geometry.device_quad(root_scale);
        let image = textures.binding(prepared_image, geometry.sampling, upload)?;
        let clip = DeviceRoundedClip::of(image_draw, root_scale);
        if let Some(clip) = clip {
            self.clips
                .resize(self.vertices.len(), DeviceRoundedClip::zeroed());
            self.clips.extend([clip; 4]);
        }
        let quad = (device_quad, tint, &uv_rect);
        self.push_quad(quad, (scissor, viewport), (image, clip.is_some()));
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
            if sampling == ImageSampling::Nearest && is_finite_positive(root_scale) {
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
        let quad = (device_quad, [1.0, 1.0, 1.0, 1.0], &uv_rect);
        self.push_quad(quad, (scissor, viewport), (image, false));
        Ok(())
    }

    fn push_quad(
        &mut self,
        (device_quad, tint, uv_rect): ([[f32; 2]; 4], [f32; 4], &ImageUvRect),
        (scissor, viewport): (TargetRect, ViewportUniformParams),
        (image, rounded): (ImageBinding, bool),
    ) {
        push_image_quad(
            (&mut self.vertices, &mut self.indices),
            device_quad,
            tint,
            uv_rect,
        );
        self.cmds.push(ImageDrawCmd {
            scissor,
            cut: !quad_within(device_quad, scissor, viewport),
            image,
            rounded,
        });
    }

    // Brings the draws of `range` that can share one together. No two of them
    // may share a pixel.
    pub(crate) fn group_textures(&mut self, range: Range<usize>) {
        let cmds = &mut self.cmds[range.clone()];
        let quads = &mut self.indices[range];
        let mut repeats = cmds.iter().filter(|cmd| cmd.image.repeats).count();
        let mut place = 0;
        while repeats > 0 && place < cmds.len() {
            let mut end = place + 1;
            for at in place + 1..cmds.len() {
                if cmds[place].joins(&cmds[at]) {
                    cmds.swap(end, at);
                    quads.swap(end, at);
                    end += 1;
                    repeats = repeats.saturating_sub(1);
                }
            }
            place = end;
        }
    }
}

// Whether no pixel of `quad` lies outside `scissor`. A quad colours the
// pixels whose centre it covers, so its edges may pass the scissor's by less
// than half a pixel.
fn quad_within(
    quad: [[f32; 2]; 4],
    (x, y, width, height): TargetRect,
    viewport: ViewportUniformParams,
) -> bool {
    const SLACK: f32 = 0.25;
    let [left, top] = [x as f32 - SLACK, y as f32 - SLACK];
    let [right, bottom] = [(x + width) as f32 + SLACK, (y + height) as f32 + SLACK];
    viewport.transform.is_identity()
        && quad.iter().all(|&[across, down]| {
            let [across, down] = [across - viewport.offset[0], down - viewport.offset[1]];
            across >= left && across <= right && down >= top && down <= bottom
        })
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
            repeats: false,
        }
    }
}

/// What an image's draw binds: its texture's bind group for the draw's
/// sampling, which keeps the texture alive whatever the cache evicts before
/// the pass is drawn, and whether the texture is an alpha mask.
pub(crate) struct ImageBinding {
    pub(super) bind_group: wgpu::BindGroup,
    pub(super) alpha_mask: bool,
    // Whether an earlier draw of the frame binds the image too.
    pub(super) repeats: bool,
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

// Its quad has the command's place among the quads of the batch.
pub(crate) struct ImageDrawCmd {
    scissor: TargetRect,
    // Whether the quad has pixels outside the scissor.
    cut: bool,
    image: ImageBinding,
    // Whether the image takes the coverage of a rounded clip in place.
    rounded: bool,
}

impl ImageDrawCmd {
    /// Target pixels the draw can touch: its scissor.
    pub(crate) fn bounds(&self) -> TargetRect {
        self.scissor
    }

    pub(super) fn variant(&self, depth: PassDepth) -> ImageVariant {
        ImageVariant {
            depth,
            alpha_mask: self.image.alpha_mask,
            rounded: self.rounded,
        }
    }

    // Whether one draw can hold both images: they share a texture and a
    // pipeline, and neither needs a scissor of its own.
    fn joins(&self, other: &Self) -> bool {
        !self.cut
            && !other.cut
            && self.rounded == other.rounded
            && self.image.bind_group == other.image.bind_group
    }
}

// Images in a row that take one draw.
pub(super) struct ImageRun<'a> {
    pub(super) indices: Range<u32>,
    pub(super) scissor: TargetRect,
    pub(super) bind_group: &'a wgpu::BindGroup,
    pub(super) variant: ImageVariant,
}

// The draws of the images `range` of `cmds` within `bound`, or within the
// whole target.
pub(super) fn image_runs(
    cmds: &[ImageDrawCmd],
    mut range: Range<usize>,
    frame: PassFrame,
    bound: Option<TargetRect>,
) -> impl Iterator<Item = ImageRun<'_>> {
    std::iter::from_fn(move || {
        let (first, scissor) = range
            .by_ref()
            .find_map(|at| Some((at, bounded_scissor(cmds[at].scissor, bound)?)))?;
        let cmd = &cmds[first];
        while cmds[range.clone()]
            .first()
            .is_some_and(|next| cmd.joins(next))
        {
            range.start += 1;
        }
        let [start, end] = [first, range.start].map(|quad| (quad * QUAD_INDICES) as u32);
        Some(ImageRun {
            indices: start..end,
            scissor: if cmd.cut {
                scissor
            } else {
                frame.scissor(bound)
            },
            bind_group: &cmd.image.bind_group,
            variant: cmd.variant(frame.depth),
        })
    })
}

/// Moves image quads and the rounded clips they take by `shift` (see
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
        let scissor = confined_scissor(Some(cmd.scissor), slot);
        cmd.cut |= scissor != cmd.scissor;
        cmd.scissor = scissor;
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
    /// The rounded clips the pass's images take in place, one a vertex.
    pub(super) clips: Option<BufferUpload>,
}

impl ImageSlot {
    /// Uploads a pass's image and glyph quads into the frame's buffers.
    pub(crate) fn upload<C: FrameCommandRecorder>(
        recorder: &mut C,
        device: &wgpu::Device,
        vertices: &[Vertex],
        indices: &[QuadIndices],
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

const QUAD_INDICES: usize = 6;

// The two triangles of an image quad.
type QuadIndices = [u32; QUAD_INDICES];

// Appends an image quad over `device_quad` and its two triangles.
fn push_image_quad(
    (vertices, indices): (&mut Vec<Vertex>, &mut Vec<QuadIndices>),
    device_quad: [[f32; 2]; 4],
    color: [f32; 4],
    uv_rect: &ImageUvRect,
) {
    let base_vertex = vertices.len() as u32;
    indices.push([0, 1, 2, 2, 1, 3].map(|corner| base_vertex + corner));
    let corners = [
        [uv_rect.min[0], uv_rect.min[1]],
        [uv_rect.max[0], uv_rect.min[1]],
        [uv_rect.min[0], uv_rect.max[1]],
        [uv_rect.max[0], uv_rect.max[1]],
    ];
    vertices.extend(
        device_quad
            .into_iter()
            .zip(corners)
            .map(|(position, uv)| Vertex {
                position,
                color,
                uv,
                uv_bounds: uv_rect.sample_bounds,
            }),
    );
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
    if sampling != ImageSampling::Nearest || !is_finite_positive(root_scale) {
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
    if sampling != ImageSampling::Nearest || !is_finite_positive(root_scale) {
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
        || extent == 0.0
        || !is_finite_positive(image_extent)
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

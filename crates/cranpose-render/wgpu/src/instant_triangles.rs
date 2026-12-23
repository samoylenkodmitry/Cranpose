// Draws whose own pipeline still compiles, through one pipeline of textured
// triangles the renderer builds as it starts: #1947's instant tier.
//
// A pipeline takes 80 to 760 ms to compile on a Mali-G31 (Mi TV Stick) and
// 20 to 210 ms on a Mali-G76, most of it a cost every program pays however
// short, and a fresh install's first screen draws with about fifteen. So the
// renderer queues two programs as it starts, ahead of every other: the
// fallback triangles of shapes (`crate::mesh_fallback`) and this one, which
// shades triangles of image vertices with a texture; its twin for passes
// with a depth buffer builds before passes start laying interiors first.
// Images draw their own vertices through it; turned glyphs, shadows and
// layer composites lay triangles here while their pipelines compile. It
// draws what theirs draw, except that a rounded clip cuts as its scissor, a
// shadow's falloff runs straight from its edge to its umbra, and a tilted
// layer's texels follow its corners without perspective. `Src` pipelines
// and `DstOut` pipelines reuse the same shader. They queue only on a miss
// or from first-screen records. Shared glyph quads reuse the source-over
// stand-in until their atlas pipeline lands. The next frame replaces each
// stand-in with the real pipeline.

use std::ops::Range;

use cranpose_render_common::layer_shadow::ShadowRRect;
use cranpose_ui_graphics::BlendMode;

use crate::{
    draw_pass::TrackedPass,
    frame_graph::BufferUpload,
    offscreen::OffscreenTarget,
    render::{GlyphKind, GlyphQuads, GlyphQuadsSet, Vertex},
};

// Blend mode slot and pending pipeline returned for layer composite stand-ins.
pub(crate) type LayerStandIn = (InstantBlend, crate::pending_pipelines::PendingPipeline);

// Blend mode slot shared by the pipelines of images, instant draws and
// fallback triangles.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum InstantBlend {
    SrcOver,
    Src,
    DstOut,
}

impl InstantBlend {
    pub(crate) const ALL: [Self; 3] = [Self::SrcOver, Self::Src, Self::DstOut];

    pub(crate) fn of(mode: BlendMode) -> Self {
        match mode {
            BlendMode::Src => Self::Src,
            BlendMode::DstOut => Self::DstOut,
            _ => Self::SrcOver,
        }
    }

    pub(crate) fn index(self) -> usize {
        self as usize
    }

    pub(crate) fn blend_state(self) -> wgpu::BlendState {
        match self {
            Self::SrcOver => wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING,
            Self::Src => wgpu::BlendState::REPLACE,
            Self::DstOut => crate::render::blend_state_for_mode(BlendMode::DstOut),
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn matches_first_screen(self, entry: &str) -> bool {
        let tag = match self {
            Self::SrcOver => "src-over",
            Self::Src => "src",
            Self::DstOut => "dst-out",
        };
        ["image/", "effect/blit-", "effect/projective-"]
            .into_iter()
            .any(|prefix| has_blend_tag(entry, prefix, tag))
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn has_blend_tag(entry: &str, prefix: &str, tag: &str) -> bool {
    entry.strip_prefix(prefix).is_some_and(|rest| {
        !(tag == "src" && rest.starts_with("src-over"))
            && rest.strip_prefix(tag).is_some_and(|tail| {
                tail.is_empty() || tail.starts_with('/') || tail.starts_with('-')
            })
    })
}

// How the instant fragment reads a draw's texture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum InstantTexels {
    // A straight colour premultiplied by alpha in the fragment stage.
    Straight,
    // An alpha mask whose red channel scales the vertex colour, premultiplied.
    Coverage,
    // A sampled colour written without extra alpha premultiplication.
    Premultiplied,
    // No texel: the vertex colour alone, as a shadow's.
    Solid,
    // An alpha mask written straight without premultiplying RGB (for `Src`).
    CoverageStraight,
}

// The instant pipelines and what their draws bind beside their own. On wasm32
// only WebGPU allocates them (once background compilation begins); WebGL2 stays
// untouched.
mod pipelines {
    use std::{
        borrow::Cow,
        sync::{Arc, OnceLock},
    };

    use super::{InstantBlend, InstantStandIn, InstantTexels};
    use crate::{
        fixed_pipeline::{FixedPipeline, FixedPipelineJob},
        render::{PassDepth, Vertex},
        shared_shader::{ShaderCode, SharedShader},
    };

    const INSTANT_FS_WGSL: &str = r"
    // Mode values: 0 = straight premultiplied; 1 = mask premultiplied;
    // 2 = sampled unscaled; 3 = solid vertex colour; 4 = mask unscaled.
    @group(2) @binding(0)
    var<uniform> instant_texels: vec4<u32>;

    @fragment
    fn instant_fs_main(input: VertexOutput) -> @location(0) vec4<f32> {
        let mode = instant_texels.x;
        let uv = clamp(input.uv, input.uv_bounds.xy, input.uv_bounds.zw);
        let sampled = textureSampleLevel(image_texture, image_sampler, uv, 0.0);
        var texel = select(sampled, vec4<f32>(1.0, 1.0, 1.0, sampled.r), (mode == 1u) | (mode == 4u));
        texel = select(texel, vec4<f32>(1.0), mode == 3u);
        let color = texel * input.color;
        return vec4<f32>(color.rgb * select(color.a, 1.0, (mode == 2u) | (mode == 4u)), color.a);
    }
    ";

    fn instant_wgsl() -> Cow<'static, str> {
        Cow::Owned(format!(
            "{}{INSTANT_FS_WGSL}",
            cranpose_ui_graphics::framework_shaders::IMAGE_WGSL
        ))
    }

    const INSTANT: ShaderCode = ShaderCode::wgsl(instant_wgsl);

    const INSTANT_PIPELINES: [&str; 6] = [
        "instant",
        "instant/depth",
        "instant/src",
        "instant/src/depth",
        "instant/dst-out",
        "instant/dst-out/depth",
    ];

    const TEXELS: [InstantTexels; 5] = [
        InstantTexels::Straight,
        InstantTexels::Coverage,
        InstantTexels::Premultiplied,
        InstantTexels::Solid,
        InstantTexels::CoverageStraight,
    ];

    fn slot(depth: PassDepth, blend: InstantBlend) -> usize {
        blend.index() * 2 + depth.index()
    }

    pub(crate) struct InstantBindings {
        texels: [wgpu::BindGroup; 5],
        untextured: wgpu::BindGroup,
    }

    // The instant pipelines across depth and blend modes, sharing one shader
    // module and texel bind groups prepared off-frame inside `job()` so
    // readiness queries and `stand_in()` stay strictly read-only.
    pub(crate) struct InstantPipelines {
        pipelines: [FixedPipeline; 6],
        shader: SharedShader,
        texels_layout: wgpu::BindGroupLayout,
        texture_layout: wgpu::BindGroupLayout,
        bindings: Arc<OnceLock<InstantBindings>>,
    }

    fn create_bindings(
        device: &wgpu::Device,
        texels_layout: &wgpu::BindGroupLayout,
        texture_layout: &wgpu::BindGroupLayout,
    ) -> InstantBindings {
        let texels = TEXELS.map(|texels| {
            let buffer = crate::frame_graph::create_filled_buffer(
                device,
                crate::frame_graph::UploadMode::Copied,
                "Instant Texels Buffer",
                wgpu::BufferUsages::UNIFORM,
                bytemuck::bytes_of(&[texels as u32, 0, 0, 0]),
            );
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Instant Texels Bind Group"),
                layout: texels_layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: buffer.as_entire_binding(),
                }],
            })
        });
        let pixel = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Instant Untextured Pixel"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            texture_binding_view_dimension: None,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let untextured = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Instant Untextured Bind Group"),
            layout: texture_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(
                        &pixel.create_view(&wgpu::TextureViewDescriptor::default()),
                    ),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(
                        &device.create_sampler(&wgpu::SamplerDescriptor::default()),
                    ),
                },
            ],
        });
        InstantBindings { texels, untextured }
    }

    impl InstantPipelines {
        pub(crate) fn for_backend(
            device: &wgpu::Device,
            backend: wgpu::Backend,
            layouts: (&wgpu::BindGroupLayout, &wgpu::BindGroupLayout),
            #[cfg(not(target_arch = "wasm32"))] shared: (
                &crate::shared_device_pipelines::SharedDevicePipelines,
                wgpu::TextureFormat,
            ),
        ) -> Option<Self> {
            #[cfg(target_arch = "wasm32")]
            if backend != wgpu::Backend::BrowserWebGpu {
                let _ = (device, layouts);
                return None;
            }
            Some(Self::new(
                device,
                backend,
                layouts,
                #[cfg(not(target_arch = "wasm32"))]
                shared,
            ))
        }

        // `layouts` are the viewport uniform's and the image texture's, which
        // the instant draws share with the image pipelines.
        fn new(
            device: &wgpu::Device,
            backend: wgpu::Backend,
            (uniform, texture): (&wgpu::BindGroupLayout, &wgpu::BindGroupLayout),
            #[cfg(not(target_arch = "wasm32"))] (shared, format): (
                &crate::shared_device_pipelines::SharedDevicePipelines,
                wgpu::TextureFormat,
            ),
        ) -> Self {
            let texels_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("Instant Texels Bind Group Layout"),
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: wgpu::BufferSize::new(16),
                    },
                    count: None,
                }],
            });
            #[cfg(not(target_arch = "wasm32"))]
            let pipelines =
                INSTANT_PIPELINES.map(|label| FixedPipeline::shared(shared, format, label));
            #[cfg(target_arch = "wasm32")]
            let pipelines = INSTANT_PIPELINES.map(FixedPipeline::new);
            #[cfg(not(target_arch = "wasm32"))]
            let bindings = shared.instant_bindings();
            #[cfg(target_arch = "wasm32")]
            let bindings = Arc::new(OnceLock::new());
            Self {
                pipelines,
                shader: SharedShader::new(
                    device,
                    backend,
                    "Instant Shader",
                    INSTANT,
                    &[Some(uniform), Some(texture), Some(&texels_layout)],
                ),
                texels_layout,
                texture_layout: texture.clone(),
                bindings,
            }
        }

        pub(crate) fn pipeline(&self, depth: PassDepth, blend: InstantBlend) -> &FixedPipeline {
            &self.pipelines[slot(depth, blend)]
        }

        // Read-only readiness check: never allocates GPU bindings.
        pub(crate) fn is_ready(&self, depth: PassDepth, blend: InstantBlend) -> bool {
            self.pipeline(depth, blend).built().is_some() && self.bindings.get().is_some()
        }

        // What a draw needs to stand in for its own pipeline once built.
        pub(crate) fn stand_in(
            &self,
            depth: PassDepth,
            blend: InstantBlend,
        ) -> Option<InstantStandIn<'_>> {
            let pipeline = self.pipeline(depth, blend).built()?;
            let bindings = self.bindings.get()?;
            Some(InstantStandIn {
                pipeline,
                texels: &bindings.texels,
                untextured: &bindings.untextured,
            })
        }

        // Builds the instant pipeline for `format` at `(depth, blend)`.
        // Prepares shared bindings before publishing so `stand_in` stays read-only.
        pub(crate) fn job(
            &self,
            device: &Arc<wgpu::Device>,
            cache: Option<wgpu::PipelineCache>,
            format: wgpu::TextureFormat,
            (depth, blend): (PassDepth, InstantBlend),
        ) -> FixedPipelineJob {
            let device = Arc::clone(device);
            let shader = self.shader.clone();
            let texels_layout = self.texels_layout.clone();
            let texture_layout = self.texture_layout.clone();
            let bindings = Arc::clone(&self.bindings);
            Box::new(move || {
                let _: &InstantBindings = bindings
                    .get_or_init(|| create_bindings(&device, &texels_layout, &texture_layout));
                let stages = shader.stages(("image_vs_main", "instant_fs_main"), &[]);
                crate::render::create_render_pipeline_logged(
                    &device,
                    cache.as_ref(),
                    INSTANT_PIPELINES[slot(depth, blend)],
                    wgpu::RenderPipelineDescriptor {
                        label: Some("Instant Pipeline"),
                        layout: Some(shader.layout()),
                        vertex: stages.vertex_state(&[Some(Vertex::desc())]),
                        fragment: Some(stages.fragment_state(&[Some(wgpu::ColorTargetState {
                            format,
                            blend: Some(blend.blend_state()),
                            write_mask: wgpu::ColorWrites::ALL,
                        })])),
                        primitive: wgpu::PrimitiveState::default(),
                        depth_stencil: depth.overlay_state(),
                        multisample: wgpu::MultisampleState::default(),
                        multiview_mask: None,
                        cache: None,
                    },
                )
            })
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) use pipelines::InstantBindings;
pub(crate) use pipelines::InstantPipelines;

// The built instant pipeline and what its draws bind beside their own.
#[derive(Clone, Copy)]
pub(crate) struct InstantStandIn<'a> {
    pipeline: &'a wgpu::RenderPipeline,
    texels: &'a [wgpu::BindGroup; 5],
    untextured: &'a wgpu::BindGroup,
}

impl InstantStandIn<'_> {
    // Sets the pipeline and how it reads the texture bound at group 1; the
    // viewport at group 0 and the texture are the draw's own.
    pub(crate) fn bind(self, pass: &mut TrackedPass<'_, '_>, texels: InstantTexels) {
        pass.set_pipeline(self.pipeline);
        pass.set_bind_group(2, &self.texels[texels as usize], &[]);
    }

    // Draws `indices` of the pass's instant triangles, under the viewport
    // bound at group 0, with `texture`, or with none.
    pub(crate) fn draw(
        self,
        pass: &mut TrackedPass<'_, '_>,
        buffers: &InstantBuffers,
        (texture, texels): (Option<&wgpu::BindGroup>, InstantTexels),
        indices: Range<u32>,
    ) {
        self.bind(pass, texels);
        pass.set_bind_group(1, texture.unwrap_or(self.untextured), &[]);
        pass.set_vertex_buffer(0, buffers.vertices.slice());
        pass.set_index_buffer(buffers.indices.slice(), wgpu::IndexFormat::Uint32);
        pass.draw_indexed(indices, 0, 0..1);
    }
}

// The triangles a pass lays for the instant pipeline: image vertices in the
// space of the viewport each draw binds, and their indices.
#[derive(Default)]
pub(crate) struct InstantTriangles {
    vertices: Vec<Vertex>,
    indices: Vec<u32>,
    // First index offset for plain and turned glyphs (six indices per quad).
    glyphs: [Option<u32>; 2],
    // The glyph quads whose draws take the laid glyphs, decided as they were
    // laid: a pipeline that lands while the pass encodes waits for the next.
    stood_in: GlyphQuadsSet,
    // The lines of a shadow part's grid across and down.
    grid: (Vec<f32>, Vec<f32>),
    // Whether a pass of the frame laid any.
    laid: bool,
}

// The pass's instant triangles on the GPU, plus glyph slice offsets per kind
// and the glyph quads that draw them.
pub(crate) struct InstantBuffers {
    vertices: BufferUpload,
    indices: BufferUpload,
    glyphs: [Option<u32>; 2],
    stood_in: GlyphQuadsSet,
}

impl InstantBuffers {
    // The pass's laid glyphs for `kind`, when present.
    pub(crate) fn glyphs<'a>(
        &'a self,
        kind: GlyphKind,
        stand_in: InstantStandIn<'a>,
    ) -> Option<InstantGlyphs<'a>> {
        Some(InstantGlyphs {
            stand_in,
            buffers: self,
            first: self.glyphs[kind.index()]?,
        })
    }
}

// Instant triangles drawn until a batch's dedicated pipeline compiles.
pub(crate) struct InstantDraw {
    pub(crate) blend: InstantBlend,
    pub(crate) texels: InstantTexels,
    pub(crate) uniform_slot: usize,
    pub(crate) indices: Range<u32>,
    pub(crate) scissor: Option<(u32, u32, u32, u32)>,
    pub(crate) waiting: crate::pending_pipelines::PendingPipeline,
}

impl InstantDraw {
    // A layer's surface composited via a caller-supplied texture bind group.
    pub(crate) fn layer(
        uniform_slot: usize,
        blend: InstantBlend,
        indices: Range<u32>,
        scissor: Option<(u32, u32, u32, u32)>,
        waiting: crate::pending_pipelines::PendingPipeline,
    ) -> Self {
        Self {
            blend,
            texels: InstantTexels::Premultiplied,
            uniform_slot,
            indices,
            scissor,
            waiting,
        }
    }

    // Shadows, which shade with their colour alone.
    pub(crate) fn shadows(
        uniform_slot: usize,
        indices: Range<u32>,
        scissor: Option<(u32, u32, u32, u32)>,
        waiting: crate::pending_pipelines::PendingPipeline,
    ) -> Self {
        Self {
            blend: InstantBlend::SrcOver,
            texels: InstantTexels::Solid,
            uniform_slot,
            indices,
            scissor,
            waiting,
        }
    }
}

// A pass's turned glyphs laid as instant triangles, for a pass whose turned
// glyph pipeline still compiles.
#[derive(Clone, Copy)]
pub(crate) struct InstantGlyphs<'a> {
    stand_in: InstantStandIn<'a>,
    buffers: &'a InstantBuffers,
    first: u32,
}

impl InstantGlyphs<'_> {
    // Whether draws of `quads` take these glyphs.
    pub(crate) fn stand_in_for(self, quads: GlyphQuads) -> bool {
        self.buffers.stood_in.contains(quads)
    }

    // Draws the turned glyphs `glyphs` of the pass with the atlas bound at
    // group 1, under the viewport bound at group 0.
    pub(crate) fn draw(self, pass: &mut TrackedPass<'_, '_>, glyphs: Range<u32>) {
        self.stand_in.bind(pass, InstantTexels::Coverage);
        pass.set_vertex_buffer(0, self.buffers.vertices.slice());
        pass.set_index_buffer(self.buffers.indices.slice(), wgpu::IndexFormat::Uint32);
        pass.draw_indexed(
            self.first + glyphs.start * 6..self.first + glyphs.end * 6,
            0,
            0..1,
        );
    }
}

impl InstantTriangles {
    // Opens a frame. Triangles are laid only while pipelines compile, so the
    // storage left by a frame that laid none is freed: the first frames of a
    // launch lay a grid for every shadow on screen.
    pub(crate) fn begin_frame(&mut self) {
        if !std::mem::take(&mut self.laid) && self.indices.is_empty() {
            *self = Self::default();
        }
    }

    // Empties the triangles for the next pass of the frame.
    pub(crate) fn clear(&mut self) {
        self.laid |= !self.indices.is_empty();
        self.vertices.clear();
        self.indices.clear();
        self.glyphs = [None; 2];
        self.stood_in = GlyphQuadsSet::default();
    }

    // The pass's triangles in buffers of their own, dropped with the frame.
    // The frame's upload rings keep the largest frame they held while later
    // frames fill half of it, and these draw only in a launch's first frames:
    // the gauntlet's at tier 12 laid 0.5 MB in one frame.
    pub(crate) fn upload(&self, device: &wgpu::Device) -> Option<InstantBuffers> {
        let buffer = |label, contents: &[u8], usage| {
            let buffer = crate::frame_graph::create_filled_buffer(
                device,
                crate::frame_graph::UploadMode::Copied,
                label,
                usage,
                contents,
            );
            let len = buffer.size();
            BufferUpload {
                buffer,
                offset: 0,
                len,
            }
        };
        (!self.indices.is_empty()).then(|| InstantBuffers {
            glyphs: self.glyphs,
            stood_in: self.stood_in,
            vertices: buffer(
                "Instant Vertices",
                bytemuck::cast_slice(&self.vertices),
                wgpu::BufferUsages::VERTEX,
            ),
            indices: buffer(
                "Instant Indices",
                bytemuck::cast_slice(&self.indices),
                wgpu::BufferUsages::INDEX,
            ),
        })
    }

    fn quad(&mut self, corners: [Vertex; 4]) {
        let first = index(self.vertices.len());
        self.indices
            .extend([first, first + 1, first + 2, first + 2, first + 1, first + 3]);
        self.vertices.extend(corners);
    }

    // Lays the pass's glyphs of `kind`, each by its four corners, for the
    // draws of `stood_in` quads.
    pub(crate) fn lay_glyphs(
        &mut self,
        (kind, stood_in): (GlyphKind, GlyphQuadsSet),
        glyphs: impl Iterator<Item = [Vertex; 4]>,
    ) {
        self.glyphs[kind.index()] = Some(index(self.indices.len()));
        self.stood_in = self.stood_in.union(stood_in);
        for corners in glyphs {
            self.quad(corners);
        }
    }

    // Lays a layer's surface, `texels`, composited over `dest` (x, y, width
    // and height in the space of the viewport its draw binds) at `alpha`.
    pub(crate) fn lay_composite(
        &mut self,
        dest: (f32, f32, f32, f32),
        texels: LayerTexels,
        alpha: f32,
    ) -> Range<u32> {
        let start = index(self.indices.len());
        let (extent, uv_bounds) = (texels.extent(), texels.bounds());
        let (x, y, w, h) = dest;
        let corner = |right: bool, bottom: bool| Vertex {
            position: [
                x + if right { w } else { 0.0 },
                y + if bottom { h } else { 0.0 },
            ],
            color: [alpha; 4],
            uv: texels.uv([
                if right { extent[0] } else { 0.0 },
                if bottom { extent[1] } else { 0.0 },
            ]),
            uv_bounds,
        };
        self.quad([
            corner(false, false),
            corner(true, false),
            corner(false, true),
            corner(true, true),
        ]);
        start..index(self.indices.len())
    }

    // Lays a tilted layer's surface, `texels`, at `alpha`: the triangle
    // strip `strip`, whose points `inverse` maps back to the surface's
    // texels. The texels follow the strip's corners without perspective.
    pub(crate) fn lay_projective(
        &mut self,
        strip: &[[f32; 2]],
        (inverse, texels): ([[f32; 3]; 3], LayerTexels),
        alpha: f32,
    ) -> Range<u32> {
        let start = index(self.indices.len());
        let uv_bounds = texels.bounds();
        let first = index(self.vertices.len());
        self.vertices.extend(strip.iter().map(|&[x, y]| {
            let row = |row: [f32; 3]| row[0] * x + row[1] * y + row[2];
            let w = row(inverse[2]);
            let w = if w.abs() > f32::EPSILON {
                w
            } else {
                f32::EPSILON
            };
            Vertex {
                position: [x, y],
                color: [alpha; 4],
                uv: texels.uv([row(inverse[0]) / w, row(inverse[1]) / w]),
                uv_bounds,
            }
        }));
        for corner in 0..index(strip.len()).saturating_sub(2) {
            self.indices
                .extend([first + corner, first + corner + 1, first + corner + 2]);
        }
        start..index(self.indices.len())
    }

    // Lays the shadow parts `parts` gives, each a rect of the shadow it
    // falls in and that shadow's colour: a grid over the rect (see
    // `grid_lines`), each corner taking the shadow's coverage there.
    pub(crate) fn lay_shadows(
        &mut self,
        parts: impl Iterator<Item = ([f32; 4], ShadowRRect, [f32; 4])>,
    ) -> Range<u32> {
        let start = index(self.indices.len());
        let Self {
            vertices,
            indices,
            grid: (xs, ys),
            ..
        } = self;
        for (rect, shadow, color) in parts {
            let bounds = shadow.bounds;
            let hole = shadow.hole.map_or(-1.0, |hole| hole.inset);
            grid_lines(
                xs,
                (rect[0], rect[2]),
                (bounds.x, bounds.x + bounds.width),
                (shadow.umbra_inset, hole),
            );
            grid_lines(
                ys,
                (rect[1], rect[3]),
                (bounds.y, bounds.y + bounds.height),
                (shadow.umbra_inset, hole),
            );
            let first = index(vertices.len());
            for &y in ys.iter() {
                for &x in xs.iter() {
                    let coverage = shadow.coverage(x, y);
                    vertices.push(Vertex {
                        position: [x, y],
                        color: [color[0], color[1], color[2], color[3] * coverage],
                        uv: [0.0; 2],
                        uv_bounds: [0.0; 4],
                    });
                }
            }
            let row = index(xs.len());
            for line in 0..index(ys.len()).saturating_sub(1) {
                for column in 0..row.saturating_sub(1) {
                    let corner = first + line * row + column;
                    indices.extend([
                        corner,
                        corner + 1,
                        corner + row,
                        corner + row,
                        corner + 1,
                        corner + row + 1,
                    ]);
                }
            }
        }
        start..index(indices.len())
    }
}

// The texels a layer's composite reads: its surface's texture, and the
// region of it that holds the layer, or none when the layer has all of it.
#[derive(Clone, Copy)]
pub(crate) struct LayerTexels {
    size: [f32; 2],
    region: Option<(f32, f32, f32, f32)>,
}

impl LayerTexels {
    pub(crate) fn new(surface: &OffscreenTarget, region: Option<(f32, f32, f32, f32)>) -> Self {
        Self {
            size: [surface.width as f32, surface.height as f32],
            region,
        }
    }

    // The region's width and height in texels.
    fn extent(self) -> [f32; 2] {
        self.region
            .map_or(self.size, |(_, _, width, height)| [width, height])
    }

    // Where the region's texel `[x, y]` is in the texture.
    fn uv(self, [x, y]: [f32; 2]) -> [f32; 2] {
        let (left, top) = self
            .region
            .map_or((0.0, 0.0), |(left, top, _, _)| (left, top));
        [(left + x) / self.size[0], (top + y) / self.size[1]]
    }

    // The bounds a draw of the region samples within: its texel centres, as
    // a texture of its own would clamp to its edge, or the whole texture.
    fn bounds(self) -> [f32; 4] {
        let [width, height] = self.size;
        self.region.map_or([0.0, 0.0, 1.0, 1.0], |(x, y, w, h)| {
            [
                (x + 0.5) / width,
                (y + 0.5) / height,
                (x + w - 0.5) / width,
                (y + h - 0.5) / height,
            ]
        })
    }
}

// A count of vertices or indices as an index: a pass lays far fewer than
// `u32::MAX`.
fn index(count: usize) -> u32 {
    u32::try_from(count).unwrap_or(u32::MAX)
}

// The grid lines across `span` of a shadow part that spans `edges` of its
// shadow: the span's ends, and the lines within it at the edges, at the
// umbra, `umbra` in from them, and at the hole, `hole` in when it has one.
// Each falloff runs straight between edge and umbra: on a card's elevation
// shadow within 4 levels of the shadow pipeline's curve, where four steps
// across it took five times the vertices.
fn grid_lines(
    lines: &mut Vec<f32>,
    span: (f32, f32),
    edges: (f32, f32),
    (umbra, hole): (f32, f32),
) {
    lines.clear();
    lines.extend([span.0, span.1]);
    lines.extend([edges.0, edges.0 + umbra, edges.1 - umbra, edges.1]);
    if hole >= 0.0 {
        lines.extend([edges.0 + hole, edges.1 - hole]);
    }
    lines.retain(|&line| line >= span.0 && line <= span.1);
    cranpose_ui_graphics::shared_sort::sort_by(lines, f32::total_cmp);
    lines.dedup();
}

//! Elevation shadows drawn straight into a pass. Each pass of a layer's
//! shadow is Skia's round rect shadow, which the fragment stage evaluates at
//! every pixel it covers, so a shadow takes no surface, blur or composite.

use bytemuck::{Pod, Zeroable};
use cranpose_render_common::layer_shadow::{ShadowHole, ShadowRRect, ShadowTurn};
use cranpose_ui_graphics::{BlendMode, Rect};

use crate::{
    geometry::{SegmentTransform, canonicalize_device_coordinate, snap_delta_for_anchor},
    render::{PassDepth, blend_state_for_mode, create_render_pipeline_logged},
    scene::RRectShadowDraw,
    shared_shader::SharedShader,
};

/// Four corners per instance, drawn as a triangle strip.
pub(crate) const SHADOW_QUAD_CORNERS: u32 = 4;

/// One rect of a shadow pass the pipeline rasterizes, with the whole
/// shadow's parameters. See `rrect_shadow.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub(crate) struct ShadowInstance {
    draw: [f32; 4],
    bounds: [f32; 4],
    radii: [f32; 4],
    ramp: [f32; 4],
    color: [f32; 4],
    // Its place in the order of a pass with a depth buffer.
    pub(crate) place: f32,
}

// How the rect of an instance that tests no hole lies.
#[derive(Clone, Copy, PartialEq)]
enum RectLies {
    Upright,
    // Turned about the shadow's middle, as the shadow is.
    WithTheShadow,
}

// The last two numbers of an instance's ramp where its pixels test no hole:
// the turn of the shadow, its cosine moved below zero, where a hole has its
// radius, and farther when the instance's rect turns too. An instance has room
// for one of the two, as a turned shadow has no hole.
fn turn_ramp(turn: ShadowTurn, rect: RectLies) -> [f32; 2] {
    let below = match rect {
        RectLies::Upright => 3.0,
        RectLies::WithTheShadow => 6.0,
    };
    [turn.sin, turn.cos - below]
}

fn turn_of_ramp([sin, cos]: [f32; 2]) -> (ShadowTurn, RectLies) {
    let (below, rect) = if cos < -4.5 {
        (6.0, RectLies::WithTheShadow)
    } else {
        (3.0, RectLies::Upright)
    };
    let turn = ShadowTurn {
        cos: cos + below,
        sin,
    };
    (turn, rect)
}

impl ShadowInstance {
    const ATTRIBS: [wgpu::VertexAttribute; 6] = wgpu::vertex_attr_array![
        0 => Float32x4,
        1 => Float32x4,
        2 => Float32x4,
        3 => Float32x4,
        4 => Float32x4,
        5 => Float32,
    ];

    pub(crate) fn desc() -> wgpu::VertexBufferLayout<'static> {
        wgpu::VertexBufferLayout {
            array_stride: size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &Self::ATTRIBS,
        }
    }

    // Puts `instances` at one `place`.
    pub(crate) fn put(instances: &mut [Self], place: f32) {
        for instance in instances {
            instance.place = place;
        }
    }

    // The rect this instance covers, the shadow it is a part of and the
    // shadow's colour.
    pub(crate) fn part(&self) -> ([f32; 4], ShadowRRect, [f32; 4]) {
        let [left, top, right, bottom] = self.bounds;
        let [umbra_inset, distance_correction, last @ ..] = self.ramp;
        let (hole, (turn, rect)) = match last {
            [inset, radius] if radius >= 0.0 => (
                Some(ShadowHole { inset, radius }),
                (ShadowTurn::NONE, RectLies::Upright),
            ),
            turn => (None, turn_of_ramp(turn)),
        };
        let shadow = ShadowRRect {
            bounds: Rect {
                x: left,
                y: top,
                width: right - left,
                height: bottom - top,
            },
            radii: self.radii,
            umbra_inset,
            distance_correction,
            hole,
            turn,
        };
        let covered = match rect {
            RectLies::Upright => self.draw,
            RectLies::WithTheShadow => edges(shadow.covered()),
        };
        (covered, shadow, self.color)
    }
}

/// `draw`'s shadow in device pixels: moved by its anchor's snap, then scaled.
pub(crate) fn device_shadow(draw: &RRectShadowDraw, root_scale: f32) -> ShadowRRect {
    let snap = draw
        .snap_anchor
        .map_or_default(|anchor| snap_delta_for_anchor(anchor, root_scale));
    draw.shadow.translated(snap.x, snap.y).scaled(root_scale)
}

/// The logical rect `draw` may cover: the rect around it moved by its
/// anchor's snap, within its clip.
pub(crate) fn rrect_shadow_bounds(draw: &RRectShadowDraw, root_scale: f32) -> Option<Rect> {
    let snap = draw
        .snap_anchor
        .map_or_default(|anchor| snap_delta_for_anchor(anchor, root_scale));
    let bounds = draw.shadow.covered().translate(snap.x, snap.y);
    match draw.clip {
        Some(clip) => clip.translate(snap.x, snap.y).intersect(bounds),
        None => Some(bounds),
    }
}

/// The device rect `draw`'s clip lets it cover: the clip moved and scaled
/// as the shadow is, its edges pushed out to whole pixels as a scissor's.
pub(crate) fn device_clip(draw: &RRectShadowDraw, root_scale: f32) -> Option<[f32; 4]> {
    let snap = draw
        .snap_anchor
        .map_or_default(|anchor| snap_delta_for_anchor(anchor, root_scale));
    draw.clip.map(|clip| {
        let clip = clip.translate(snap.x, snap.y);
        let edge = |value: f32| canonicalize_device_coordinate(value * root_scale);
        [
            edge(clip.x).floor(),
            edge(clip.y).floor(),
            edge(clip.x + clip.width).ceil(),
            edge(clip.y + clip.height).ceil(),
        ]
    })
}

fn edges(rect: Rect) -> [f32; 4] {
    [rect.x, rect.y, rect.x + rect.width, rect.y + rect.height]
}

fn holds(outer: [f32; 4], inner: [f32; 4]) -> bool {
    outer[0] <= inner[0] && outer[1] <= inner[1] && outer[2] >= inner[2] && outer[3] >= inner[3]
}

fn intersect(a: [f32; 4], b: [f32; 4]) -> Option<[f32; 4]> {
    let cut = [
        a[0].max(b[0]),
        a[1].max(b[1]),
        a[2].min(b[2]),
        a[3].min(b[3]),
    ];
    (cut[0] < cut[2] && cut[1] < cut[3]).then_some(cut)
}

// Appends the instances `draw`'s shadow takes in the device pixels of a
// segment at `root_scale`, which `transform` places: the rects around a square
// hole, which leave it out whole, or one rect whose pixels test a round hole,
// each cut to the clip. Returns the rect that holds them all, or `None` where
// the clip leaves nothing.
pub(crate) fn append_shadow_instances(
    draw: &RRectShadowDraw,
    (root_scale, transform): (f32, SegmentTransform),
    instances: &mut Vec<ShadowInstance>,
) -> Option<[f32; 4]> {
    let shadow = device_shadow(draw, root_scale);
    let (bounds, covered) = (edges(shadow.bounds), edges(shadow.covered()));
    let clip = device_clip(draw, root_scale);
    let area = clip.map_or(Some(covered), |clip| intersect(covered, clip))?;
    let color = [
        draw.color.r(),
        draw.color.g(),
        draw.color.b(),
        draw.color.a(),
    ];
    let instance = |rect: [f32; 4], [hole_or_sine, radius_or_cosine]: [f32; 2]| ShadowInstance {
        draw: rect,
        bounds,
        radii: shadow.radii,
        ramp: [
            shadow.umbra_inset,
            shadow.distance_correction,
            hole_or_sine,
            radius_or_cosine,
        ],
        color,
        place: 0.0,
    };
    let whole = turn_ramp(shadow.turn, RectLies::Upright);
    match (shadow.hole, shadow.hole_rect()) {
        (Some(hole), Some(rect)) if hole.radius <= 0.0 => {
            let [left, top, right, bottom] = edges(rect);
            let across = [[bounds[0], bounds[2]]];
            let parts = [[bounds[0], left], [left, right], [right, bounds[2]]];
            // An edge that slants has to end at the same points for the rects
            // on both of its sides: else pixels between them stay empty.
            let columns = if transform.slants() {
                parts.as_slice()
            } else {
                across.as_slice()
            };
            let beside = [
                [bounds[0], top, left, bottom],
                [right, top, bounds[2], bottom],
            ];
            instances.extend(
                columns
                    .iter()
                    .flat_map(|&[from, to]| {
                        [[from, bounds[1], to, top], [from, bottom, to, bounds[3]]]
                    })
                    .chain(beside)
                    .filter_map(|band| intersect(band, area))
                    .map(|band| instance(band, whole)),
            );
        }
        (Some(hole), _) => instances.push(instance(area, [hole.inset, hole.radius])),
        // What the turned bounds leave empty of the rect around them takes no
        // pixels where no clip cuts that rect.
        (None, _)
            if shadow.turn != ShadowTurn::NONE && clip.is_none_or(|clip| holds(clip, covered)) =>
        {
            instances.push(instance(
                bounds,
                turn_ramp(shadow.turn, RectLies::WithTheShadow),
            ));
        }
        (None, _) => instances.push(instance(area, whole)),
    }
    Some(area)
}

/// The round rect shadow pipeline for a pass with a depth buffer or not.
pub(crate) fn create_rrect_shadow_pipeline(
    device: &wgpu::Device,
    cache: Option<&wgpu::PipelineCache>,
    surface_format: wgpu::TextureFormat,
    shader: &SharedShader,
    depth: PassDepth,
) -> wgpu::RenderPipeline {
    let stages = shader.stages(("rrect_shadow_vs_main", "rrect_shadow_fs_main"), &[]);
    create_render_pipeline_logged(
        device,
        cache,
        match depth {
            PassDepth::On => "rrect-shadow depth",
            PassDepth::Off => "rrect-shadow",
        },
        wgpu::RenderPipelineDescriptor {
            label: Some("Round Rect Shadow Pipeline"),
            layout: Some(shader.layout()),
            vertex: stages.vertex_state(&[Some(ShadowInstance::desc())]),
            fragment: Some(stages.fragment_state(&[Some(wgpu::ColorTargetState {
                format: surface_format,
                blend: Some(blend_state_for_mode(BlendMode::SrcOver)),
                write_mask: wgpu::ColorWrites::ALL,
            })])),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleStrip,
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

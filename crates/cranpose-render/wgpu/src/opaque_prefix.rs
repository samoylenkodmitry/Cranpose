use std::hash::{Hash, Hasher};

use cranpose_render_common::{
    graph::DrawCommandId,
    raster_cache::{LayerRasterCacheKey, RasterScale},
};
use cranpose_ui_graphics::{
    BRUSH_KIND_LINEAR, BRUSH_KIND_RADIAL, BRUSH_KIND_SWEEP, BlendMode, BrushRecord,
    GradientStopRecord, Point, RECORD_KIND_RECT, RecordLane, RecordTables, Rect, ShapeRecord,
    TileMode, whole,
};

use crate::{
    capture_hash::capture_hasher,
    frame::DeviceRect,
    geometry::{device_rect, snap_delta_for_anchor, unorm8_byte},
    render::hash_f32_for_cache,
    scene::{DrawOp, DrawOpKind, Placement, RunDraw},
    scenes::SceneView,
};

pub(crate) struct OpaquePrefix {
    pub(crate) key: LayerRasterCacheKey,
    pub(crate) command: DrawCommandId,
    pub(crate) z_index: usize,
    pub(crate) device_rect: (f32, f32, f32, f32),
    pub(crate) records: u32,
}

pub(crate) struct PrefixContext<'a> {
    pub(crate) scene: SceneView<'a>,
    pub(crate) base: wgpu::LoadOp<wgpu::Color>,
    pub(crate) page_offset: [f32; 2],
    pub(crate) page_size: (u32, u32),
    pub(crate) scale: f32,
}

struct Candidate<'a> {
    placement: &'a Placement,
    run: Option<&'a RunDraw>,
    record: ShapeRecord,
    brush: Option<&'a BrushRecord>,
    stops: &'a [GradientStopRecord],
    explicit: &'a [f32],
}

#[derive(Clone, Copy)]
struct Edges {
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
}

impl Edges {
    fn is_area(&self) -> bool {
        self.right > self.left && self.bottom > self.top
    }

    fn whole(self) -> Option<Self> {
        whole(self.left)?;
        whole(self.top)?;
        whole(self.right)?;
        whole(self.bottom)?;
        self.is_area().then_some(self)
    }

    fn rect(self) -> Rect {
        Rect {
            x: self.left,
            y: self.top,
            width: self.right - self.left,
            height: self.bottom - self.top,
        }
    }
}

fn whole(value: f32) -> Option<f32> {
    whole::is_whole(value).then_some(value)
}

fn hash_rect<H: Hasher>(rect: Rect, state: &mut H) {
    for value in [rect.x, rect.y, rect.width, rect.height] {
        hash_f32_for_cache(value, state);
    }
}

fn plain_rect(record: &ShapeRecord) -> bool {
    record.blend_mode() == BlendMode::SrcOver
        && record.kind() == RECORD_KIND_RECT
        && !record.is_stroked()
        && record.radii == [0.0; 4]
}

fn brush_stops<'a>(
    tables: &'a RecordTables,
    brush: &BrushRecord,
) -> Option<(&'a [GradientStopRecord], &'a [f32])> {
    let start = brush.stop_start as usize;
    let stops = tables
        .stops()
        .get(start..start + brush.stop_count as usize)?;
    let explicit = if brush.explicit_len == u32::MAX {
        &[][..]
    } else {
        let start = brush.explicit_start as usize;
        tables
            .explicit_stops()
            .get(start..start + brush.explicit_len as usize)?
    };
    Some((stops, explicit))
}

fn shape_brush<'a>(
    tables: &'a RecordTables,
    record: &ShapeRecord,
) -> Option<(Option<&'a BrushRecord>, &'a [GradientStopRecord], &'a [f32])> {
    let brush = match record.brush {
        0 => None,
        index => Some(tables.brushes().get(index as usize - 1)?),
    };
    let (stops, explicit) = match brush {
        Some(brush) => brush_stops(tables, brush)?,
        None => (&[][..], &[][..]),
    };
    Some((brush, stops, explicit))
}

fn candidate(scene: SceneView<'_>, op: DrawOp) -> Option<Candidate<'_>> {
    match op.kind() {
        DrawOpKind::Run(index) => {
            let run = scene.run(index);
            if run.placement.paints() || run.placement.clip_rounded() {
                return None;
            }
            let tables = run.tables();
            let segment = tables.segments.get(run.segments.start as usize)?;
            let record = tables.shapes.get(segment.start as usize)?;
            if segment.lane != RecordLane::Shapes
                || segment.blend != BlendMode::SrcOver
                || !plain_rect(&record)
            {
                return None;
            }
            let (brush, stops, explicit) = shape_brush(tables, &record)?;
            Some(Candidate {
                placement: &run.placement,
                run: Some(run),
                record,
                brush,
                stops,
                explicit,
            })
        }
        DrawOpKind::SolidFill(index) => {
            let fill = scene.solid_fill(index);
            if fill.fill.radius().is_some()
                || fill.placement.paints()
                || fill.placement.clip_rounded()
            {
                return None;
            }
            let record = fill.shape_record();
            if !plain_rect(&record) {
                return None;
            }
            Some(Candidate {
                placement: &fill.placement,
                run: None,
                record,
                brush: None,
                stops: &[],
                explicit: &[],
            })
        }
        _ => None,
    }
}

fn is_opaque(candidate: &Candidate<'_>) -> bool {
    match candidate.brush {
        None => candidate.record.color[3] == 1.0,
        Some(brush) => {
            matches!(
                brush.kind,
                BRUSH_KIND_LINEAR | BRUSH_KIND_RADIAL | BRUSH_KIND_SWEEP
            ) && brush.tile_mode == TileMode::Clamp as u32
                && !candidate.stops.is_empty()
                && candidate.stops.iter().all(|stop| stop.color[3] == 1.0)
        }
    }
}

fn device_edges(rect: [f32; 4], offset: Point, scale: f32, canonicalize: bool) -> Edges {
    let [left, top, right, bottom] =
        crate::run_geometry::device_shape_edges(rect, 0.0, offset, scale, canonicalize);
    Edges {
        left,
        top,
        right,
        bottom,
    }
}

fn clip_contains(clip: Rect, edges: &Edges, scale: f32, canonicalize: bool) -> bool {
    let device = device_rect(clip, scale, canonicalize);
    device.x <= edges.left
        && device.y <= edges.top
        && device.x + device.width >= edges.right
        && device.y + device.height >= edges.bottom
}

fn clamp_to_page(edges: Edges, context: &PrefixContext<'_>) -> Option<Edges> {
    let [page_x, page_y] = context.page_offset;
    whole(page_x)?;
    whole(page_y)?;
    let clamped = Edges {
        left: edges.left.max(page_x),
        top: edges.top.max(page_y),
        right: edges.right.min(page_x + context.page_size.0 as f32),
        bottom: edges.bottom.min(page_y + context.page_size.1 as f32),
    };
    clamped.is_area().then_some(clamped)
}

fn hash_shape_record<H: Hasher>(
    record: &ShapeRecord,
    brush: Option<&BrushRecord>,
    stops: &[GradientStopRecord],
    explicit: &[f32],
    hasher: &mut H,
) {
    bytemuck::bytes_of(record).hash(hasher);
    if let Some(brush) = brush {
        bytemuck::bytes_of(brush).hash(hasher);
        bytemuck::cast_slice::<_, u8>(stops).hash(hasher);
        for position in explicit {
            hash_f32_for_cache(*position, hasher);
        }
    }
}

fn same_edges(a: &Edges, b: &Edges) -> bool {
    a.left.to_bits() == b.left.to_bits()
        && a.top.to_bits() == b.top.to_bits()
        && a.right.to_bits() == b.right.to_bits()
        && a.bottom.to_bits() == b.bottom.to_bits()
}

fn absorb_prefix_layers<H: Hasher>(
    run: &RunDraw,
    snap: Point,
    scale: f32,
    raw_edges: &Edges,
    hasher: &mut H,
) -> (u32, bool) {
    let tables = run.tables();
    let canonicalize = run.placement.has_snap_anchor();
    let offset = Point {
        x: run.placement.offset.x + snap.x,
        y: run.placement.offset.y + snap.y,
    };
    let mut records = 1u32;
    let mut any_gradient = false;
    let segments = &tables.segments[run.segments.start as usize..run.segments.end as usize];
    for (seg_idx, segment) in segments.iter().enumerate() {
        if segment.lane != RecordLane::Shapes || segment.blend != BlendMode::SrcOver {
            break;
        }
        let skip = usize::from(seg_idx == 0);
        let start = segment.start as usize + skip;
        let end = segment.start as usize + segment.count as usize;
        for index in start..end {
            let Some(record) = tables.shapes.get(index) else {
                return (records, any_gradient);
            };
            if !plain_rect(&record) || record.brush == 0 {
                return (records, any_gradient);
            }
            let rec_edges = device_edges(record.rect, offset, scale, canonicalize);
            let Some((brush, stops, explicit)) = same_edges(&rec_edges, raw_edges)
                .then(|| shape_brush(tables, &record))
                .flatten()
            else {
                return (records, any_gradient);
            };
            any_gradient |= brush.is_some();
            hash_shape_record(&record, brush, stops, explicit, hasher);
            records += 1;
        }
    }
    (records, any_gradient)
}

fn prefix_hash(
    candidate: &Candidate<'_>,
    snap: Point,
    context: &PrefixContext<'_>,
    raw_edges: &Edges,
    edges: &Edges,
) -> (u64, u32, bool) {
    let mut hasher = capture_hasher();
    hash_shape_record(
        &candidate.record,
        candidate.brush,
        candidate.stops,
        candidate.explicit,
        &mut hasher,
    );
    let (records, extra_gradient) = match candidate.run {
        Some(run) => absorb_prefix_layers(run, snap, context.scale, raw_edges, &mut hasher),
        None => (1, false),
    };
    records.hash(&mut hasher);
    let placement = candidate.placement;
    for value in [
        placement.offset.x,
        placement.offset.y,
        snap.x,
        snap.y,
        context.scale,
    ] {
        hash_f32_for_cache(value, &mut hasher);
    }
    match placement.clip() {
        Some(clip) => {
            1u8.hash(&mut hasher);
            hash_rect(clip, &mut hasher);
        }
        None => 0u8.hash(&mut hasher),
    }
    match context.base {
        wgpu::LoadOp::Clear(color) => {
            1u8.hash(&mut hasher);
            for channel in [color.r, color.g, color.b, color.a] {
                channel.to_bits().hash(&mut hasher);
            }
        }
        _ => 0u8.hash(&mut hasher),
    }
    let [page_x, page_y] = context.page_offset;
    for value in [
        edges.left,
        edges.top,
        edges.right,
        edges.bottom,
        page_x,
        page_y,
    ] {
        hash_f32_for_cache(value, &mut hasher);
    }
    (
        hasher.finish(),
        records,
        candidate.brush.is_some() || extra_gradient,
    )
}

/// The candidate's device edges and snap, when its placement puts it on
/// whole pixels and no clip cuts into it.
fn placed_edges(candidate: &Candidate<'_>, scale: f32) -> Option<(Edges, Point)> {
    let placement = candidate.placement;
    let snap = placement
        .snap_anchor()
        .map_or_default(|anchor| snap_delta_for_anchor(anchor, scale));
    let canonicalize = placement.has_snap_anchor();
    let offset = Point {
        x: placement.offset.x + snap.x,
        y: placement.offset.y + snap.y,
    };
    let edges = device_edges(candidate.record.rect, offset, scale, canonicalize).whole()?;
    if placement
        .clip()
        .is_some_and(|clip| !clip_contains(clip, &edges, scale, canonicalize))
    {
        return None;
    }
    Some((edges, snap))
}

pub(crate) struct PageFill {
    pub(crate) clear: wgpu::Color,
    pub(crate) snapped_if_changed: Option<[f32; 4]>,
    pub(crate) z_index: usize,
}

/// The color a flush's first op paints its whole page with, and that op's
/// z, when the op starts with one solid opaque rectangle covering the page:
/// the pass clears to the color instead of shading and blending every pixel
/// of the page, which a tiled GPU does for free.
pub(crate) fn page_fill_color(context: &PrefixContext<'_>, ops: &[DrawOp]) -> Option<PageFill> {
    let op = ops.first()?;
    let candidate = candidate(context.scene, *op)?;
    if candidate.brush.is_some() || !is_opaque(&candidate) {
        return None;
    }
    let (edges, snap) = placed_edges(&candidate, context.scale)?;
    if let Some(run) = candidate.run
        && run.record_count() > 1
        && absorb_prefix_layers(run, snap, context.scale, &edges, &mut capture_hasher()).1
    {
        return None;
    }
    let [page_x, page_y] = context.page_offset;
    let covers = edges.left <= page_x
        && edges.top <= page_y
        && edges.right >= page_x + context.page_size.0 as f32
        && edges.bottom >= page_y + context.page_size.1 as f32;
    let raw = candidate.record.color;
    let snapped = raw.map(crate::geometry::snap_unorm8);
    let [r, g, b, a] = snapped.map(f64::from);
    #[expect(
        clippy::float_cmp,
        reason = "exact value equality checks whether snap_unorm8 changed a channel, treating -0.0 and 0.0 as equal"
    )]
    let changed = snapped != raw;
    covers.then_some(PageFill {
        clear: wgpu::Color { r, g, b, a },
        snapped_if_changed: changed.then_some(snapped),
        z_index: op.z_index(),
    })
}

fn is_single_solid_opaque(candidate: &Candidate<'_>) -> bool {
    let single = match candidate.run {
        Some(run) => {
            run.segments.end - run.segments.start == 1
                && run
                    .tables()
                    .segments
                    .get(run.segments.start as usize)
                    .is_some_and(|segment| segment.count == 1)
        }
        None => true,
    };
    single && candidate.brush.is_none() && is_opaque(candidate)
}

pub(crate) fn capture_solid_rect(
    scene: SceneView<'_>,
    op: DrawOp,
    capture: Rect,
    scale: f32,
) -> Option<([f32; 4], Rect, Option<Rect>)> {
    let candidate = candidate(scene, op)?;
    if !is_single_solid_opaque(&candidate) {
        return None;
    }
    let placement = candidate.placement;
    let snap = placement
        .snap_anchor()
        .map_or_default(|anchor| snap_delta_for_anchor(anchor, scale));
    let painted = device_edges(
        candidate.record.rect,
        Point::new(placement.offset.x + snap.x, placement.offset.y + snap.y),
        scale,
        placement.has_snap_anchor(),
    )
    .rect()
    .intersect(capture)?;
    let clip = placement.device_clip(scale).map(|[x, y, width, height]| {
        let device = Rect {
            x,
            y,
            width,
            height,
        };
        device.intersect(capture).unwrap_or(device)
    });
    Some((candidate.record.color, painted, clip))
}

// The exact 8-bit RGBA fill when `content` paints nothing except one solid
// opaque whole-pixel rectangle that covers `surface_rect` at `scale`.
pub(crate) fn solid_surface_fill(
    content: SceneView<'_>,
    surface_rect: DeviceRect,
    scale: f32,
) -> Option<[u8; 4]> {
    if !content.children().is_empty()
        || !content.shadow_draws().is_empty()
        || !content.backdrop_layers().is_empty()
        || !content.effect_layers().is_empty()
        || content.draw_ops().len() != 1
    {
        return None;
    }
    let op = content.draw_ops().first()?;
    let candidate = candidate(content, *op)?;
    if !is_single_solid_opaque(&candidate) || !candidate.record.color.iter().all(|c| c.is_finite())
    {
        return None;
    }
    let (edges, _) = placed_edges(&candidate, scale)?;
    let covers = edges.left <= surface_rect.x
        && edges.top <= surface_rect.y
        && edges.right >= surface_rect.x + surface_rect.width
        && edges.bottom >= surface_rect.y + surface_rect.height;
    covers.then(|| candidate.record.color.map(unorm8_byte))
}

// Whether `op` starts with a shape that can be `covered` device pixels wide and
// tall at `scale`. This reads the bounds of a draw alone and leaves most of them
// out. Snapping moves an edge by less than half a pixel.
fn may_cover(scene: SceneView<'_>, op: DrawOp, covered: Rect, scale: f32) -> bool {
    let bounds = match op.kind() {
        DrawOpKind::Run(index) => scene.run(index).bounds,
        DrawOpKind::SolidFill(index) => scene.solid_fill(index).fill.rect(),
        _ => return false,
    };
    bounds.width * scale + 1.0 >= covered.width && bounds.height * scale + 1.0 >= covered.height
}

fn opaque_solid_rect(scene: SceneView<'_>, op: DrawOp, scale: f32) -> Option<Edges> {
    let candidate = candidate(scene, op)?;
    if candidate.brush.is_some() || !is_opaque(&candidate) {
        return None;
    }
    placed_edges(&candidate, scale).map(|(edges, _)| edges)
}

// Pushes onto `rects` the whole-pixel opaque solid rectangles drawn strictly
// above `min_z`. A scene's draws lie in the order of their z.
pub(crate) fn opaque_solid_rects(
    scene: SceneView<'_>,
    min_z: usize,
    scale: f32,
    rects: &mut Vec<(usize, DeviceRect)>,
) {
    let ops = scene.draw_ops();
    for op in &ops[ops.partition_point(|op| op.z_index() <= min_z)..] {
        if let Some(edges) = opaque_solid_rect(scene, *op, scale) {
            let rect = edges.rect();
            rects.push((
                op.z_index(),
                DeviceRect {
                    x: rect.x,
                    y: rect.y,
                    width: rect.width,
                    height: rect.height,
                },
            ));
        }
    }
}

// Highest draw op z whose first solid opaque rectangle fills `cover` cleanly.
pub(crate) fn opaque_cover_z(scene: SceneView<'_>, cover: Rect, scale: f32) -> usize {
    if scene
        .children()
        .iter()
        .any(|child| !scene.mesh(child).is_empty())
    {
        return 0;
    }
    let effects = scene.effect_layers();
    scene
        .draw_ops()
        .iter()
        .rev()
        .filter(|op| may_cover(scene, **op, cover, scale))
        .find_map(|op| {
            let edges = opaque_solid_rect(scene, *op, scale)?;
            let covers = edges.left <= cover.x
                && edges.top <= cover.y
                && edges.right >= cover.x + cover.width
                && edges.bottom >= cover.y + cover.height;
            if !covers {
                return None;
            }
            let split = effects
                .iter()
                .any(|effect| effect.z_start < op.z_index() && effect.z_end > op.z_index());
            (!split).then_some(op.z_index())
        })
        .unwrap_or(0)
}

pub(crate) fn opaque_prefix(context: &PrefixContext<'_>, ops: &[DrawOp]) -> Option<OpaquePrefix> {
    let op = ops.first()?;
    let candidate = candidate(context.scene, *op)?;
    // A solid fill draws for less than copying it back from a cached texture
    // costs, and the cache would hold a page-sized texture for it: on a
    // Pixel 9 Pro caching the benchmarks' solid backgrounds cost 13 to 27 MB
    // of PSS and saved no GPU clock. Only gradients, whose per-pixel stop
    // lookups the copy saves, are cached.
    if !is_opaque(&candidate) {
        return None;
    }
    // The prefix's admission gate follows its draw command from frame to
    // frame.
    let command = candidate.run?.command()?;
    let scale = context.scale;
    let (raw_edges, snap) = placed_edges(&candidate, scale)?;
    let edges = clamp_to_page(raw_edges, context)?;
    let (hash, records, any_gradient) = prefix_hash(&candidate, snap, context, &raw_edges, &edges);
    if !any_gradient {
        return None;
    }
    let width = edges.right - edges.left;
    let height = edges.bottom - edges.top;
    Some(OpaquePrefix {
        key: LayerRasterCacheKey::prefix_snapshot(
            hash,
            1,
            Rect {
                x: edges.left,
                y: edges.top,
                width,
                height,
            },
            (width as u32, height as u32),
            RasterScale::from_scale(scale),
        ),
        command,
        z_index: op.z_index(),
        device_rect: (edges.left, edges.top, width, height),
        records,
    })
}

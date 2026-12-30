use cranpose_ui_graphics::{Rect, float::is_finite_positive, whole};

#[cfg(not(any(target_arch = "wasm32", target_os = "zkvm")))]
use super::shared_glyph_clip;
use super::{
    GlyphExtent, GlyphInstance, GlyphQuads, TargetRect, TurnedGlyph, ViewportUniformParams,
    glyph_atlas::TextGlyphAtlas,
    text_glyph_cache::{GlyphEmitOut, GlyphRunBounds, SharedGlyphScissor, record_shared_glyph_cmd},
    text_item_cache::ExactPlainDraw,
};

pub(super) fn within_edges(covered: [f32; 4], edges: Option<[f32; 4]>) -> bool {
    edges.is_none_or(|edges| {
        covered[0] >= edges[0]
            && covered[1] >= edges[1]
            && covered[2] <= edges[2]
            && covered[3] <= edges[3]
    })
}

// Whether nothing of `rect` lies inside `edges`.
fn outside_edges(rect: [f32; 4], edges: [f32; 4]) -> bool {
    rect[3] <= edges[1] || rect[1] >= edges[3] || rect[2] <= edges[0] || rect[0] >= edges[2]
}

// Where a run is drawn that its clip or the edge of the target cuts, or a
// turn of its layer.
#[derive(Clone, Copy)]
pub(super) struct RunCut {
    pub(super) clip: Option<Rect>,
    pub(super) raster_rect: Rect,
    pub(super) bounds: GlyphRunBounds,
    pub(super) scissor: TargetRect,
    // Where its quads are cut: see [`super::glyph_cut_edges`].
    pub(super) edges: Option<[f32; 4]>,
}

// The quads that [`emit_cut_run`] added.
pub(super) enum CutDraw {
    Nothing,
    Plain(std::ops::Range<usize>, ExactPlainDraw, Rect),
    Turned(std::ops::Range<usize>),
}

// Emits the parts of `quads`, moved by `delta`, that `cut` leaves, with their
// draw command.
pub(super) fn emit_cut_run(
    quads: (&[GlyphInstance], [f32; 2]),
    cut: RunCut,
    (viewport, root_scale, atlas): (&ViewportUniformParams, f32, &TextGlyphAtlas),
    out: &mut GlyphEmitOut<'_, '_>,
) -> CutDraw {
    let Some(visible) = visible_logical_rect(cut.clip, *viewport, root_scale) else {
        return CutDraw::Nothing;
    };
    let turned = !viewport.transform.is_identity();
    let start = out.instances.len_for(viewport.transform);
    let whole = (cut.bounds).within_viewport(cut.raster_rect, cut.clip, *viewport, root_scale);
    let shows = |glyph: &GlyphInstance| whole || glyph.shows_in(visible, root_scale);
    let (extent, kind) = if turned {
        let edges = cut.edges;
        append_turned_quads(quads, (edges, shows), *viewport, &mut out.instances.turned);
        (GlyphExtent::EMPTY, GlyphQuads::Turned)
    } else {
        let edges = cut.edges.unwrap_or(UNCUT);
        let uncut = shown_pixels(visible, root_scale, edges);
        append_cut_quads(
            quads,
            (edges, uncut, shows),
            viewport.offset,
            &mut out.instances.plain,
        )
    };
    let range = start..out.instances.len_for(viewport.transform);
    if let Some(stats) = out.hit_stats {
        stats.record_text_glyph_atlas_hits(u32::try_from(range.len()).unwrap_or(u32::MAX));
    }
    let drawn = (range.clone(), kind);
    let scissor = SharedGlyphScissor::Clipped(extent, cut.scissor);
    match record_shared_glyph_cmd(atlas, drawn, (scissor, viewport), out.cmds) {
        None => CutDraw::Nothing,
        Some(_) if turned => CutDraw::Turned(range),
        Some(exact) => CutDraw::Plain(range, exact, visible),
    }
}

// The edges of a run that nothing cuts.
const UNCUT: [f32; 4] = [
    f32::NEG_INFINITY,
    f32::NEG_INFINITY,
    f32::INFINITY,
    f32::INFINITY,
];

// The box of whole pixels within `edges` that `visible` shows entirely: a
// glyph inside it shows and is not cut.
fn shown_pixels(visible: Rect, root_scale: f32, edges: [f32; 4]) -> [f32; 4] {
    [
        whole::ceil(visible.x * root_scale).max(edges[0]),
        whole::ceil(visible.y * root_scale).max(edges[1]),
        whole::floor((visible.x + visible.width) * root_scale).min(edges[2]),
        whole::floor((visible.y + visible.height) * root_scale).min(edges[3]),
    ]
}

// The part of `glyph` that lies within `edges` and that `shows` lets through,
// with the box it covers. A run that its clip cuts has most glyphs whole
// inside or whole outside, which one look at two boxes tells.
#[inline]
fn cut_quad(
    glyph: GlyphInstance,
    (edges, uncut): ([f32; 4], [f32; 4]),
    shows: impl Fn(&GlyphInstance) -> bool,
) -> Option<(GlyphInstance, [f32; 4])> {
    let rect = glyph.rect();
    if outside_edges(rect, edges) {
        return None;
    }
    if within_edges(rect, Some(uncut)) {
        return Some((glyph, rect));
    }
    let cut = Some(glyph).filter(shows)?.cut_to(edges)?;
    Some((cut, cut.rect()))
}

// Adds to `plain` what `cut` leaves of `quads`, and tells their extent and
// kind.
fn append_cut_quads(
    (quads, delta): (&[GlyphInstance], [f32; 2]),
    (edges, uncut, shows): ([f32; 4], [f32; 4], impl Fn(&GlyphInstance) -> bool),
    offset: [f32; 2],
    plain: &mut Vec<GlyphInstance>,
) -> (GlyphExtent, GlyphQuads) {
    let mut extent = GlyphExtent::EMPTY;
    let mut kind = GlyphQuads::Aligned;
    // The glyphs of a run lie whole pixels apart, so its first one tells
    // whether the others lie on the pixels of the target.
    if let Some(first) = quads.first() {
        kind = GlyphQuads::plain_at(first.moved(delta).rect(), offset);
    }
    for glyph in quads {
        if let Some((glyph, rect)) = cut_quad(glyph.moved(delta), (edges, uncut), &shows) {
            extent.add(rect);
            plain.push(glyph);
        }
    }
    (extent, kind)
}

// Cuts the quads of an unturned run, which lie in `quads` from `start` on, in
// their place, as [`emit_cut_run`] cuts a copy of them. Returns the target
// pixels they then cover, or `None` for a run that still needs its scissor.
#[cfg(not(any(target_arch = "wasm32", target_os = "zkvm")))]
pub(super) fn cut_run_in_place(
    (quads, start): (&mut Vec<GlyphInstance>, usize),
    cut: &RunCut,
    (viewport, root_scale): (ViewportUniformParams, f32),
) -> Option<TargetRect> {
    let mut extent = GlyphExtent::EMPTY;
    let mut kept = start;
    if let Some(visible) = visible_logical_rect(cut.clip, viewport, root_scale) {
        let edges = cut.edges.unwrap_or(UNCUT);
        let uncut = shown_pixels(visible, root_scale, edges);
        for at in start..quads.len() {
            let shows = |glyph: &GlyphInstance| glyph.shows_in(visible, root_scale);
            if let Some((glyph, rect)) = cut_quad(quads[at], (edges, uncut), shows) {
                extent.add(rect);
                quads[kept] = glyph;
                kept += 1;
            }
        }
    }
    quads.truncate(kept);
    if kept == start {
        return Some(cut.scissor);
    }
    let (scissor, bounds) = shared_glyph_clip(extent, cut.scissor, &viewport);
    scissor.is_none().then_some(bounds)
}

fn append_turned_quads(
    (quads, delta): (&[GlyphInstance], [f32; 2]),
    (edges, shows): (Option<[f32; 4]>, impl Fn(&GlyphInstance) -> bool),
    viewport: ViewportUniformParams,
    turned: &mut Vec<TurnedGlyph>,
) {
    turned.extend(
        quads
            .iter()
            .map(|glyph| glyph.moved(delta))
            .filter(shows)
            .filter_map(|glyph| {
                let quad = glyph.quad();
                edges.map_or(Some(quad), |edges| quad.clipped_to(edges))
            })
            .map(|quad| TurnedGlyph::new(quad, viewport.transform)),
    );
}

fn visible_logical_rect(
    clip: Option<Rect>,
    viewport: ViewportUniformParams,
    root_scale: f32,
) -> Option<Rect> {
    if !is_finite_positive(root_scale) {
        return None;
    }
    let viewport_rect = viewport.scene_rect(root_scale);
    match clip {
        Some(clip) => clip.intersect(viewport_rect),
        None => Some(viewport_rect),
    }
}

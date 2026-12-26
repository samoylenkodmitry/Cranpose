// How a layer's own primitives and draw runs enter the scene, placed by
// the layer's content context.

use cranpose_render_common::{
    graph::{DrawPrimitiveNode, DrawRunNode, TextPrimitiveNode},
    primitive_emit::{PrimitiveClipSpace, resolve_primitive_clip},
    scene_store::{ItemRef, ShapeRef},
};
use cranpose_ui_graphics::{GraphicsLayer, Point, RecordLane, Rect};

use crate::{
    pipeline::{TextPlacement, push_draw_primitive, push_text_style_draws},
    scene::{
        ClipRounding, ContentContext, Placement as RunPlacement, RunDraw, ShadowDraw, ShadowOwner,
        SnapAnchor,
    },
    scenes::{DrawsMark, SceneBank, ShadowMark},
};

pub(super) fn push_content(out: &mut SceneBank, node: ItemRef<'_>, content: &ContentContext<'_>) {
    match node {
        ItemRef::Draw(draw) => push_draw(out, draw, content),
        ItemRef::Text(text) => push_text(out, text, content),
        ItemRef::Run(run) => push_draw_run(out, run, content),
        ItemRef::Shape(shape) => push_shapes(out, shape, content),
        ItemRef::Layer(_) | ItemRef::Leaf(_) => {}
    }
}

fn push_draw(out: &mut SceneBank, draw: &DrawPrimitiveNode, content: &ContentContext<'_>) {
    let ContentContext {
        layer_bounds,
        local_layer,
        visual_clip,
        rounding,
        anchor: snap_anchor,
        ..
    } = *content;
    let mark = snap_mark(out, snap_anchor);
    let clip = match draw.clip {
        None => visual_clip,
        Some(local_clip) => resolve_primitive_clip(
            Some(local_clip),
            layer_bounds,
            local_layer,
            visual_clip,
            PrimitiveClipSpace::Local,
        ),
    };
    if clip.is_some_and(|clip| clip.is_empty()) {
        return;
    }
    push_draw_primitive(
        &draw.primitive,
        &ContentContext {
            visual_clip: clip,
            rounding: rounding.filter(|_| clip == visual_clip),
            ..*content
        },
        out,
        None,
        None,
    );
    assign_snap_anchor_since(out, mark);
}

fn push_text(out: &mut SceneBank, text: &TextPrimitiveNode, content: &ContentContext<'_>) {
    push_text_node(
        out,
        text,
        (
            content.layer_bounds,
            content.local_layer,
            content.visual_clip,
            content.anchor,
        ),
    );
}

pub(super) fn push_text_node(
    out: &mut SceneBank,
    text: &TextPrimitiveNode,
    (layer_bounds, local_layer, visual_clip, snap_anchor): (
        Rect,
        &GraphicsLayer,
        Option<Rect>,
        Option<SnapAnchor>,
    ),
) {
    let text_rect = text.rect().translate(layer_bounds.x, layer_bounds.y);
    let text_clip = match text.clip() {
        None => visual_clip,
        Some(clip) => resolve_primitive_clip(
            Some(clip),
            layer_bounds,
            local_layer,
            visual_clip,
            PrimitiveClipSpace::Local,
        ),
    };
    if text_clip.is_some_and(|clip| clip.is_empty()) {
        return;
    }
    push_text_style_draws(
        out,
        text,
        TextPlacement {
            text_rect,
            layer: local_layer,
            clip: text_clip,
            snap_anchor,
        },
    );
}

/// Places a recorded run: every maximal stretch of shape segments becomes
/// one run draw under the layer's placement, and the primitives of the
/// other lane (text, images, shadows) take their own item paths between
/// them, in the order the command drew.
// Where a run of the layer's content draws: at the layer's origin, painted
// by its layer and cut by its visual clip.
pub(super) fn run_placement_at(
    layer_bounds: Rect,
    local_layer: &GraphicsLayer,
    visual_clip: Option<Rect>,
    rounding: Option<ClipRounding>,
    anchor: Option<SnapAnchor>,
) -> RunPlacement {
    RunPlacement::painted(
        Point::new(layer_bounds.x, layer_bounds.y),
        anchor,
        visual_clip,
        local_layer,
    )
    .with_rounding(rounding)
}

#[inline]
fn run_placement(content: &ContentContext<'_>) -> RunPlacement {
    run_placement_at(
        content.layer_bounds,
        content.local_layer,
        content.visual_clip,
        content.rounding,
        content.anchor,
    )
}

// Places a shape item: its shapes draw as one run of the chunk they sit in.
fn push_shapes(out: &mut SceneBank, shape: ShapeRef<'_>, content: &ContentContext<'_>) {
    if let Some(fill) = shape.as_solid_fill() {
        out.push_solid_fill(fill, run_placement(content));
    } else if let Some(shapes) = shape.recorded() {
        out.push_run(RunDraw::of_recorded(
            shape.print(),
            shapes,
            run_placement(content),
        ));
    }
}

fn push_draw_run(out: &mut SceneBank, run: &DrawRunNode, content: &ContentContext<'_>) {
    if !run.summary.has_shapes && !run.summary.has_others {
        return;
    }
    let snap_anchor = content.anchor;
    let placement = run_placement(content);
    let recording = &*run.recording;
    // A run of shapes alone draws as one run, read without its segments.
    if run.summary.shapes_only() {
        out.push_run(RunDraw::of(
            recording,
            run.command,
            run.segments.clone(),
            placement,
        ));
        return;
    }
    let mark = snap_mark(out, snap_anchor);
    let mut shapes_from: Option<u32> = None;
    let flush_shapes = |out: &mut SceneBank, end: u32, from: &mut Option<u32>| {
        if let Some(start) = from.take() {
            out.push_run(RunDraw::of(
                recording,
                run.command,
                start..end,
                placement.clone(),
            ));
        }
    };
    for (index, segment) in recording.segments_in(&run.segments).enumerate() {
        let position = run.segments.start + index as u32;
        match segment.lane {
            RecordLane::Shapes => {
                shapes_from.get_or_insert(position);
            }
            RecordLane::Content | RecordLane::GroupStart | RecordLane::GroupEnd => {}
            RecordLane::Others => {
                flush_shapes(out, position, &mut shapes_from);
                let range = segment.range();
                let start = range.start;
                for (offset, primitive) in recording.others()[range].iter().enumerate() {
                    let owner = run.command.map(|command| {
                        let index = u32::try_from(start + offset)
                            .expect("a command records fewer than 2^32 primitives");
                        ShadowOwner::Command(command, index)
                    });
                    push_draw_primitive(primitive, content, out, None, owner);
                }
            }
        }
    }
    flush_shapes(out, run.segments.end, &mut shapes_from);
    assign_snap_anchor_since(out, mark);
}

// The anchor that the draws of a push snap to, and the draws the layer held
// before the push.
#[derive(Clone, Copy)]
pub(crate) struct SnapMark {
    anchor: SnapAnchor,
    draws: DrawsMark,
}

// Where the layer's draws stand before a push whose draws snap to
// `snap_anchor`; `None` when they snap to nothing.
pub(crate) fn snap_mark(scene: &SceneBank, snap_anchor: Option<SnapAnchor>) -> Option<SnapMark> {
    snap_anchor.map(|anchor| SnapMark {
        anchor,
        draws: scene.draws_mark(),
    })
}

// Snaps the draws pushed since `mark` to its anchor.
pub(crate) fn assign_snap_anchor_since(scene: &mut SceneBank, mark: Option<SnapMark>) {
    let Some(SnapMark { anchor, draws }) = mark else {
        return;
    };
    let since = scene.draws_since(draws);
    for image in since.images {
        image.snap_anchor = Some(anchor);
    }
    for text in since.texts {
        text.set_snap_anchor(Some(anchor));
    }
    anchor_shadows(since.shadow_draws, anchor);
    for shadow in since.rrect_shadows {
        shadow.snap_anchor = Some(anchor);
    }
    for layer in since.effect_layers {
        layer.snap_anchor = Some(anchor);
    }
}

/// Anchors the layer shadows pushed since `shadows_before` with
/// `snap_anchor`.
pub(super) fn assign_shadow_anchor(
    scene: &mut SceneBank,
    shadows_before: ShadowMark,
    snap_anchor: Option<SnapAnchor>,
) {
    if let Some(anchor) = snap_anchor {
        for shadow in scene.shadows_since(shadows_before) {
            shadow.snap_anchor = Some(anchor);
        }
    }
}

fn anchor_shadows(shadows: &mut [ShadowDraw], anchor: SnapAnchor) {
    for shadow in shadows {
        for run in shadow
            .shapes
            .iter_mut()
            .chain(&mut shadow.post_blur_cutouts)
        {
            run.placement.set_snap_anchor(Some(anchor));
        }
        for text in &mut shadow.texts {
            text.set_snap_anchor(Some(anchor));
        }
    }
}

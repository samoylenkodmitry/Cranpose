// A layer of a frame's scenes as its readers see it: its part of every
// list of its bank.

use cranpose_ui_graphics::RenderEffect;
use smallvec::SmallVec;

use super::{
    LayerIndex,
    scene_bank::{DrawIndex, EMPTY_LAYER, LayerNode, ListMarks, SceneBank},
};
use crate::{
    collect::{ChildExtras, ChildLayer, MeshChild},
    retained_pass::{RetainedChunkRef, RetainedSpan},
    scene::{
        BackdropLayer, DrawOp, EffectLayer, ImageDraw, RRectShadowDraw, RunDraw, ShadowDraw,
        SolidFillDraw, TextDraw,
    },
};

// The draws of one layer. Indices into its lists, such as a draw op's,
// count from the layer's own start.
#[derive(Clone, Copy)]
pub(crate) struct SceneView<'a> {
    layers: &'a Vec<LayerNode>,
    layer: LayerIndex,
    node: &'a LayerNode,
    bank: &'a SceneBank,
    // The depth of `bank`.
    depth: u32,
}

impl<'a> SceneView<'a> {
    // The draws of `layer` of `layers`, found from `bank`, the bank of
    // `depth`, which the layer lies no shallower than.
    #[inline]
    pub(super) fn at(
        layers: &'a Vec<LayerNode>,
        layer: LayerIndex,
        (mut bank, depth): (&'a SceneBank, u32),
    ) -> Self {
        let node = &layers[layer.index()];
        let below = node
            .depth
            .checked_sub(depth)
            .expect("a layer lies no shallower than the layer that holds it");
        for _ in 0..below {
            bank = bank
                .deeper
                .as_deref()
                .expect("a written layer's bank exists");
        }
        Self {
            layers,
            layer,
            node,
            bank,
            depth: node.depth,
        }
    }

    #[inline]
    pub(crate) fn layer(self) -> LayerIndex {
        self.layer
    }

    #[inline]
    pub(crate) fn resolve(self, layer: LayerIndex) -> Self {
        Self::at(self.layers, layer, (self.bank, self.depth))
    }

    #[inline]
    pub(crate) fn child_of(self, layer: LayerIndex, child_index: usize) -> (Self, &'a ChildLayer) {
        let parent = self.resolve(layer);
        (parent, &parent.children()[child_index])
    }

    #[inline]
    fn part<T>(self, list: &'a [T], marks: impl Fn(&ListMarks) -> usize) -> &'a [T] {
        &list[self.node.part(marks)]
    }

    #[inline]
    pub(crate) fn runs(self) -> &'a [RunDraw] {
        self.part(&self.bank.runs, |marks| marks.runs)
    }

    #[inline]
    pub(crate) fn solid_fills(self) -> &'a [SolidFillDraw] {
        self.part(&self.bank.solid_fills, |marks| marks.solid_fills)
    }

    #[inline]
    pub(crate) fn images(self) -> &'a [ImageDraw] {
        self.part(&self.bank.images, |marks| marks.images)
    }

    #[inline]
    pub(crate) fn texts(self) -> &'a [TextDraw] {
        self.part(&self.bank.texts, |marks| marks.texts)
    }

    #[inline]
    pub(crate) fn shadow_draws(self) -> &'a [ShadowDraw] {
        self.part(&self.bank.shadow_draws, |marks| marks.shadow_draws)
    }

    #[inline]
    pub(crate) fn rrect_shadows(self) -> &'a [RRectShadowDraw] {
        self.part(&self.bank.rrect_shadows, |marks| marks.rrect_shadows)
    }

    #[inline]
    pub(crate) fn draw_ops(self) -> &'a [DrawOp] {
        self.part(&self.bank.draw_ops, |marks| marks.draw_ops)
    }

    #[inline]
    pub(crate) fn retained_chunks(self) -> &'a [RetainedChunkRef] {
        self.part(&self.bank.retained_chunks, |marks| marks.retained_chunks)
    }

    #[inline]
    pub(crate) fn retained_spans(self) -> &'a [RetainedSpan] {
        self.part(&self.bank.retained_spans, |marks| marks.retained_spans)
    }

    #[inline]
    pub(crate) fn effect_layers(self) -> &'a [EffectLayer] {
        self.part(&self.bank.effect_layers, |marks| marks.effect_layers)
    }

    #[inline]
    pub(crate) fn backdrop_layers(self) -> &'a [BackdropLayer] {
        self.part(&self.bank.backdrop_layers, |marks| marks.backdrop_layers)
    }

    #[inline]
    pub(crate) fn children(self) -> &'a [ChildLayer] {
        self.part(&self.bank.children, |marks| marks.children)
    }

    #[cold]
    #[inline(never)]
    pub(crate) fn glyph_count(self) -> usize {
        let text_glyphs: usize = self
            .texts()
            .iter()
            .map(|text| text.layout.glyph_count())
            .sum();
        let shadow_glyphs: usize = self
            .shadow_draws()
            .iter()
            .filter(|draw| !draw.requires_surface())
            .flat_map(|draw| draw.texts.iter())
            .map(|text| text.layout.glyph_count())
            .sum();
        text_glyphs + shadow_glyphs
    }

    #[cold]
    #[inline(never)]
    pub(crate) fn shape_record_count(self) -> usize {
        let run_records: usize = self
            .runs()
            .iter()
            .map(|run| run.record_count() as usize)
            .sum();
        let shadow_records: usize = self
            .shadow_draws()
            .iter()
            .filter(|draw| !draw.requires_surface())
            .filter_map(|draw| draw.shapes.as_ref())
            .map(|shapes| shapes.record_count() as usize)
            .sum();
        run_records + self.solid_fills().len() + shadow_records
    }

    // The run a draw op of the layer names.
    #[inline]
    pub(crate) fn run(self, index: DrawIndex) -> &'a RunDraw {
        &self.bank.runs[index.index()]
    }

    // The compact solid fill a draw op of the layer names.
    #[inline]
    pub(crate) fn solid_fill(self, index: DrawIndex) -> &'a SolidFillDraw {
        &self.bank.solid_fills[index.index()]
    }

    // The image a draw op of the layer names.
    #[inline]
    pub(crate) fn image(self, index: DrawIndex) -> &'a ImageDraw {
        &self.bank.images[index.index()]
    }

    // The text a draw op of the layer names.
    #[inline]
    pub(crate) fn text(self, index: DrawIndex) -> &'a TextDraw {
        &self.bank.texts[index.index()]
    }

    // The shadow a draw op of the layer names.
    #[inline]
    pub(crate) fn shadow_draw(self, index: DrawIndex) -> &'a ShadowDraw {
        &self.bank.shadow_draws[index.index()]
    }

    // The rounded-rect shadow a draw op of the layer names.
    #[inline]
    pub(crate) fn rrect_shadow(self, index: DrawIndex) -> &'a RRectShadowDraw {
        &self.bank.rrect_shadows[index.index()]
    }

    // The retained chunk a draw op of the layer names.
    #[inline]
    pub(crate) fn retained_chunk(self, index: DrawIndex) -> &'a RetainedChunkRef {
        &self.bank.retained_chunks[index.index()]
    }

    // Whether a backdrop in the layer or in a child's content reads what
    // lies beneath.
    pub(crate) fn contains_backdrop(self) -> bool {
        self.node.has_backdrop
    }

    // The content of `child`, a child of this layer.
    #[inline]
    pub(crate) fn content(self, child: &ChildLayer) -> Self {
        Self::at(self.layers, child.content, (self.bank, self.depth))
    }

    // A layer with no draws among the same frame's scenes, at this one's
    // depth.
    pub(crate) fn empty(self) -> Self {
        Self {
            node: &EMPTY_LAYER,
            ..self
        }
    }

    // Whether `child`, or its content, reads what lies beneath it.
    pub(crate) fn reads_backdrop(self, child: &ChildLayer) -> bool {
        reads_backdrop(self.layers, child, self.extras(child))
    }

    // The effects and meshes of `child`, a child of the layer, when it has
    // any.
    #[inline]
    pub(crate) fn extras(self, child: &ChildLayer) -> Option<&'a ChildExtras> {
        child
            .extras
            .map(|extras| &self.bank.child_extras[extras.index()])
    }

    #[inline]
    pub(crate) fn effect(self, child: &ChildLayer) -> Option<&'a RenderEffect> {
        self.extras(child)?.effect.as_ref()
    }

    #[inline]
    pub(crate) fn backdrop(self, child: &ChildLayer) -> Option<&'a RenderEffect> {
        self.extras(child)?.backdrop.as_ref()
    }

    // The backdrop through which `child` reads what lies beneath it, and the
    // alpha it draws that at.
    #[inline]
    pub(crate) fn backdrop_read(self, child: &ChildLayer) -> Option<(&'a RenderEffect, f32)> {
        self.extras(child)?.backdrop_read()
    }

    // The meshes of `child` when it is a mesh surface in a scene, its owner
    // first; empty for a flat layer.
    #[inline]
    pub(crate) fn mesh(self, child: &ChildLayer) -> &'a [MeshChild] {
        self.extras(child)
            .and_then(|extras| extras.mesh.as_deref())
            .map_or(&[], SmallVec::as_slice)
    }
}

// Whether `child`, with `extras`, or its content among `layers`, reads what
// lies beneath it.
pub(super) fn reads_backdrop(
    layers: &[LayerNode],
    child: &ChildLayer,
    extras: Option<&ChildExtras>,
) -> bool {
    extras.is_some_and(|extras| extras.backdrop_read().is_some())
        || layers[child.content.index()].has_backdrop
}

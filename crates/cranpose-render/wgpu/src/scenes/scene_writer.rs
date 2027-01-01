// The layer a walk writes: its draws go to the end of its bank's lists,
// and a layer it opens beneath writes to the bank of the next depth.

use super::{
    LayerIndex, SceneView,
    draw_marks::ShadowMark,
    scene_bank::{LayerNode, ListMarks, SceneBank},
    scene_view::reads_backdrop,
};
#[cfg(test)]
use crate::scene::{RunDraw, TextDraw};
use crate::{
    collect::{ChildExtras, ChildLayer, ExtrasIndex, ShownSink},
    retained_pass::RetainedSpan,
    scene::{BackdropLayer, DrawOp, EffectLayer, ImageDraw, RRectShadowDraw, ShadowDraw},
};

// The open layer of a walk. Its lists are its parts of its bank's lists.
// The bank pushes the layer's draws.
#[must_use = "a layer ends with `close`"]
pub(crate) struct SceneWriter<'a, 'b> {
    bank: &'a mut SceneBank,
    // The frame's layers, which the layer joins as it closes.
    layers: &'a mut Vec<LayerNode>,
    shown: Option<&'a mut ShownSink<'b>>,
    // Where the layer's parts of its bank's lists start.
    start: ListMarks,
    depth: u32,
    // Whether a backdrop the layer pushed, or a child's content, reads what
    // lies beneath.
    has_backdrop: bool,
}

const _: () = assert!(
    size_of::<SceneWriter<'_, '_>>() <= 128,
    "SceneWriter stays at most 128 B"
);

impl<'a, 'b> SceneWriter<'a, 'b> {
    // Opens a layer at `depth`, whose draws go to `bank`, for `layers`.
    pub(super) fn open(
        bank: &'a mut SceneBank,
        layers: &'a mut Vec<LayerNode>,
        shown: Option<&'a mut ShownSink<'b>>,
        depth: u32,
    ) -> Self {
        Self {
            start: bank.open_layer(),
            bank,
            layers,
            shown,
            depth,
            has_backdrop: false,
        }
    }

    // The bank that pushes the layer's draws.
    #[inline]
    pub(crate) fn bank(&mut self) -> &mut SceneBank {
        self.bank
    }

    // Opens a layer beneath this one; this one takes draws again once
    // that one is closed.
    pub(crate) fn open_child(&mut self) -> SceneWriter<'_, 'b> {
        let deeper = self.bank.deeper.get_or_insert_with(Box::default);
        SceneWriter::open(
            deeper,
            &mut *self.layers,
            self.shown.as_deref_mut(),
            self.depth + 1,
        )
    }

    // Ends the layer: its parts of the lists end where they stand.
    pub(crate) fn close(self) -> LayerIndex {
        self.bank.flush_loose();
        let layer = LayerIndex::at(self.layers.len());
        self.layers.push(LayerNode {
            depth: self.depth,
            start: self.start,
            end: self.bank.marks(),
            has_backdrop: self.has_backdrop,
        });
        layer
    }

    // Whether a backdrop in `layer`, a layer closed before, or in a child's
    // content reads what lies beneath.
    pub(crate) fn contains_backdrop(&self, layer: LayerIndex) -> bool {
        self.layers[layer.index()].has_backdrop
    }

    // The draws of `layer`, a layer that this one or a layer above it
    // opened beneath.
    #[inline]
    pub(crate) fn view(&self, layer: LayerIndex) -> SceneView<'_> {
        SceneView::at(&*self.layers, layer, (&*self.bank, self.depth))
    }

    // Where a window's walk records how it draws each record.
    pub(crate) fn shown(&mut self) -> Option<&mut ShownSink<'b>> {
        self.shown.as_deref_mut()
    }

    // Where a window's walk records how it draws each record, and the
    // rounded-rect shadows the layer pushed since `mark`, none without one.
    pub(crate) fn shown_with_shadows(
        &mut self,
        mark: Option<ShadowMark>,
    ) -> (Option<&mut ShownSink<'b>>, &[RRectShadowDraw]) {
        let shadows = mark.map_or(&[][..], |mark| &self.bank.rrect_shadows[mark.0..]);
        (self.shown.as_deref_mut(), shadows)
    }

    pub(crate) fn push_backdrop_layer(&mut self, mut layer: BackdropLayer) {
        self.bank.flush_loose();
        layer.z_index = self.bank.take_z();
        self.has_backdrop |= layer.alpha != 0.0;
        self.bank.backdrop_layers.push(layer);
    }

    pub(crate) fn push_retained_span(&mut self, span: RetainedSpan) {
        self.bank.retained_spans.push(span);
    }

    // Pushes `child`, and `extras` when it has any.
    #[expect(
        clippy::inline_always,
        reason = "out of line, a child pushed by value was copied twice with memcpy"
    )]
    #[inline(always)]
    pub(crate) fn push_child(&mut self, mut child: ChildLayer, extras: ChildExtras) {
        self.has_backdrop |= reads_backdrop(self.layers, &child, Some(&extras));
        if !extras.is_empty() {
            child.extras = Some(ExtrasIndex::at(self.bank.child_extras.len()));
            self.bank.child_extras.push(extras);
        }
        self.bank.children.push(child);
    }

    #[cfg(test)]
    pub(crate) fn runs(&mut self) -> &mut [RunDraw] {
        let start = self.start.runs;
        &mut self.bank.runs[start..]
    }

    #[cfg(test)]
    pub(crate) fn texts(&mut self) -> &mut [TextDraw] {
        let start = self.start.texts;
        &mut self.bank.texts[start..]
    }

    #[inline]
    pub(crate) fn rrect_shadows(&mut self) -> &mut [RRectShadowDraw] {
        let start = self.start.rrect_shadows;
        &mut self.bank.rrect_shadows[start..]
    }

    #[inline]
    // The layer's backdrops, which stay as pushed: the layer's backdrop
    // summary follows them.
    pub(crate) fn backdrop_layers(&self) -> &[BackdropLayer] {
        &self.bank.backdrop_layers[self.start.backdrop_layers..]
    }

    #[inline]
    // The layer's children, which stay as pushed: the layer's backdrop
    // summary follows them.
    pub(crate) fn children(&self) -> &[ChildLayer] {
        &self.bank.children[self.start.children..]
    }

    #[inline]
    pub(crate) fn draw_ops(&mut self) -> &mut [DrawOp] {
        let start = self.start.draw_ops;
        &mut self.bank.draw_ops[start..]
    }

    #[inline]
    pub(crate) fn images(&mut self) -> &mut [ImageDraw] {
        let start = self.start.images;
        &mut self.bank.images[start..]
    }

    #[inline]
    pub(crate) fn shadow_draws(&mut self) -> &mut [ShadowDraw] {
        let start = self.start.shadow_draws;
        &mut self.bank.shadow_draws[start..]
    }

    #[inline]
    pub(crate) fn effect_layers(&mut self) -> &mut [EffectLayer] {
        let start = self.start.effect_layers;
        &mut self.bank.effect_layers[start..]
    }
}

#[cfg(test)]
#[path = "tests/scene_writer_tests.rs"]
mod tests;

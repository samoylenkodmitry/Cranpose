use std::{
    any::{Any, TypeId},
    rc::Rc,
};

use cranpose_foundation::{ModifierNodeChain, NodeCapabilities, PlainElement as _};

use super::super::{
    DimensionConstraint, EdgeInsets, LayoutProperties, Point, ResolvedModifiers,
    layout_data::LayoutDataNode,
};
use crate::modifier_nodes::{
    AlignmentElement, FillDirection, FillElement, OffsetElement, PaddingElement, SizeElement,
    WeightElement,
};

// Works out the padding, layout properties and offset of `chain` from its
// layout nodes.
pub(super) fn resolve_modifiers(chain: &ModifierNodeChain) -> ResolvedModifiers {
    let resolution = collect(chain, NodeCapabilities::LAYOUT);
    let mut resolved = ResolvedModifiers::default();
    resolved.set_padding(resolution.padding);
    resolved.set_layout_properties(resolution.layout);
    resolved.set_offset(resolution.offset);
    resolved
}

// Works out the fill fractions of `chain` from its parent-data fill elements.
pub(super) fn resolve_fill_fractions(chain: &ModifierNodeChain) -> (f32, f32) {
    let mut fill_width = None;
    let mut fill_height = None;
    chain.for_each_forward_matching(NodeCapabilities::PARENT_DATA, |node_ref| {
        if let Some(fill) = node_ref.plain::<FillElement>() {
            let (horizontal, vertical) = fill.fills();
            if horizontal {
                fill_width.get_or_insert_with(|| fill.fraction());
            }
            if vertical {
                fill_height.get_or_insert_with(|| fill.fraction());
            }
        }
    });
    (
        fill_width.unwrap_or_default(),
        fill_height.unwrap_or_default(),
    )
}

// Works out the parent data of `chain` from its parent-data nodes.
pub(super) fn resolve_parent_data(chain: &ModifierNodeChain) -> cranpose_ui_layout::ParentData {
    let Resolution {
        layout,
        fill_width,
        fill_height,
        layout_data,
        ..
    } = collect(chain, NodeCapabilities::PARENT_DATA);
    let weight = layout.weight.unwrap_or_default();
    cranpose_ui_layout::ParentData {
        weight: weight.weight,
        fill: weight.fill,
        box_alignment: layout.box_alignment,
        row_alignment: layout.row_alignment,
        row_baseline: layout.row_baseline,
        column_alignment: layout.column_alignment,
        fill_width_fraction: fill_width.unwrap_or_default(),
        fill_height_fraction: fill_height.unwrap_or_default(),
        layout_data,
    }
}

// One walk over `chain`'s nodes of `kind`, from the outermost in.
fn collect(chain: &ModifierNodeChain, kind: NodeCapabilities) -> Resolution {
    let mut resolution = Resolution {
        direction: chain.layout_direction(),
        ..Resolution::default()
    };
    chain.for_each_forward_matching(kind, |node_ref| match node_ref.plain_words() {
        Some((fns, words)) => resolution.take_plain(fns, &words),
        None => {
            node_ref.with_node(|node| resolution.take(node.as_any()));
        }
    });
    resolution
}

// What a walk over a chain's layout nodes, from the outermost in, gathers
// for its resolved modifiers and parent data. Of each kind the parent reads,
// the outermost node wins, as Compose folds `modifyParentData` from the
// innermost node out.
#[derive(Default)]
struct Resolution {
    layout: LayoutProperties,
    padding: EdgeInsets,
    // The direction the chain's node reads, which mirrors its offsets.
    direction: crate::LayoutDirection,
    offset: Point,
    fill_width: Option<f32>,
    fill_height: Option<f32>,
    layout_data: Option<Rc<dyn cranpose_ui_layout::LayoutData>>,
}

impl Resolution {
    // Takes in the next plain element of the walk, of the type `fns`
    // tells, from its `words`.
    fn take_plain(&mut self, fns: &cranpose_foundation::PlainFns, words: &[u32]) {
        // One type lookup an element: each `read` asks for it again.
        let kind = fns.element_type();
        if kind == TypeId::of::<PaddingElement>() {
            self.padding += PaddingElement::from_words(words).padding();
        } else if kind == TypeId::of::<SizeElement>() {
            apply_size_node(&mut self.layout, &SizeElement::from_words(words));
        } else if kind == TypeId::of::<FillElement>() {
            self.take_fill(&FillElement::from_words(words));
        } else if kind == TypeId::of::<WeightElement>() {
            self.layout
                .weight
                .get_or_insert_with(|| WeightElement::from_words(words).layout_weight());
        } else if kind == TypeId::of::<AlignmentElement>() {
            apply_alignment(&mut self.layout, &AlignmentElement::from_words(words));
        } else if kind == TypeId::of::<OffsetElement>() {
            let delta = OffsetElement::from_words(words).offset(self.direction);
            self.offset.x += delta.x;
            self.offset.y += delta.y;
        }
    }

    // Takes in the next node of the walk.
    fn take(&mut self, node: &dyn Any) {
        if self.layout_data.is_none()
            && let Some(data) = node.downcast_ref::<LayoutDataNode>()
        {
            self.layout_data = Some(Rc::clone(data.data()));
        }
    }

    fn take_fill(&mut self, fill: &FillElement) {
        apply_fill_node(&mut self.layout, fill);
        let (horizontal, vertical) = fill.fills();
        if horizontal {
            self.fill_width.get_or_insert_with(|| fill.fraction());
        }
        if vertical {
            self.fill_height.get_or_insert_with(|| fill.fraction());
        }
    }
}

// Sets the alignments a parent reads from `element` that no outer one set.
fn apply_alignment(layout: &mut LayoutProperties, element: &AlignmentElement) {
    if layout.box_alignment.is_none() {
        layout.box_alignment = element.in_box();
    }
    if layout.column_alignment.is_none() {
        layout.column_alignment = element.in_column();
    }
    // A row alignment and a baseline alignment both set where a Row child
    // sits across it: the outer one of either kind wins.
    if layout.row_alignment.is_none() && !layout.row_baseline {
        layout.row_alignment = element.in_row();
        layout.row_baseline = element.on_row_baseline();
    }
}

fn apply_size_node(layout: &mut LayoutProperties, node: &SizeElement) {
    apply_size_axis(
        node.min_width(),
        node.max_width(),
        node.enforce_incoming(),
        &mut layout.width,
        &mut layout.min_width,
        &mut layout.max_width,
    );
    apply_size_axis(
        node.min_height(),
        node.max_height(),
        node.enforce_incoming(),
        &mut layout.height,
        &mut layout.min_height,
        &mut layout.max_height,
    );
}

// One axis of a size node: a range keeps its two bounds, a fixed side sets
// the dimension, and a required size sets both.
fn apply_size_axis(
    min: Option<f32>,
    max: Option<f32>,
    enforce_incoming: bool,
    dimension: &mut DimensionConstraint,
    min_slot: &mut Option<f32>,
    max_slot: &mut Option<f32>,
) {
    let fixed = min == max;
    if let (true, Some(size)) = (fixed, max.or(min)) {
        *dimension = DimensionConstraint::Points(size);
    }
    if fixed && enforce_incoming {
        return;
    }
    if let Some(min) = min {
        *min_slot = Some(min);
    }
    if let Some(max) = max {
        *max_slot = Some(max);
    }
}

fn apply_fill_node(layout: &mut LayoutProperties, node: &FillElement) {
    let fraction = node.fraction();
    match node.direction() {
        FillDirection::Horizontal => {
            layout.width = DimensionConstraint::Fraction(fraction);
        }
        FillDirection::Vertical => {
            layout.height = DimensionConstraint::Fraction(fraction);
        }
        FillDirection::Both => {
            layout.width = DimensionConstraint::Fraction(fraction);
            layout.height = DimensionConstraint::Fraction(fraction);
        }
    }
}

// Facts about a record's subtree that its walks branch on, worked out when a
// walk first reads them after a change and kept until the next change.
//
// A record keeps each fact only while the facts it follows from stand: its
// child facts follow from all its children's, and a containment that holds
// follows from every child's containment. A change forgets the fact it
// touches in its record and climbs while the records it reaches kept that
// fact, so a record that kept none ends the climb. Draws, sizes and places
// touch containment; the children a record holds, a pointer handler, a
// space and an origin sink touch the child facts. A record's own draw facts
// follow from its own draws alone.

use std::{cell::Cell, mem::size_of};

use cranpose_core::{RecordId, collections::growth_slack::GrowthSlack};
use cranpose_ui::GraphicsLayer;
#[cfg(feature = "window-damage")]
use cranpose_ui::Rect;
#[cfg(feature = "window-damage")]
use cranpose_ui_graphics::DrawPrimitive;

#[cfg(feature = "window-damage")]
use super::ItemRef;
use super::{Item, ItemKind, LayerProps, LayerRef, RecordFlags, SceneStore};
#[cfg(feature = "window-damage")]
use crate::graph::{CONTAINED_DRAW_SLACK, inflate_rect, rect_within};

#[cfg(feature = "window-damage")]
const CHILDREN_VALID: u32 = 1 << 0;
#[cfg(feature = "window-damage")]
const HIT_TARGETS: u32 = 1 << 1;
#[cfg(feature = "window-damage")]
const ORIGIN_SINKS: u32 = 1 << 2;
#[cfg(feature = "window-damage")]
const SPACE: u32 = 1 << 3;
#[cfg(feature = "window-damage")]
const FLAT_RETAINABLE: u32 = 1 << 4;
#[cfg(feature = "window-damage")]
const CONTAINED_VALID: u32 = 1 << 5;
#[cfg(feature = "window-damage")]
const CONTAINED_VALUE: u32 = 1 << 6;
#[cfg(feature = "window-damage")]
const OWN_VALID: u32 = 1 << 7;
#[cfg(feature = "window-damage")]
const OWN_PIXEL_SENSITIVE: u32 = 1 << 8;
#[cfg(feature = "window-damage")]
const OWN_DRAWN: u32 = 1 << 9;
#[cfg(feature = "window-damage")]
const ITEMS_SHIFT: u32 = 16;
#[cfg(feature = "window-damage")]
const CHILDREN_MASK: u32 =
    CHILDREN_VALID | HIT_TARGETS | ORIGIN_SINKS | SPACE | FLAT_RETAINABLE | (0xFFFF << ITEMS_SHIFT);
#[cfg(feature = "window-damage")]
const CONTAINED_MASK: u32 = CONTAINED_VALID | CONTAINED_VALUE;
#[cfg(feature = "window-damage")]
const OWN_MASK: u32 = OWN_VALID | OWN_PIXEL_SENSITIVE | OWN_DRAWN;

#[cfg(feature = "window-damage")]
#[derive(Clone, Copy, PartialEq, Eq)]
enum Containment {
    Within,
    Past,
}

// Packed per-record subtree facts (4 bytes total, down from 6).
#[cfg(feature = "window-damage")]
#[derive(Clone, Copy, Default)]
struct RowFacts(u32);

#[cfg(not(feature = "window-damage"))]
#[derive(Clone, Copy, Default)]
struct RowFacts {
    children: Option<ChildFacts>,
}

#[cfg(feature = "window-damage")]
const _: () = assert!(size_of::<RowFacts>() == 4, "RowFacts stays 4 bytes");

#[cfg(not(feature = "window-damage"))]
impl RowFacts {
    #[inline]
    fn children(self) -> Option<ChildFacts> {
        self.children
    }

    #[inline]
    fn set_children(&mut self, facts: ChildFacts) {
        self.children = Some(facts);
    }

    #[inline]
    fn take_children(&mut self) -> bool {
        self.children.take().is_some()
    }
}

#[cfg(feature = "window-damage")]
impl RowFacts {
    #[inline]
    fn children(self) -> Option<ChildFacts> {
        if self.0 & CHILDREN_VALID == 0 {
            return None;
        }
        Some(ChildFacts {
            hit_targets: self.0 & HIT_TARGETS != 0,
            origin_sinks: self.0 & ORIGIN_SINKS != 0,
            space: self.0 & SPACE != 0,
            flat_retainable: self.0 & FLAT_RETAINABLE != 0,
            subtree_items: (self.0 >> ITEMS_SHIFT) as u16,
        })
    }

    #[inline]
    fn set_children(&mut self, facts: ChildFacts) {
        let mut bits = (self.0 & !CHILDREN_MASK)
            | CHILDREN_VALID
            | (u32::from(facts.subtree_items) << ITEMS_SHIFT);
        if facts.hit_targets {
            bits |= HIT_TARGETS;
        }
        if facts.origin_sinks {
            bits |= ORIGIN_SINKS;
        }
        if facts.space {
            bits |= SPACE;
        }
        if facts.flat_retainable {
            bits |= FLAT_RETAINABLE;
        }
        self.0 = bits;
    }

    #[inline]
    fn take_children(&mut self) -> bool {
        let had = self.0 & CHILDREN_VALID != 0;
        self.0 &= !CHILDREN_MASK;
        had
    }

    #[inline]
    fn contained(self) -> Option<bool> {
        (self.0 & CONTAINED_VALID != 0).then_some(self.0 & CONTAINED_VALUE != 0)
    }

    #[inline]
    fn set_contained(&mut self, state: Containment) {
        let mut bits = (self.0 & !CONTAINED_MASK) | CONTAINED_VALID;
        if state == Containment::Within {
            bits |= CONTAINED_VALUE;
        }
        self.0 = bits;
    }

    #[inline]
    fn take_contained(&mut self) -> bool {
        let had = self.0 & CONTAINED_VALID != 0;
        self.0 &= !CONTAINED_MASK;
        had
    }

    #[inline]
    fn own(self) -> Option<OwnDrawFacts> {
        if self.0 & OWN_VALID == 0 {
            return None;
        }
        Some(OwnDrawFacts {
            pixel_sensitive: self.0 & OWN_PIXEL_SENSITIVE != 0,
            drawn: self.0 & OWN_DRAWN != 0,
        })
    }

    #[inline]
    fn set_own(&mut self, facts: OwnDrawFacts) {
        let mut bits = (self.0 & !OWN_MASK) | OWN_VALID;
        if facts.pixel_sensitive {
            bits |= OWN_PIXEL_SENSITIVE;
        }
        if facts.drawn {
            bits |= OWN_DRAWN;
        }
        self.0 = bits;
    }

    #[inline]
    fn clear_own(&mut self) {
        self.0 &= !OWN_MASK;
    }
}

/// What a record's own draws hold that decides how a renderer snaps them
/// to the pixel grid.
#[cfg(feature = "window-damage")]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OwnDrawFacts {
    /// Whether a text or an image is among them: content whose pixels must
    /// land on the grid.
    pub pixel_sensitive: bool,
    /// Whether one puts anything on the target beyond shadows and content
    /// slots.
    pub drawn: bool,
}

// Subtree facts propagated bottom-up from children: pointer handling, live
// window origins, 3D spaces, and (under `window-damage`) flat-retainability
// and saturating draw item count.
#[derive(Clone, Copy)]
struct ChildFacts {
    hit_targets: bool,
    origin_sinks: bool,
    space: bool,
    #[cfg(feature = "window-damage")]
    flat_retainable: bool,
    #[cfg(feature = "window-damage")]
    subtree_items: u16,
}

#[cfg(feature = "window-damage")]
#[inline]
pub(super) fn isolation_active(isolation: crate::graph::IsolationReasons) -> bool {
    isolation.explicit_offscreen
        || isolation.effect
        || isolation.blend_mode
        || isolation.group_opacity
}

#[derive(Clone, Default)]
pub(crate) struct Facts {
    rows: Vec<Cell<RowFacts>>,
}

impl Facts {
    // Adds the row of a new record, with no facts.
    pub(super) fn push_row(&mut self) {
        self.rows.push(Cell::default());
    }

    // Makes the freed row at `index`, which a new record takes, hold no
    // facts.
    pub(super) fn reopen_row(&mut self, index: usize) {
        self.rows[index].set(RowFacts::default());
    }

    pub(super) fn clear(&mut self) {
        self.rows.clear();
    }

    // Makes room for `rows` rows in all.
    pub(super) fn reserve_rows(&mut self, rows: usize) {
        self.rows
            .reserve_exact(rows.saturating_sub(self.rows.len()));
    }

    pub(super) fn heap_bytes(&self) -> usize {
        self.rows.capacity() * size_of::<Cell<RowFacts>>()
    }

    pub(super) fn trim_growth_slack(&mut self) {
        self.rows.trim_growth_slack();
    }

    pub(super) fn cut_rows(&mut self, len: usize) {
        super::growth_slack::cut_rows(&mut self.rows, len);
    }
}

// Forgets the containment of the record at `index` and of each ancestor
// whose containment followed from it.
#[cfg(feature = "window-damage")]
pub(super) fn forget_contained(store: &SceneStore, index: usize) {
    forget(store, index, RowFacts::take_contained);
}

// Forgets the child facts of the record at `index` and of each ancestor
// whose child facts followed from them.
pub(super) fn forget_children(store: &SceneStore, index: usize) {
    forget(store, index, RowFacts::take_children);
}

// Forgets the own draw facts of the record at `index`, whose own draws
// changed.
#[cfg(feature = "window-damage")]
pub(super) fn forget_own(store: &SceneStore, index: usize) {
    let row = &store.facts.rows[index];
    let mut facts = row.get();
    facts.clear_own();
    row.set(facts);
}

// Without window damage no reader asks for own draw facts.
#[cfg(not(feature = "window-damage"))]
#[inline]
pub(super) fn forget_own(_store: &SceneStore, _index: usize) {}

// Whether the record at `index` keeps its containment.
#[cfg(feature = "window-damage")]
pub(super) fn keeps_contained(store: &SceneStore, index: usize) -> bool {
    store.facts.rows[index].get().contained().is_some()
}

// Climbs from the record at `index` while `take` finds a fact the record
// kept, which it forgets.
fn forget(store: &SceneStore, index: usize, take: impl Fn(&mut RowFacts) -> bool) {
    let mut current = Some(index);
    while let Some(index) = current {
        let row = &store.facts.rows[index];
        let mut facts = row.get();
        if !take(&mut facts) {
            break;
        }
        row.set(facts);
        current = store.tree[index].parent.map(RecordId::index);
    }
}

#[inline]
pub(super) fn has_hit_targets(layer: LayerRef<'_>) -> bool {
    child_facts(layer).hit_targets
}

#[inline]
pub(super) fn has_origin_sinks(layer: LayerRef<'_>) -> bool {
    child_facts(layer).origin_sinks
}

#[inline]
pub(super) fn has_space(layer: LayerRef<'_>) -> bool {
    child_facts(layer).space
}

#[cfg(feature = "window-damage")]
#[inline]
pub(super) fn flat_retainable_items(layer: LayerRef<'_>) -> (bool, u16) {
    let facts = child_facts(layer);
    (facts.flat_retainable, facts.subtree_items)
}

#[cfg(feature = "window-damage")]
#[inline]
pub(super) fn cached_subtree_items(layer: LayerRef<'_>) -> Option<u16> {
    layer.store.facts.rows[layer.id.index()]
        .get()
        .children()
        .map(|facts| facts.subtree_items)
}

// Whether everything `layer` and its subtree draw lies within its local
// bounds, give or take the slack of antialiasing.
#[cfg(feature = "window-damage")]
#[inline]
pub(super) fn contained(layer: LayerRef<'_>) -> bool {
    match layer.store.facts.rows[layer.id.index()].get().contained() {
        Some(contained) => contained,
        None => work_out_contained(layer),
    }
}

#[cfg(feature = "window-damage")]
#[inline(never)]
fn work_out_contained(layer: LayerRef<'_>) -> bool {
    let row = &layer.store.facts.rows[layer.id.index()];
    let contained = layer.visual_clip_rect().is_some()
        || items_draw_within(
            layer,
            inflate_rect(layer.local_bounds(), CONTAINED_DRAW_SLACK),
        );
    let mut kept = row.get();
    kept.set_contained(if contained {
        Containment::Within
    } else {
        Containment::Past
    });
    row.set(kept);
    contained
}

#[cfg(feature = "window-damage")]
#[inline]
pub(super) fn own_draw_facts(layer: LayerRef<'_>) -> OwnDrawFacts {
    match layer.store.facts.rows[layer.id.index()].get().own() {
        Some(facts) => facts,
        None => work_out_own_draw_facts(layer),
    }
}

#[cfg(feature = "window-damage")]
#[inline(never)]
fn work_out_own_draw_facts(layer: LayerRef<'_>) -> OwnDrawFacts {
    let mut facts = OwnDrawFacts::default();
    layer.for_each_non_owned_item(|raw| {
        if raw.kind() == ItemKind::Child {
            return;
        }
        let (pixel_sensitive, drawn) = match ItemRef::of(layer.store, raw) {
            ItemRef::Text(_) => (true, true),
            ItemRef::Draw(draw) => (
                primitive_is_pixel_sensitive(&draw.primitive),
                !matches!(
                    draw.primitive,
                    DrawPrimitive::Content | DrawPrimitive::Shadow(_)
                ),
            ),
            ItemRef::Run(run) => (
                run.summary.has_text || run.summary.has_pixel_sensitive,
                run.summary.has_non_shadow,
            ),
            ItemRef::Shape(shape) => (false, shape.shape_count() > 0),
            ItemRef::Layer(_) | ItemRef::Leaf(_) => return,
        };
        facts.pixel_sensitive |= pixel_sensitive;
        facts.drawn |= drawn;
    });
    let row = &layer.store.facts.rows[layer.id.index()];
    let mut kept = row.get();
    kept.set_own(facts);
    row.set(kept);
    facts
}

#[cfg(feature = "window-damage")]
fn primitive_is_pixel_sensitive(primitive: &DrawPrimitive) -> bool {
    match primitive {
        DrawPrimitive::Blend { primitive, .. } => primitive_is_pixel_sensitive(primitive),
        DrawPrimitive::Image { .. } | DrawPrimitive::Text(_) => true,
        _ => false,
    }
}

#[inline]
fn child_facts(layer: LayerRef<'_>) -> ChildFacts {
    match layer.store.facts.rows[layer.id.index()].get().children() {
        Some(facts) => facts,
        None => work_out_child_facts(layer),
    }
}

#[cfg(feature = "window-damage")]
#[inline(never)]
fn work_out_child_facts(layer: LayerRef<'_>) -> ChildFacts {
    let row = &layer.store.facts.rows[layer.id.index()];
    let flags = layer.flags();
    let non_flat = RecordFlags::CLIP_TO_BOUNDS
        | RecordFlags::HAS_GRAPHICS_LAYER
        | RecordFlags::MOTION_ANIMATED
        | RecordFlags::TRANSLATED_CONTENT
        | RecordFlags::CASTS_SHADOW;
    let own_flat = flags.only(non_flat) == RecordFlags::default()
        && layer.store.tree[layer.id.index()].transform.is_none()
        && layer
            .props()
            .is_none_or(|props| !isolation_active(props.isolation));
    let mut facts = ChildFacts {
        hit_targets: layer.hit_test().is_some(),
        origin_sinks: flags.contains(RecordFlags::ORIGIN_SINKS),
        space: layer.graphics_layer().space.is_some(),
        flat_retainable: own_flat,
        subtree_items: 0,
    };
    let mut own_draws = 0u16;
    for item in layer.store.items(layer.id) {
        if let Some(child_id) = item.as_child() {
            let child = child_facts(LayerRef::new(layer.store, child_id));
            facts.hit_targets |= child.hit_targets;
            facts.origin_sinks |= child.origin_sinks;
            facts.space |= child.space;
            facts.flat_retainable &= child.flat_retainable;
            facts.subtree_items = facts.subtree_items.saturating_add(child.subtree_items);
        } else {
            own_draws = own_draws.saturating_add(1);
        }
    }
    facts.subtree_items = facts.subtree_items.saturating_add(own_draws);
    let mut kept = row.get();
    kept.set_children(facts);
    row.set(kept);
    facts
}

#[cfg(not(feature = "window-damage"))]
#[inline(never)]
fn work_out_child_facts(layer: LayerRef<'_>) -> ChildFacts {
    let row = &layer.store.facts.rows[layer.id.index()];
    let mut facts = ChildFacts {
        hit_targets: layer.hit_test().is_some(),
        origin_sinks: layer.flags().contains(RecordFlags::ORIGIN_SINKS),
        space: layer.graphics_layer().space.is_some(),
    };
    for child in layer.children() {
        let child = child_facts(child);
        facts.hit_targets |= child.hit_targets;
        facts.origin_sinks |= child.origin_sinks;
        facts.space |= child.space;
    }
    let mut kept = row.get();
    kept.set_children(facts);
    row.set(kept);
    facts
}

// Whether the items of `layer` put nothing outside `bounds` of it.
#[cfg(feature = "window-damage")]
fn items_draw_within(layer: LayerRef<'_>, bounds: Rect) -> bool {
    let items = layer.store.items(layer.id);
    let owned = layer.owned_leaves();
    let content_offset = layer.content_offset();
    let mut pos = 0usize;
    let mut leaf_cursor = 0usize;
    while pos < items.len() {
        while let Some(&leaf) = owned.get(leaf_cursor)
            && leaf.item_start() == pos
        {
            leaf_cursor += 1;
            pos += leaf.item_len();
            let origin = leaf.origin();
            if !(rect_within(
                inflate_rect(leaf.node_rect(), CONTAINED_DRAW_SLACK)
                    .translate(origin.x + content_offset.x, origin.y + content_offset.y),
                bounds,
            ) && leaf.draws_within_bounds())
            {
                return false;
            }
        }
        let Some(&raw) = items.get(pos) else {
            break;
        };
        pos += 1;
        let ok = match ItemRef::of(layer.store, raw) {
            ItemRef::Draw(_) => false,
            ItemRef::Text(text) => text.draws_within(bounds),
            ItemRef::Run(run) => run.draws_within(bounds),
            ItemRef::Shape(shape) => shape
                .coverage()
                .is_none_or(|covered| rect_within(covered, bounds)),
            ItemRef::Layer(child) => {
                let graphics_layer = child.graphics_layer();
                graphics_layer.shadow_elevation <= 0.0
                    && graphics_layer.render_effect.is_none()
                    && graphics_layer.backdrop_effect.is_none()
                    && rect_within(
                        child.transform_to_parent().bounds_for_rect(inflate_rect(
                            child.local_bounds(),
                            CONTAINED_DRAW_SLACK,
                        )),
                        bounds,
                    )
                    && contained(child)
            }
            ItemRef::Leaf(leaf) => {
                let origin = leaf.origin();
                rect_within(
                    inflate_rect(leaf.node_rect(), CONTAINED_DRAW_SLACK)
                        .translate(origin.x, origin.y),
                    bounds,
                ) && contained(leaf)
            }
        };
        if !ok {
            return false;
        }
    }
    true
}

// What of a record's properties its containment and reach and its parent's
// follow from: whether it draws offscreen and where its layer bounds lie.
pub(super) fn props_inputs(props: &LayerProps) -> (bool, Option<[u32; 4]>) {
    (
        props.isolation.group_opacity || props.isolation.explicit_offscreen,
        props.layer_bounds.map(|b| {
            [
                b.x.to_bits(),
                b.y.to_bits(),
                b.width.to_bits(),
                b.height.to_bits(),
            ]
        }),
    )
}

// What of a graphics layer its record's containment and reach and its
// parent's follow from: a clip, a shadow, and how far an effect or a backdrop
// reaches past the layer. A layer that only moves leaves them alone.
pub(super) fn layer_inputs(layer: &GraphicsLayer) -> (bool, bool, Option<u32>, Option<u32>) {
    (
        layer.clip,
        layer.shadow_elevation > 0.0,
        layer
            .render_effect
            .as_ref()
            .map(|effect| (effect.input_padding() + effect.output_padding()).to_bits()),
        layer
            .backdrop_effect
            .as_ref()
            .map(|backdrop| backdrop.output_padding().to_bits()),
    )
}

// Whether `old` and `new` hold the same children in the same order.
pub(super) fn same_children(old: &[Item], new: &[Item]) -> bool {
    fn children(items: &[Item]) -> impl Iterator<Item = Item> + '_ {
        items
            .iter()
            .copied()
            .filter(|item| item.kind() == ItemKind::Child)
    }
    children(old).eq(children(new))
}

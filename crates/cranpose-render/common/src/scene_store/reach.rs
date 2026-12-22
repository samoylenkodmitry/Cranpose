// Where a record's subtree draws: its reach, worked out when a reader asks
// for the records a change left stale, and its extent in its parent's space.

#[cfg(feature = "window-damage")]
use cranpose_core::RecordId;
#[cfg(feature = "window-damage")]
use cranpose_ui::Point;
use cranpose_ui::Rect;
#[cfg(feature = "window-damage")]
use cranpose_ui_graphics::{
    BlendMode, DrawPrimitive, RecordLane, ShadowPrimitive, expand_rect, primitive_coverage_rect,
};

#[cfg(feature = "window-damage")]
use super::{
    Item, ItemKind, ItemRef, LayerRef, OwnReachState, RecordFlags, RecordKind, SceneStore,
    own_marks,
};
#[cfg(feature = "window-damage")]
use crate::graph::{DrawPrimitiveNode, DrawRunNode};

/// Where a record's subtree draws, in one space.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Reach {
    /// It draws nothing.
    Empty,
    /// It draws within the rect.
    Finite(Rect),
    /// It may draw anywhere: paint whose bounds are not known, an elevation
    /// shadow, whose reach depends on the window's light, or a projection
    /// that reaches the eye plane.
    Unknown,
}

impl Reach {
    /// The reach of `rect`; `None` reads as unknown.
    pub fn of(rect: Option<Rect>) -> Self {
        rect.map_or(Self::Unknown, Self::Finite)
    }

    /// Where either draws.
    #[inline]
    #[must_use]
    pub fn union(self, other: Self) -> Self {
        match (self, other) {
            (Self::Unknown, _) | (_, Self::Unknown) => Self::Unknown,
            (Self::Empty, reach) | (reach, Self::Empty) => reach,
            (Self::Finite(a), Self::Finite(b)) => Self::Finite(a.union(b)),
        }
    }

    /// The part `clip` leaves; `None` cuts nothing.
    #[inline]
    #[must_use]
    pub fn within(self, clip: Option<Rect>) -> Self {
        let Some(clip) = clip else {
            return self;
        };
        match self {
            Self::Empty => Self::Empty,
            Self::Finite(rect) => rect.intersect(clip).map_or(Self::Empty, Self::Finite),
            Self::Unknown => Self::Finite(clip),
        }
    }

    /// The reach with its rect mapped by `map`; a rect mapped to a value
    /// that is not finite reads as unknown.
    #[inline]
    #[must_use]
    pub fn mapped(self, map: impl FnOnce(Rect) -> Rect) -> Self {
        let Self::Finite(rect) = self else {
            return self;
        };
        let mapped = map(rect);
        if mapped.x.is_finite()
            && mapped.y.is_finite()
            && mapped.width.is_finite()
            && mapped.height.is_finite()
        {
            Self::Finite(mapped)
        } else {
            Self::Unknown
        }
    }

    /// The rect, when the reach is finite.
    pub fn rect(self) -> Option<Rect> {
        match self {
            Self::Finite(rect) => Some(rect),
            Self::Empty | Self::Unknown => None,
        }
    }
}

/// What a record draws in its parent's space.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Extent {
    /// Where its subtree draws, placed by its transform and grown by its
    /// effects, beside its elevation shadow.
    pub reach: Reach,
    /// What casts its elevation shadow, whose reach depends on the
    /// window's light; `None` without one.
    pub caster: Option<ShadowCaster>,
}

/// A record's elevation shadow, in its parent's space.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShadowCaster {
    /// The record's bounds, placed by its transform.
    pub bounds: Rect,
    /// The elevation, scaled by the record's own scale.
    pub height: f32,
}

#[cfg(feature = "window-damage")]
fn placed_owned_reach(
    owned: &[super::OwnedLeaf],
    leaf_cursor: &mut usize,
    pos: usize,
    content_offset: Point,
    reach: Reach,
) -> Reach {
    while *leaf_cursor < owned.len() && owned[*leaf_cursor].item_range().end <= pos {
        *leaf_cursor += 1;
    }
    if let Some(leaf) = owned
        .get(*leaf_cursor)
        .filter(|leaf| leaf.item_range().contains(&pos))
    {
        let origin = leaf.origin();
        reach
            .mapped(|rect| rect.translate(origin.x + content_offset.x, origin.y + content_offset.y))
    } else {
        reach
    }
}

// Works out the reach of `id` when a change left it stale, after that of
// each of its children a change left stale.
#[cfg(feature = "window-damage")]
#[inline]
fn own_item_reach(store: &SceneStore, item: Item) -> Option<Reach> {
    match item.kind() {
        ItemKind::Shape => Some(
            store
                .shapes_coverage(item)
                .map_or(Reach::Empty, Reach::Finite),
        ),
        ItemKind::Text => Some(Reach::of(store.text(item).draw_bounds())),
        ItemKind::Draw => Some(draw_reach(store.draw(item))),
        ItemKind::Run => Some(run_reach(store.run(item))),
        ItemKind::Child => None,
    }
}

#[cfg(feature = "window-damage")]
#[inline]
pub(crate) fn child_reach_in_parent(
    store: &SceneStore,
    child: RecordId,
    parent_content_offset: Point,
) -> Reach {
    let idx = child.index();
    let row = &store.tree[idx];
    if row.transform.is_none() && !row.flags.contains(RecordFlags::HAS_GRAPHICS_LAYER) {
        let [px, py] = store.geo[idx].placement;
        let (ox, oy) = match row.kind {
            RecordKind::Leaf => (px + parent_content_offset.x, py + parent_content_offset.y),
            RecordKind::Layer | RecordKind::Wrapper => (
                px + 0.0 + parent_content_offset.x,
                py + 0.0 + parent_content_offset.y,
            ),
            RecordKind::DrawGroup => (px, py),
        };
        return store.reach(idx).mapped(|rect| rect.translate(ox, oy));
    }
    child_reach(LayerRef::new(store, child))
}

#[cfg(feature = "window-damage")]
pub(super) fn refresh(store: &mut SceneStore, id: RecordId) {
    let index = id.index();
    if !store.tree[index].flags.contains(RecordFlags::REACH_STALE) {
        return;
    }
    let span = store.tree[index].items;
    let content_offset = store.content_offset(id);
    let has_owned = !store.owned_leaves(id).is_empty();
    let shift_owned = content_offset != Point::default() && has_owned;
    let own_valid = !shift_owned && store.tree[index].reach_state.own_valid();
    let has_marks = !shift_owned
        && store.tree[index]
            .flags
            .contains(RecordFlags::OWN_MARKS_HELD);
    let mut own = if own_valid {
        stored_own_reach(store, id)
    } else {
        Reach::Empty
    };
    let scan_own_items = !own_valid && !has_marks;
    let mut has_child = false;
    {
        let items = store.items.span(span);
        let owned = store.owned_leaves(id);
        let mut leaf_cursor = 0usize;
        for (position, &item) in items.iter().enumerate() {
            if item.as_child().is_some() {
                has_child = true;
            } else if scan_own_items && let Some(reach) = own_item_reach(store, item) {
                let reach = if has_owned {
                    placed_owned_reach(owned, &mut leaf_cursor, position, content_offset, reach)
                } else {
                    reach
                };
                own = own.union(reach);
            }
        }
    }
    let mut children = Reach::Empty;
    if has_child {
        for position in 0..span.len() {
            if let Some(child) = store.items.span(span)[position].as_child() {
                refresh(store, child);
                children = children.union(child_reach_in_parent(store, child, content_offset));
            }
        }
    }
    if !own_valid && has_marks {
        own = own_marks::reach(store.marks.pool.span(store.warm[index].own_marks));
    }
    settle(store, id, own, children);
}

#[cfg(feature = "window-damage")]
#[inline]
pub(super) fn stored_own_reach(store: &SceneStore, id: RecordId) -> Reach {
    let index = id.index();
    match store.tree[index].reach_state.own_reach() {
        OwnReachState::Empty => Reach::Empty,
        OwnReachState::SameAsReach => Reach::Finite(store.geo[index].reach),
        OwnReachState::SideRect => store
            .marks
            .own_reach_rects
            .get(&id)
            .copied()
            .map_or(Reach::Unknown, Reach::Finite),
        OwnReachState::Unknown => Reach::Unknown,
    }
}

// Where the own draws of `layer` reach, read straight from its items when its
// cached own reach is not current.
#[cfg(feature = "window-damage")]
#[cold]
#[inline(never)]
pub(super) fn own_items_reach(layer: LayerRef<'_>) -> Reach {
    let content_offset = layer.content_offset();
    let owned = layer.owned_leaves();
    let mut leaf_cursor = 0usize;
    let mut own = Reach::Empty;
    for (pos, item) in layer.items().enumerate() {
        if let Some(reach) = own_draw_reach(item) {
            let reach = if owned.is_empty() {
                reach
            } else {
                placed_owned_reach(owned, &mut leaf_cursor, pos, content_offset, reach)
            };
            own = own.union(reach);
        }
    }
    own
}

#[cfg(feature = "window-damage")]
#[inline]
fn same_rect_bits(a: Rect, b: Rect) -> bool {
    a.x.to_bits() == b.x.to_bits()
        && a.y.to_bits() == b.y.to_bits()
        && a.width.to_bits() == b.width.to_bits()
        && a.height.to_bits() == b.height.to_bits()
}

#[cfg(feature = "window-damage")]
#[inline]
fn store_own_reach(store: &mut SceneStore, id: RecordId, own: Reach, clipped_reach: Reach) {
    let index = id.index();
    let had_side = store.tree[index].reach_state.own_reach() == OwnReachState::SideRect;
    let state = match own {
        Reach::Empty => OwnReachState::Empty,
        Reach::Unknown => OwnReachState::Unknown,
        Reach::Finite(rect) => {
            if matches!(clipped_reach, Reach::Finite(r) if same_rect_bits(r, rect)) {
                OwnReachState::SameAsReach
            } else {
                store.marks.own_reach_rects.insert(id, rect);
                store.tree[index]
                    .reach_state
                    .set_own_reach(OwnReachState::SideRect);
                return;
            }
        }
    };
    if had_side {
        store.marks.own_reach_rects.remove(&id);
    }
    store.tree[index].reach_state.set_own_reach(state);
}

// Where `child`, whose reach is worked out, draws in its parent's space; an
// elevation shadow may reach anywhere.
#[cfg(feature = "window-damage")]
pub(super) fn child_reach(child: LayerRef<'_>) -> Reach {
    let extent = child.extent();
    match extent.caster {
        Some(_) => Reach::Unknown,
        None => extent.reach,
    }
}

// Sets `id`'s clipped reach from `own` and `children`. Caches `own` for later
// `own_reach` reads and child-only refreshes.
#[cfg(feature = "window-damage")]
#[inline]
pub(crate) fn settle(store: &mut SceneStore, id: RecordId, own: Reach, children: Reach) {
    let index = id.index();
    let flags = store.tree[index].flags;
    let clip = if flags.contains(RecordFlags::CLIP_TO_BOUNDS)
        || flags.contains(RecordFlags::HAS_GRAPHICS_LAYER)
    {
        LayerRef::new(store, id).visual_clip_rect()
    } else {
        None
    };
    let clipped = own.union(children).within(clip);
    store.set_reach(index, clipped);
    store_own_reach(store, id, own, clipped);
    let flags = &mut store.tree[index].flags;
    *flags = flags.without(RecordFlags::REACH_STALE);
}

// Whether all that `inner` reaches lies within `outer`; an unknown reach
// holds nothing and is held by nothing.
#[cfg(feature = "window-damage")]
pub(super) fn holds(outer: Reach, inner: Reach) -> bool {
    match (outer, inner) {
        (_, Reach::Empty) => true,
        (Reach::Finite(outer), Reach::Finite(inner)) => {
            outer.x <= inner.x
                && outer.y <= inner.y
                && inner.x + inner.width <= outer.x + outer.width
                && inner.y + inner.height <= outer.y + outer.height
        }
        _ => false,
    }
}

// Where an own draw of a record draws, in the record's space; `None` for a
// child.
#[cfg(feature = "window-damage")]
pub(super) fn own_draw_reach(item: ItemRef<'_>) -> Option<Reach> {
    match item {
        ItemRef::Draw(draw) => Some(draw_reach(draw)),
        ItemRef::Text(text) => Some(Reach::of(text.draw_bounds())),
        ItemRef::Run(run) => Some(run_reach(run)),
        ItemRef::Shape(shape) => Some(shape.coverage().map_or(Reach::Empty, Reach::Finite)),
        ItemRef::Layer(_) | ItemRef::Leaf(_) => None,
    }
}

#[cfg(feature = "window-damage")]
fn draw_reach(draw: &DrawPrimitiveNode) -> Reach {
    primitive_reach(&draw.primitive).within(draw.clip)
}

#[cfg(feature = "window-damage")]
fn run_reach(run: &DrawRunNode) -> Reach {
    let reach = run.recording.bounds().map_or(Reach::Empty, Reach::Finite);
    if !run.summary.has_shadow {
        return reach;
    }
    let recording = &*run.recording;
    recording
        .segments_in(&run.segments)
        .filter(|segment| segment.lane == RecordLane::Others)
        .flat_map(|segment| &recording.others()[segment.range()])
        .fold(reach, |reach, primitive| {
            reach.union(primitive_reach(primitive))
        })
}

// Where `primitive` draws. A shadow's blur reaches past its shape by at most
// its radius and [`BLUR_PIXEL_SLACK`] pixels; at a raster scale under one,
// a renderer adds the pixels the logical units here leave out.
#[cfg(feature = "window-damage")]
fn primitive_reach(primitive: &DrawPrimitive) -> Reach {
    match primitive {
        DrawPrimitive::Blend { primitive, .. } => primitive_reach(primitive),
        DrawPrimitive::Shadow(ShadowPrimitive::Drop {
            shape, blur_radius, ..
        }) => primitive_reach(shape)
            .mapped(|rect| expand_rect(rect, blur_radius.max(0.0) + BLUR_PIXEL_SLACK)),
        DrawPrimitive::Shadow(ShadowPrimitive::Inner { clip_rect, .. }) => {
            Reach::Finite(*clip_rect)
        }
        primitive => Reach::of(primitive_coverage_rect(primitive)),
    }
}

/// The most device pixels a blur reaches past its radius: the scratch
/// block's rounding and the taps' tail.
pub const BLUR_PIXEL_SLACK: f32 = 17.0;

// The extent of `layer` in its parent's space.
#[cfg(feature = "window-damage")]
pub(super) fn extent(layer: LayerRef<'_>) -> Extent {
    let placement = layer.placement();
    let Some(graphics_layer) = layer.store().graphics_layer(layer.id()) else {
        return Extent {
            reach: layer.reach().mapped(|rect| placement.bounds_for_rect(rect)),
            caster: None,
        };
    };
    let effect = graphics_layer.render_effect.as_ref().map_or(0.0, |effect| {
        effect.input_padding() + effect.output_padding()
    });
    let backdrop = graphics_layer
        .backdrop_effect
        .as_ref()
        .map_or(Reach::Empty, |backdrop| {
            Reach::Finite(expand_rect(layer.local_bounds(), backdrop.output_padding()))
        });
    // A blend other than source-over, or an effect that does not keep
    // transparency, writes the layer's whole surface whatever its content
    // draws: a shader may paint a layer that holds nothing.
    let paints_surface = graphics_layer.blend_mode != BlendMode::SrcOver
        || graphics_layer
            .render_effect
            .as_ref()
            .is_some_and(|effect| !effect.preserves_transparency());
    let surface = if paints_surface {
        Reach::Finite(expand_rect(layer.local_bounds(), effect))
    } else {
        Reach::Empty
    };
    let space = graphics_layer.space.is_some();
    let reach = if space {
        Reach::Unknown
    } else {
        layer
            .reach()
            .mapped(|rect| expand_rect(rect, effect))
            .union(surface)
            .union(backdrop)
            .mapped(|rect| placement.bounds_for_rect(rect))
    };
    let caster = (graphics_layer.shadow_elevation > 0.0).then(|| ShadowCaster {
        bounds: placement.bounds_for_rect(layer.local_bounds()),
        height: crate::layer_shadow::shadow_height(graphics_layer),
    });
    Extent { reach, caster }
}

#[cfg(feature = "window-damage")]
#[expect(clippy::multiple_inherent_impl, reason = "one file per concern")]
impl SceneStore {
    #[inline]
    pub(crate) fn is_reach_stale(&self, id: RecordId) -> bool {
        self.tree[id.index()]
            .flags
            .contains(RecordFlags::REACH_STALE)
    }

    #[inline]
    pub(crate) fn child_reach_in_parent(
        &self,
        child: RecordId,
        parent_content_offset: Point,
    ) -> Reach {
        child_reach_in_parent(self, child, parent_content_offset)
    }

    #[inline]
    pub(crate) fn settle_fresh_reach(&mut self, id: RecordId, own: Reach, children: Reach) {
        settle(self, id, own, children);
    }
}

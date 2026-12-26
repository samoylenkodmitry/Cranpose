// One record of a store as its readers see it: the layer a renderer draws,
// hit testing walks and the inspector shows, under the names a layer of the
// render graph had.

use cranpose_core::{NodeId, RecordId, RecordRef, SceneUpdate, StoreId};
use cranpose_ui::{GraphicsLayer, Point, Rect, RenderEffect, Size};
use cranpose_ui_graphics::{BlendMode, ColorFilter, CompositingStrategy};

#[cfg(feature = "window-damage")]
use super::{Extent, OwnDrawFacts, Reach};
use super::{Item, ItemKind, LayerProps, Placement, RecordFlags, RecordKind, SceneStore, ShapeRef};
use crate::{
    graph::{
        CachePolicy, DrawPrimitiveNode, DrawRunNode, HitTestNode, IsolationReasons, PrimitivePhase,
        ProjectiveTransform, TextPrimitiveNode,
    },
    raster_cache::LayerRasterCacheHashes,
};

/// How a record's own draws relate to its subtree reach.
#[cfg(feature = "window-damage")]
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LayerOwnReach {
    /// The record draws nothing of its own.
    Empty,
    /// The record's own draws reach the same area as [`LayerRef::reach`].
    SameAsReach,
    /// The record's own draws reach an area distinct from [`LayerRef::reach`].
    Distinct(Reach),
}

/// One record of a [`SceneStore`]: a layer, a wrapper, a draw group or a
/// leaf drawn in its parent's layer.
#[derive(Clone, Copy)]
pub struct LayerRef<'a> {
    pub(super) store: &'a SceneStore,
    pub(super) id: RecordId,
}

/// One item of a record, in draw order.
#[derive(Clone, Copy)]
pub enum ItemRef<'a> {
    /// A child layer: a node's layer, a wrapper or a draw group.
    Layer(LayerRef<'a>),
    /// A layout node drawn in this record's layer, placed by a translation.
    Leaf(LayerRef<'a>),
    /// A draw primitive with its clip.
    Draw(&'a DrawPrimitiveNode),
    /// A text.
    Text(&'a TextPrimitiveNode),
    /// A run of one draw command's primitives.
    Run(&'a DrawRunNode),
    /// Shapes the store keeps in a chunk it shares among shape items.
    Shape(ShapeRef<'a>),
}

/// One draw-order entry of a record: either a regular item or a simple child
/// leaf owned directly in the record's item span.
#[derive(Clone, Copy)]
pub enum LayerEntry<'a> {
    /// A regular item belonging to the record itself or a child record.
    Item(ItemRef<'a>),
    /// A simple child leaf owned directly in the record's item span.
    OwnedLeaf(super::OwnedLeaf),
}

/// Draw-order iterator over a record's items and parent-owned leaves.
pub struct LayerEntries<'a> {
    store: &'a SceneStore,
    items: &'a [Item],
    owned: &'a [super::OwnedLeaf],
    pos: usize,
    leaf: usize,
}

impl<'a> Iterator for LayerEntries<'a> {
    type Item = LayerEntry<'a>;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        if let Some(&leaf) = self.owned.get(self.leaf)
            && leaf.item_start() == self.pos
        {
            self.leaf += 1;
            self.pos += leaf.item_len();
            return Some(LayerEntry::OwnedLeaf(leaf));
        }
        if let Some(&item) = self.items.get(self.pos) {
            self.pos += 1;
            return Some(LayerEntry::Item(ItemRef::of(self.store, item)));
        }
        let &leaf = self.owned.get(self.leaf)?;
        self.leaf += 1;
        Some(LayerEntry::OwnedLeaf(leaf))
    }
}

/// What a record and its subtree were at their last changes, and where the
/// record sat in its parent's layer: two values taken of one record agree
/// where nothing changed in between.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RecordChanges {
    store: StoreId,
    record: RecordRef,
    subtree: SceneUpdate,
    own: SceneUpdate,
    // The record's placement in its parent and its parent's content offset,
    // which together put it in its parent's layer.
    placed: SceneUpdate,
    parent_placed: SceneUpdate,
}

impl RecordChanges {
    /// The record the changes are of, with the generation of its row.
    #[inline]
    pub fn record(self) -> RecordRef {
        self.record
    }

    /// Whether nothing in the record's subtree changed between `self` and
    /// `other`.
    #[inline]
    pub fn same_subtree(self, other: Self) -> bool {
        (self.store, self.record, self.subtree) == (other.store, other.record, other.subtree)
    }

    /// Whether the record itself, its properties, draws and items, did not
    /// change between `self` and `other`, whatever changed beneath it.
    #[inline]
    pub fn same_own(self, other: Self) -> bool {
        (self.store, self.record, self.own) == (other.store, other.record, other.own)
    }

    /// Whether the record sat in one place in its parent's layer between
    /// `self` and `other`: neither it nor its parent's content moved.
    #[inline]
    pub fn same_place(self, other: Self) -> bool {
        (self.store, self.record, self.placed, self.parent_placed)
            == (other.store, other.record, other.placed, other.parent_placed)
    }

    /// Whether the record's subtree or its placement changed during `update`.
    #[cfg(feature = "window-damage")]
    #[inline]
    pub fn changed_in(self, update: SceneUpdate) -> bool {
        self.subtree == update || self.placed == update || self.parent_placed == update
    }

    /// Whether the record's own placement or its parent's content offset
    /// changed during `update`.
    #[cfg(feature = "window-damage")]
    #[inline]
    pub fn placed_in(self, update: SceneUpdate) -> bool {
        self.placed == update || self.parent_placed == update
    }

    /// Whether a descendant changed during `update` while the record's own
    /// content and placement stayed unchanged.
    #[cfg(feature = "window-damage")]
    #[inline]
    pub fn descendant_only_changed_in(self, update: SceneUpdate) -> bool {
        self.subtree == update
            && self.own != update
            && self.placed != update
            && self.parent_placed != update
    }
}

impl<'a> LayerRef<'a> {
    #[inline]
    pub(crate) fn new(store: &'a SceneStore, id: RecordId) -> Self {
        Self { store, id }
    }

    /// The store that holds the record.
    #[inline]
    pub fn store(self) -> &'a SceneStore {
        self.store
    }

    /// The record's id in its store.
    #[inline]
    pub fn id(self) -> RecordId {
        self.id
    }

    /// What the record draws for.
    #[inline]
    pub fn kind(self) -> RecordKind {
        self.store.tree[self.id.index()].kind
    }

    /// The layout node of a node's layer or leaf; `None` for a wrapper, a
    /// draw group and an overlay.
    #[inline]
    pub fn node_id(self) -> Option<NodeId> {
        match self.kind() {
            RecordKind::Layer | RecordKind::Leaf => self.owner(),
            RecordKind::Wrapper | RecordKind::DrawGroup => None,
        }
    }

    /// The node whose outer draws a wrapper holds.
    #[inline]
    pub fn wraps(self) -> Option<NodeId> {
        match self.kind() {
            RecordKind::Wrapper => self.owner(),
            RecordKind::Layer | RecordKind::Leaf | RecordKind::DrawGroup => None,
        }
    }

    /// [`Self::node_id`] and [`Self::wraps`] from one read of the record.
    #[inline]
    pub fn identity(self) -> (Option<NodeId>, Option<NodeId>) {
        let owner = self.owner();
        match self.kind() {
            RecordKind::Layer | RecordKind::Leaf => (owner, None),
            RecordKind::Wrapper => (None, owner),
            RecordKind::DrawGroup => (None, None),
        }
    }

    /// The layout node the record draws for, whatever its kind.
    #[inline]
    pub fn owner(self) -> Option<NodeId> {
        self.store.node(self.id)
    }

    /// The record that holds this one.
    #[inline]
    pub fn parent(self) -> Option<Self> {
        self.store.tree[self.id.index()]
            .parent
            .map(|parent| Self::new(self.store, parent))
    }

    /// The properties the record keeps beyond its fixed-size parts.
    #[inline]
    pub fn props(self) -> Option<&'a LayerProps> {
        self.store.props(self.id)
    }

    /// The record's flags.
    #[inline]
    pub fn flags(self) -> RecordFlags {
        self.store.tree[self.id.index()].flags
    }

    /// The node's rect, `(0, 0, size)`, where its pointer handlers are.
    #[inline]
    pub fn node_rect(self) -> Rect {
        self.store.geo[self.id.index()].node_rect()
    }

    /// The node's size.
    #[inline]
    pub fn size(self) -> Size {
        let [width, height] = self.store.geo[self.id.index()].size;
        Size { width, height }
    }

    #[expect(
        clippy::inline_always,
        reason = "the collect walk and the update call it for every record; out of line the gauntlet frame took 2% more instructions"
    )]
    /// The bounds of the layer, where its clip cuts, its transforms pivot and
    /// an offscreen pass draws it.
    #[inline(always)]
    pub fn local_bounds(self) -> Rect {
        if !self.flags().contains(RecordFlags::HAS_LAYER_BOUNDS) {
            return self.node_rect();
        }
        self.props()
            .and_then(|props| props.layer_bounds)
            .unwrap_or_else(|| self.node_rect())
    }

    /// The node's rect when it differs from [`Self::local_bounds`].
    #[inline]
    pub fn node_bounds(self) -> Option<Rect> {
        self.props()
            .and_then(|props| props.layer_bounds)
            .map(|_| self.node_rect())
    }

    /// The record's top left in its parent's layer: its placement and the
    /// parent's content offset. A leaf's transform moves it there.
    #[inline]
    pub fn origin(self) -> Point {
        self.store.origin(self.id)
    }

    /// Maps the record's space to its parent's content space, with the
    /// placement, the graphics layer transform and the parent's content
    /// offset applied.
    #[inline]
    pub fn transform_to_parent(self) -> ProjectiveTransform {
        self.store.transform_to_parent(self.id)
    }

    /// Where the record sits in its parent's layer: [`Self::transform_to_parent`]
    /// without making a transform of a point.
    #[inline]
    pub fn placement(self) -> Placement {
        self.store.placement(self.id)
    }

    /// Offset of the node's content box from its origin, where its children
    /// are placed.
    #[inline]
    pub fn content_offset(self) -> Point {
        self.store.content_offset(self.id)
    }

    /// Where layout placed the record within its parent's content, before
    /// the parent's content offset.
    #[inline]
    pub fn origin_in_parent(self) -> Point {
        self.store.origin_in_parent(self.id)
    }

    /// Whether the record lies in a motion context such as an animated
    /// scroll, where a renderer must not snap its content rigidly to the
    /// pixel grid.
    #[inline]
    pub fn motion_context_animated(self) -> bool {
        self.flags().contains(RecordFlags::MOTION_ANIMATED)
    }

    /// Whether the record moves its content as one translated block, so a
    /// renderer may snap that content to the pixel grid as a whole.
    #[inline]
    pub fn translated_content_context(self) -> bool {
        self.flags().contains(RecordFlags::TRANSLATED_CONTENT)
    }

    /// Translation of the content in a translated content context.
    #[inline]
    pub fn translated_content_offset(self) -> Point {
        self.props()
            .map_or_default(|props| props.translated_content_offset)
    }

    /// Whether the record stores a custom graphics layer.
    #[inline]
    pub fn has_graphics_layer(self) -> bool {
        self.flags().contains(RecordFlags::HAS_GRAPHICS_LAYER)
    }

    /// The graphics layer properties; defaults when none were set.
    #[inline]
    pub fn graphics_layer(self) -> &'a GraphicsLayer {
        self.store
            .graphics_layer(self.id)
            .unwrap_or(&GraphicsLayer::DEFAULT)
    }

    // Whether the record's graphics layer lies in 3D.
    #[inline]
    pub(crate) fn in_space(self) -> bool {
        self.store.in_space(self.id)
    }

    /// Whether the record cuts its content to its local bounds.
    #[inline]
    pub fn clip_to_bounds(self) -> bool {
        self.flags().contains(RecordFlags::CLIP_TO_BOUNDS)
    }

    /// Whether the record's own content, properties, or placement changed in
    /// an update after the one that created it.
    #[cfg(feature = "window-damage")]
    #[inline]
    pub fn was_mutated(self) -> bool {
        self.flags().contains(RecordFlags::MUTATED)
    }

    /// Whether update `update` changed the record's own content or properties
    /// and an earlier one made the record.
    #[cfg(feature = "window-damage")]
    #[inline]
    pub fn started_to_change(self, update: SceneUpdate) -> bool {
        self.was_mutated() && self.store.tree[self.id.index()].content_rev == update
    }

    /// Pointer handling of the node.
    #[inline]
    pub fn hit_test(self) -> Option<&'a HitTestNode> {
        self.props().and_then(|props| props.hit_test.as_ref())
    }

    /// Whether the record or a record beneath it handles pointers.
    #[inline]
    pub fn has_hit_targets(self) -> bool {
        super::facts::has_hit_targets(self)
    }

    /// Whether the record's subtree publishes live window origins: a text
    /// field's popup anchor, a scroll container's viewport rect.
    #[inline]
    pub fn has_origin_sinks(self) -> bool {
        super::facts::has_origin_sinks(self)
    }

    /// Whether the record or a record beneath it is a scene, a mesh surface
    /// or a 3D transform.
    #[inline]
    pub fn has_space(self) -> bool {
        super::facts::has_space(self)
    }

    /// Whether the record and every record beneath it draw flat in place with
    /// no graphics layer, transform, isolation or motion context, and the
    /// saturating count of draw items in the subtree.
    #[cfg(feature = "window-damage")]
    #[inline]
    pub fn flat_retainable_items(self) -> (bool, u16) {
        super::facts::flat_retainable_items(self)
    }

    /// Cached draw item count of the record's subtree when child facts are
    /// already computed, or `None` without walking the subtree.
    #[cfg(feature = "window-damage")]
    #[inline]
    pub fn cached_subtree_items(self) -> Option<u16> {
        super::facts::cached_subtree_items(self)
    }

    /// What the record's own draws hold that decides how a renderer snaps
    /// them to the pixel grid.
    #[cfg(feature = "window-damage")]
    #[inline]
    pub fn own_draw_facts(self) -> OwnDrawFacts {
        super::facts::own_draw_facts(self)
    }

    /// Where the record's subtree draws, in its own space: what its items
    /// draw and its children's extents, within its clip. A change beneath
    /// the record since [`SceneStore::refresh_reach`] leaves it unknown.
    #[cfg(feature = "window-damage")]
    pub fn reach(self) -> Reach {
        if self.flags().contains(RecordFlags::REACH_STALE) {
            return Reach::Unknown;
        }
        self.store.reach(self.id.index())
    }

    /// Whether the record is a leaf whose last redraw changed only where it
    /// reached at the [`SceneStore::refresh_reach`] before that redraw. Such
    /// a leaf redraws within where it drew then, as long as it did not move.
    #[cfg(feature = "window-damage")]
    #[inline]
    pub fn redrawn_within(self) -> bool {
        self.flags().contains(RecordFlags::REDRAWN_WITHIN)
    }

    /// Where the record's own draws reach, beside its children's, in its
    /// own space and within its clip. A change beneath the record since
    /// [`SceneStore::refresh_reach`] leaves it unknown.
    #[cfg(feature = "window-damage")]
    pub fn own_reach(self) -> Reach {
        if self.flags().contains(RecordFlags::REACH_STALE) {
            return Reach::Unknown;
        }
        let index = self.id.index();
        let states = self.store.tree[index].states;
        if !states.own_valid() {
            return super::reach::own_items_reach(self).within(self.visual_clip_rect());
        }
        match states.own_reach() {
            super::OwnReachState::Empty => Reach::Empty,
            super::OwnReachState::SameAsReach => Reach::Finite(self.store.geo[index].reach),
            super::OwnReachState::Unknown => Reach::Unknown.within(self.visual_clip_rect()),
            super::OwnReachState::SideRect => {
                super::reach::stored_own_reach(self.store, self.id).within(self.visual_clip_rect())
            }
        }
    }

    /// [`Self::reach`] and how the record's own draws relate to it, from one
    /// read of the record.
    #[cfg(feature = "window-damage")]
    #[inline]
    pub fn reaches(self) -> (Reach, LayerOwnReach) {
        if self.flags().contains(RecordFlags::REACH_STALE) {
            return (Reach::Unknown, LayerOwnReach::SameAsReach);
        }
        let index = self.id.index();
        let states = self.store.tree[index].states;
        let reach = match states.reach() {
            super::ReachState::Empty => Reach::Empty,
            super::ReachState::Finite => Reach::Finite(self.store.geo[index].reach),
            super::ReachState::Unknown => Reach::Unknown,
        };
        if !states.own_valid() {
            let own = super::reach::own_items_reach(self).within(self.visual_clip_rect());
            return (reach, LayerOwnReach::Distinct(own));
        }
        let own = match states.own_reach() {
            super::OwnReachState::Empty => LayerOwnReach::Empty,
            super::OwnReachState::SameAsReach => LayerOwnReach::SameAsReach,
            super::OwnReachState::Unknown => {
                LayerOwnReach::Distinct(Reach::Unknown.within(self.visual_clip_rect()))
            }
            super::OwnReachState::SideRect => LayerOwnReach::Distinct(
                super::reach::stored_own_reach(self.store, self.id).within(self.visual_clip_rect()),
            ),
        };
        (reach, own)
    }

    /// What the record draws in its parent's space.
    #[cfg(feature = "window-damage")]
    pub fn extent(self) -> Extent {
        super::reach::extent(self)
    }

    /// Whether everything the record's subtree draws lies within its local
    /// bounds, give or take [`crate::graph::CONTAINED_DRAW_SLACK`].
    #[cfg(feature = "window-damage")]
    #[inline]
    pub fn draws_within_bounds(self) -> bool {
        super::facts::contained(self)
    }

    /// The reasons the record is drawn through its own offscreen buffer.
    #[inline]
    pub fn isolation(self) -> IsolationReasons {
        self.props().map_or_default(|props| props.isolation)
    }

    /// Whether the record's own composition needs its content on a texture
    /// of its own: a reason to draw offscreen, or a graphics layer that
    /// composites apart.
    #[inline]
    pub fn needs_surface(self) -> bool {
        self.has_layer_state() && self.composes_apart()
    }

    /// [`Self::needs_surface`] of a record whose graphics layer the caller
    /// has already read.
    #[inline]
    pub fn needs_surface_with(self, graphics: &GraphicsLayer) -> bool {
        self.has_layer_state() && self.composes_apart_with(graphics)
    }

    // A record with neither properties nor a graphics layer draws in place.
    #[inline]
    fn has_layer_state(self) -> bool {
        self.flags()
            .only(RecordFlags::HAS_PROPS | RecordFlags::HAS_GRAPHICS_LAYER)
            != RecordFlags::default()
    }

    #[inline(never)]
    fn composes_apart(self) -> bool {
        composes_apart(self.graphics_layer(), self.isolation())
    }

    #[inline(never)]
    fn composes_apart_with(self, graphics: &GraphicsLayer) -> bool {
        composes_apart(graphics, self.isolation())
    }

    /// The phase a draw group paints in among its node's own draws; `None`
    /// for every other kind.
    pub fn draw_phase(self) -> Option<PrimitivePhase> {
        (self.kind() == RecordKind::DrawGroup).then(|| {
            if self.flags().contains(RecordFlags::AFTER_CHILDREN) {
                PrimitivePhase::AfterChildren
            } else {
                PrimitivePhase::BeforeChildren
            }
        })
    }

    /// Whether a renderer may keep the record's pixels between frames.
    #[inline]
    pub fn cache_policy(self) -> CachePolicy {
        self.props().map_or_default(|props| props.cache_policy)
    }

    #[expect(
        clippy::inline_always,
        reason = "the collect walk and the update call it for every record; out of line the gauntlet frame took 2% more instructions"
    )]
    /// The rectangle that cuts the content and pointer hits: the local
    /// bounds when the record clips to them or its graphics layer clips.
    #[inline(always)]
    pub fn clip_rect(self) -> Option<Rect> {
        (self.clip_to_bounds() || self.graphics_layer().clip).then(|| self.local_bounds())
    }

    /// Where the record's own shadow is cut: its bounds when it clips its
    /// content to them. A graphics-layer clip leaves the shadow whole.
    #[inline]
    pub fn shadow_clip(self) -> Option<Rect> {
        self.clip_to_bounds().then(|| self.local_bounds())
    }

    #[expect(
        clippy::inline_always,
        reason = "the collect walk and the update call it for every record; out of line the gauntlet frame took 2% more instructions"
    )]
    /// Where the record's drawing is cut: its clip or, when it composites
    /// through an offscreen buffer for its alpha or by request, its bounds.
    #[inline(always)]
    pub fn visual_clip_rect(self) -> Option<Rect> {
        let clip = self.clip_rect();
        if clip.is_some() {
            return clip;
        }
        self.cut_by_isolation().then(|| self.local_bounds())
    }

    #[expect(
        clippy::inline_always,
        reason = "the collect walk calls it for every record; out of line the gauntlet frame took 2.5 M more instructions"
    )]
    /// [`Self::visual_clip_rect`] of the record whose graphics layer
    /// `graphics` and local bounds `bounds` a reader holds already.
    #[inline(always)]
    pub fn visual_clip_of(self, graphics: &GraphicsLayer, bounds: Rect) -> Option<Rect> {
        (self.clip_to_bounds() || graphics.clip || self.cut_by_isolation()).then_some(bounds)
    }

    // Whether the record composites through an offscreen buffer for its
    // alpha or by request, which cuts its drawing to its bounds.
    #[inline]
    fn cut_by_isolation(self) -> bool {
        let isolation = self.isolation();
        isolation.group_opacity || isolation.explicit_offscreen
    }

    /// The render effect applied to the record's content.
    #[inline]
    pub fn effect(self) -> Option<&'a RenderEffect> {
        self.graphics_layer().render_effect.as_ref()
    }

    /// The effect applied to what lies behind the record.
    #[inline]
    pub fn backdrop(self) -> Option<&'a RenderEffect> {
        self.graphics_layer().backdrop_effect.as_ref()
    }

    /// Alpha of the record from 0.0 (transparent) to 1.0 (opaque).
    #[inline]
    pub fn opacity(self) -> f32 {
        self.graphics_layer().alpha
    }

    /// How the record composites onto what lies beneath it.
    #[inline]
    pub fn blend_mode(self) -> BlendMode {
        self.graphics_layer().blend_mode
    }

    /// The color filter applied to the record's content.
    #[inline]
    pub fn color_filter(self) -> Option<&'a ColorFilter> {
        self.graphics_layer().color_filter.as_ref()
    }

    /// Hash of everything the record draws into its target. Equal hashes
    /// mean cached pixels are still valid.
    pub fn target_content_hash(self) -> u64 {
        self.raster_cache_hashes().target_content
    }

    /// Hash of everything the record draws into its target under a translated
    /// content context that ignores `motion_context_animated` throughout the
    /// subtree.
    pub fn translated_target_content_hash(self) -> u64 {
        let index = self.id.index();
        let subtree_rev = self.store.tree[index].subtree_rev;
        self.store
            .hashes
            .translated_content(index, subtree_rev, || {
                super::content_hash::translated_target_content_hash(self)
            })
    }

    /// Hash of the record's content like [`Self::target_content_hash`],
    /// without the translated content offset, so it stays equal while the
    /// content only moves.
    pub fn motion_source_content_hash(self) -> u64 {
        super::content_hash::motion_source_content_hash(self)
    }

    /// Hash of the record's render effect, for keying cached effect output.
    pub fn effect_hash(self) -> u64 {
        self.raster_cache_hashes().effect
    }

    fn raster_cache_hashes(self) -> LayerRasterCacheHashes {
        let index = self.id.index();
        let subtree_rev = self.store.tree[index].subtree_rev;
        self.store.hashes.hashes(index, subtree_rev, || {
            super::content_hash::raster_cache_hashes(self)
        })
    }

    /// Whether what the record draws changed in scene update `update` and in
    /// the one before it, so a raster cache keyed on its content would miss
    /// again.
    #[cfg(feature = "window-damage")]
    pub fn content_churns(self, update: SceneUpdate) -> bool {
        self.props()
            .is_some_and(|props| props.content_run.churns(update))
    }

    /// What the record and its subtree were at their last changes, and
    /// where it sat in its parent's layer.
    #[inline]
    pub fn changes(self) -> RecordChanges {
        let row = &self.store.tree[self.id.index()];
        let parent_placed = row.parent.map_or_else(SceneUpdate::default, |parent| {
            self.store.tree[parent.index()].place_rev
        });
        RecordChanges {
            store: self.store.id(),
            record: self.store.record_ref(self.id),
            subtree: row.subtree_rev,
            own: row.content_rev,
            placed: row.place_rev,
            parent_placed,
        }
    }

    /// Whether the record itself, its properties, draws and items, changed
    /// since `held` at most by the offset at which it moves its translated
    /// content, whatever changed beneath it. A record that draws nothing of
    /// its own keeps its children through such a change.
    #[inline]
    pub fn only_translated_since(self, held: RecordChanges) -> bool {
        let now = self.changes();
        now.same_own(held)
            || self
                .props()
                .is_some_and(|props| props.translate_run.covers(held.own, now.own))
    }

    /// How many items the record holds.
    #[inline]
    pub fn item_count(self) -> usize {
        self.store.items(self.id).len()
    }

    /// Resolves a raw `item` belonging to this record's store.
    #[inline]
    pub fn resolve_item(self, item: Item) -> ItemRef<'a> {
        ItemRef::of(self.store, item)
    }

    /// The record's item at `index` in draw order, read without the items
    /// before it.
    #[inline]
    pub fn item(self, index: usize) -> Option<ItemRef<'a>> {
        let item = *self.store.items(self.id).get(index)?;
        Some(ItemRef::of(self.store, item))
    }

    /// The record's items in draw order.
    #[inline]
    pub fn items(self) -> impl DoubleEndedIterator<Item = ItemRef<'a>> + ExactSizeIterator + 'a {
        let store = self.store;
        store
            .items(self.id)
            .iter()
            .map(move |item| ItemRef::of(store, *item))
    }

    /// The kinds of the record's items in draw order, read without the
    /// items themselves.
    #[inline]
    pub fn item_kinds(self) -> impl Iterator<Item = ItemKind> + 'a {
        self.store.items(self.id).iter().map(|item| item.kind())
    }

    /// The record's own draws in draw order: its items without its children.
    #[inline]
    pub fn own_draws(self) -> impl Iterator<Item = ItemRef<'a>> + 'a {
        let store = self.store;
        store
            .items(self.id)
            .iter()
            .filter(|item| item.kind() != ItemKind::Child)
            .map(move |item| ItemRef::of(store, *item))
    }

    /// The child records among the items, in draw order.
    #[inline]
    pub fn children(self) -> impl DoubleEndedIterator<Item = Self> + 'a {
        let store = self.store;
        store
            .items(self.id)
            .iter()
            .filter_map(move |item| item.as_child().map(|child| Self::new(store, child)))
    }

    /// Simple child leaves whose draws and text sit directly in this record's
    /// item span, sorted by item position.
    #[inline]
    pub fn owned_leaves(self) -> &'a [super::OwnedLeaf] {
        self.store.owned_leaves(self.id)
    }

    /// Whether this record owns any simple child leaves in its item span.
    #[inline]
    pub fn has_owned_leaves(self) -> bool {
        !self.owned_leaves().is_empty()
    }

    /// Whether any owned child leaf in this record draws pixel-sensitive
    /// content (text or image).
    #[inline]
    pub fn has_pixel_sensitive_owned_leaf(self) -> bool {
        self.owned_leaves()
            .iter()
            .any(|leaf| leaf.pixel_sensitive())
    }

    /// The record's items in `range` in draw order.
    #[inline]
    pub fn items_in(self, range: std::ops::Range<usize>) -> impl Iterator<Item = ItemRef<'a>> + 'a {
        let store = self.store;
        store.items(self.id)[range]
            .iter()
            .map(move |item| ItemRef::of(store, *item))
    }

    /// Walks this record's regular items and parent-owned leaves in draw order.
    #[inline]
    pub fn entries(self) -> LayerEntries<'a> {
        LayerEntries {
            store: self.store,
            items: self.store.items(self.id),
            owned: self.store.owned_leaves(self.id),
            pos: 0,
            leaf: 0,
        }
    }

    // Walks raw item handles belonging to this record itself or its child
    // records, skipping items owned by parent-owned leaves without constructing
    // `ItemRef` for skipped entries.
    #[cfg(feature = "window-damage")]
    #[inline]
    pub(super) fn for_each_non_owned_item(self, mut visit: impl FnMut(Item)) {
        let items = self.store.items(self.id);
        let owned = self.owned_leaves();
        let mut pos = 0usize;
        let mut leaf = 0usize;
        while pos < items.len() {
            while let Some(&owned_leaf) = owned.get(leaf)
                && owned_leaf.item_start() == pos
            {
                leaf += 1;
                pos += owned_leaf.item_len();
            }
            let Some(&raw) = items.get(pos) else {
                break;
            };
            pos += 1;
            visit(raw);
        }
    }
}

impl<'a> ItemRef<'a> {
    #[expect(
        clippy::inline_always,
        reason = "the collect walk and the update call it for every record; out of line the gauntlet frame took 2% more instructions"
    )]
    #[inline(always)]
    pub(crate) fn of(store: &'a SceneStore, item: Item) -> Self {
        match item.kind() {
            ItemKind::Child => {
                let child = LayerRef::new(
                    store,
                    RecordId::from_index(item.index()).expect("a child item names a record row"),
                );
                match child.kind() {
                    RecordKind::Leaf => Self::Leaf(child),
                    RecordKind::Layer | RecordKind::Wrapper | RecordKind::DrawGroup => {
                        Self::Layer(child)
                    }
                }
            }
            ItemKind::Draw => Self::Draw(store.draw(item)),
            ItemKind::Text => Self::Text(store.text(item)),
            ItemKind::Run => Self::Run(store.run(item)),
            ItemKind::Shape => Self::Shape(store.shapes(item)),
        }
    }
}

#[inline]
fn composes_apart(graphics: &GraphicsLayer, isolation: IsolationReasons) -> bool {
    isolation.explicit_offscreen
        || isolation.effect
        || isolation.blend_mode
        || isolation.group_opacity
        || graphics.compositing_strategy == CompositingStrategy::Offscreen
        || crate::layer_composition::layer_requires_isolation(graphics)
}

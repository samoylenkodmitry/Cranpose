//! Zero-allocation borrowed slice views and sparse shared caching for layout nodes.

use std::{any::TypeId, marker::PhantomData, ops::Deref, rc::Rc};

use cranpose_foundation::{ModifierNodeChain, SingleNodeRef};
use cranpose_ui_graphics::{
    CornerRadii, EdgeInsets, Rect, RoundedCornerShape, ShapeRecorder, Size,
};

use super::{
    DrawnText, ModifierNodeSlices,
    snapshot::{chain_has_slice_work, collect_modifier_slices_into, try_collect_single_text_slice},
};
use crate::{
    draw::DrawCommand,
    modifier::{
        Color, CoordinatorRect, ModifierChainHandle, packed::PackedColor,
        packed_chain::packed_of_chain,
    },
    text_modifier_node::TextModifierNode,
    widgets::nodes::LayoutParts,
};

/// A layout node's [`ModifierNodeSlices`]: synthesized on the stack for common
/// simple chains, or shared via an `Rc` for general chains.
pub struct ModifierSlicesRef<'a> {
    read: SlicesRead,
    _borrow: PhantomData<&'a ModifierNodeSlices>,
}

enum SlicesRead {
    Inline(ModifierNodeSlices),
    Shared(Rc<ModifierNodeSlices>),
}

impl Deref for ModifierSlicesRef<'_> {
    type Target = ModifierNodeSlices;

    #[inline]
    fn deref(&self) -> &Self::Target {
        match &self.read {
            SlicesRead::Inline(slices) => slices,
            SlicesRead::Shared(slices) => slices,
        }
    }
}

// What a layout node's slices are collected from.
pub(crate) struct SlicesSource<'a> {
    pub(crate) chain: &'a ModifierNodeChain,
    pub(crate) parts: &'a Rc<LayoutParts>,
    pub(crate) density: f32,
}

impl ModifierSlicesRef<'_> {
    #[inline]
    pub(crate) fn empty() -> Self {
        Self::inline(ModifierNodeSlices::default())
    }

    #[inline]
    pub(crate) fn inline(slices: ModifierNodeSlices) -> Self {
        Self {
            read: SlicesRead::Inline(slices),
            _borrow: PhantomData,
        }
    }

    #[inline]
    pub(crate) fn from_shared(slices: Rc<ModifierNodeSlices>) -> Self {
        Self {
            read: SlicesRead::Shared(slices),
            _borrow: PhantomData,
        }
    }

    pub(crate) fn aside(source: &SlicesSource<'_>) -> Self {
        if !chain_has_slice_work(source.chain) {
            return Self::empty();
        }
        Self::from_shared(collect_slices_aside(source))
    }

    /// The shared `Rc` that holds the slices, when they live in one: a node
    /// whose slices hit-test keeps them shared.
    #[inline]
    pub fn shared(&self) -> Option<&Rc<ModifierNodeSlices>> {
        match &self.read {
            SlicesRead::Shared(shared) => Some(shared),
            SlicesRead::Inline(_) => None,
        }
    }
}

/// A single plain background fill synthesized directly from a packed modifier
/// chain without heap allocation or weak-reference churn.
#[derive(Clone, Copy)]
pub struct InlineBackground<'a> {
    color: PackedColor,
    corner_radius: f32,
    ordinal: u32,
    parts: &'a LayoutParts,
}

impl InlineBackground<'_> {
    /// The color the background fills with.
    #[inline]
    pub fn color(&self) -> Color {
        match self.color {
            PackedColor::Srgb8(color) => {
                Color::from_rgba_u8(color[0], color[1], color[2], color[3])
            }
            PackedColor::Full(color) => color,
        }
    }

    /// The rect the background fills in a node of `size`, with the radii of
    /// its corners when a corner shape rounds it.
    #[inline]
    pub fn shape_in(&self, size: Size) -> (Rect, Option<CornerRadii>) {
        let rect = self
            .parts
            .placed_coordinator_rect(self.ordinal as usize, size)
            .unwrap_or_else(|| Rect::from_size(size));
        let radii = (!self.corner_radius.is_nan()).then(|| {
            RoundedCornerShape::uniform(self.corner_radius).resolve(rect.width, rect.height)
        });
        (rect, radii)
    }

    /// Records the background into `recorder` as `shape`, which
    /// [`Self::shape_in`] gives for the node's size.
    #[inline]
    pub fn record(&self, shape: (Rect, Option<CornerRadii>), recorder: &mut ShapeRecorder) {
        crate::background_draw::record_background_shape(self.color(), shape, recorder);
    }
}

/// Borrowed view of a layout node's modifier slices for scene lowering:
/// zero-allocation and zero-refcount for empty, single-background, and
/// single-text chains, borrowing a cached [`ModifierNodeSlices`] otherwise.
#[derive(Clone, Copy)]
pub struct NodeSlices<'a>(NodeSlicesRepr<'a>);

#[derive(Clone, Copy)]
enum NodeSlicesRepr<'a> {
    Empty,
    SingleBackground(InlineBackground<'a>),
    SingleText {
        node: SingleNodeRef<'a>,
        parts: &'a LayoutParts,
    },
    Shared(&'a Rc<ModifierNodeSlices>),
}

impl<'a> NodeSlices<'a> {
    /// Whether this node uses one of the simple inline representations
    /// (empty, single plain background, or single plain text), meaning it has
    /// no graphics layers, clips, pointer handlers, window geometry sinks,
    /// translated content contexts, or general draw closures.
    #[inline]
    pub fn is_simple(&self) -> bool {
        !matches!(self.0, NodeSlicesRepr::Shared(_))
    }

    /// Borrows the underlying [`ModifierNodeSlices`] for layer, clip, pointer,
    /// and rare queries, or `None` when this node uses a simple inline
    /// representation with no layer, clip, pointer, or rare state.
    #[inline]
    pub fn general(&self) -> Option<&'a ModifierNodeSlices> {
        match self.0 {
            NodeSlicesRepr::Shared(shared) => Some(shared),
            NodeSlicesRepr::Empty
            | NodeSlicesRepr::SingleBackground(_)
            | NodeSlicesRepr::SingleText { .. } => None,
        }
    }

    /// The single inline background when this node is a simple packed
    /// single-background chain.
    #[inline]
    pub fn single_background(&self) -> Option<InlineBackground<'a>> {
        match self.0 {
            NodeSlicesRepr::SingleBackground(background) => Some(background),
            _ => None,
        }
    }

    /// General draw commands when this node is not using the inline
    /// single-background representation.
    #[inline]
    pub fn general_draw_commands(&self) -> &'a [DrawCommand] {
        match self.0 {
            NodeSlicesRepr::Shared(shared) => shared.draw_commands(),
            _ => &[],
        }
    }

    /// Total number of draw commands on this node.
    #[inline]
    pub fn draw_count(&self) -> usize {
        match self.0 {
            NodeSlicesRepr::SingleBackground(_) => 1,
            NodeSlicesRepr::Shared(shared) => shared.draw_commands().len(),
            NodeSlicesRepr::Empty | NodeSlicesRepr::SingleText { .. } => 0,
        }
    }

    /// Whether this node has any draw commands.
    #[inline]
    pub fn has_draws(&self) -> bool {
        self.draw_count() > 0
    }

    /// Whether this node has any inner draw commands past its outer wrappers.
    #[inline]
    pub fn has_inner_draws(&self) -> bool {
        match self.0 {
            NodeSlicesRepr::SingleBackground(_) => true,
            NodeSlicesRepr::Shared(shared) => {
                !shared.draw_commands()[shared.outer_draw_command_count()..].is_empty()
            }
            NodeSlicesRepr::Empty | NodeSlicesRepr::SingleText { .. } => false,
        }
    }

    /// Whether every draw command on this node is a plain background fill.
    #[inline]
    pub fn all_draws_are_backgrounds(&self) -> bool {
        match self.0 {
            NodeSlicesRepr::Empty
            | NodeSlicesRepr::SingleBackground(_)
            | NodeSlicesRepr::SingleText { .. } => true,
            NodeSlicesRepr::Shared(shared) => shared
                .draw_commands()
                .iter()
                .all(|command| matches!(command, DrawCommand::Background(_))),
        }
    }

    /// Number of plain background draw commands on this node.
    #[inline]
    pub fn background_count(&self) -> usize {
        match self.0 {
            NodeSlicesRepr::SingleBackground(_) => 1,
            NodeSlicesRepr::Shared(shared) => shared
                .draw_commands()
                .iter()
                .filter(|command| matches!(command, DrawCommand::Background(_)))
                .count(),
            NodeSlicesRepr::Empty | NodeSlicesRepr::SingleText { .. } => 0,
        }
    }

    /// Whether this node carries a text slice.
    #[inline]
    pub fn has_text(&self) -> bool {
        match self.0 {
            NodeSlicesRepr::SingleText { .. } => true,
            NodeSlicesRepr::Shared(shared) => shared.has_text(),
            NodeSlicesRepr::Empty | NodeSlicesRepr::SingleBackground(_) => false,
        }
    }

    /// The text this node draws at `node_size`, when it has a measured layout.
    #[inline]
    pub fn drawn_text(&self, node_size: Size) -> Option<DrawnText> {
        match self.0 {
            NodeSlicesRepr::Empty | NodeSlicesRepr::SingleBackground(_) => None,
            NodeSlicesRepr::SingleText { node, parts } => {
                drawn_text_from_single_node(node, parts, node_size)
            }
            NodeSlicesRepr::Shared(shared) => shared.drawn_text(node_size),
        }
    }

    /// The shared `Rc` holding the slices for pointer hit-testing, when the
    /// node uses cached general slices.
    #[inline]
    pub fn shared(&self) -> Option<&'a Rc<ModifierNodeSlices>> {
        match self.0 {
            NodeSlicesRepr::Shared(shared) => Some(shared),
            _ => None,
        }
    }
}

#[inline]
fn drawn_text_from_single_node(
    node: SingleNodeRef<'_>,
    parts: &LayoutParts,
    node_size: Size,
) -> Option<DrawnText> {
    let layout = node.with_node(|node| {
        node.as_any()
            .downcast_ref::<TextModifierNode>()?
            .measured_layout()
    })?;
    let rect = parts
        .placed_coordinator_rect(0, node_size)
        .unwrap_or_else(|| Rect::from_size(node_size));
    Some(DrawnText {
        rect,
        pan: None,
        layout,
    })
}

#[derive(Clone, Copy)]
enum GuardKind<'a> {
    Empty,
    SingleBackground(InlineBackground<'a>),
    SingleText {
        node: SingleNodeRef<'a>,
        parts: &'a LayoutParts,
    },
    Shared,
}

/// Scope guard holding any owned shared [`ModifierNodeSlices`] required by a
/// [`NodeSlices`] view. Simple inline chains leave `owned` as `None`, so
/// dropping the guard does no reference-count work.
pub struct NodeSlicesGuard<'a> {
    kind: GuardKind<'a>,
    owned: Option<Rc<ModifierNodeSlices>>,
}

impl<'a> NodeSlicesGuard<'a> {
    const EMPTY: Self = Self {
        kind: GuardKind::Empty,
        owned: None,
    };

    #[inline]
    const fn single_background(background: InlineBackground<'a>) -> Self {
        Self {
            kind: GuardKind::SingleBackground(background),
            owned: None,
        }
    }

    #[inline]
    const fn single_text(node: SingleNodeRef<'a>, parts: &'a LayoutParts) -> Self {
        Self {
            kind: GuardKind::SingleText { node, parts },
            owned: None,
        }
    }

    #[inline]
    const fn shared(slices: Rc<ModifierNodeSlices>) -> Self {
        Self {
            kind: GuardKind::Shared,
            owned: Some(slices),
        }
    }

    /// Borrows the [`NodeSlices`] view guarded by `self`.
    #[inline]
    pub fn as_slices(&self) -> NodeSlices<'_> {
        match self.kind {
            GuardKind::Empty => NodeSlices(NodeSlicesRepr::Empty),
            GuardKind::SingleBackground(background) => {
                NodeSlices(NodeSlicesRepr::SingleBackground(background))
            }
            GuardKind::SingleText { node, parts } => {
                NodeSlices(NodeSlicesRepr::SingleText { node, parts })
            }
            GuardKind::Shared => NodeSlices(NodeSlicesRepr::Shared(
                self.owned.as_ref().expect("shared guard owns slices"),
            )),
        }
    }
}

pub(crate) fn shared_empty_slices() -> Rc<ModifierNodeSlices> {
    crate::thread_state::with(|state| Rc::clone(state.empty_slices.get_or_init(Rc::default)))
}

// Whether `chain` can serve its slices inline without keeping a cached
// `Rc<ModifierNodeSlices>` in `RareChainState`.
#[inline]
pub(crate) fn can_synthesize_slices_inline(chain: &ModifierNodeChain) -> bool {
    if !chain_has_slice_work(chain) {
        return true;
    }
    if let Some(packed) = packed_of_chain(chain) {
        return packed.try_single_background().is_some();
    }
    chain
        .single_node_of_type(TypeId::of::<TextModifierNode>())
        .is_some()
}

// Synthesizes a standalone `ModifierNodeSlices` for a single-background packed
// or single-`TextModifierNode` chain on the stack.
#[cfg_attr(target_arch = "wasm32", inline(never))]
fn try_collect_non_empty_inline_slices(
    chain: &ModifierNodeChain,
    parts: &Rc<LayoutParts>,
) -> Option<ModifierNodeSlices> {
    if let Some(packed) = packed_of_chain(chain) {
        let (color, radius, ordinal) = packed.try_single_background()?;
        let draw = match color {
            PackedColor::Srgb8(srgb) => {
                crate::BackgroundDraw::from_srgb_placed(srgb, radius, Some(parts), ordinal as usize)
            }
            PackedColor::Full(full) => crate::BackgroundDraw::new(
                full,
                (!radius.is_nan()).then(|| RoundedCornerShape::uniform(radius)),
                CoordinatorRect::new(Some(parts), ordinal as usize, EdgeInsets::default()),
            ),
        };
        let mut slices = ModifierNodeSlices::default();
        slices
            .primary
            .set_single_draw(DrawCommand::Background(draw));
        return Some(slices);
    }
    let mut slices = ModifierNodeSlices::default();
    if try_collect_single_text_slice(chain, chain.capabilities(), Some(parts), &mut slices) {
        return Some(slices);
    }
    None
}

// Freshness of a node's cached modifier slices relative to its current chain.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SlicesFreshness {
    Fresh,
    Stale,
}

impl SlicesFreshness {
    #[inline]
    fn is_stale(self) -> bool {
        matches!(self, Self::Stale)
    }
}

// Refreshes a node's cached slices when `freshness` is stale.
#[inline]
pub(crate) fn update_node_slices(
    modifier_chain: &mut ModifierChainHandle,
    parts: &Rc<LayoutParts>,
    density: impl FnOnce() -> f32,
    freshness: SlicesFreshness,
) -> bool {
    if !freshness.is_stale() {
        return false;
    }
    if can_synthesize_slices_inline(modifier_chain.chain()) {
        modifier_chain.clear_cached_modifier_slices();
    } else {
        update_shared_node_slices(modifier_chain, parts, density());
    }
    true
}

#[cold]
#[inline(never)]
fn update_shared_node_slices(
    modifier_chain: &mut ModifierChainHandle,
    parts: &Rc<LayoutParts>,
    density: f32,
) -> Rc<ModifierNodeSlices> {
    let slot = modifier_chain.take_cached_modifier_slices_keeping_slot();
    let source = SlicesSource {
        chain: modifier_chain.chain(),
        parts,
        density,
    };
    let shared = collect_shared_slices(slot, &source);
    modifier_chain.set_cached_modifier_slices(Rc::clone(&shared));
    shared
}

// Refreshes stale slices if needed and returns a zero-refcount `NodeSlicesGuard`
// in a single pass.
#[inline]
pub(crate) fn refresh_node_slices<'a>(
    modifier_chain: &'a mut ModifierChainHandle,
    parts: &'a Rc<LayoutParts>,
    density: impl FnOnce() -> f32,
    freshness: SlicesFreshness,
    clear_stale: impl FnOnce(),
) -> NodeSlicesGuard<'a> {
    if !chain_has_slice_work(modifier_chain.chain()) {
        if freshness.is_stale() {
            modifier_chain.clear_cached_modifier_slices();
            clear_stale();
        }
        return NodeSlicesGuard::EMPTY;
    }
    if freshness.is_stale() {
        refresh_stale_non_empty_node_slices(modifier_chain, parts, density, clear_stale)
    } else {
        read_non_empty_node_slices(modifier_chain, parts, density, SlicesFreshness::Fresh)
    }
}

#[cfg_attr(target_arch = "wasm32", inline(never))]
fn refresh_stale_non_empty_node_slices<'a>(
    modifier_chain: &'a mut ModifierChainHandle,
    parts: &'a Rc<LayoutParts>,
    density: impl FnOnce() -> f32,
    clear_stale: impl FnOnce(),
) -> NodeSlicesGuard<'a> {
    if let Some(packed) = packed_of_chain(modifier_chain.chain()) {
        if let Some((color, corner_radius, ordinal)) = packed.try_single_background() {
            modifier_chain.clear_cached_modifier_slices();
            clear_stale();
            return NodeSlicesGuard::single_background(InlineBackground {
                color,
                corner_radius,
                ordinal,
                parts,
            });
        }
    } else if modifier_chain
        .chain()
        .single_node_of_type(TypeId::of::<TextModifierNode>())
        .is_some()
    {
        modifier_chain.clear_cached_modifier_slices();
        clear_stale();
        let node = modifier_chain
            .chain()
            .single_node_of_type(TypeId::of::<TextModifierNode>())
            .expect("single text node just matched");
        return NodeSlicesGuard::single_text(node, parts);
    }
    let shared = update_shared_node_slices(modifier_chain, parts, density());
    clear_stale();
    NodeSlicesGuard::shared(shared)
}

// Reads a node's slices for scene lowering without mutating the cache.
#[inline]
pub(crate) fn read_node_slices<'a>(
    modifier_chain: &'a ModifierChainHandle,
    parts: &'a Rc<LayoutParts>,
    density: impl FnOnce() -> f32,
    freshness: SlicesFreshness,
) -> NodeSlicesGuard<'a> {
    if !chain_has_slice_work(modifier_chain.chain()) {
        return NodeSlicesGuard::EMPTY;
    }
    read_non_empty_node_slices(modifier_chain, parts, density, freshness)
}

#[cfg_attr(target_arch = "wasm32", inline(never))]
fn read_non_empty_node_slices<'a>(
    modifier_chain: &'a ModifierChainHandle,
    parts: &'a Rc<LayoutParts>,
    density: impl FnOnce() -> f32,
    freshness: SlicesFreshness,
) -> NodeSlicesGuard<'a> {
    let chain = modifier_chain.chain();
    if let Some(packed) = packed_of_chain(chain) {
        if let Some((color, corner_radius, ordinal)) = packed.try_single_background() {
            return NodeSlicesGuard::single_background(InlineBackground {
                color,
                corner_radius,
                ordinal,
                parts,
            });
        }
    } else if let Some(node) = chain.single_node_of_type(TypeId::of::<TextModifierNode>()) {
        return NodeSlicesGuard::single_text(node, parts);
    }
    if !freshness.is_stale()
        && let Some(shared) = modifier_chain.cached_modifier_slices()
    {
        return NodeSlicesGuard::shared(shared);
    }
    let source = SlicesSource {
        chain,
        parts,
        density: density(),
    };
    NodeSlicesGuard::shared(collect_slices_aside(&source))
}

// Public `modifier_slices()` read path.
#[cfg_attr(target_arch = "wasm32", inline(never))]
pub(crate) fn borrow_node_slices<'a>(
    modifier_chain: &'a ModifierChainHandle,
    parts: &'a Rc<LayoutParts>,
    density: f32,
    freshness: SlicesFreshness,
) -> ModifierSlicesRef<'a> {
    let chain = modifier_chain.chain();
    if !chain_has_slice_work(chain) {
        return ModifierSlicesRef::empty();
    }
    let source = SlicesSource {
        chain,
        parts,
        density,
    };
    if freshness.is_stale() {
        return ModifierSlicesRef::aside(&source);
    }
    if let Some(shared) = modifier_chain.cached_modifier_slices() {
        return ModifierSlicesRef::from_shared(shared);
    }
    try_collect_non_empty_inline_slices(chain, parts).map_or_else(
        || ModifierSlicesRef::aside(&source),
        ModifierSlicesRef::inline,
    )
}

// Public `modifier_slices_snapshot()` read path.
#[cfg_attr(target_arch = "wasm32", inline(never))]
pub(crate) fn snapshot_node_slices(
    modifier_chain: &mut ModifierChainHandle,
    parts: &Rc<LayoutParts>,
    density: f32,
    freshness: SlicesFreshness,
) -> Rc<ModifierNodeSlices> {
    let chain = modifier_chain.chain();
    if freshness.is_stale() {
        if !chain_has_slice_work(chain) {
            return shared_empty_slices();
        }
        return collect_slices_aside(&SlicesSource {
            chain,
            parts,
            density,
        });
    }
    if let Some(shared) = modifier_chain.cached_modifier_slices() {
        return shared;
    }
    if !chain_has_slice_work(chain) {
        return shared_empty_slices();
    }
    let shared = match try_collect_non_empty_inline_slices(chain, parts) {
        Some(slices) if slices.is_empty() => return shared_empty_slices(),
        Some(slices) => Rc::new(slices),
        None => collect_slices_aside(&SlicesSource {
            chain,
            parts,
            density,
        }),
    };
    modifier_chain.set_cached_modifier_slices(Rc::clone(&shared));
    shared
}

// Collects `source` into a shared `Rc<ModifierNodeSlices>`, reusing `slot` in
// place when nothing else holds it.
#[cold]
#[inline(never)]
pub(crate) fn collect_shared_slices(
    slot: Option<Rc<ModifierNodeSlices>>,
    source: &SlicesSource<'_>,
) -> Rc<ModifierNodeSlices> {
    if let Some(mut shared) = slot
        && let Some(target) = Rc::get_mut(&mut shared)
    {
        collect_modifier_slices_into(source.chain, target, Some(source.parts), source.density);
        return shared;
    }
    collect_slices_aside(source)
}

// Collects the slices for one read of a node whose snapshot is stale, leaving
// the snapshot as it is.
#[cold]
#[inline(never)]
pub(crate) fn collect_slices_aside(source: &SlicesSource<'_>) -> Rc<ModifierNodeSlices> {
    let mut slices = ModifierNodeSlices::default();
    collect_modifier_slices_into(
        source.chain,
        &mut slices,
        Some(source.parts),
        source.density,
    );
    Rc::new(slices)
}

//! Zero-allocation borrowed slice views and sparse shared caching for layout nodes.

use std::{any::TypeId, marker::PhantomData, ops::Deref, rc::Rc};

use cranpose_foundation::{ModifierNodeChain, NodeCapabilities, PACKED_CHAIN_WORDS, SingleNodeRef};
use cranpose_ui_graphics::{CornerRadii, Rect, RoundedCornerShape, Size};

use super::{
    DrawnText, ModifierNodeSlices,
    snapshot::{
        background_draw_from_packed, chain_has_slice_work, collect_modifier_slices_into,
        try_collect_single_text_slice,
    },
};
use crate::{
    draw::DrawCommand,
    modifier::{
        Color, ModifierChainHandle,
        packed::{
            decode_bg_color, decode_bg_ordinal, decode_bg_radius, try_single_background_meta,
        },
        packed_chain::packed_words_of_chain,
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
    words: &'a [u32; PACKED_CHAIN_WORDS],
    meta: u32,
    parts: &'a LayoutParts,
}

impl InlineBackground<'_> {
    /// The color the background fills with.
    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    #[cfg_attr(target_arch = "wasm32", inline(never))]
    pub fn color(&self) -> Color {
        decode_bg_color(self.words, self.meta)
    }

    /// The rect the background fills in a node of `size`, with the radii of
    /// its corners when a corner shape rounds it.
    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    #[cfg_attr(target_arch = "wasm32", inline(never))]
    pub fn shape_in(&self, size: Size) -> (Rect, Option<CornerRadii>) {
        let rect = self
            .parts
            .placed_coordinator_rect(decode_bg_ordinal(self.meta), size)
            .unwrap_or_else(|| Rect::from_size(size));
        let radii = decode_bg_radius(self.words, self.meta)
            .map(|radius| RoundedCornerShape::uniform(radius).resolve(rect.width, rect.height));
        (rect, radii)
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
    SingleBackground {
        words: &'a [u32; PACKED_CHAIN_WORDS],
        meta: u32,
        parts: &'a LayoutParts,
    },
    SingleText {
        node: SingleNodeRef<'a>,
        ordinal: u32,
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
            | NodeSlicesRepr::SingleBackground { .. }
            | NodeSlicesRepr::SingleText { .. } => None,
        }
    }

    /// The single inline background when this node is a simple packed
    /// single-background chain.
    #[inline]
    pub fn single_background(&self) -> Option<InlineBackground<'a>> {
        match self.0 {
            NodeSlicesRepr::SingleBackground { words, meta, parts } => {
                Some(InlineBackground { words, meta, parts })
            }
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
            NodeSlicesRepr::SingleBackground { .. } => 1,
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
            NodeSlicesRepr::SingleBackground { .. } => true,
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
            | NodeSlicesRepr::SingleBackground { .. }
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
            NodeSlicesRepr::SingleBackground { .. } => 1,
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
            NodeSlicesRepr::Empty | NodeSlicesRepr::SingleBackground { .. } => false,
        }
    }

    /// The text this node draws at `node_size`, when it has a measured layout.
    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    #[cfg_attr(target_arch = "wasm32", inline(never))]
    pub fn drawn_text(&self, node_size: Size) -> Option<DrawnText> {
        match self.0 {
            NodeSlicesRepr::Empty | NodeSlicesRepr::SingleBackground { .. } => None,
            NodeSlicesRepr::SingleText {
                node,
                ordinal,
                parts,
            } => drawn_text_from_single_node(node, ordinal, parts, node_size),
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

#[cfg_attr(not(target_arch = "wasm32"), inline)]
#[cfg_attr(target_arch = "wasm32", inline(never))]
fn drawn_text_from_single_node(
    node: SingleNodeRef<'_>,
    ordinal: u32,
    parts: &LayoutParts,
    node_size: Size,
) -> Option<DrawnText> {
    let layout = node.with_node(|node| {
        node.as_any()
            .downcast_ref::<TextModifierNode>()?
            .measured_layout()
    })?;
    let rect = parts
        .placed_coordinator_rect(ordinal as usize, node_size)
        .unwrap_or_else(|| Rect::from_size(node_size));
    Some(DrawnText {
        rect,
        pan: None,
        layout,
    })
}

enum GuardRepr<'a> {
    Empty,
    SingleBackground {
        words: &'a [u32; PACKED_CHAIN_WORDS],
        meta: u32,
        parts: &'a LayoutParts,
    },
    SingleText {
        node: SingleNodeRef<'a>,
        ordinal: u32,
        parts: &'a LayoutParts,
    },
    Shared(Rc<ModifierNodeSlices>),
}

/// Scope guard holding any owned shared [`ModifierNodeSlices`] required by a
/// [`NodeSlices`] view. Simple inline chains hold no `Rc`, so dropping the
/// guard does no reference-count work.
pub struct NodeSlicesGuard<'a>(GuardRepr<'a>);

const _: () = assert!(
    size_of::<NodeSlices<'_>>() <= 24,
    "NodeSlices stays at most 24 B"
);
const _: () = assert!(
    size_of::<NodeSlicesGuard<'_>>() <= 24,
    "NodeSlicesGuard stays at most 24 B"
);

impl<'a> NodeSlicesGuard<'a> {
    const EMPTY: Self = Self(GuardRepr::Empty);

    #[inline]
    const fn single_background(background: InlineBackground<'a>) -> Self {
        Self(GuardRepr::SingleBackground {
            words: background.words,
            meta: background.meta,
            parts: background.parts,
        })
    }

    #[inline]
    const fn single_text(node: SingleNodeRef<'a>, ordinal: u32, parts: &'a LayoutParts) -> Self {
        Self(GuardRepr::SingleText {
            node,
            ordinal,
            parts,
        })
    }

    #[inline]
    const fn shared(slices: Rc<ModifierNodeSlices>) -> Self {
        Self(GuardRepr::Shared(slices))
    }

    /// Borrows the [`NodeSlices`] view guarded by `self`.
    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    #[cfg_attr(target_arch = "wasm32", inline(never))]
    pub fn as_slices(&self) -> NodeSlices<'_> {
        match &self.0 {
            GuardRepr::Empty => NodeSlices(NodeSlicesRepr::Empty),
            GuardRepr::SingleBackground { words, meta, parts } => {
                NodeSlices(NodeSlicesRepr::SingleBackground {
                    words,
                    meta: *meta,
                    parts,
                })
            }
            GuardRepr::SingleText {
                node,
                ordinal,
                parts,
            } => NodeSlices(NodeSlicesRepr::SingleText {
                node: *node,
                ordinal: *ordinal,
                parts,
            }),
            GuardRepr::Shared(shared) => NodeSlices(NodeSlicesRepr::Shared(shared)),
        }
    }
}

pub(crate) fn shared_empty_slices() -> Rc<ModifierNodeSlices> {
    crate::thread_state::with(|state| Rc::clone(state.empty_slices.get_or_init(Rc::default)))
}

#[inline]
fn find_inline_text_node(chain: &ModifierNodeChain) -> Option<(SingleNodeRef<'_>, u32)> {
    let caps = chain.capabilities();
    if caps.contains(NodeCapabilities::POINTER_INPUT)
        || !caps.contains(NodeCapabilities::DRAW | NodeCapabilities::LAYOUT)
    {
        return None;
    }
    chain.sole_node_with_plain_layout(
        TypeId::of::<TextModifierNode>(),
        TypeId::of::<crate::modifier_nodes::PaddingElement>(),
    )
}

// Whether `chain` can serve its slices inline without keeping a cached
// `Rc<ModifierNodeSlices>` in `RareChainState`.
#[cfg_attr(not(target_arch = "wasm32"), inline)]
#[cfg_attr(target_arch = "wasm32", inline(never))]
pub(crate) fn can_synthesize_slices_inline(chain: &ModifierNodeChain) -> bool {
    if !chain_has_slice_work(chain) {
        return true;
    }
    if let Some(words) = packed_words_of_chain(chain) {
        return try_single_background_meta(words).is_some();
    }
    find_inline_text_node(chain).is_some()
}

// Synthesizes a standalone `ModifierNodeSlices` for a single-background packed
// or single-`TextModifierNode` chain on the stack.
#[cfg_attr(target_arch = "wasm32", inline(never))]
fn try_collect_non_empty_inline_slices(
    chain: &ModifierNodeChain,
    parts: &Rc<LayoutParts>,
) -> Option<ModifierNodeSlices> {
    if let Some(words) = packed_words_of_chain(chain) {
        let meta = try_single_background_meta(words)?;
        let draw = background_draw_from_packed(words, meta, Some(parts));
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

// Where a node's density comes from when general slices need collection.
#[derive(Clone, Copy)]
pub(crate) enum DensitySource {
    Id(u16),
    Value(f32),
}

impl DensitySource {
    #[inline]
    fn resolve(self) -> f32 {
        match self {
            Self::Id(id) => crate::density::density_by_id(id).density(),
            Self::Value(density) => density,
        }
    }
}

#[cfg_attr(not(target_arch = "wasm32"), inline)]
#[cfg_attr(target_arch = "wasm32", inline(never))]
fn try_inline_non_empty_slices<'a>(
    chain: &'a ModifierNodeChain,
    parts: &'a LayoutParts,
) -> Option<NodeSlicesGuard<'a>> {
    if let Some(words) = packed_words_of_chain(chain) {
        let meta = try_single_background_meta(words)?;
        return Some(NodeSlicesGuard::single_background(InlineBackground {
            words,
            meta,
            parts,
        }));
    }
    let (node, ordinal) = find_inline_text_node(chain)?;
    Some(NodeSlicesGuard::single_text(node, ordinal, parts))
}

// Refreshes a node's cached slices when `freshness` is stale.
#[cfg_attr(not(target_arch = "wasm32"), inline)]
#[cfg_attr(target_arch = "wasm32", inline(never))]
pub(crate) fn update_node_slices(
    modifier_chain: &mut ModifierChainHandle,
    parts: &Rc<LayoutParts>,
    density: DensitySource,
    freshness: SlicesFreshness,
) -> bool {
    if !freshness.is_stale() {
        return false;
    }
    if can_synthesize_slices_inline(modifier_chain.chain()) {
        modifier_chain.clear_cached_modifier_slices();
    } else {
        update_shared_node_slices(modifier_chain, parts, density.resolve());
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
#[cfg_attr(not(target_arch = "wasm32"), inline)]
#[cfg_attr(target_arch = "wasm32", inline(never))]
pub(crate) fn refresh_node_slices<'a>(
    modifier_chain: &'a mut ModifierChainHandle,
    parts: &'a Rc<LayoutParts>,
    density: DensitySource,
    freshness: SlicesFreshness,
) -> NodeSlicesGuard<'a> {
    if !freshness.is_stale() {
        read_fresh_node_slices(modifier_chain, parts, density)
    } else {
        refresh_stale_node_slices(modifier_chain, parts, density)
    }
}

#[cfg_attr(target_arch = "wasm32", inline(never))]
fn refresh_stale_node_slices<'a>(
    modifier_chain: &'a mut ModifierChainHandle,
    parts: &'a Rc<LayoutParts>,
    density: DensitySource,
) -> NodeSlicesGuard<'a> {
    if !chain_has_slice_work(modifier_chain.chain()) {
        modifier_chain.clear_cached_modifier_slices();
        NodeSlicesGuard::EMPTY
    } else if let Some(meta) =
        packed_words_of_chain(modifier_chain.chain()).and_then(try_single_background_meta)
    {
        modifier_chain.clear_cached_modifier_slices();
        match packed_words_of_chain(modifier_chain.chain()) {
            Some(words) => {
                NodeSlicesGuard::single_background(InlineBackground { words, meta, parts })
            }
            None => NodeSlicesGuard::EMPTY,
        }
    } else if find_inline_text_node(modifier_chain.chain()).is_some() {
        modifier_chain.clear_cached_modifier_slices();
        match find_inline_text_node(modifier_chain.chain()) {
            Some((node, ordinal)) => NodeSlicesGuard::single_text(node, ordinal, parts),
            None => NodeSlicesGuard::EMPTY,
        }
    } else {
        NodeSlicesGuard::shared(update_shared_node_slices(
            modifier_chain,
            parts,
            density.resolve(),
        ))
    }
}

// Reads a node's slices for scene lowering without mutating the cache.
#[cfg_attr(not(target_arch = "wasm32"), inline)]
#[cfg_attr(target_arch = "wasm32", inline(never))]
pub(crate) fn read_node_slices<'a>(
    modifier_chain: &'a ModifierChainHandle,
    parts: &'a Rc<LayoutParts>,
    density: DensitySource,
    freshness: SlicesFreshness,
) -> NodeSlicesGuard<'a> {
    if !freshness.is_stale() {
        return read_fresh_node_slices(modifier_chain, parts, density);
    }
    let chain = modifier_chain.chain();
    if !chain_has_slice_work(chain) {
        return NodeSlicesGuard::EMPTY;
    }
    if let Some(inline) = try_inline_non_empty_slices(chain, parts) {
        return inline;
    }
    read_slices_aside(chain, parts, density)
}

// Fast path for fresh chains: every non-inlineable chain with slice work
// already has `RARE_HAS_SLICES_BIT` cached, so an uncached fresh chain without
// `DRAW` has empty slices.
#[cfg_attr(not(target_arch = "wasm32"), inline)]
#[cfg_attr(target_arch = "wasm32", inline(never))]
fn read_fresh_node_slices<'a>(
    modifier_chain: &'a ModifierChainHandle,
    parts: &'a Rc<LayoutParts>,
    density: DensitySource,
) -> NodeSlicesGuard<'a> {
    if let Some(shared) = modifier_chain.cached_modifier_slices() {
        return NodeSlicesGuard::shared(shared);
    }
    let chain = modifier_chain.chain();
    if !chain.capabilities().intersects(NodeCapabilities::DRAW) {
        return NodeSlicesGuard::EMPTY;
    }
    if let Some(inline) = try_inline_non_empty_slices(chain, parts) {
        return inline;
    }
    read_slices_aside(chain, parts, density)
}

#[cold]
#[inline(never)]
fn read_slices_aside(
    chain: &ModifierNodeChain,
    parts: &Rc<LayoutParts>,
    density: DensitySource,
) -> NodeSlicesGuard<'static> {
    NodeSlicesGuard::shared(collect_slices_aside(&SlicesSource {
        chain,
        parts,
        density: density.resolve(),
    }))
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

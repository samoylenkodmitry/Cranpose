//! Inline slice views and sparse shared caching for layout nodes.

use std::{
    any::TypeId,
    cell::{Ref, RefCell},
    ops::Deref,
    rc::Rc,
};

use cranpose_foundation::{
    ModifierNode, ModifierNodeChain, NodeCapabilities, PACKED_CHAIN_WORDS, SingleNodeRef,
    SoleChainNode,
};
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
        packed::{decode_bg_color, decode_bg_ordinal, decode_bg_radius, has_single_background},
        packed_chain::packed_words_of_chain,
    },
    text_modifier_node::{TextChunk, TextModifierNode},
    widgets::nodes::LayoutParts,
};

/// A layout node's [`ModifierNodeSlices`]: synthesized inline for common simple
/// chains, or shared via an `Rc` for general chains.
pub struct ModifierSlicesRef {
    read: SlicesRead,
}

enum SlicesRead {
    Inline(ModifierNodeSlices),
    Shared(Rc<ModifierNodeSlices>),
}

impl Deref for ModifierSlicesRef {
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

impl ModifierSlicesRef {
    #[inline]
    pub(crate) fn empty() -> Self {
        Self::inline(ModifierNodeSlices::default())
    }

    #[inline]
    pub(crate) fn inline(slices: ModifierNodeSlices) -> Self {
        Self {
            read: SlicesRead::Inline(slices),
        }
    }

    #[inline]
    pub(crate) fn from_shared(slices: Rc<ModifierNodeSlices>) -> Self {
        Self {
            read: SlicesRead::Shared(slices),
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
    parts: &'a LayoutParts,
}

impl InlineBackground<'_> {
    /// The color the background fills with.
    #[inline]
    pub fn color(&self) -> Color {
        decode_bg_color(self.words)
    }

    /// The rect the background fills in a node of `size`, with the radii of
    /// its corners when a corner shape rounds it.
    #[inline]
    pub fn shape_in(&self, size: Size) -> (Rect, Option<CornerRadii>) {
        let ordinal = decode_bg_ordinal(self.words);
        let rect = if ordinal == 0 {
            Rect::from_size(size)
        } else {
            self.parts
                .placed_coordinator_rect(ordinal, size)
                .unwrap_or_else(|| Rect::from_size(size))
        };
        let radii = decode_bg_radius(self.words)
            .map(|radius| RoundedCornerShape::uniform(radius).resolve(rect.width, rect.height));
        (rect, radii)
    }
}

#[derive(Clone, Copy)]
enum InlineTextRef<'a> {
    Slab { chunk: &'a TextChunk, slot: u8 },
    Rc(&'a Rc<RefCell<dyn ModifierNode>>),
}

#[derive(Clone, Copy)]
enum Slices<'a, S> {
    Empty,
    SingleBackground {
        words: &'a [u32; PACKED_CHAIN_WORDS],
        parts: &'a LayoutParts,
    },
    SingleText {
        node: InlineTextRef<'a>,
    },
    PlacedText {
        node: &'a Rc<RefCell<dyn ModifierNode>>,
        ordinal: u32,
        parts: &'a LayoutParts,
    },
    Shared(S),
}

impl<'a, S> Slices<'a, S> {
    #[inline]
    fn map_shared_ref<'b, T>(&'b self, map: impl FnOnce(&'b S) -> T) -> Slices<'b, T>
    where
        'a: 'b,
    {
        match self {
            Self::Empty => Slices::Empty,
            Self::SingleBackground { words, parts } => Slices::SingleBackground { words, parts },
            Self::SingleText { node } => Slices::SingleText { node: *node },
            Self::PlacedText {
                node,
                ordinal,
                parts,
            } => Slices::PlacedText {
                node,
                ordinal: *ordinal,
                parts,
            },
            Self::Shared(shared) => Slices::Shared(map(shared)),
        }
    }

    #[inline]
    fn map_shared_into<T>(self, map: impl FnOnce(S) -> T) -> Slices<'a, T> {
        match self {
            Self::Empty => Slices::Empty,
            Self::SingleBackground { words, parts } => Slices::SingleBackground { words, parts },
            Self::SingleText { node } => Slices::SingleText { node },
            Self::PlacedText {
                node,
                ordinal,
                parts,
            } => Slices::PlacedText {
                node,
                ordinal,
                parts,
            },
            Self::Shared(shared) => Slices::Shared(map(shared)),
        }
    }
}

/// Borrowed view of a layout node's modifier slices for scene lowering:
/// synthesized inline for empty, single-background, and single-text chains,
/// borrowing cached [`ModifierNodeSlices`] otherwise.
#[derive(Clone, Copy)]
pub struct NodeSlices<'a>(Slices<'a, &'a Rc<ModifierNodeSlices>>);

impl<'a> NodeSlices<'a> {
    const EMPTY: Self = Self(Slices::Empty);

    #[inline]
    const fn from_single_background(
        words: &'a [u32; PACKED_CHAIN_WORDS],
        parts: &'a LayoutParts,
    ) -> Self {
        Self(Slices::SingleBackground { words, parts })
    }

    #[inline]
    const fn from_single_text(node: InlineTextRef<'a>) -> Self {
        Self(Slices::SingleText { node })
    }

    #[inline]
    const fn from_placed_text(
        node: &'a Rc<RefCell<dyn ModifierNode>>,
        ordinal: u32,
        parts: &'a LayoutParts,
    ) -> Self {
        Self(Slices::PlacedText {
            node,
            ordinal,
            parts,
        })
    }

    #[inline]
    const fn from_shared(shared: &'a Rc<ModifierNodeSlices>) -> Self {
        Self(Slices::Shared(shared))
    }

    #[inline]
    fn into_guard(self) -> NodeSlicesGuard<'a> {
        NodeSlicesGuard(self.0.map_shared_into(GuardShared::Borrowed))
    }

    /// Whether this node uses one of the simple inline representations
    /// (empty, single plain background, or single plain text), meaning it has
    /// no graphics layers, clips, pointer handlers, window geometry sinks,
    /// translated content contexts, or general draw closures.
    #[inline]
    pub fn is_simple(&self) -> bool {
        !matches!(self.0, Slices::Shared(_))
    }

    /// Borrows the underlying [`ModifierNodeSlices`] for layer, clip, pointer,
    /// and rare queries, or `None` when this node uses a simple inline
    /// representation with no layer, clip, pointer, or rare state.
    #[inline]
    pub fn general(&self) -> Option<&'a ModifierNodeSlices> {
        match self.0 {
            Slices::Shared(shared) => Some(shared),
            Slices::Empty
            | Slices::SingleBackground { .. }
            | Slices::SingleText { .. }
            | Slices::PlacedText { .. } => None,
        }
    }

    /// The single inline background when this node is a simple packed
    /// single-background chain.
    #[inline]
    pub fn single_background(&self) -> Option<InlineBackground<'a>> {
        match self.0 {
            Slices::SingleBackground { words, parts } => Some(InlineBackground { words, parts }),
            _ => None,
        }
    }

    /// General draw commands when this node is not using the inline
    /// single-background representation.
    #[inline]
    pub fn general_draw_commands(&self) -> &'a [DrawCommand] {
        match self.0 {
            Slices::Shared(shared) => shared.draw_commands(),
            _ => &[],
        }
    }

    /// Total number of draw commands on this node.
    #[inline]
    pub fn draw_count(&self) -> usize {
        match self.0 {
            Slices::SingleBackground { .. } => 1,
            Slices::Shared(shared) => shared.draw_commands().len(),
            Slices::Empty | Slices::SingleText { .. } | Slices::PlacedText { .. } => 0,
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
            Slices::SingleBackground { .. } => true,
            Slices::Shared(shared) => {
                !shared.draw_commands()[shared.outer_draw_command_count()..].is_empty()
            }
            Slices::Empty | Slices::SingleText { .. } | Slices::PlacedText { .. } => false,
        }
    }

    /// Whether every draw command on this node is a plain background fill.
    #[inline]
    pub fn all_draws_are_backgrounds(&self) -> bool {
        match self.0 {
            Slices::Empty
            | Slices::SingleBackground { .. }
            | Slices::SingleText { .. }
            | Slices::PlacedText { .. } => true,
            Slices::Shared(shared) => shared
                .draw_commands()
                .iter()
                .all(|command| matches!(command, DrawCommand::Background(_))),
        }
    }

    /// Number of plain background draw commands on this node.
    #[inline]
    pub fn background_count(&self) -> usize {
        match self.0 {
            Slices::SingleBackground { .. } => 1,
            Slices::Shared(shared) => shared
                .draw_commands()
                .iter()
                .filter(|command| matches!(command, DrawCommand::Background(_)))
                .count(),
            Slices::Empty | Slices::SingleText { .. } | Slices::PlacedText { .. } => 0,
        }
    }

    /// Whether this node carries a text slice.
    #[inline]
    pub fn has_text(&self) -> bool {
        match self.0 {
            Slices::SingleText { .. } | Slices::PlacedText { .. } => true,
            Slices::Shared(shared) => shared.has_text(),
            Slices::Empty | Slices::SingleBackground { .. } => false,
        }
    }

    /// The text this node draws at `node_size`, when it has a measured layout.
    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    #[cfg_attr(target_arch = "wasm32", inline(never))]
    pub fn drawn_text(&self, node_size: Size) -> Option<DrawnText> {
        match self.0 {
            Slices::Empty | Slices::SingleBackground { .. } => None,
            Slices::SingleText {
                node: InlineTextRef::Slab { chunk, slot },
            } => chunk
                .borrow_slot(slot)
                .drawn_text(Rect::from_size(node_size)),
            _ => self.drawn_text_non_slab(node_size),
        }
    }

    #[cold]
    #[inline(never)]
    fn drawn_text_non_slab(&self, node_size: Size) -> Option<DrawnText> {
        let (node_ref, rect): (Ref<'_, TextModifierNode>, Rect) = match self.0 {
            Slices::SingleText {
                node: InlineTextRef::Rc(node),
            } => (borrow_text_from_rc(node)?, Rect::from_size(node_size)),
            Slices::PlacedText {
                node,
                ordinal,
                parts,
            } => {
                let rect = parts
                    .placed_coordinator_rect(ordinal as usize, node_size)
                    .unwrap_or_else(|| Rect::from_size(node_size));
                (borrow_text_from_rc(node)?, rect)
            }
            Slices::Shared(shared) => return shared.drawn_text(node_size),
            Slices::Empty
            | Slices::SingleBackground { .. }
            | Slices::SingleText {
                node: InlineTextRef::Slab { .. },
            } => return None,
        };
        node_ref.drawn_text(rect)
    }

    /// The shared `Rc` holding the slices for pointer hit-testing, when the
    /// node uses cached general slices.
    #[inline]
    pub fn shared(&self) -> Option<&'a Rc<ModifierNodeSlices>> {
        match self.0 {
            Slices::Shared(shared) => Some(shared),
            _ => None,
        }
    }
}

enum GuardShared<'a> {
    Borrowed(&'a Rc<ModifierNodeSlices>),
    Owned(Rc<ModifierNodeSlices>),
}

impl GuardShared<'_> {
    #[inline]
    fn as_rc(&self) -> &Rc<ModifierNodeSlices> {
        match self {
            Self::Borrowed(shared) => shared,
            Self::Owned(shared) => shared,
        }
    }
}

/// Scope guard backing a [`NodeSlices`] view. Simple inline chains and fresh
/// cached general chains borrow directly from the node without cloning an `Rc`;
/// read-only reads of a stale general chain hold an owned `Rc<ModifierNodeSlices>`.
pub struct NodeSlicesGuard<'a>(Slices<'a, GuardShared<'a>>);

const _: () = assert!(
    size_of::<NodeSlices<'_>>() <= 24,
    "NodeSlices stays at most 24 B"
);
const _: () = assert!(
    size_of::<NodeSlicesGuard<'_>>() <= 24,
    "NodeSlicesGuard stays at most 24 B"
);

impl NodeSlicesGuard<'_> {
    #[inline]
    const fn owned_shared(slices: Rc<ModifierNodeSlices>) -> Self {
        Self(Slices::Shared(GuardShared::Owned(slices)))
    }

    /// Borrows the [`NodeSlices`] view guarded by `self`.
    #[inline]
    pub fn as_slices(&self) -> NodeSlices<'_> {
        NodeSlices(self.0.map_shared_ref(GuardShared::as_rc))
    }
}

pub(crate) fn shared_empty_slices() -> Rc<ModifierNodeSlices> {
    crate::thread_state::with(|state| Rc::clone(state.empty_slices.get_or_init(Rc::default)))
}

#[inline(never)]
pub(crate) fn recycle_cached_slices(mut rc: Rc<ModifierNodeSlices>) {
    let Some(target) = Rc::get_mut(&mut rc) else {
        return;
    };
    *target = ModifierNodeSlices::default();
    let replaced =
        crate::thread_state::try_with(|state| state.spare_modifier_slices.replace(Some(rc)))
            .flatten();
    drop(replaced);
}

#[inline]
fn clear_cached_slice_slot(cached: &mut Option<Rc<ModifierNodeSlices>>) {
    if let Some(slices) = cached.take() {
        recycle_cached_slices(slices);
    }
}

#[inline]
fn borrow_text_from_rc(node: &Rc<RefCell<dyn ModifierNode>>) -> Option<Ref<'_, TextModifierNode>> {
    Ref::filter_map(node.borrow(), |node| {
        node.as_any().downcast_ref::<TextModifierNode>()
    })
    .ok()
}

#[inline]
fn find_inline_text_node(chain: &ModifierNodeChain) -> Option<SoleChainNode<'_>> {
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

#[cold]
#[inline(never)]
fn inline_slices_of_rare_chain<'a>(
    chain: &'a ModifierNodeChain,
    parts: &'a LayoutParts,
) -> Option<NodeSlices<'a>> {
    match find_inline_text_node(chain)? {
        SoleChainNode::Single(SingleNodeRef::Rc(node)) => {
            Some(NodeSlices::from_single_text(InlineTextRef::Rc(node)))
        }
        SoleChainNode::Single(SingleNodeRef::Slab(slab)) => {
            let chunk = TextChunk::borrow_from_slab(slab)?;
            Some(NodeSlices::from_single_text(InlineTextRef::Slab {
                chunk,
                slot: slab.slot(),
            }))
        }
        SoleChainNode::Placed { node, ordinal } => {
            Some(NodeSlices::from_placed_text(node, ordinal, parts))
        }
    }
}

#[inline]
fn inline_slices_of_non_empty_chain<'a>(
    chain: &'a ModifierNodeChain,
    parts: &'a LayoutParts,
) -> Option<NodeSlices<'a>> {
    if let Some(words) = packed_words_of_chain(chain) {
        return has_single_background(words)
            .then(|| NodeSlices::from_single_background(words, parts));
    }
    if let Some(slab) = chain.single_slab_node()
        && let Some(chunk) = TextChunk::borrow_from_slab(slab)
    {
        return Some(NodeSlices::from_single_text(InlineTextRef::Slab {
            chunk,
            slot: slab.slot(),
        }));
    }
    inline_slices_of_rare_chain(chain, parts)
}

// Synthesizes a standalone `ModifierNodeSlices` for a single-background packed
// or single-`TextModifierNode` chain on the stack.
#[cfg_attr(target_arch = "wasm32", inline(never))]
fn try_collect_non_empty_inline_slices(
    chain: &ModifierNodeChain,
    parts: &Rc<LayoutParts>,
) -> Option<ModifierNodeSlices> {
    if let Some(words) = packed_words_of_chain(chain) {
        if !has_single_background(words) {
            return None;
        }
        let draw = background_draw_from_packed(words, Some(parts));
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
    let _slices: NodeSlices<'_> =
        refresh_node_slices(modifier_chain, parts, density, SlicesFreshness::Stale);
    true
}

#[inline(never)]
fn update_shared_slice_slot<'a>(
    chain: &ModifierNodeChain,
    cached: &'a mut Option<Rc<ModifierNodeSlices>>,
    parts: &Rc<LayoutParts>,
    density: f32,
) -> &'a Rc<ModifierNodeSlices> {
    let slot = cached
        .take()
        .or_else(|| crate::thread_state::with(|state| state.spare_modifier_slices.take()));
    let source = SlicesSource {
        chain,
        parts,
        density,
    };
    let shared = if let Some(mut shared) = slot
        && let Some(target) = Rc::get_mut(&mut shared)
    {
        collect_modifier_slices_into(source.chain, target, Some(source.parts), source.density);
        shared
    } else {
        collect_slices_aside(&source)
    };
    cached.insert(shared)
}

// Refreshes stale slices if needed and returns a borrowed `NodeSlices` view
// directly in one pass.
#[cfg_attr(not(target_arch = "wasm32"), inline)]
#[cfg_attr(target_arch = "wasm32", inline(never))]
pub(crate) fn refresh_node_slices<'a>(
    modifier_chain: &'a mut ModifierChainHandle,
    parts: &'a Rc<LayoutParts>,
    density: DensitySource,
    freshness: SlicesFreshness,
) -> NodeSlices<'a> {
    let (chain, cached) = modifier_chain.split_for_slices_mut();
    match (freshness.is_stale(), cached) {
        (false, Some(shared)) => NodeSlices::from_shared(shared),
        (false, cached) => {
            if !chain.capabilities().intersects(NodeCapabilities::DRAW) {
                NodeSlices::EMPTY
            } else {
                refresh_uncached_or_stale_slices(
                    chain,
                    cached,
                    parts,
                    density,
                    SlicesFreshness::Fresh,
                )
            }
        }
        (true, cached) => {
            refresh_uncached_or_stale_slices(chain, cached, parts, density, SlicesFreshness::Stale)
        }
    }
}

#[cfg_attr(not(target_arch = "wasm32"), inline(never))]
fn refresh_uncached_or_stale_slices<'a>(
    chain: &'a ModifierNodeChain,
    cached: &'a mut Option<Rc<ModifierNodeSlices>>,
    parts: &'a Rc<LayoutParts>,
    density: DensitySource,
    freshness: SlicesFreshness,
) -> NodeSlices<'a> {
    let stale = freshness.is_stale();
    if let Some(words) = packed_words_of_chain(chain) {
        if has_single_background(words) {
            if stale && cached.is_some() {
                clear_cached_slice_slot(cached);
            }
            return NodeSlices::from_single_background(words, parts);
        }
    } else if let Some(slab) = chain.single_slab_node()
        && let Some(chunk) = TextChunk::borrow_from_slab(slab)
    {
        if stale && cached.is_some() {
            clear_cached_slice_slot(cached);
        }
        return NodeSlices::from_single_text(InlineTextRef::Slab {
            chunk,
            slot: slab.slot(),
        });
    }
    refresh_general_or_empty_slices(chain, cached, parts, density, freshness)
}

#[cold]
#[inline(never)]
fn refresh_general_or_empty_slices<'a>(
    chain: &'a ModifierNodeChain,
    cached: &'a mut Option<Rc<ModifierNodeSlices>>,
    parts: &'a Rc<LayoutParts>,
    density: DensitySource,
    freshness: SlicesFreshness,
) -> NodeSlices<'a> {
    let stale = freshness.is_stale();
    let inline = if stale && !chain_has_slice_work(chain) {
        Some(NodeSlices::EMPTY)
    } else {
        inline_slices_of_rare_chain(chain, parts)
    };
    match inline {
        Some(slices) => {
            if stale && cached.is_some() {
                clear_cached_slice_slot(cached);
            }
            slices
        }
        None => NodeSlices::from_shared(update_shared_slice_slot(
            chain,
            cached,
            parts,
            density.resolve(),
        )),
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
        if let Some(shared) = modifier_chain.cached_modifier_slices() {
            return NodeSlices::from_shared(shared).into_guard();
        }
        if !modifier_chain
            .chain()
            .capabilities()
            .intersects(NodeCapabilities::DRAW)
        {
            return NodeSlices::EMPTY.into_guard();
        }
    }
    read_uncached_node_slices(modifier_chain.chain(), parts, density)
}

#[cfg_attr(not(target_arch = "wasm32"), inline(never))]
fn read_uncached_node_slices<'a>(
    chain: &'a ModifierNodeChain,
    parts: &'a Rc<LayoutParts>,
    density: DensitySource,
) -> NodeSlicesGuard<'a> {
    if !chain_has_slice_work(chain) {
        return NodeSlices::EMPTY.into_guard();
    }
    inline_slices_of_non_empty_chain(chain, parts).map_or_else(
        || read_slices_aside(chain, parts, density),
        NodeSlices::into_guard,
    )
}

#[cfg_attr(not(target_arch = "wasm32"), cold, inline(never))]
fn read_slices_aside(
    chain: &ModifierNodeChain,
    parts: &Rc<LayoutParts>,
    density: DensitySource,
) -> NodeSlicesGuard<'static> {
    NodeSlicesGuard::owned_shared(collect_slices_aside(&SlicesSource {
        chain,
        parts,
        density: density.resolve(),
    }))
}

// Public `modifier_slices()` read path.
#[cfg_attr(target_arch = "wasm32", inline(never))]
pub(crate) fn borrow_node_slices(
    modifier_chain: &ModifierChainHandle,
    parts: &Rc<LayoutParts>,
    density: f32,
    freshness: SlicesFreshness,
) -> ModifierSlicesRef {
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
        return ModifierSlicesRef::from_shared(Rc::clone(shared));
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
    let (chain, cached) = modifier_chain.split_for_slices_mut();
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
    if let Some(shared) = cached.as_ref() {
        return Rc::clone(shared);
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
    *cached = Some(Rc::clone(&shared));
    shared
}

// Collects the slices for a node without reusing an existing `Rc`.
#[inline(never)]
fn collect_slices_aside(source: &SlicesSource<'_>) -> Rc<ModifierNodeSlices> {
    let mut slices = ModifierNodeSlices::default();
    collect_modifier_slices_into(
        source.chain,
        &mut slices,
        Some(source.parts),
        source.density,
    );
    Rc::new(slices)
}

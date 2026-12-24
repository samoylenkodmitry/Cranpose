//! Slice snapshot storage and zero-allocation inline synthesis for simple chains.

use std::{cell::Cell, ops::Deref, rc::Rc};

use cranpose_foundation::{ModifierNodeChain, NodeCapabilities};

use super::{
    ModifierNodeSlices,
    snapshot::{
        chain_has_slice_work, collect_modifier_slices_into, is_single_text_slice_chain,
        try_collect_single_text_slice,
    },
};
use crate::{draw::DrawCommand, widgets::nodes::LayoutParts};

pub(crate) enum SlicesStorage {
    Inline(ModifierNodeSlices),
    Shared(Rc<ModifierNodeSlices>),
}

const _: () = assert!(
    size_of::<SlicesStorage>() <= 24,
    "SlicesStorage stays at most 24 B"
);

impl Default for SlicesStorage {
    fn default() -> Self {
        Self::Inline(ModifierNodeSlices::default())
    }
}

impl SlicesStorage {
    #[inline]
    fn as_slices(&self) -> &ModifierNodeSlices {
        match self {
            Self::Inline(slices) => slices,
            Self::Shared(slices) => slices,
        }
    }

    #[inline]
    pub(crate) fn borrow(&self) -> ModifierSlicesRef<'_> {
        ModifierSlicesRef(SlicesRead::Held(self))
    }

    #[inline]
    pub(crate) fn get(&mut self) -> Rc<ModifierNodeSlices> {
        if let Self::Shared(shared) = self {
            return Rc::clone(shared);
        }
        self.promote_shared()
    }

    #[cold]
    #[inline(never)]
    fn promote_shared(&mut self) -> Rc<ModifierNodeSlices> {
        match self {
            Self::Shared(shared) => Rc::clone(shared),
            Self::Inline(slices) => {
                if slices.is_empty() {
                    return shared_empty_slices();
                }
                let shared = Rc::new(std::mem::take(slices));
                let out = Rc::clone(&shared);
                *self = Self::Shared(shared);
                out
            }
        }
    }

    pub(crate) fn collect(&mut self, source: &SlicesSource<'_>) {
        let SlicesSource {
            chain,
            parts,
            density,
        } = *source;
        let parts = Some(parts);
        let caps = chain.capabilities();
        if !chain_has_slice_work(chain) {
            match self {
                Self::Inline(slices) => slices.clear(),
                Self::Shared(shared) => {
                    if let Some(slices) = Rc::get_mut(shared) {
                        slices.clear();
                    } else {
                        *self = Self::default();
                    }
                }
            }
            return;
        }
        match self {
            Self::Inline(slices) => {
                if caps.intersects(NodeCapabilities::POINTER_INPUT) && slices.is_empty() {
                    let mut shared = Rc::new(ModifierNodeSlices::default());
                    if let Some(target) = Rc::get_mut(&mut shared) {
                        collect_modifier_slices_into(chain, target, parts, density);
                    }
                    if slices_need_shared_rc(&shared) {
                        *self = Self::Shared(shared);
                    } else if let Ok(inline) = Rc::try_unwrap(shared) {
                        *slices = inline;
                    }
                } else {
                    collect_modifier_slices_into(chain, slices, parts, density);
                    if slices_need_shared_rc(slices) {
                        let owned = std::mem::take(slices);
                        *self = Self::Shared(Rc::new(owned));
                    }
                }
            }
            Self::Shared(shared) => {
                if let Some(slices) = Rc::get_mut(shared) {
                    collect_modifier_slices_into(chain, slices, parts, density);
                } else {
                    let mut fresh = ModifierNodeSlices::default();
                    collect_modifier_slices_into(chain, &mut fresh, parts, density);
                    *self = if slices_need_shared_rc(&fresh) {
                        Self::Shared(Rc::new(fresh))
                    } else {
                        Self::Inline(fresh)
                    };
                }
            }
        }
    }
}

fn slices_need_shared_rc(slices: &ModifierNodeSlices) -> bool {
    !slices.pointer_inputs().is_empty() || slices.pointer_icon().is_some()
}

/// A layout node's [`ModifierNodeSlices`]: borrowed from the node when they
/// are current, synthesized on the stack for common simple chains, or
/// collected for this read alone when its chain changed after the last
/// collection.
pub struct ModifierSlicesRef<'a>(SlicesRead<'a>);

enum SlicesRead<'a> {
    Held(&'a SlicesStorage),
    Inline(ModifierNodeSlices),
    Shared(Rc<ModifierNodeSlices>),
    Aside(Rc<ModifierNodeSlices>),
}

impl Deref for ModifierSlicesRef<'_> {
    type Target = ModifierNodeSlices;

    #[inline]
    fn deref(&self) -> &Self::Target {
        match &self.0 {
            SlicesRead::Held(storage) => storage.as_slices(),
            SlicesRead::Inline(slices) => slices,
            SlicesRead::Shared(slices) | SlicesRead::Aside(slices) => slices,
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
    pub(crate) fn inline(slices: ModifierNodeSlices) -> Self {
        Self(SlicesRead::Inline(slices))
    }

    #[inline]
    pub(crate) fn from_shared(slices: Rc<ModifierNodeSlices>) -> Self {
        Self(SlicesRead::Shared(slices))
    }

    pub(crate) fn aside(source: &SlicesSource<'_>) -> Self {
        Self(SlicesRead::Aside(collect_slices_aside(source)))
    }

    /// The shared `Rc` that holds the slices, when they live in one: a node
    /// whose slices hit-test keeps them shared.
    #[inline]
    pub fn shared(&self) -> Option<&Rc<ModifierNodeSlices>> {
        match &self.0 {
            SlicesRead::Held(SlicesStorage::Shared(shared))
            | SlicesRead::Shared(shared)
            | SlicesRead::Aside(shared) => Some(shared),
            SlicesRead::Held(SlicesStorage::Inline(_)) | SlicesRead::Inline(_) => None,
        }
    }
}

pub(crate) fn shared_empty_slices() -> Rc<ModifierNodeSlices> {
    crate::thread_state::with(|state| Rc::clone(state.empty_slices.get_or_init(Rc::default)))
}

// Whether `chain` can synthesize its slices on read without keeping a cached
// `Rc<ModifierNodeSlices>` in `RareChainState`.
#[inline]
pub(crate) fn can_synthesize_slices_inline(chain: &ModifierNodeChain) -> bool {
    if !chain_has_slice_work(chain) {
        return true;
    }
    if let Some(packed) = crate::modifier::packed_chain::packed_of_chain(chain) {
        return packed.try_single_srgb_background().is_some();
    }
    is_single_text_slice_chain(chain, chain.capabilities())
}

// Synthesizes the slices for an empty, single-sRGB-background packed, or
// single-`TextModifierNode` chain directly on the stack with no heap allocation.
#[inline]
pub(crate) fn try_collect_inline_slices(
    chain: &ModifierNodeChain,
    parts: &Rc<LayoutParts>,
) -> Option<ModifierNodeSlices> {
    if !chain_has_slice_work(chain) {
        return Some(ModifierNodeSlices::default());
    }
    if let Some(packed) = crate::modifier::packed_chain::packed_of_chain(chain) {
        let (color, radius, ordinal) = packed.try_single_srgb_background()?;
        let mut slices = ModifierNodeSlices::default();
        slices.primary.set_single_draw(DrawCommand::Background(
            crate::BackgroundDraw::from_srgb_placed(color, radius, Some(parts), ordinal),
        ));
        return Some(slices);
    }
    let mut slices = ModifierNodeSlices::default();
    if try_collect_single_text_slice(chain, chain.capabilities(), Some(parts), &mut slices) {
        return Some(slices);
    }
    None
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

// A node's modifier slices, and whether its chain changed after they were
// collected. Most nodes have no pointer handlers and keep their slices inline
// without an `Rc` allocation; nodes that hit-test or whose caller requests an
// owned snapshot promote to a shared `Rc`.
pub(crate) struct SlicesSnapshot {
    storage: SlicesStorage,
    stale: Cell<bool>,
}

impl Default for SlicesSnapshot {
    fn default() -> Self {
        Self {
            storage: SlicesStorage::default(),
            stale: Cell::new(true),
        }
    }
}

impl SlicesSnapshot {
    #[inline]
    pub(crate) fn is_stale(&self) -> bool {
        self.stale.get()
    }

    // Marks the slices stale: the next read collects them.
    #[inline]
    pub(crate) fn mark_stale(&self) {
        self.stale.set(true);
    }

    // Collects the slices of `source` when they are stale.
    #[inline]
    pub(crate) fn update<'a>(&mut self, source: impl FnOnce() -> SlicesSource<'a>) {
        if self.stale.get() {
            self.storage.collect(&source());
            self.stale.set(false);
        }
    }

    // The slices as last collected.
    #[inline]
    pub(crate) fn borrow(&self) -> ModifierSlicesRef<'_> {
        self.storage.borrow()
    }

    #[inline]
    pub(crate) fn get(&mut self) -> Rc<ModifierNodeSlices> {
        self.storage.get()
    }
}

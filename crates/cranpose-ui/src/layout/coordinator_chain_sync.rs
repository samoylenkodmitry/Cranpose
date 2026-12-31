// Syncing and walking a layout node's modifier chain into `CoordinatorChain`.

use std::rc::Rc;

use cranpose_foundation::{NodeCapabilities, PrepareAt};
use smallvec::SmallVec;

use super::{CoordinatorChain, RootKind};
use crate::{
    layout::{
        ModifierChainInputs,
        chain_state::{
            CHAIN_ALL_DIRECT_BIT, CHAIN_HAS_OFFSET_BIT, CHAIN_MOVED_BIT, REVISION_OVERFLOW,
        },
        coordinator_node::{
            CoordinatorNodes, Found, collect_packed_layouts, sync_single_slab,
            try_build_packed_nodes,
        },
    },
    modifier::Point,
    modifier_nodes::OffsetElement,
    widgets::nodes::LayoutNode,
};

#[expect(
    clippy::multiple_inherent_impl,
    reason = "coordinator chain sync and walk live in their own submodule"
)]
impl CoordinatorChain {
    #[cfg(not(any(target_arch = "wasm32", target_os = "espidf")))]
    #[inline]
    fn finish_fresh_sync(
        &mut self,
        revision: u32,
        density_id: u16,
        offset: Point,
        uses_chain: bool,
    ) {
        self.state.trailing_pass_through = 0;
        self.state.set_synced(
            revision,
            density_id,
            ModifierChainInputs {
                density: crate::density::Density::DEFAULT,
                window_root: false,
                offset,
                uses_chain,
            },
        );
        self.state.enable_flag(CHAIN_MOVED_BIT);
    }

    #[cfg(not(any(target_arch = "wasm32", target_os = "espidf")))]
    pub(in crate::layout) fn sync_fresh_empty(&mut self, revision: u32, density_id: u16) -> bool {
        if !self.nodes.is_empty() {
            return false;
        }
        self.state.clear_flag(CHAIN_ALL_DIRECT_BIT);
        self.state.clear_flag(CHAIN_HAS_OFFSET_BIT);
        self.finish_fresh_sync(revision, density_id, Point::default(), false);
        true
    }

    #[cfg(not(any(target_arch = "wasm32", target_os = "espidf")))]
    pub(in crate::layout) fn sync_fresh_text_slab(
        &mut self,
        handle: crate::text_modifier_node::TextSlabHandle,
        revision: u32,
        density_id: u16,
    ) -> bool {
        if !self.nodes.is_empty() {
            return false;
        }
        self.nodes
            .replace_empty(CoordinatorNodes::OneTextSlab(handle));
        self.state.clear_flag(CHAIN_ALL_DIRECT_BIT);
        self.state.clear_flag(CHAIN_HAS_OFFSET_BIT);
        self.finish_fresh_sync(revision, density_id, Point::default(), true);
        true
    }

    #[cfg(not(any(target_arch = "wasm32", target_os = "espidf")))]
    pub(in crate::layout) fn sync_fresh_packed(
        &mut self,
        packed: &crate::modifier::packed::Packed,
        direction: crate::LayoutDirection,
        revision: u32,
        density_id: u16,
    ) -> bool {
        if !self.nodes.is_empty() {
            return false;
        }
        let at = PrepareAt {
            density: crate::density::density_by_id(density_id).density(),
            direction,
        };
        let Some((nodes, offset)) = try_build_packed_nodes(packed, at) else {
            return false;
        };
        let uses_chain = !nodes.is_empty();
        self.nodes.replace_empty(nodes);
        self.sync_node_flags();
        self.finish_fresh_sync(revision, density_id, offset, uses_chain);
        true
    }

    #[cfg(not(any(target_arch = "wasm32", target_os = "espidf")))]
    pub(in crate::layout) fn sync_fresh(
        &mut self,
        chain_handle: &crate::modifier::ModifierChainHandle,
        density_id: u16,
    ) -> bool {
        if !self.nodes.is_empty() {
            return false;
        }
        let _: u64 = chain_handle.take_changed_in_place();
        let mut inputs = ModifierChainInputs {
            density: crate::density::Density::DEFAULT,
            window_root: false,
            offset: Point::default(),
            uses_chain: false,
        };
        if !self.try_walk_empty(chain_handle, density_id, &mut inputs) {
            return false;
        }
        let revision = chain_handle.revision().map_or(0, std::num::NonZeroU32::get);
        self.state.set_synced(revision, density_id, inputs);
        self.state.enable_flag(CHAIN_MOVED_BIT);
        true
    }

    pub(in crate::layout) fn sync(&mut self, node: &LayoutNode) {
        let density_id = node.density_id();
        let density = crate::density::density_by_id(density_id);
        let chain = node.modifier_chain();
        let at = PrepareAt {
            density: density.density(),
            direction: chain.layout_direction(),
        };
        let revision = chain.revision().map_or(0, std::num::NonZeroU32::get);
        if self
            .try_sync_cached(density_id, density, chain, at, revision)
            .is_some()
        {
            return;
        }
        let root = if node.is_window_root() {
            RootKind::Window
        } else {
            RootKind::Node
        };
        let _inputs = self.walk_and_cache(chain, root, (density_id, density), at, revision);
    }

    pub(in crate::layout) fn sync_subcompose(
        &mut self,
        density: crate::density::Density,
        chain: &crate::modifier::ModifierChainHandle,
    ) -> ModifierChainInputs {
        let density_id = crate::density::intern_density(density);
        let at = PrepareAt {
            density: density.density(),
            direction: chain.layout_direction(),
        };
        let revision = chain.revision().map_or(0, std::num::NonZeroU32::get);
        if let Some(inputs) = self.try_sync_cached(density_id, density, chain, at, revision) {
            return inputs;
        }
        self.walk_and_cache(chain, RootKind::Node, (density_id, density), at, revision)
    }

    #[inline]
    fn try_sync_cached(
        &mut self,
        density_id: u16,
        density: crate::density::Density,
        chain: &crate::modifier::ModifierChainHandle,
        at: PrepareAt,
        revision: u32,
    ) -> Option<ModifierChainInputs> {
        // A walk reads every entry, so it takes the changes too.
        let changed = chain.take_changed_in_place();
        let synced = self.state.synced_inputs()?;
        if synced.revision == REVISION_OVERFLOW
            || synced.revision != revision
            || synced.density_id != density_id
        {
            return None;
        }
        // Values changed in place: the entries stand where they were,
        // and the coordinators of those entries take their words again.
        if changed != 0 {
            self.read_changed(chain.chain(), changed, at);
        }
        let offset = if self.state.flag(CHAIN_HAS_OFFSET_BIT) {
            self.nodes.offset()
        } else {
            Point::default()
        };
        Some(synced.inputs(density, offset))
    }

    // Out of line: steady-state syncs hit the cached revision and never walk.
    #[inline(never)]
    fn walk_and_cache(
        &mut self,
        chain: &crate::modifier::ModifierChainHandle,
        root: RootKind,
        (density_id, density): (u16, crate::density::Density),
        at: PrepareAt,
        revision: u32,
    ) -> ModifierChainInputs {
        let inputs = self.walk(chain, root, (density_id, density), at);
        self.state.set_synced(revision, density_id, inputs);
        // Other modifiers may place other coordinators.
        self.state.enable_flag(CHAIN_MOVED_BIT);
        inputs
    }

    // Out of line: most syncs find nothing changed.
    #[inline(never)]
    fn read_changed(
        &mut self,
        chain: &cranpose_foundation::ModifierNodeChain,
        changed: u64,
        at: PrepareAt,
    ) {
        let prev_offset = (self.nodes.is_one() && self.state.flag(CHAIN_HAS_OFFSET_BIT))
            .then(|| self.nodes.offset());
        self.nodes.read_changed(chain, changed, at);
        if let Some(prev) = prev_offset
            && self.nodes.offset() != prev
        {
            self.state.enable_flag(CHAIN_MOVED_BIT);
        }
    }

    // Walks an empty coordinator list for the four common single-pass shapes
    // (no layout modifiers, packed direct ops, single text slab, or single node).
    fn try_walk_empty(
        &mut self,
        chain_handle: &crate::modifier::ModifierChainHandle,
        density_id: u16,
        inputs: &mut ModifierChainInputs,
    ) -> bool {
        if !chain_handle.has_layout_nodes() {
            self.state.trailing_pass_through = 0;
            self.state.clear_flag(CHAIN_ALL_DIRECT_BIT);
            self.state.clear_flag(CHAIN_HAS_OFFSET_BIT);
            return true;
        }
        let chain = chain_handle.chain();
        if let Some(packed) = crate::modifier::packed_chain::packed_of_chain(chain) {
            let at = PrepareAt {
                density: crate::density::density_by_id(density_id).density(),
                direction: chain_handle.layout_direction(),
            };
            let Some((nodes, offset)) = try_build_packed_nodes(&packed, at) else {
                return false;
            };
            self.nodes.replace_empty(nodes);
            self.state.trailing_pass_through = 0;
            inputs.offset = offset;
            inputs.uses_chain = !self.nodes.is_empty();
            self.sync_node_flags();
            return true;
        }
        if let Some(slab) = chain.single_slab_node() {
            self.finish_single_slab(slab, inputs);
            return true;
        }
        if chain.is_single_node()
            && let Some(node) = chain.get_node_rc(0)
        {
            if node.borrow().as_layout_node().is_some() {
                self.nodes.replace_empty(CoordinatorNodes::OneNode {
                    index: 0,
                    node: Rc::clone(node),
                });
                self.state.trailing_pass_through = 0;
                inputs.uses_chain = true;
            } else {
                self.state.trailing_pass_through = 1;
            }
            self.state.clear_flag(CHAIN_ALL_DIRECT_BIT);
            self.state.clear_flag(CHAIN_HAS_OFFSET_BIT);
            return true;
        }
        false
    }

    #[inline]
    fn finish_single_slab(
        &mut self,
        slab: &cranpose_foundation::SlabNode,
        inputs: &mut ModifierChainInputs,
    ) {
        if sync_single_slab(&mut self.nodes, slab) {
            self.state.trailing_pass_through = 0;
            inputs.uses_chain = true;
        } else {
            self.state.trailing_pass_through = 1;
        }
        self.state.clear_flag(CHAIN_ALL_DIRECT_BIT);
        self.state.clear_flag(CHAIN_HAS_OFFSET_BIT);
    }

    // Out of line: steady-state syncs hit the cached revision and never walk.
    #[inline(never)]
    fn walk(
        &mut self,
        chain_handle: &crate::modifier::ModifierChainHandle,
        root: RootKind,
        (density_id, density): (u16, crate::density::Density),
        at: PrepareAt,
    ) -> ModifierChainInputs {
        let mut inputs = ModifierChainInputs {
            density,
            window_root: root == RootKind::Window,
            offset: Point::default(),
            uses_chain: false,
        };
        if self.nodes.is_empty() && self.try_walk_empty(chain_handle, density_id, &mut inputs) {
            return inputs;
        }
        if !chain_handle.has_layout_nodes() {
            self.nodes.clear();
            self.state.trailing_pass_through = 0;
            self.state.clear_flag(CHAIN_ALL_DIRECT_BIT);
            self.state.clear_flag(CHAIN_HAS_OFFSET_BIT);
            return inputs;
        }

        let chain = chain_handle.chain();
        if let Some(slab) = chain.single_slab_node() {
            self.finish_single_slab(slab, &mut inputs);
            return inputs;
        }
        let packed = crate::modifier::packed_chain::packed_of_chain(chain);
        // The layout modifiers of the chain in order, with their entries,
        // which a rebuild reads again: a chain holds a few.
        let mut layouts: SmallVec<[(usize, Found<'_>); 8]> = SmallVec::new();
        if let Some(packed) = packed {
            collect_packed_layouts(&packed, at, &mut layouts, &mut inputs.offset);
        } else {
            chain.for_each_forward_matching(NodeCapabilities::LAYOUT, |node_ref| {
                let Some(index) = node_ref.entry_index() else {
                    return;
                };
                if let Some(found) = Found::at(chain, index, &node_ref) {
                    layouts.push((index, found));
                }
                if let Some(offset) = node_ref.plain::<OffsetElement>() {
                    let delta = offset.placed(at);
                    inputs.offset.x += delta.x;
                    inputs.offset.y += delta.y;
                }
            });
        }

        let mut trailing = 0_u8;
        while trailing < u8::MAX && matches!(layouts.last(), Some((_, Found::PassThrough))) {
            layouts.pop();
            trailing += 1;
        }
        self.state.trailing_pass_through = trailing;
        inputs.uses_chain = !layouts.is_empty();
        if !inputs.uses_chain {
            self.nodes.clear();
            self.state.clear_flag(CHAIN_ALL_DIRECT_BIT);
            self.state.clear_flag(CHAIN_HAS_OFFSET_BIT);
            return inputs;
        }
        if self.nodes.is_empty() || !self.nodes.takes_all(&layouts, at) {
            self.nodes.rebuild(&layouts, at);
        }
        self.sync_node_flags();
        inputs
    }

    #[inline]
    fn sync_node_flags(&mut self) {
        if self.nodes.all_direct() {
            self.state.enable_flag(CHAIN_ALL_DIRECT_BIT);
        } else {
            self.state.clear_flag(CHAIN_ALL_DIRECT_BIT);
        }
        if self.nodes.has_offset() {
            self.state.enable_flag(CHAIN_HAS_OFFSET_BIT);
        } else {
            self.state.clear_flag(CHAIN_HAS_OFFSET_BIT);
        }
    }
}

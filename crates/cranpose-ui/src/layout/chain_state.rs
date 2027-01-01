//! Compact per-node coordinator chain metadata.

use std::cell::Cell;

use super::ModifierChainInputs;
use crate::modifier::{Point, Size};

// Sentinel for a chain whose revision exceeded `u32::MAX - 1` (or was 0),
// forcing a fresh walk rather than risking a false revision match. `0` means
// the chain has not been synced yet, freeing a flag bit.
pub(super) const REVISION_OVERFLOW: u32 = u32::MAX;

pub(super) const CHAIN_ALL_DIRECT_BIT: u8 = 1 << 0;
pub(super) const CHAIN_PLACED_BIT: u8 = 1 << 1;
pub(super) const CHAIN_MOVED_BIT: u8 = 1 << 2;
const CHAIN_INNER_ZERO_BIT: u8 = 1 << 3;
pub(super) const CHAIN_WINDOW_ROOT_BIT: u8 = 1 << 4;
pub(super) const CHAIN_USES_CHAIN_BIT: u8 = 1 << 5;
pub(super) const CHAIN_HAS_OFFSET_BIT: u8 = 1 << 6;
const CHAIN_INNER_RARE_BIT: u8 = 1 << 7;

#[derive(Clone, Copy)]
pub(super) struct SyncedInputs {
    pub(super) revision: u32,
    pub(super) density_id: u16,
    pub(super) window_root: bool,
    pub(super) uses_chain: bool,
}

impl SyncedInputs {
    #[inline]
    pub(super) fn inputs(
        self,
        density: crate::density::Density,
        offset: Point,
    ) -> ModifierChainInputs {
        ModifierChainInputs {
            density,
            offset,
            window_root: self.window_root,
            uses_chain: self.uses_chain,
        }
    }
}

// Reconstructs a symmetric-padding or unpadded chain's inner size from the
// outer node size and content offset already stored in `LayoutCells`.
#[inline]
fn symmetric_inner_size(outer: Size, content_offset: Point) -> Size {
    Size {
        width: outer.width - 2.0 * content_offset.x,
        height: outer.height - 2.0 * content_offset.y,
    }
}

#[inline]
pub(super) fn same_size_bits(a: Size, b: Size) -> bool {
    a.width.to_bits() == b.width.to_bits() && a.height.to_bits() == b.height.to_bits()
}

// Compact 8 B chain metadata. Inner size is reconstructed inline for both
// symmetric/unpadded chains and zero-inner leaves (such as `TextModifierNode`
// which measures text without calling its empty leaf policy); only asymmetric
// or size-clamped non-zero inner sizes spill to `UiThreadState`.
#[derive(Default)]
pub(super) struct ChainState {
    // Non-zero once synced: the chain revision last synced at, or
    // `REVISION_OVERFLOW` past 2^32 - 1 updates.
    pub(super) revision: u32,
    // Interned `Density` id (`0` = `Density::default()`) the chain was synced for.
    pub(super) density_id: u16,
    // Trailing pass-through layout-capable entries share the inner content
    // coordinator rect, so they need no per-frame coordinator node.
    pub(super) trailing_pass_through: u8,
    pub(super) flags: Cell<u8>,
}

const _: () = assert!(size_of::<ChainState>() <= 8, "ChainState stays at most 8 B");

impl Drop for ChainState {
    fn drop(&mut self) {
        if self.flag(CHAIN_INNER_RARE_BIT) {
            let key = self.table_key();
            let _: Option<()> = crate::thread_state::try_with(|state| {
                if let Ok(mut map) = state.rare_chain_inner_sizes.try_borrow_mut() {
                    map.remove(&key);
                }
            });
        }
    }
}

impl ChainState {
    #[inline]
    fn table_key(&self) -> usize {
        std::ptr::from_ref(self) as usize
    }

    #[inline]
    pub(super) fn synced_inputs(&self) -> Option<SyncedInputs> {
        (self.revision != 0).then(|| SyncedInputs {
            revision: self.revision,
            density_id: self.density_id,
            window_root: self.flag(CHAIN_WINDOW_ROOT_BIT),
            uses_chain: self.flag(CHAIN_USES_CHAIN_BIT),
        })
    }

    pub(super) fn set_synced(
        &mut self,
        revision: u32,
        density_id: u16,
        inputs: ModifierChainInputs,
    ) {
        self.revision = if revision == 0 || revision == REVISION_OVERFLOW {
            REVISION_OVERFLOW
        } else {
            revision
        };
        self.density_id = density_id;
        let mut flags = self.flags.get() & !(CHAIN_WINDOW_ROOT_BIT | CHAIN_USES_CHAIN_BIT);
        if inputs.window_root {
            flags |= CHAIN_WINDOW_ROOT_BIT;
        }
        if inputs.uses_chain {
            flags |= CHAIN_USES_CHAIN_BIT;
        } else {
            flags &= !CHAIN_INNER_ZERO_BIT;
        }
        self.flags.set(flags);
        if !inputs.uses_chain && (flags & CHAIN_INNER_RARE_BIT) != 0 {
            self.clear_rare_inner_size();
        }
    }

    #[cfg(not(any(target_arch = "wasm32", target_os = "espidf")))]
    #[inline]
    pub(super) fn set_fresh_synced(&mut self, revision: u32, density_id: u16, extra_flags: u8) {
        self.revision = if revision == 0 || revision == REVISION_OVERFLOW {
            REVISION_OVERFLOW
        } else {
            revision
        };
        self.density_id = density_id;
        self.trailing_pass_through = 0;
        let prev = self.flags.get();
        let clear = CHAIN_WINDOW_ROOT_BIT
            | CHAIN_USES_CHAIN_BIT
            | CHAIN_ALL_DIRECT_BIT
            | CHAIN_HAS_OFFSET_BIT
            | if (extra_flags & CHAIN_USES_CHAIN_BIT) == 0 {
                CHAIN_INNER_ZERO_BIT
            } else {
                0
            };
        let next = (prev & !clear) | extra_flags | CHAIN_MOVED_BIT;
        self.flags.set(next);
        if (extra_flags & CHAIN_USES_CHAIN_BIT) == 0 && (next & CHAIN_INNER_RARE_BIT) != 0 {
            self.clear_rare_inner_size();
        }
    }

    #[inline]
    pub(super) fn enable_flag(&self, bit: u8) {
        self.flags.set(self.flags.get() | bit);
    }

    #[inline]
    pub(super) fn clear_flag(&self, bit: u8) {
        self.flags.set(self.flags.get() & !bit);
    }

    #[inline]
    pub(super) fn flag(&self, bit: u8) -> bool {
        (self.flags.get() & bit) != 0
    }

    pub(super) fn place<T: Copy + PartialEq>(&self, cell: &Cell<T>, value: T) {
        if cell.replace(value) != value {
            self.enable_flag(CHAIN_MOVED_BIT);
        }
    }

    #[inline]
    pub(super) fn inner_size(&self, outer: Size, content_offset: Point) -> Size {
        let flags = self.flags.get();
        if (flags & CHAIN_INNER_ZERO_BIT) != 0 {
            Size::default()
        } else if (flags & CHAIN_INNER_RARE_BIT) != 0 {
            self.rare_inner_size()
        } else {
            symmetric_inner_size(outer, content_offset)
        }
    }

    #[cold]
    #[inline(never)]
    fn rare_inner_size(&self) -> Size {
        let key = self.table_key();
        crate::thread_state::with(|state| {
            state
                .rare_chain_inner_sizes
                .borrow()
                .get(&key)
                .copied()
                .unwrap_or_default()
        })
    }

    #[inline]
    pub(super) fn note_zero_inner_placed(&self) -> bool {
        let flags = self.flags.get();
        if (flags & CHAIN_INNER_RARE_BIT) != 0 {
            self.clear_rare_inner_size();
        }
        self.flags.set(
            (flags & !(CHAIN_INNER_RARE_BIT | CHAIN_MOVED_BIT))
                | CHAIN_INNER_ZERO_BIT
                | CHAIN_PLACED_BIT,
        );
        (flags & CHAIN_MOVED_BIT) != 0
    }

    #[inline]
    pub(super) fn store_inner_size_placed(
        &self,
        flags: u8,
        outer: Size,
        content_offset: Point,
        inner: Size,
    ) {
        if (inner.width.to_bits() | inner.height.to_bits()) == 0 {
            if (flags & CHAIN_INNER_RARE_BIT) != 0 {
                self.clear_rare_inner_size();
            }
            self.flags.set(
                (flags & !(CHAIN_INNER_RARE_BIT | CHAIN_MOVED_BIT))
                    | CHAIN_INNER_ZERO_BIT
                    | CHAIN_PLACED_BIT,
            );
        } else if same_size_bits(symmetric_inner_size(outer, content_offset), inner) {
            if (flags & CHAIN_INNER_RARE_BIT) != 0 {
                self.clear_rare_inner_size();
            }
            self.flags.set(
                (flags & !(CHAIN_INNER_RARE_BIT | CHAIN_INNER_ZERO_BIT | CHAIN_MOVED_BIT))
                    | CHAIN_PLACED_BIT,
            );
        } else {
            self.flags
                .set((flags & !(CHAIN_INNER_ZERO_BIT | CHAIN_MOVED_BIT)) | CHAIN_PLACED_BIT);
            self.set_rare_inner_size(inner);
        }
    }

    #[inline]
    pub(super) fn store_inner_size(&self, outer: Size, content_offset: Point, inner: Size) {
        if same_size_bits(inner, Size::default()) {
            if self.flag(CHAIN_INNER_RARE_BIT) {
                self.clear_rare_inner_size();
            }
            self.enable_flag(CHAIN_INNER_ZERO_BIT);
        } else if same_size_bits(symmetric_inner_size(outer, content_offset), inner) {
            if self.flag(CHAIN_INNER_RARE_BIT) {
                self.clear_rare_inner_size();
            }
            self.clear_flag(CHAIN_INNER_ZERO_BIT);
        } else {
            self.clear_flag(CHAIN_INNER_ZERO_BIT);
            self.set_rare_inner_size(inner);
        }
    }

    #[cold]
    #[inline(never)]
    fn set_rare_inner_size(&self, inner: Size) {
        let key = self.table_key();
        crate::thread_state::with(|state| {
            state.rare_chain_inner_sizes.borrow_mut().insert(key, inner);
        });
        self.enable_flag(CHAIN_INNER_RARE_BIT);
    }

    pub(super) fn clear_rare_inner_size(&self) {
        if self.flag(CHAIN_INNER_RARE_BIT) {
            let key = self.table_key();
            crate::thread_state::with(|state| {
                state.rare_chain_inner_sizes.borrow_mut().remove(&key);
            });
            self.clear_flag(CHAIN_INNER_RARE_BIT);
        }
    }

    #[inline]
    pub(super) fn reset(&mut self) {
        if self.flag(CHAIN_INNER_RARE_BIT) {
            self.clear_rare_inner_size();
        }
        self.revision = 0;
        self.density_id = 0;
        self.trailing_pass_through = 0;
        self.flags.set(0);
    }
}

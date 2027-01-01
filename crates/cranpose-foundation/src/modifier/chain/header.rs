// Compact 4-byte metadata embedded in each `ChainEntries` variant so
// `ModifierNodeChain` fits in 40 B without paying an extra aligned word.

use std::cell::Cell;

use super::{
    NodeCapabilities,
    packed_codec::{MAX_PACKED_CODECS, PackedCodecId},
};

const CAPS_MASK: u16 = 0x01ff;
const ATTACHED_BIT: u16 = 1 << 9;
const RTL_BIT: u16 = 1 << 10;
const CODEC_SHIFT: u32 = 13;
const CODEC_MASK: u16 = 0b111 << CODEC_SHIFT;

const _: () = assert!(
    NodeCapabilities::ALL_KNOWN_BITS <= CAPS_MASK as u32,
    "NodeCapabilities bits fit in ChainHeader"
);
const _: () = assert!(
    MAX_PACKED_CODECS <= 8,
    "PackedCodecId fits in 3 bits of ChainHeader"
);

// Compact 4-byte chain metadata embedded in each `ChainEntries` variant so
// `ModifierNodeChain` fits in 40 B without paying an extra aligned word.
#[derive(Default)]
pub(super) struct ChainHeader {
    meta: u16,
    changed_in_place: Cell<u16>,
}

const _: () = assert!(size_of::<ChainHeader>() == 4, "ChainHeader stays 4 B");

impl ChainHeader {
    #[inline]
    pub(super) fn clone_meta(&self) -> Self {
        Self {
            meta: self.meta,
            changed_in_place: Cell::new(self.changed_in_place.get()),
        }
    }

    #[inline]
    pub(super) fn capabilities(&self) -> NodeCapabilities {
        NodeCapabilities::from_raw(u32::from(self.meta & CAPS_MASK))
    }

    #[inline]
    pub(super) fn set_capabilities(&mut self, caps: NodeCapabilities) {
        debug_assert!(
            caps.bits() <= u32::from(CAPS_MASK),
            "capabilities fit in ChainHeader"
        );
        let bits = u16::try_from(caps.bits() & u32::from(CAPS_MASK)).unwrap_or(0);
        self.meta = (self.meta & !CAPS_MASK) | bits;
    }

    #[inline]
    pub(super) fn attached(&self) -> bool {
        (self.meta & ATTACHED_BIT) != 0
    }

    #[inline]
    pub(super) fn set_attached(&mut self, attached: bool) {
        if attached {
            self.meta |= ATTACHED_BIT;
        } else {
            self.meta &= !ATTACHED_BIT;
        }
    }

    #[inline]
    pub(super) fn layout_direction(&self) -> cranpose_ui_layout::LayoutDirection {
        if (self.meta & RTL_BIT) != 0 {
            cranpose_ui_layout::LayoutDirection::Rtl
        } else {
            cranpose_ui_layout::LayoutDirection::Ltr
        }
    }

    #[inline]
    pub(super) fn set_layout_direction(
        &mut self,
        direction: cranpose_ui_layout::LayoutDirection,
    ) -> bool {
        let rtl = matches!(direction, cranpose_ui_layout::LayoutDirection::Rtl);
        if ((self.meta & RTL_BIT) != 0) == rtl {
            return false;
        }
        if rtl {
            self.meta |= RTL_BIT;
        } else {
            self.meta &= !RTL_BIT;
        }
        true
    }

    #[inline]
    pub(super) fn codec(&self) -> PackedCodecId {
        PackedCodecId(u8::try_from((self.meta & CODEC_MASK) >> CODEC_SHIFT).unwrap_or(0))
    }

    #[inline]
    pub(super) fn set_codec(&mut self, codec: PackedCodecId) {
        debug_assert!(
            usize::from(codec.0) < MAX_PACKED_CODECS,
            "PackedCodecId fits in 3 bits"
        );
        self.meta = (self.meta & !CODEC_MASK) | (u16::from(codec.0) << CODEC_SHIFT);
    }

    #[inline]
    pub(super) fn mark_changed_in_place(&self, mask: u16) {
        self.changed_in_place
            .set(self.changed_in_place.get() | mask);
    }

    #[inline]
    pub(super) fn take_changed_in_place(&self) -> u16 {
        self.changed_in_place.take()
    }
}

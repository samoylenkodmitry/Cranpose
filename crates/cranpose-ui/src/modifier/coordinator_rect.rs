//! Where each layout modifier of a node's chain put its content, which is
//! where the draw modifiers and the text after it draw.

use std::rc::{Rc, Weak};

use cranpose_ui_graphics::{EdgeInsets, Point, Rect, Size};

use crate::widgets::nodes::LayoutParts;

#[derive(Clone)]
pub(crate) struct InsetCoordinatorRect {
    parts: Weak<LayoutParts>,
    ordinal: u32,
    padding: EdgeInsets,
}

// Where one draw modifier or text of a chain draws: in the rect of its
// coordinator, the first layout modifier after it (its own when it lays out
// too, as text does), or the node's content when none follows. Coordinators
// are as Compose has them: for the k-th layout modifier of the chain, the
// rect relative to the node that modifier was placed at and sized to, and
// after the last one the rect of the node's own content. Until layout has
// placed that coordinator it draws inside the padding declared before it,
// which is also all a node laid out without coordinators knows.
#[derive(Clone, Default)]
pub(crate) enum CoordinatorRect {
    #[default]
    Node,
    Placed {
        // The parts of the node whose layout places the coordinators, held weak:
        // slices a renderer or a dispatcher keeps after the node left must not
        // keep its layout alive.
        parts: Weak<LayoutParts>,
        ordinal: u32,
    },
    // Top and bottom share one inset. Covers uniform and horizontal-asymmetric
    // padding inline with exact `f32` values.
    PlacedHorizontal {
        parts: Weak<LayoutParts>,
        ordinal: u16,
        left: f32,
        right: f32,
        vertical: f32,
    },
    // Left and right share one inset. Covers vertical-asymmetric padding
    // inline with exact `f32` values.
    PlacedVertical {
        parts: Weak<LayoutParts>,
        ordinal: u16,
        horizontal: f32,
        top: f32,
        bottom: f32,
    },
    Inset(Box<InsetCoordinatorRect>),
}

const _: () = assert!(
    size_of::<CoordinatorRect>() <= 24,
    "CoordinatorRect stays at most 24 B"
);

// Compact 16-byte form of `CoordinatorRect` for zero, uniform, or exact
// quarter/sixteenth-dp symmetric fallback padding, keeping `BackgroundDraw`
// and `TextSlice` at 24 B without heap boxing common padded elements.
#[derive(Clone)]
pub(crate) enum CompactCoordinatorRect {
    Node,
    Placed {
        parts: Weak<LayoutParts>,
        ordinal: u32,
    },
    PlacedUniform {
        parts: Weak<LayoutParts>,
        ordinal: u16,
        inset: f32,
    },
    PlacedSymmetric {
        parts: Weak<LayoutParts>,
        ordinal: u8,
        horizontal_q16: u16,
        vertical_q16: u16,
    },
}

#[inline]
pub(crate) fn encode_inset_q16(value: f32) -> Option<u16> {
    let bits = value.to_bits();
    if bits == 0 {
        return Some(0);
    }
    let exp = bits >> 23;
    // Non-negative exact multiples of 2^-4 (0.0625) in [2^-4, 4095.9375] have
    // sign bit 0 and biased exponent 123..=138.
    if exp.wrapping_sub(123) > 15 {
        return None;
    }
    let sig = (bits & 0x7f_ffff) | 0x80_0000;
    let shift = 146 - exp;
    if sig & ((1_u32 << shift) - 1) != 0 {
        return None;
    }
    #[expect(
        clippy::cast_possible_truncation,
        reason = "sig < 2^24 and shift >= 8, so sig >> shift fits in u16"
    )]
    Some((sig >> shift) as u16)
}

#[inline]
pub(crate) fn decode_inset_q16(encoded: u16) -> f32 {
    f32::from(encoded) * 0.0625
}

const _: () = assert!(
    size_of::<CompactCoordinatorRect>() <= 16,
    "CompactCoordinatorRect stays at most 16 B"
);

impl CompactCoordinatorRect {
    fn target(&self) -> Option<(&Weak<LayoutParts>, u32)> {
        match self {
            Self::Node => None,
            Self::Placed { parts, ordinal } => Some((parts, *ordinal)),
            Self::PlacedUniform { parts, ordinal, .. } => Some((parts, u32::from(*ordinal))),
            Self::PlacedSymmetric { parts, ordinal, .. } => Some((parts, u32::from(*ordinal))),
        }
    }

    fn fallback_padding(&self) -> EdgeInsets {
        match self {
            Self::Node | Self::Placed { .. } => EdgeInsets::default(),
            Self::PlacedUniform { inset, .. } => EdgeInsets::uniform(*inset),
            Self::PlacedSymmetric {
                horizontal_q16,
                vertical_q16,
                ..
            } => EdgeInsets::symmetric(
                decode_inset_q16(*horizontal_q16),
                decode_inset_q16(*vertical_q16),
            ),
        }
    }

    pub(crate) fn placed_rect(
        parts: &Weak<LayoutParts>,
        ordinal: usize,
        fallback: EdgeInsets,
        node_size: Size,
    ) -> Rect {
        parts
            .upgrade()
            .and_then(|parts| parts.placed_coordinator_rect(ordinal, node_size))
            .unwrap_or_else(|| fallback.inset_rect(node_size))
    }

    pub(crate) fn rect(&self, node_size: Size) -> Rect {
        self.target()
            .and_then(|(parts, ordinal)| {
                parts
                    .upgrade()?
                    .placed_coordinator_rect(ordinal as usize, node_size)
            })
            .unwrap_or_else(|| self.fallback_padding().inset_rect(node_size))
    }

    pub(crate) fn same_as(&self, other: &Self) -> bool {
        same_target(
            self.target(),
            self.fallback_padding(),
            other.target(),
            other.fallback_padding(),
        )
    }

    pub(crate) fn into_coordinator_rect(self) -> CoordinatorRect {
        match self {
            Self::Node => CoordinatorRect::Node,
            Self::Placed { parts, ordinal } => CoordinatorRect::Placed { parts, ordinal },
            Self::PlacedUniform {
                parts,
                ordinal,
                inset,
            } => CoordinatorRect::PlacedHorizontal {
                parts,
                ordinal,
                left: inset,
                right: inset,
                vertical: inset,
            },
            Self::PlacedSymmetric {
                parts,
                ordinal,
                horizontal_q16,
                vertical_q16,
            } => {
                let horizontal = decode_inset_q16(horizontal_q16);
                let vertical = decode_inset_q16(vertical_q16);
                CoordinatorRect::PlacedHorizontal {
                    parts,
                    ordinal: u16::from(ordinal),
                    left: horizontal,
                    right: horizontal,
                    vertical,
                }
            }
        }
    }

    pub(crate) fn same_as_full(&self, other: &CoordinatorRect) -> bool {
        same_target(
            self.target(),
            self.fallback_padding(),
            other.target(),
            other.fallback_padding(),
        )
    }
}

fn same_target(
    a_target: Option<(&Weak<LayoutParts>, u32)>,
    a_padding: EdgeInsets,
    b_target: Option<(&Weak<LayoutParts>, u32)>,
    b_padding: EdgeInsets,
) -> bool {
    match (a_target, b_target) {
        (None, None) => true,
        (Some((a_parts, a_ordinal)), Some((b_parts, b_ordinal))) => {
            Weak::ptr_eq(a_parts, b_parts) && a_ordinal == b_ordinal && a_padding == b_padding
        }
        _ => false,
    }
}

impl CoordinatorRect {
    pub(crate) fn try_into_compact(self) -> Result<CompactCoordinatorRect, Self> {
        match self {
            Self::Node => Ok(CompactCoordinatorRect::Node),
            Self::Placed { parts, ordinal } => {
                Ok(CompactCoordinatorRect::Placed { parts, ordinal })
            }
            Self::PlacedHorizontal {
                parts,
                ordinal,
                left,
                right,
                vertical,
            } if left.to_bits() == right.to_bits() => {
                if left.to_bits() == vertical.to_bits() {
                    return Ok(CompactCoordinatorRect::PlacedUniform {
                        parts,
                        ordinal,
                        inset: left,
                    });
                }
                if let (Ok(ordinal), Some(horizontal_q16), Some(vertical_q16)) = (
                    u8::try_from(ordinal),
                    encode_inset_q16(left),
                    encode_inset_q16(vertical),
                ) {
                    return Ok(CompactCoordinatorRect::PlacedSymmetric {
                        parts,
                        ordinal,
                        horizontal_q16,
                        vertical_q16,
                    });
                }
                Err(Self::PlacedHorizontal {
                    parts,
                    ordinal,
                    left,
                    right,
                    vertical,
                })
            }
            other => Err(other),
        }
    }

    pub(crate) fn new(
        parts: Option<&Rc<LayoutParts>>,
        ordinal: usize,
        padding: EdgeInsets,
    ) -> Self {
        let ordinal = u32::try_from(ordinal).expect("coordinator ordinal overflow");
        if padding != EdgeInsets::default() {
            let parts = parts.map_or_else(Weak::new, Rc::downgrade);
            if let Ok(short_ordinal) = u16::try_from(ordinal) {
                if padding.top.to_bits() == padding.bottom.to_bits() {
                    return Self::PlacedHorizontal {
                        parts,
                        ordinal: short_ordinal,
                        left: padding.left,
                        right: padding.right,
                        vertical: padding.top,
                    };
                }
                if padding.left.to_bits() == padding.right.to_bits() {
                    return Self::PlacedVertical {
                        parts,
                        ordinal: short_ordinal,
                        horizontal: padding.left,
                        top: padding.top,
                        bottom: padding.bottom,
                    };
                }
            }
            return Self::Inset(Box::new(InsetCoordinatorRect {
                parts,
                ordinal,
                padding,
            }));
        }
        match parts {
            Some(parts) => Self::Placed {
                parts: Rc::downgrade(parts),
                ordinal,
            },
            None => Self::Node,
        }
    }

    fn target(&self) -> Option<(&Weak<LayoutParts>, u32)> {
        match self {
            Self::Node => None,
            Self::Placed { parts, ordinal } => Some((parts, *ordinal)),
            Self::PlacedHorizontal { parts, ordinal, .. }
            | Self::PlacedVertical { parts, ordinal, .. } => Some((parts, u32::from(*ordinal))),
            Self::Inset(inset) => Some((&inset.parts, inset.ordinal)),
        }
    }

    // Whether `other` names the same coordinator of the same node, with the
    // same padding before it.
    pub(crate) fn same_as(&self, other: &Self) -> bool {
        match (self.target(), other.target()) {
            (None, None) => true,
            (Some((a_parts, a_ordinal)), Some((b_parts, b_ordinal))) => {
                Weak::ptr_eq(a_parts, b_parts)
                    && a_ordinal == b_ordinal
                    && self.fallback_padding() == other.fallback_padding()
            }
            _ => false,
        }
    }

    fn placed_rect(&self, node_size: Size) -> Option<Rect> {
        let (parts, ordinal) = self.target()?;
        parts
            .upgrade()?
            .placed_coordinator_rect(ordinal as usize, node_size)
    }

    fn fallback_padding(&self) -> EdgeInsets {
        match self {
            Self::Node | Self::Placed { .. } => EdgeInsets::default(),
            Self::PlacedHorizontal {
                left,
                right,
                vertical,
                ..
            } => EdgeInsets {
                left: *left,
                top: *vertical,
                right: *right,
                bottom: *vertical,
            },
            Self::PlacedVertical {
                horizontal,
                top,
                bottom,
                ..
            } => EdgeInsets {
                left: *horizontal,
                top: *top,
                right: *horizontal,
                bottom: *bottom,
            },
            Self::Inset(inset) => inset.padding,
        }
    }

    /// The rect in a node of `node_size`.
    pub(crate) fn rect(&self, node_size: Size) -> Rect {
        self.placed_rect(node_size)
            .unwrap_or_else(|| self.fallback_padding().inset_rect(node_size))
    }

    /// The insets from the edges of a node of `node_size` to [`Self::rect`].
    pub(crate) fn insets(&self, node_size: Size) -> EdgeInsets {
        let rect = self.rect(node_size);
        EdgeInsets {
            left: rect.x,
            top: rect.y,
            right: node_size.width - rect.x - rect.width,
            bottom: node_size.height - rect.y - rect.height,
        }
    }

    /// The rect's top-left corner in its node.
    pub(crate) fn origin(&self) -> Point {
        self.placed_rect(Size::default()).map_or_else(
            || {
                let padding = self.fallback_padding();
                Point {
                    x: padding.left,
                    y: padding.top,
                }
            },
            |rect| Point {
                x: rect.x,
                y: rect.y,
            },
        )
    }
}

#[cfg(test)]
#[path = "tests/coordinator_rect_tests.rs"]
mod tests;

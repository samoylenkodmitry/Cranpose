//! Where each layout modifier of a node's chain put its content, which is
//! where the draw modifiers and the text after it draw.

use cranpose_ui_graphics::{EdgeInsets, Point, Rect, Size};

use crate::widgets::nodes::{LayoutParts, PartsHandle};

#[derive(Clone)]
pub(crate) struct InsetCoordinatorRect {
    parts: Option<PartsHandle>,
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
        // The parts of the node whose layout places the coordinators, held by
        // generational handle: slices a renderer or a dispatcher keeps after
        // the node left must not keep its layout alive or read a later node.
        parts: PartsHandle,
        ordinal: u32,
    },
    // Top and bottom share one inset. Covers uniform and horizontal-asymmetric
    // padding inline with exact `f32` values.
    PlacedHorizontal {
        parts: Option<PartsHandle>,
        ordinal: u16,
        left: f32,
        right: f32,
        vertical: f32,
    },
    // Left and right share one inset. Covers vertical-asymmetric padding
    // inline with exact `f32` values.
    PlacedVertical {
        parts: Option<PartsHandle>,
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
#[derive(Clone, Copy)]
pub(crate) enum CompactCoordinatorRect {
    Node,
    Placed {
        parts: PartsHandle,
        ordinal: u32,
    },
    PlacedUniform {
        parts: Option<PartsHandle>,
        ordinal: u16,
        inset: f32,
    },
    PlacedSymmetric {
        parts: Option<PartsHandle>,
        ordinal: u8,
        horizontal_q16: u16,
        vertical_q16: u16,
    },
}

pub(crate) fn encode_inset_q16(value: f32) -> Option<u16> {
    let bits = value.to_bits();
    if bits == 0 {
        return Some(0);
    }
    if bits >> 31 != 0 {
        return None;
    }
    let exp = (bits >> 23) & 0xff;
    // Exact multiples of 2^-4 (0.0625) in [2^-4, 4095.9375] have biased exponent 123..=138.
    if !(123..=138).contains(&exp) {
        return None;
    }
    let sig = (bits & 0x7f_ffff) | 0x80_0000;
    let shift = 146 - exp;
    if sig & ((1_u32 << shift) - 1) != 0 {
        return None;
    }
    u16::try_from(sig >> shift).ok()
}

#[inline]
pub(crate) fn decode_inset_q16(encoded: u16) -> f32 {
    f32::from(encoded) * 0.0625
}

const _: () = assert!(
    size_of::<CompactCoordinatorRect>() <= 16,
    "CompactCoordinatorRect stays at most 16 B"
);

#[cfg_attr(target_os = "espidf", inline(never))]
#[cfg_attr(not(target_os = "espidf"), inline)]
fn resolve_placed_rect(parts: PartsHandle, ordinal: usize, node_size: Size) -> Option<Rect> {
    parts
        .with_live(|parts, key| parts.placed_coordinator_rect(key, ordinal, node_size))
        .flatten()
}

#[inline]
fn resolve_placed_rect_in(
    parts: PartsHandle,
    ordinal: usize,
    node_size: Size,
    known: (PartsHandle, &LayoutParts),
) -> Option<Rect> {
    if known.0 == parts {
        return known
            .1
            .placed_coordinator_rect(parts.index(), ordinal, node_size);
    }
    resolve_placed_rect(parts, ordinal, node_size)
}

#[inline]
fn resolve_target_rect(
    spec: (Option<(Option<PartsHandle>, u32)>, EdgeInsets),
    node_size: Size,
    known: Option<(PartsHandle, &LayoutParts)>,
) -> Rect {
    let (target, fallback) = spec;
    target
        .and_then(|(parts, ordinal)| {
            let parts = parts?;
            let ordinal = ordinal as usize;
            match known {
                Some(known) => resolve_placed_rect_in(parts, ordinal, node_size, known),
                None => resolve_placed_rect(parts, ordinal, node_size),
            }
        })
        .unwrap_or_else(|| fallback.inset_rect(node_size))
}

impl CompactCoordinatorRect {
    fn target(&self) -> Option<(Option<PartsHandle>, u32)> {
        match *self {
            Self::Node => None,
            Self::Placed { parts, ordinal } => Some((Some(parts), ordinal)),
            Self::PlacedUniform { parts, ordinal, .. } => Some((parts, u32::from(ordinal))),
            Self::PlacedSymmetric { parts, ordinal, .. } => Some((parts, u32::from(ordinal))),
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
        parts: PartsHandle,
        ordinal: usize,
        fallback: EdgeInsets,
        node_size: Size,
    ) -> Rect {
        resolve_placed_rect(parts, ordinal, node_size)
            .unwrap_or_else(|| fallback.inset_rect(node_size))
    }

    #[inline]
    pub(crate) fn placed_rect_in(
        parts: PartsHandle,
        ordinal: usize,
        fallback: EdgeInsets,
        node_size: Size,
        known: (PartsHandle, &LayoutParts),
    ) -> Rect {
        resolve_placed_rect_in(parts, ordinal, node_size, known)
            .unwrap_or_else(|| fallback.inset_rect(node_size))
    }

    pub(crate) fn rect(&self, node_size: Size) -> Rect {
        resolve_target_rect((self.target(), self.fallback_padding()), node_size, None)
    }

    #[inline]
    pub(crate) fn rect_in(&self, node_size: Size, known: (PartsHandle, &LayoutParts)) -> Rect {
        let spec = (self.target(), self.fallback_padding());
        resolve_target_rect(spec, node_size, Some(known))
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
    a_target: Option<(Option<PartsHandle>, u32)>,
    a_padding: EdgeInsets,
    b_target: Option<(Option<PartsHandle>, u32)>,
    b_padding: EdgeInsets,
) -> bool {
    match (a_target, b_target) {
        (None, None) => true,
        (Some((a_parts, a_ordinal)), Some((b_parts, b_ordinal))) => {
            a_parts == b_parts && a_ordinal == b_ordinal && a_padding == b_padding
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

    pub(crate) fn new(parts: Option<PartsHandle>, ordinal: usize, padding: EdgeInsets) -> Self {
        let ordinal = u32::try_from(ordinal).expect("coordinator ordinal overflow");
        if padding != EdgeInsets::default() {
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
            Some(parts) => Self::Placed { parts, ordinal },
            None => Self::Node,
        }
    }

    fn target(&self) -> Option<(Option<PartsHandle>, u32)> {
        match self {
            Self::Node => None,
            Self::Placed { parts, ordinal } => Some((Some(*parts), *ordinal)),
            Self::PlacedHorizontal { parts, ordinal, .. }
            | Self::PlacedVertical { parts, ordinal, .. } => Some((*parts, u32::from(*ordinal))),
            Self::Inset(inset) => Some((inset.parts, inset.ordinal)),
        }
    }

    // Whether `other` names the same coordinator of the same node, with the
    // same padding before it.
    pub(crate) fn same_as(&self, other: &Self) -> bool {
        same_target(
            self.target(),
            self.fallback_padding(),
            other.target(),
            other.fallback_padding(),
        )
    }

    fn placed_rect(&self, node_size: Size) -> Option<Rect> {
        let (parts, ordinal) = self.target()?;
        resolve_placed_rect(parts?, ordinal as usize, node_size)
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

    #[inline]
    pub(crate) fn rect_in(&self, node_size: Size, known: (PartsHandle, &LayoutParts)) -> Rect {
        let spec = (self.target(), self.fallback_padding());
        resolve_target_rect(spec, node_size, Some(known))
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

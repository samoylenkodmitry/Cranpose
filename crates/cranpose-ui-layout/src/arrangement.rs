//! Arrangement strategies for distributing children along an axis

use cranpose_ui_graphics::{float::is_finite_positive, whole};

use crate::{
    alignment::bias_offset,
    pixels::{from_px, to_whole_px},
    round_to_px,
};

/// Trait implemented by arrangement strategies that distribute children on an axis.
pub trait Arrangement {
    /// Computes the position for each child given the available space and
    /// their sizes, on the device pixel grid of `density`, where Compose
    /// places children.
    fn arrange(&self, density: f32, total_size: f32, sizes: &[f32], out_positions: &mut [f32]);
}

/// Arrangement strategy matching Jetpack Compose's linear arrangements.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LinearArrangement {
    /// Place children consecutively starting from the leading edge.
    Start,
    /// Place children so the last child touches the trailing edge.
    End,
    /// Place children so they are centered as a block.
    Center,
    /// Distribute the remaining space evenly between children.
    SpaceBetween,
    /// Distribute the remaining space before, after, and between children.
    SpaceAround,
    /// Distribute the remaining space before the first child, between children, and after the last child.
    SpaceEvenly,
    /// Insert a fixed amount of space between children.
    SpacedBy(f32),
    /// Insert a fixed amount of space between children and place the block
    /// they make at `bias` of the space left over: -1 the start, 0 the
    /// middle, 1 the end.
    SpacedByAligned {
        /// Space between two children, in logical pixels.
        spacing: f32,
        /// Where the block sits in the space left over, -1 to 1.
        bias: f32,
    },
}

/// An alignment along one axis, which places a block at a bias of the space
/// left beside it.
pub trait AxisAlignment {
    /// -1 the start, 0 the middle, 1 the end.
    fn bias(&self) -> f32;
}

impl AxisAlignment for crate::HorizontalAlignment {
    fn bias(&self) -> f32 {
        Self::bias(self)
    }
}

impl AxisAlignment for crate::VerticalAlignment {
    fn bias(&self) -> f32 {
        Self::bias(self)
    }
}

impl LinearArrangement {
    /// Creates an arrangement that inserts a fixed spacing between children.
    pub fn spaced_by(spacing: f32) -> Self {
        Self::SpacedBy(spacing)
    }

    /// Compose's `Arrangement.spacedBy(space, alignment)`: `spacing` between
    /// children, and the block they make placed by `alignment` in the space
    /// left over, as when the numbers of a table cell keep to its end.
    pub fn spaced_by_aligned(spacing: f32, alignment: impl AxisAlignment) -> Self {
        Self::SpacedByAligned {
            spacing,
            bias: alignment.bias(),
        }
    }

    /// Whether the arrangement puts a fixed spacing between children and
    /// keeps them within the container on its own when they overflow it.
    pub fn is_spaced(&self) -> bool {
        matches!(self, Self::SpacedBy(_) | Self::SpacedByAligned { .. })
    }

    /// The space a spaced arrangement puts between children, on the device
    /// pixel grid of `density` as Compose's `roundToPx` puts it; none for the
    /// others.
    pub fn spacing(&self, density: f32) -> f32 {
        match *self {
            Self::SpacedBy(spacing) | Self::SpacedByAligned { spacing, .. } => {
                round_to_px(spacing.max(0.0), density)
            }
            _ => 0.0,
        }
    }

    /// Compose's `placeLeftOrTop` and its `placeCenter`, `placeSpace*` and
    /// `placeRightOrBottom` kin: each child `gap` after the one before, the
    /// first at `start`, every position rounded to a device pixel.
    #[inline]
    fn fill_positions(
        density: f32,
        start_px: f32,
        gap_px: f32,
        sizes: &[f32],
        out_positions: &mut [f32],
    ) {
        debug_assert_eq!(sizes.len(), out_positions.len());
        let last = sizes.len().saturating_sub(1);
        let mut cursor_px = start_px;
        for (i, (&size, position)) in sizes.iter().zip(out_positions.iter_mut()).enumerate() {
            *position = from_px(whole::floor(cursor_px + 0.5), density);
            if i < last {
                cursor_px += to_whole_px(size, density) + gap_px;
            }
        }
    }

    // Compose's `SpacedAligned`: each child after the one before and `spacing`
    // more, never past the end of `total_px`, with an optional `bias` shift
    // when the block is shorter than `total_px`.
    fn spaced_positions_px(
        density: f32,
        spacing_px: f32,
        total_px: f32,
        sizes: &[f32],
        out_positions: &mut [f32],
        bias: Option<f32>,
    ) {
        let last = sizes.len().saturating_sub(1);
        let mut occupied_px = 0.0_f32;
        let mut last_end_px = 0.0_f32;
        if bias.is_none() {
            for (i, (&size, position)) in sizes.iter().zip(out_positions.iter_mut()).enumerate() {
                let size_px = to_whole_px(size, density);
                let pos_px = occupied_px.min(total_px - size_px);
                *position = from_px(pos_px, density);
                if i < last {
                    let end_px = pos_px + size_px;
                    let space_after = spacing_px.min(total_px - end_px);
                    occupied_px = end_px + space_after;
                }
            }
            return;
        }
        for (i, (&size, position)) in sizes.iter().zip(out_positions.iter_mut()).enumerate() {
            let size_px = to_whole_px(size, density);
            let pos_px = occupied_px.min(total_px - size_px);
            *position = pos_px;
            last_end_px = pos_px + size_px;
            if i < last {
                let space_after = spacing_px.min(total_px - last_end_px);
                occupied_px = last_end_px + space_after;
            }
        }
        let shift_px = match bias {
            Some(bias) if last_end_px < total_px => {
                whole::floor((total_px - last_end_px) * 0.5 * (1.0 + bias) + 0.5)
            }
            _ => 0.0,
        };
        for position in out_positions.iter_mut() {
            *position = from_px(*position + shift_px, density);
        }
    }

    // Where the first child starts and the gap after each one, for the
    // arrangements that hand out what the children leave: `remaining`.
    fn start_and_gap(&self, remaining: f32, count: f32) -> (f32, f32) {
        match *self {
            Self::Start | Self::SpacedBy(_) | Self::SpacedByAligned { .. } => (0.0, 0.0),
            Self::End => (remaining, 0.0),
            Self::Center => (remaining * 0.5, 0.0),
            Self::SpaceBetween => (0.0, remaining / (count - 1.0).max(1.0)),
            Self::SpaceAround => {
                let gap = remaining / count;
                (gap * 0.5, gap)
            }
            Self::SpaceEvenly => {
                let gap = remaining / (count + 1.0);
                (gap, gap)
            }
        }
    }

    fn arrange_continuous(&self, total_size: f32, sizes: &[f32], out_positions: &mut [f32]) {
        let (Self::SpacedBy(spacing) | Self::SpacedByAligned { spacing, .. }) = *self else {
            let remaining = total_size - sizes.iter().sum::<f32>();
            let (mut cursor, gap) = self.start_and_gap(remaining, sizes.len() as f32);
            for (&size, position) in sizes.iter().zip(out_positions.iter_mut()) {
                *position = cursor;
                cursor += size + gap;
            }
            return;
        };
        let spacing = spacing.max(0.0);
        let mut occupied = 0.0_f32;
        for (&size, position) in sizes.iter().zip(out_positions.iter_mut()) {
            *position = occupied.min(total_size - size);
            let space_after = spacing.min(total_size - *position - size);
            occupied = *position + size + space_after;
        }
        if let Self::SpacedByAligned { bias, .. } = *self
            && let (Some(&last), Some(&last_size)) = (out_positions.last(), sizes.last())
        {
            let occupied = last + last_size;
            if occupied < total_size {
                let shift = bias_offset(bias, total_size, occupied, 0.0);
                for position in out_positions.iter_mut() {
                    *position += shift;
                }
            }
        }
    }
}

impl Arrangement for LinearArrangement {
    fn arrange(&self, density: f32, total_size: f32, sizes: &[f32], out_positions: &mut [f32]) {
        debug_assert_eq!(sizes.len(), out_positions.len());
        if sizes.is_empty() {
            return;
        }
        if !is_finite_positive(density) {
            self.arrange_continuous(total_size, sizes, out_positions);
            return;
        }

        if let Self::SpacedBy(spacing) | Self::SpacedByAligned { spacing, .. } = *self {
            let bias = match *self {
                Self::SpacedByAligned { bias, .. } => Some(bias),
                _ => None,
            };
            Self::spaced_positions_px(
                density,
                to_whole_px(spacing.max(0.0), density),
                to_whole_px(total_size, density),
                sizes,
                out_positions,
                bias,
            );
            return;
        }
        let remaining_px = if *self == Self::Start {
            0.0
        } else {
            let consumed_px: f32 = sizes.iter().map(|&size| to_whole_px(size, density)).sum();
            to_whole_px(total_size, density) - consumed_px
        };
        // Called once: a call in each arm put a copy of the loop in each.
        let (start_px, gap_px) = self.start_and_gap(remaining_px, sizes.len() as f32);
        Self::fill_positions(density, start_px, gap_px, sizes, out_positions);
    }
}

#[cfg(test)]
#[path = "tests/arrangement_tests.rs"]
mod tests;

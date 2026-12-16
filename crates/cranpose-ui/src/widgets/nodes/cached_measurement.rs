use cranpose_ui_layout::{AlignmentLines, BoundRange, Constraints, ConstraintsHold};

use super::{
    compact_measured::{CompactMeasured, decode_offset_q16, measured_with},
    node_cache::{CompactHold, CompactMin, IntrinsicKind},
};
use crate::{
    layout::MeasuredNode,
    modifier::{Point, Size, coordinator_rect::encode_inset_q16},
};

const INLINE_HOLD_NONE: u8 = u8::MAX;

#[inline]
fn inline_hold_unpack_for_size(
    width_kind: u8,
    height_kind: u8,
    width_val: f32,
    height_val: f32,
    constraints: Constraints,
    size: Size,
) -> Option<ConstraintsHold> {
    if width_kind == INLINE_HOLD_NONE {
        return None;
    }
    CompactHold::Compact {
        width_kind,
        height_kind,
        width_val,
        height_val,
    }
    .unpack_for_size(constraints, size)
}

#[inline]
fn inline_bounded_width_unpack_for_size(
    min: CompactMin,
    height_kind: u8,
    max: BoundRange,
    height_val: f32,
    constraints: Constraints,
    size: Size,
) -> Option<ConstraintsHold> {
    CompactHold::BoundedWidth {
        min,
        height_kind,
        max,
        height_val,
    }
    .unpack_for_size(constraints, size)
}

#[inline]
fn single_baseline_of(lines: AlignmentLines) -> Option<f32> {
    match (lines.first_baseline(), lines.last_baseline()) {
        (Some(first), Some(last)) if first.to_bits() == last.to_bits() => Some(first),
        _ => None,
    }
}

// Cold heap payload for nodes whose parent queried intrinsic sizes; kept out
// of `NodeCache` so the 99.9% of nodes without cached intrinsics save 8 B.
pub(super) struct IntrinsicsCacheState {
    pub(super) measurement: CachedMeasurement,
    pub(super) intrinsics: Vec<(IntrinsicKind, f32)>,
}

pub(super) enum CachedMeasurement {
    Empty {
        constraints: Constraints,
        hold_box: Option<Box<ConstraintsHold>>,
        measured_box: Option<Box<MeasuredNode>>,
    },
    ValidZeroOffset {
        constraints: Constraints,
        size: Size,
        hold: CompactHold,
    },
    ValidPadded {
        constraints: Constraints,
        size: Size,
        offset_x_q16: u16,
        offset_y_q16: u16,
        hold: CompactHold,
    },
    ValidPlain {
        constraints: Constraints,
        size: Size,
        content_offset: Point,
        hold_width_val: f32,
        hold_height_val: f32,
        hold_width_kind: u8,
        hold_height_kind: u8,
    },
    ValidSingleBaseline {
        constraints: Constraints,
        size: Size,
        baseline: f32,
        hold: CompactHold,
    },
    ValidBaselines {
        constraints: Constraints,
        size: Size,
        alignment_lines: AlignmentLines,
        hold_width_val: f32,
        hold_height_val: f32,
        hold_width_kind: u8,
        hold_height_kind: u8,
    },
    ValidBaselinesBoundedWidth {
        constraints: Constraints,
        size: Size,
        alignment_lines: AlignmentLines,
        max: BoundRange,
        height_val: f32,
        min: CompactMin,
        height_kind: u8,
    },
    ValidUniformPaddedBaselines {
        constraints: Constraints,
        size: Size,
        alignment_lines: AlignmentLines,
        uniform_offset: f32,
        hold_width_val: f32,
        hold_height_val: f32,
        hold_width_kind: u8,
        hold_height_kind: u8,
    },
    ValidPaddedBaselines {
        constraints: Constraints,
        size: Size,
        alignment_lines: AlignmentLines,
        hold_width_val: f32,
        hold_height_val: f32,
        offset_x_q16: u16,
        offset_y_q16: u16,
        hold_width_kind: u8,
        hold_height_kind: u8,
    },
    ValidFull {
        constraints: Constraints,
        measured: Box<MeasuredNode>,
        hold: CompactHold,
    },
    // The measurement the cache last let go of. It is never served for a
    // measure; it still says how the node last measured and keeps its last
    // constraints for parent records.
    Retired {
        constraints: Constraints,
        measured: CompactMeasured,
    },
    RetiredPlainHeld {
        constraints: Constraints,
        size: Size,
        content_offset: Point,
        hold_box: Box<ConstraintsHold>,
    },
    RetiredFullHeld {
        constraints: Constraints,
        measured: Box<MeasuredNode>,
        hold_box: Box<ConstraintsHold>,
    },
    WithIntrinsics(Box<IntrinsicsCacheState>),
}

const _: () = assert!(
    size_of::<CachedMeasurement>() <= 48,
    "CachedMeasurement stays at most 48 B"
);

impl Default for CachedMeasurement {
    fn default() -> Self {
        Self::Empty {
            constraints: Constraints::tight(0.0, 0.0),
            hold_box: None,
            measured_box: None,
        }
    }
}

impl CachedMeasurement {
    #[inline]
    pub(super) fn inner(&self) -> &Self {
        match self {
            Self::WithIntrinsics(boxed) => &boxed.measurement,
            other => other,
        }
    }

    #[inline]
    pub(super) fn inner_mut(&mut self) -> &mut Self {
        match self {
            Self::WithIntrinsics(boxed) => &mut boxed.measurement,
            other => other,
        }
    }

    pub(super) fn clear_intrinsics(&mut self) {
        if let Self::WithIntrinsics(boxed) = self {
            boxed.intrinsics.clear();
        }
    }

    pub(super) fn intrinsic(&self, kind: IntrinsicKind) -> Option<f32> {
        let Self::WithIntrinsics(boxed) = self else {
            return None;
        };
        boxed
            .intrinsics
            .iter()
            .find(|(stored_kind, _)| *stored_kind == kind)
            .map(|(_, value)| *value)
    }

    pub(super) fn store_intrinsic(&mut self, kind: IntrinsicKind, value: f32) {
        let intrinsics = match self {
            Self::WithIntrinsics(boxed) => &mut boxed.intrinsics,
            other => {
                let measurement = std::mem::take(other);
                *other = Self::WithIntrinsics(Box::new(IntrinsicsCacheState {
                    measurement,
                    intrinsics: Vec::new(),
                }));
                let Self::WithIntrinsics(boxed) = other else {
                    unreachable!("just constructed WithIntrinsics");
                };
                &mut boxed.intrinsics
            }
        };
        if let Some((_, existing)) = intrinsics
            .iter_mut()
            .find(|(stored_kind, _)| stored_kind == &kind)
        {
            *existing = value;
        } else {
            intrinsics.push((kind, value));
        }
    }

    #[inline]
    pub(super) fn last_constraints(&self) -> Constraints {
        match *self.inner() {
            Self::Empty { constraints, .. }
            | Self::ValidZeroOffset { constraints, .. }
            | Self::ValidPadded { constraints, .. }
            | Self::ValidPlain { constraints, .. }
            | Self::ValidSingleBaseline { constraints, .. }
            | Self::ValidBaselines { constraints, .. }
            | Self::ValidBaselinesBoundedWidth { constraints, .. }
            | Self::ValidUniformPaddedBaselines { constraints, .. }
            | Self::ValidPaddedBaselines { constraints, .. }
            | Self::ValidFull { constraints, .. }
            | Self::Retired { constraints, .. }
            | Self::RetiredPlainHeld { constraints, .. }
            | Self::RetiredFullHeld { constraints, .. } => constraints,
            Self::WithIntrinsics(_) => unreachable!("unwrapped by inner"),
        }
    }

    pub(super) fn pack_valid(
        constraints: Constraints,
        measured: MeasuredNode,
        hold: CompactHold,
        reuse: Option<Box<MeasuredNode>>,
    ) -> Self {
        if !measured.window_root
            && measured.offset.x.to_bits() == 0
            && measured.offset.y.to_bits() == 0
        {
            let no_baselines = measured.alignment_lines.first_baseline().is_none()
                && measured.alignment_lines.last_baseline().is_none();
            let zero_offset = measured.content_offset.x.to_bits() == 0
                && measured.content_offset.y.to_bits() == 0;
            if no_baselines {
                if zero_offset {
                    return Self::ValidZeroOffset {
                        constraints,
                        size: measured.size,
                        hold,
                    };
                }
                if let (Some(offset_x_q16), Some(offset_y_q16)) = (
                    encode_inset_q16(measured.content_offset.x),
                    encode_inset_q16(measured.content_offset.y),
                ) {
                    return Self::ValidPadded {
                        constraints,
                        size: measured.size,
                        offset_x_q16,
                        offset_y_q16,
                        hold,
                    };
                }
                if let Some((wk, hk, wv, hv)) = pack_inline_compact_hold(&hold) {
                    return Self::ValidPlain {
                        constraints,
                        size: measured.size,
                        content_offset: measured.content_offset,
                        hold_width_val: wv,
                        hold_height_val: hv,
                        hold_width_kind: wk,
                        hold_height_kind: hk,
                    };
                }
            } else if zero_offset {
                match Self::pack_zero_offset_baselines(constraints, &measured, hold) {
                    Ok(packed) => return packed,
                    Err(unpacked) => {
                        return Self::pack_full(constraints, measured, unpacked, reuse);
                    }
                }
            } else if let Some(packed) = Self::pack_padded_baselines(constraints, &measured, &hold)
            {
                return packed;
            }
        }
        Self::pack_full(constraints, measured, hold, reuse)
    }

    #[inline]
    fn pack_full(
        constraints: Constraints,
        measured: MeasuredNode,
        hold: CompactHold,
        reuse: Option<Box<MeasuredNode>>,
    ) -> Self {
        let mut slot = reuse.unwrap_or_else(|| Box::new(measured));
        *slot = measured;
        Self::ValidFull {
            constraints,
            measured: slot,
            hold,
        }
    }

    #[inline]
    fn pack_zero_offset_baselines(
        constraints: Constraints,
        measured: &MeasuredNode,
        hold: CompactHold,
    ) -> Result<Self, CompactHold> {
        if let Some(baseline) = single_baseline_of(measured.alignment_lines) {
            return Ok(Self::ValidSingleBaseline {
                constraints,
                size: measured.size,
                baseline,
                hold,
            });
        }
        if let Some((wk, hk, wv, hv)) = pack_inline_compact_hold(&hold) {
            return Ok(Self::ValidBaselines {
                constraints,
                size: measured.size,
                alignment_lines: measured.alignment_lines,
                hold_width_val: wv,
                hold_height_val: hv,
                hold_width_kind: wk,
                hold_height_kind: hk,
            });
        }
        if let CompactHold::BoundedWidth {
            min,
            height_kind,
            max,
            height_val,
        } = hold
        {
            return Ok(Self::ValidBaselinesBoundedWidth {
                constraints,
                size: measured.size,
                alignment_lines: measured.alignment_lines,
                max,
                height_val,
                min,
                height_kind,
            });
        }
        Err(hold)
    }

    #[inline]
    fn pack_padded_baselines(
        constraints: Constraints,
        measured: &MeasuredNode,
        hold: &CompactHold,
    ) -> Option<Self> {
        let (wk, hk, wv, hv) = pack_inline_compact_hold(hold)?;
        if measured.content_offset.x.to_bits() == measured.content_offset.y.to_bits() {
            return Some(Self::ValidUniformPaddedBaselines {
                constraints,
                size: measured.size,
                alignment_lines: measured.alignment_lines,
                uniform_offset: measured.content_offset.x,
                hold_width_val: wv,
                hold_height_val: hv,
                hold_width_kind: wk,
                hold_height_kind: hk,
            });
        }
        let (offset_x_q16, offset_y_q16) = (
            encode_inset_q16(measured.content_offset.x)?,
            encode_inset_q16(measured.content_offset.y)?,
        );
        Some(Self::ValidPaddedBaselines {
            constraints,
            size: measured.size,
            alignment_lines: measured.alignment_lines,
            hold_width_val: wv,
            hold_height_val: hv,
            offset_x_q16,
            offset_y_q16,
            hold_width_kind: wk,
            hold_height_kind: hk,
        })
    }

    #[inline]
    fn hold_matches_query(
        constraints: Constraints,
        size: Size,
        hold: &CompactHold,
        query: Constraints,
    ) -> bool {
        constraints == query
            || hold
                .unpack_for_size(constraints, size)
                .is_some_and(|hold| hold.contains(query))
    }

    #[inline]
    pub(super) fn valid_size_and_hold(&self) -> Option<(Size, ConstraintsHold)> {
        match self.inner() {
            Self::ValidZeroOffset {
                constraints,
                size,
                hold,
            }
            | Self::ValidPadded {
                constraints,
                size,
                hold,
                ..
            }
            | Self::ValidSingleBaseline {
                constraints,
                size,
                hold,
                ..
            } => Some((*size, hold.unpack_for_size(*constraints, *size)?)),
            Self::Empty { .. }
            | Self::Retired { .. }
            | Self::RetiredPlainHeld { .. }
            | Self::RetiredFullHeld { .. } => None,
            other => other.valid_size_and_hold_cold(),
        }
    }

    #[inline(never)]
    fn valid_size_and_hold_cold(&self) -> Option<(Size, ConstraintsHold)> {
        match self {
            Self::ValidPlain {
                constraints,
                size,
                hold_width_val,
                hold_height_val,
                hold_width_kind,
                hold_height_kind,
                ..
            }
            | Self::ValidBaselines {
                constraints,
                size,
                hold_width_val,
                hold_height_val,
                hold_width_kind,
                hold_height_kind,
                ..
            }
            | Self::ValidUniformPaddedBaselines {
                constraints,
                size,
                hold_width_val,
                hold_height_val,
                hold_width_kind,
                hold_height_kind,
                ..
            }
            | Self::ValidPaddedBaselines {
                constraints,
                size,
                hold_width_val,
                hold_height_val,
                hold_width_kind,
                hold_height_kind,
                ..
            } => Some((
                *size,
                inline_hold_unpack_for_size(
                    *hold_width_kind,
                    *hold_height_kind,
                    *hold_width_val,
                    *hold_height_val,
                    *constraints,
                    *size,
                )?,
            )),
            Self::ValidBaselinesBoundedWidth {
                constraints,
                size,
                max,
                height_val,
                min,
                height_kind,
                ..
            } => Some((
                *size,
                inline_bounded_width_unpack_for_size(
                    *min,
                    *height_kind,
                    *max,
                    *height_val,
                    *constraints,
                    *size,
                )?,
            )),
            Self::ValidFull {
                constraints,
                measured,
                hold,
            } => Some((
                measured.size_for_parent(),
                hold.unpack_for_size(*constraints, measured.size())?,
            )),
            _ => None,
        }
    }

    #[inline]
    pub(super) fn valid_measured(&self) -> Option<MeasuredNode> {
        match self.inner() {
            Self::ValidZeroOffset { size, .. } => Some(measured_with(
                *size,
                Point::default(),
                AlignmentLines::default(),
            )),
            Self::ValidPadded {
                size,
                offset_x_q16,
                offset_y_q16,
                ..
            } => Some(measured_with(
                *size,
                decode_offset_q16(*offset_x_q16, *offset_y_q16),
                AlignmentLines::default(),
            )),
            Self::ValidSingleBaseline { size, baseline, .. } => Some(measured_with(
                *size,
                Point::default(),
                AlignmentLines::new(Some(*baseline), Some(*baseline)),
            )),
            Self::Empty { .. }
            | Self::Retired { .. }
            | Self::RetiredPlainHeld { .. }
            | Self::RetiredFullHeld { .. } => None,
            other => other.valid_measured_cold(),
        }
    }

    #[inline(never)]
    fn valid_measured_cold(&self) -> Option<MeasuredNode> {
        match self {
            Self::ValidPlain {
                size,
                content_offset,
                ..
            } => Some(measured_with(
                *size,
                *content_offset,
                AlignmentLines::default(),
            )),
            Self::ValidBaselines {
                size,
                alignment_lines,
                ..
            }
            | Self::ValidBaselinesBoundedWidth {
                size,
                alignment_lines,
                ..
            } => Some(measured_with(*size, Point::default(), *alignment_lines)),
            Self::ValidUniformPaddedBaselines {
                size,
                uniform_offset,
                alignment_lines,
                ..
            } => Some(measured_with(
                *size,
                Point {
                    x: *uniform_offset,
                    y: *uniform_offset,
                },
                *alignment_lines,
            )),
            Self::ValidPaddedBaselines {
                size,
                offset_x_q16,
                offset_y_q16,
                alignment_lines,
                ..
            } => Some(measured_with(
                *size,
                decode_offset_q16(*offset_x_q16, *offset_y_q16),
                *alignment_lines,
            )),
            Self::ValidFull { measured, .. } => Some(**measured),
            _ => None,
        }
    }

    #[inline]
    pub(super) fn matches_constraints(&self, query: Constraints) -> Option<MeasuredNode> {
        match self.inner() {
            Self::ValidZeroOffset {
                constraints,
                size,
                hold,
            } => Self::hold_matches_query(*constraints, *size, hold, query)
                .then(|| measured_with(*size, Point::default(), AlignmentLines::default())),
            Self::ValidPadded {
                constraints,
                size,
                offset_x_q16,
                offset_y_q16,
                hold,
            } => Self::hold_matches_query(*constraints, *size, hold, query).then(|| {
                measured_with(
                    *size,
                    decode_offset_q16(*offset_x_q16, *offset_y_q16),
                    AlignmentLines::default(),
                )
            }),
            Self::ValidSingleBaseline {
                constraints,
                size,
                baseline,
                hold,
            } => Self::hold_matches_query(*constraints, *size, hold, query).then(|| {
                measured_with(
                    *size,
                    Point::default(),
                    AlignmentLines::new(Some(*baseline), Some(*baseline)),
                )
            }),
            other => other.matches_constraints_cold(query),
        }
    }

    #[inline(never)]
    fn matches_constraints_cold(&self, query: Constraints) -> Option<MeasuredNode> {
        let constraints = self.valid_constraints()?;
        if constraints == query
            || self
                .valid_size_and_hold()
                .is_some_and(|(_, hold)| hold.contains(query))
        {
            self.valid_measured()
        } else {
            None
        }
    }

    #[inline]
    pub(super) fn held_alignment_lines(&self) -> Option<AlignmentLines> {
        match self.inner() {
            Self::ValidSingleBaseline { baseline, .. } => {
                Some(AlignmentLines::new(Some(*baseline), Some(*baseline)))
            }
            Self::ValidBaselines {
                alignment_lines, ..
            }
            | Self::ValidBaselinesBoundedWidth {
                alignment_lines, ..
            }
            | Self::ValidUniformPaddedBaselines {
                alignment_lines, ..
            }
            | Self::ValidPaddedBaselines {
                alignment_lines, ..
            } => Some(*alignment_lines),
            Self::ValidFull { measured, .. } => Some(measured.alignment_lines_for_parent()),
            Self::ValidZeroOffset { .. }
            | Self::ValidPadded { .. }
            | Self::ValidPlain { .. }
            | Self::Empty { .. }
            | Self::Retired { .. }
            | Self::RetiredPlainHeld { .. }
            | Self::RetiredFullHeld { .. } => None,
            Self::WithIntrinsics(_) => unreachable!("unwrapped by inner"),
        }
    }

    #[inline]
    pub(super) fn valid_constraints(&self) -> Option<Constraints> {
        match *self.inner() {
            Self::ValidZeroOffset { constraints, .. }
            | Self::ValidPadded { constraints, .. }
            | Self::ValidPlain { constraints, .. }
            | Self::ValidSingleBaseline { constraints, .. }
            | Self::ValidBaselines { constraints, .. }
            | Self::ValidBaselinesBoundedWidth { constraints, .. }
            | Self::ValidUniformPaddedBaselines { constraints, .. }
            | Self::ValidPaddedBaselines { constraints, .. }
            | Self::ValidFull { constraints, .. } => Some(constraints),
            Self::Empty { .. }
            | Self::Retired { .. }
            | Self::RetiredPlainHeld { .. }
            | Self::RetiredFullHeld { .. } => None,
            Self::WithIntrinsics(_) => unreachable!("unwrapped by inner"),
        }
    }

    // Updates the stored constraints of a valid measurement to `next` while
    // keeping its `ConstraintsHold` equivalent. Returns `true` when the entry
    // was valid and matched `expected` (when `Some`).
    pub(super) fn rekey_valid(
        &mut self,
        next: Constraints,
        expected: Option<MeasuredNode>,
    ) -> bool {
        let inner = self.inner_mut();
        let Some(measured) = inner.valid_measured() else {
            return false;
        };
        if expected.is_some_and(|expected| expected != measured) {
            return false;
        }
        if inner.last_constraints() == next {
            return true;
        }
        match inner {
            Self::ValidZeroOffset {
                constraints, hold, ..
            }
            | Self::ValidPadded {
                constraints, hold, ..
            }
            | Self::ValidSingleBaseline {
                constraints, hold, ..
            }
            | Self::ValidFull {
                constraints, hold, ..
            } => {
                let unpacked = hold.unpack(*constraints, measured);
                let reuse = hold.take_box();
                *constraints = next;
                *hold = CompactHold::pack(unpacked, next, measured, reuse);
            }
            Self::ValidPlain { .. }
            | Self::ValidBaselines { .. }
            | Self::ValidBaselinesBoundedWidth { .. }
            | Self::ValidUniformPaddedBaselines { .. }
            | Self::ValidPaddedBaselines { .. } => {
                let unpacked = inner.valid_size_and_hold().map(|(_, hold)| hold);
                let hold = CompactHold::pack(unpacked, next, measured, None);
                *inner = Self::pack_valid(next, measured, hold, None);
            }
            Self::Empty { .. }
            | Self::Retired { .. }
            | Self::RetiredPlainHeld { .. }
            | Self::RetiredFullHeld { .. } => return false,
            Self::WithIntrinsics(_) => unreachable!("unwrapped by inner_mut"),
        }
        true
    }

    pub(super) fn set_empty_constraints(&mut self, value: Constraints) {
        if let Self::Empty { constraints, .. } = self.inner_mut() {
            *constraints = value;
        }
    }

    #[inline]
    pub(super) fn take_boxes(
        &mut self,
    ) -> (
        Constraints,
        Option<Box<ConstraintsHold>>,
        Option<Box<MeasuredNode>>,
    ) {
        let inner = self.inner_mut();
        if let Self::Empty {
            constraints,
            hold_box: None,
            measured_box: None,
        } = *inner
        {
            return (constraints, None, None);
        }
        Self::take_boxes_slow(inner)
    }

    #[inline(never)]
    fn take_boxes_slow(
        inner: &mut Self,
    ) -> (
        Constraints,
        Option<Box<ConstraintsHold>>,
        Option<Box<MeasuredNode>>,
    ) {
        match std::mem::take(inner) {
            Self::Empty {
                constraints,
                hold_box,
                measured_box,
            } => (constraints, hold_box, measured_box),
            Self::ValidZeroOffset {
                constraints,
                mut hold,
                ..
            }
            | Self::ValidPadded {
                constraints,
                mut hold,
                ..
            }
            | Self::ValidSingleBaseline {
                constraints,
                mut hold,
                ..
            } => (constraints, hold.take_box(), None),
            Self::ValidPlain { constraints, .. }
            | Self::ValidBaselines { constraints, .. }
            | Self::ValidBaselinesBoundedWidth { constraints, .. }
            | Self::ValidUniformPaddedBaselines { constraints, .. }
            | Self::ValidPaddedBaselines { constraints, .. } => (constraints, None, None),
            Self::ValidFull {
                constraints,
                measured,
                mut hold,
            } => (constraints, hold.take_box(), Some(measured)),
            Self::Retired {
                constraints,
                measured,
            } => (constraints, None, measured.take_box()),
            Self::RetiredPlainHeld {
                constraints,
                hold_box,
                ..
            } => (constraints, Some(hold_box), None),
            Self::RetiredFullHeld {
                constraints,
                measured,
                hold_box,
            } => (constraints, Some(hold_box), Some(measured)),
            Self::WithIntrinsics(_) => unreachable!("unwrapped by inner_mut"),
        }
    }

    pub(super) fn held(&self) -> Option<MeasuredNode> {
        let inner = self.inner();
        if let Some(measured) = inner.valid_measured() {
            return Some(measured);
        }
        match inner {
            Self::Retired { measured, .. } => Some(measured.unpack()),
            Self::RetiredPlainHeld {
                size,
                content_offset,
                ..
            } => Some(measured_with(
                *size,
                *content_offset,
                AlignmentLines::default(),
            )),
            Self::RetiredFullHeld { measured, .. } => Some(**measured),
            _ => None,
        }
    }

    #[inline]
    pub(super) fn retire(&mut self) {
        let inner = self.inner_mut();
        if matches!(
            inner,
            Self::Empty { .. }
                | Self::Retired { .. }
                | Self::RetiredPlainHeld { .. }
                | Self::RetiredFullHeld { .. }
        ) {
            return;
        }
        Self::retire_slow(inner);
    }

    #[inline(never)]
    fn retire_slow(inner: &mut Self) {
        let Some(measured) = inner.valid_measured() else {
            return;
        };
        let (constraints, hold_box, measured_box) = Self::take_boxes_slow(inner);
        *inner = match (hold_box, measured_box) {
            (Some(hold_box), Some(measured_box)) => Self::RetiredFullHeld {
                constraints,
                measured: measured_box,
                hold_box,
            },
            (Some(hold_box), None)
                if !measured.window_root
                    && measured.offset.x.to_bits() == 0
                    && measured.offset.y.to_bits() == 0
                    && measured.alignment_lines.first_baseline().is_none()
                    && measured.alignment_lines.last_baseline().is_none() =>
            {
                Self::RetiredPlainHeld {
                    constraints,
                    size: measured.size,
                    content_offset: measured.content_offset,
                    hold_box,
                }
            }
            (_, measured_box) => Self::Retired {
                constraints,
                measured: CompactMeasured::pack(measured, measured_box),
            },
        };
    }
}

#[inline]
fn pack_inline_compact_hold(hold: &CompactHold) -> Option<(u8, u8, f32, f32)> {
    match *hold {
        CompactHold::None => Some((INLINE_HOLD_NONE, 0, 0.0, 0.0)),
        CompactHold::Compact {
            width_kind,
            height_kind,
            width_val,
            height_val,
        } => Some((width_kind, height_kind, width_val, height_val)),
        _ => None,
    }
}

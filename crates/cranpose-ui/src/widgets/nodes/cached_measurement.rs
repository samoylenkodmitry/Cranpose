use cranpose_ui_layout::{AlignmentLines, BoundRange, Constraints, ConstraintsHold};

use super::{
    compact_measured::{
        CompactConstraintsKind, CompactMeasured, EmptyFullState, FullMeasurement,
        decode_offset_q16, inline_bounded_width_unpack_for_size, inline_hold_unpack_for_size,
        is_plain_measured, measured_with, pack_compact_constraints, pack_inline_compact_hold,
        single_baseline_of, unpack_compact_constraints,
    },
    node_cache::{CompactHold, CompactMin, IntrinsicKind},
};
use crate::{
    layout::MeasuredNode,
    modifier::{Point, Size, coordinator_rect::encode_inset_q16},
};

// Cold heap payload for nodes whose parent queried intrinsic sizes; kept out
// of `NodeCache` so the 99.9% of nodes without cached intrinsics save 8 B.
pub(super) struct IntrinsicsCacheState {
    pub(super) measurement: CachedMeasurement,
    pub(super) intrinsics: Vec<(IntrinsicKind, f32)>,
}

pub(super) enum CachedMeasurement {
    Empty {
        bounds: [f32; 2],
        kind: CompactConstraintsKind,
        hold_box: Option<Box<ConstraintsHold>>,
        full_box: Option<Box<FullMeasurement>>,
    },
    EmptyFull(Box<EmptyFullState>),
    ValidZeroOffset {
        bounds: [f32; 2],
        kind: CompactConstraintsKind,
        size: Size,
        hold: CompactHold,
    },
    ValidPadded {
        bounds: [f32; 2],
        kind: CompactConstraintsKind,
        size: Size,
        offset_x_q16: u16,
        offset_y_q16: u16,
        hold: CompactHold,
    },
    ValidPlain {
        bounds: [f32; 2],
        kind: CompactConstraintsKind,
        size: Size,
        content_offset: Point,
        hold_width_val: f32,
        hold_height_val: f32,
        hold_width_kind: u8,
        hold_height_kind: u8,
    },
    ValidSingleBaseline {
        bounds: [f32; 2],
        kind: CompactConstraintsKind,
        size: Size,
        baseline: f32,
        hold: CompactHold,
    },
    ValidBaselines {
        bounds: [f32; 2],
        kind: CompactConstraintsKind,
        size: Size,
        alignment_lines: AlignmentLines,
        hold_width_val: f32,
        hold_height_val: f32,
        hold_width_kind: u8,
        hold_height_kind: u8,
    },
    ValidBaselinesBoundedWidth {
        bounds: [f32; 2],
        kind: CompactConstraintsKind,
        size: Size,
        alignment_lines: AlignmentLines,
        max: BoundRange,
        height_val: f32,
        min: CompactMin,
        height_kind: u8,
    },
    ValidUniformPaddedBaselines {
        bounds: [f32; 2],
        kind: CompactConstraintsKind,
        size: Size,
        alignment_lines: AlignmentLines,
        uniform_offset: f32,
        hold_width_val: f32,
        hold_height_val: f32,
        hold_width_kind: u8,
        hold_height_kind: u8,
    },
    ValidPaddedBaselines {
        bounds: [f32; 2],
        kind: CompactConstraintsKind,
        size: Size,
        alignment_lines: AlignmentLines,
        hold_width_val: f32,
        hold_height_val: f32,
        offset_x_q16: u16,
        offset_y_q16: u16,
        hold_width_kind: u8,
        hold_height_kind: u8,
    },
    ValidFull(Box<FullMeasurement>),
    // The measurement the cache last let go of. It is never served for a
    // measure; it still says how the node last measured and keeps its last
    // constraints for parent records.
    Retired {
        bounds: [f32; 2],
        kind: CompactConstraintsKind,
        measured: CompactMeasured,
    },
    RetiredPlainHeld {
        bounds: [f32; 2],
        kind: CompactConstraintsKind,
        size: Size,
        content_offset: Point,
        hold_box: Box<ConstraintsHold>,
    },
    RetiredFull(Box<FullMeasurement>),
    WithIntrinsics(Box<IntrinsicsCacheState>),
}

const _: () = assert!(
    size_of::<CachedMeasurement>() <= 40,
    "CachedMeasurement stays at most 40 B"
);

impl Default for CachedMeasurement {
    fn default() -> Self {
        Self::Empty {
            bounds: [0.0, 0.0],
            kind: CompactConstraintsKind::Tight,
            hold_box: None,
            full_box: None,
        }
    }
}

impl CachedMeasurement {
    #[inline]
    pub(super) fn empty_with(
        constraints: Constraints,
        hold_box: Option<Box<ConstraintsHold>>,
        full_box: Option<Box<FullMeasurement>>,
    ) -> Self {
        if let Some((kind, bounds)) = pack_compact_constraints(constraints) {
            Self::Empty {
                bounds,
                kind,
                hold_box,
                full_box,
            }
        } else {
            Self::EmptyFull(Box::new(EmptyFullState {
                constraints,
                hold_box,
                full_box,
            }))
        }
    }

    #[inline]
    pub(super) fn is_plain_empty(&self) -> bool {
        matches!(self, Self::Empty { .. })
    }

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
        let inner = self.inner();
        if let Some(constraints) = inner.valid_constraints() {
            return constraints;
        }
        match inner {
            Self::Empty { bounds, kind, .. }
            | Self::Retired { bounds, kind, .. }
            | Self::RetiredPlainHeld { bounds, kind, .. } => {
                unpack_compact_constraints(*kind, *bounds)
            }
            Self::EmptyFull(empty) => empty.constraints,
            Self::RetiredFull(full) => full.constraints,
            _ => unreachable!("valid variants returned above"),
        }
    }

    pub(super) fn pack_valid(
        constraints: Constraints,
        measured: MeasuredNode,
        hold: CompactHold,
        reuse: Option<Box<FullMeasurement>>,
    ) -> Self {
        let Some((kind, bounds)) = pack_compact_constraints(constraints) else {
            return Self::pack_full(constraints, measured, hold, reuse);
        };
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
                        bounds,
                        kind,
                        size: measured.size,
                        hold,
                    };
                }
                if let (Some(offset_x_q16), Some(offset_y_q16)) = (
                    encode_inset_q16(measured.content_offset.x),
                    encode_inset_q16(measured.content_offset.y),
                ) {
                    return Self::ValidPadded {
                        bounds,
                        kind,
                        size: measured.size,
                        offset_x_q16,
                        offset_y_q16,
                        hold,
                    };
                }
                if let Some((wk, hk, wv, hv)) = pack_inline_compact_hold(&hold) {
                    return Self::ValidPlain {
                        bounds,
                        kind,
                        size: measured.size,
                        content_offset: measured.content_offset,
                        hold_width_val: wv,
                        hold_height_val: hv,
                        hold_width_kind: wk,
                        hold_height_kind: hk,
                    };
                }
            } else if zero_offset {
                match Self::pack_zero_offset_baselines((kind, bounds), &measured, hold) {
                    Ok(packed) => return packed,
                    Err(unpacked) => {
                        return Self::pack_full(constraints, measured, unpacked, reuse);
                    }
                }
            } else if let Some(packed) =
                Self::pack_padded_baselines((kind, bounds), &measured, &hold)
            {
                return packed;
            }
        }
        Self::pack_full(constraints, measured, hold, reuse)
    }

    #[cold]
    #[inline(never)]
    fn pack_full(
        constraints: Constraints,
        measured: MeasuredNode,
        hold: CompactHold,
        reuse: Option<Box<FullMeasurement>>,
    ) -> Self {
        Self::ValidFull(FullMeasurement::reuse_or_alloc(
            reuse,
            constraints,
            measured,
            hold,
        ))
    }

    #[inline]
    fn pack_zero_offset_baselines(
        (kind, bounds): (CompactConstraintsKind, [f32; 2]),
        measured: &MeasuredNode,
        hold: CompactHold,
    ) -> Result<Self, CompactHold> {
        if let Some(baseline) = single_baseline_of(measured.alignment_lines) {
            return Ok(Self::ValidSingleBaseline {
                bounds,
                kind,
                size: measured.size,
                baseline,
                hold,
            });
        }
        if let Some((wk, hk, wv, hv)) = pack_inline_compact_hold(&hold) {
            return Ok(Self::ValidBaselines {
                bounds,
                kind,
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
                bounds,
                kind,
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
        (kind, bounds): (CompactConstraintsKind, [f32; 2]),
        measured: &MeasuredNode,
        hold: &CompactHold,
    ) -> Option<Self> {
        let (wk, hk, wv, hv) = pack_inline_compact_hold(hold)?;
        if measured.content_offset.x.to_bits() == measured.content_offset.y.to_bits() {
            return Some(Self::ValidUniformPaddedBaselines {
                bounds,
                kind,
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
            bounds,
            kind,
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
                bounds,
                kind,
                size,
                hold,
            }
            | Self::ValidPadded {
                bounds,
                kind,
                size,
                hold,
                ..
            }
            | Self::ValidSingleBaseline {
                bounds,
                kind,
                size,
                hold,
                ..
            } => {
                let constraints = unpack_compact_constraints(*kind, *bounds);
                Some((*size, hold.unpack_for_size(constraints, *size)?))
            }
            Self::Empty { .. }
            | Self::EmptyFull(_)
            | Self::Retired { .. }
            | Self::RetiredPlainHeld { .. }
            | Self::RetiredFull(_) => None,
            other => other.valid_size_and_hold_cold(),
        }
    }

    #[inline(never)]
    fn valid_size_and_hold_cold(&self) -> Option<(Size, ConstraintsHold)> {
        match self {
            Self::ValidPlain {
                bounds,
                kind,
                size,
                hold_width_val,
                hold_height_val,
                hold_width_kind,
                hold_height_kind,
                ..
            }
            | Self::ValidBaselines {
                bounds,
                kind,
                size,
                hold_width_val,
                hold_height_val,
                hold_width_kind,
                hold_height_kind,
                ..
            }
            | Self::ValidUniformPaddedBaselines {
                bounds,
                kind,
                size,
                hold_width_val,
                hold_height_val,
                hold_width_kind,
                hold_height_kind,
                ..
            }
            | Self::ValidPaddedBaselines {
                bounds,
                kind,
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
                    unpack_compact_constraints(*kind, *bounds),
                    *size,
                )?,
            )),
            Self::ValidBaselinesBoundedWidth {
                bounds,
                kind,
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
                    unpack_compact_constraints(*kind, *bounds),
                    *size,
                )?,
            )),
            Self::ValidFull(full) => Some((
                full.measured.size_for_parent(),
                full.hold
                    .unpack_for_size(full.constraints, full.measured.size())?,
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
            | Self::EmptyFull(_)
            | Self::Retired { .. }
            | Self::RetiredPlainHeld { .. }
            | Self::RetiredFull(_) => None,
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
            Self::ValidFull(full) => Some(full.measured),
            _ => None,
        }
    }

    #[inline]
    pub(super) fn matches_constraints(&self, query: Constraints) -> Option<MeasuredNode> {
        match self.inner() {
            Self::ValidZeroOffset {
                bounds,
                kind,
                size,
                hold,
            } => Self::hold_matches_query(
                unpack_compact_constraints(*kind, *bounds),
                *size,
                hold,
                query,
            )
            .then(|| measured_with(*size, Point::default(), AlignmentLines::default())),
            Self::ValidPadded {
                bounds,
                kind,
                size,
                offset_x_q16,
                offset_y_q16,
                hold,
            } => Self::hold_matches_query(
                unpack_compact_constraints(*kind, *bounds),
                *size,
                hold,
                query,
            )
            .then(|| {
                measured_with(
                    *size,
                    decode_offset_q16(*offset_x_q16, *offset_y_q16),
                    AlignmentLines::default(),
                )
            }),
            Self::ValidSingleBaseline {
                bounds,
                kind,
                size,
                baseline,
                hold,
            } => Self::hold_matches_query(
                unpack_compact_constraints(*kind, *bounds),
                *size,
                hold,
                query,
            )
            .then(|| {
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
            Self::ValidFull(full) => Some(full.measured.alignment_lines_for_parent()),
            Self::ValidZeroOffset { .. }
            | Self::ValidPadded { .. }
            | Self::ValidPlain { .. }
            | Self::Empty { .. }
            | Self::EmptyFull(_)
            | Self::Retired { .. }
            | Self::RetiredPlainHeld { .. }
            | Self::RetiredFull(_) => None,
            Self::WithIntrinsics(_) => unreachable!("unwrapped by inner"),
        }
    }

    #[inline]
    pub(super) fn valid_constraints(&self) -> Option<Constraints> {
        match self.inner() {
            Self::ValidZeroOffset { bounds, kind, .. }
            | Self::ValidPadded { bounds, kind, .. }
            | Self::ValidPlain { bounds, kind, .. }
            | Self::ValidSingleBaseline { bounds, kind, .. }
            | Self::ValidBaselines { bounds, kind, .. }
            | Self::ValidBaselinesBoundedWidth { bounds, kind, .. }
            | Self::ValidUniformPaddedBaselines { bounds, kind, .. }
            | Self::ValidPaddedBaselines { bounds, kind, .. } => {
                Some(unpack_compact_constraints(*kind, *bounds))
            }
            Self::ValidFull(full) => Some(full.constraints),
            Self::Empty { .. }
            | Self::EmptyFull(_)
            | Self::Retired { .. }
            | Self::RetiredPlainHeld { .. }
            | Self::RetiredFull(_) => None,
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
        if let Self::ValidFull(full) = inner {
            let unpacked = full.hold.unpack(full.constraints, measured);
            let reuse = full.hold.take_box();
            full.constraints = next;
            full.hold = CompactHold::pack(unpacked, next, measured, reuse);
            return true;
        }
        if Self::rekey_compact_in_place(inner, next, measured) {
            return true;
        }
        let unpacked = inner.valid_size_and_hold().map(|(_, hold)| hold);
        let (_, hold_box, full_box) = Self::take_boxes_slow(inner);
        let hold = CompactHold::pack(unpacked, next, measured, hold_box);
        *inner = Self::pack_valid(next, measured, hold, full_box);
        true
    }

    fn rekey_compact_in_place(inner: &mut Self, next: Constraints, measured: MeasuredNode) -> bool {
        let Some((next_kind, next_bounds)) = pack_compact_constraints(next) else {
            return false;
        };
        let (Self::ValidZeroOffset {
            bounds, kind, hold, ..
        }
        | Self::ValidPadded {
            bounds, kind, hold, ..
        }
        | Self::ValidSingleBaseline {
            bounds, kind, hold, ..
        }) = inner
        else {
            return false;
        };
        let prev = unpack_compact_constraints(*kind, *bounds);
        let unpacked = hold.unpack(prev, measured);
        let reuse = hold.take_box();
        *kind = next_kind;
        *bounds = next_bounds;
        *hold = CompactHold::pack(unpacked, next, measured, reuse);
        true
    }

    pub(super) fn set_empty_constraints(&mut self, value: Constraints) {
        let inner = self.inner_mut();
        match inner {
            Self::Empty {
                bounds,
                kind,
                hold_box,
                full_box,
            } => {
                if let Some((next_kind, next_bounds)) = pack_compact_constraints(value) {
                    *kind = next_kind;
                    *bounds = next_bounds;
                } else {
                    *inner = Self::EmptyFull(Box::new(EmptyFullState {
                        constraints: value,
                        hold_box: hold_box.take(),
                        full_box: full_box.take(),
                    }));
                }
            }
            Self::EmptyFull(empty) => {
                empty.constraints = value;
            }
            _ => {}
        }
    }

    #[inline]
    pub(super) fn take_boxes(
        &mut self,
    ) -> (
        Constraints,
        Option<Box<ConstraintsHold>>,
        Option<Box<FullMeasurement>>,
    ) {
        let inner = self.inner_mut();
        if let Self::Empty {
            bounds,
            kind,
            hold_box: None,
            full_box: None,
        } = *inner
        {
            return (unpack_compact_constraints(kind, bounds), None, None);
        }
        Self::take_boxes_slow(inner)
    }

    #[inline(never)]
    fn take_boxes_slow(
        inner: &mut Self,
    ) -> (
        Constraints,
        Option<Box<ConstraintsHold>>,
        Option<Box<FullMeasurement>>,
    ) {
        let constraints = inner.last_constraints();
        let (hold_box, full_box) = match std::mem::take(inner) {
            Self::Empty {
                hold_box, full_box, ..
            } => (hold_box, full_box),
            Self::EmptyFull(empty) => (empty.hold_box, empty.full_box),
            Self::ValidZeroOffset { mut hold, .. }
            | Self::ValidPadded { mut hold, .. }
            | Self::ValidSingleBaseline { mut hold, .. } => (hold.take_box(), None),
            Self::ValidFull(mut full) | Self::RetiredFull(mut full) => {
                (full.hold.take_box(), Some(full))
            }
            Self::RetiredPlainHeld { hold_box, .. } => (Some(hold_box), None),
            Self::ValidPlain { .. }
            | Self::ValidBaselines { .. }
            | Self::ValidBaselinesBoundedWidth { .. }
            | Self::ValidUniformPaddedBaselines { .. }
            | Self::ValidPaddedBaselines { .. }
            | Self::Retired { .. } => (None, None),
            Self::WithIntrinsics(_) => unreachable!("unwrapped by inner_mut"),
        };
        (constraints, hold_box, full_box)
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
            Self::RetiredFull(full) => Some(full.measured),
            _ => None,
        }
    }

    #[inline]
    pub(super) fn retire(&mut self) {
        let inner = self.inner_mut();
        if matches!(
            inner,
            Self::Empty { .. }
                | Self::EmptyFull(_)
                | Self::Retired { .. }
                | Self::RetiredPlainHeld { .. }
                | Self::RetiredFull(_)
        ) {
            return;
        }
        Self::retire_slow(inner);
    }

    #[inline(never)]
    fn retire_slow(inner: &mut Self) {
        if matches!(inner, Self::ValidFull(_)) {
            if let Self::ValidFull(full) = std::mem::take(inner) {
                *inner = Self::RetiredFull(full);
            }
            return;
        }
        let Some(measured) = inner.valid_measured() else {
            return;
        };
        let (constraints, hold_box, full_box) = Self::take_boxes_slow(inner);
        *inner = match (pack_compact_constraints(constraints), hold_box) {
            (Some((kind, bounds)), Some(hold_box)) if is_plain_measured(&measured) => {
                Self::RetiredPlainHeld {
                    bounds,
                    kind,
                    size: measured.size,
                    content_offset: measured.content_offset,
                    hold_box,
                }
            }
            (Some((kind, bounds)), None) => Self::Retired {
                bounds,
                kind,
                measured: CompactMeasured::pack(measured, None),
            },
            (_, hold_box) => Self::RetiredFull(FullMeasurement::reuse_or_alloc(
                full_box,
                constraints,
                measured,
                hold_box.map_or(CompactHold::None, CompactHold::General),
            )),
        };
    }
}

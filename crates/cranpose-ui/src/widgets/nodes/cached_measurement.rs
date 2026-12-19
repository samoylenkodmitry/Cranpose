use cranpose_ui_layout::{AlignmentLines, BoundRange, Constraints, ConstraintsHold};

use super::{
    compact_hold::{CompactHold, CompactMin},
    compact_measured::{
        CompactConstraintsKind, EmptyFullState, FullMeasurement, pack_compact_constraints,
        pack_inline_compact_hold, single_baseline_of, unpack_compact_constraints,
    },
    intrinsic_kind::IntrinsicKind,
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

// How a held measurement serves a query: made under the query, or made under
// another key whose hold covers the query.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum KeyMatch {
    Same,
    Held,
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
        hold: CompactHold,
    },
    ValidPadded {
        bounds: [f32; 2],
        kind: CompactConstraintsKind,
        offset_x_q16: u16,
        offset_y_q16: u16,
        hold: CompactHold,
    },
    ValidPlain {
        bounds: [f32; 2],
        kind: CompactConstraintsKind,
        content_offset: Point,
        hold_width_val: f32,
        hold_height_val: f32,
        hold_width_kind: u8,
        hold_height_kind: u8,
    },
    ValidSingleBaseline {
        bounds: [f32; 2],
        kind: CompactConstraintsKind,
        baseline: f32,
        hold: CompactHold,
    },
    ValidBaselines {
        bounds: [f32; 2],
        kind: CompactConstraintsKind,
        alignment_lines: AlignmentLines,
        hold_width_val: f32,
        hold_height_val: f32,
        hold_width_kind: u8,
        hold_height_kind: u8,
    },
    ValidBaselinesBoundedWidth {
        bounds: [f32; 2],
        kind: CompactConstraintsKind,
        alignment_lines: AlignmentLines,
        max: BoundRange,
        height_val: f32,
        min: CompactMin,
        height_kind: u8,
    },
    ValidUniformPaddedBaselines {
        bounds: [f32; 2],
        kind: CompactConstraintsKind,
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
        alignment_lines: AlignmentLines,
        hold_width_val: f32,
        hold_height_val: f32,
        offset_x_q16: u16,
        offset_y_q16: u16,
        hold_width_kind: u8,
        hold_height_kind: u8,
    },
    ValidFull(Box<FullMeasurement>),
    WithIntrinsics(Box<IntrinsicsCacheState>),
}

const _: () = assert!(
    size_of::<CachedMeasurement>() <= 32,
    "CachedMeasurement stays at most 32 B"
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
    pub(super) fn is_unboxed_empty(&self) -> bool {
        matches!(
            self,
            Self::Empty {
                hold_box: None,
                full_box: None,
                ..
            }
        )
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
            Self::Empty { bounds, kind, .. } => unpack_compact_constraints(*kind, *bounds),
            Self::EmptyFull(empty) => empty.constraints,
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
                    return Self::ValidZeroOffset { bounds, kind, hold };
                }
                if let (Some(offset_x_q16), Some(offset_y_q16)) = (
                    encode_inset_q16(measured.content_offset.x),
                    encode_inset_q16(measured.content_offset.y),
                ) {
                    return Self::ValidPadded {
                        bounds,
                        kind,
                        offset_x_q16,
                        offset_y_q16,
                        hold,
                    };
                }
                if let Some((wk, hk, wv, hv)) = pack_inline_compact_hold(&hold) {
                    return Self::ValidPlain {
                        bounds,
                        kind,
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
                baseline,
                hold,
            });
        }
        if let Some((wk, hk, wv, hv)) = pack_inline_compact_hold(&hold) {
            return Ok(Self::ValidBaselines {
                bounds,
                kind,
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
            alignment_lines: measured.alignment_lines,
            hold_width_val: wv,
            hold_height_val: hv,
            offset_x_q16,
            offset_y_q16,
            hold_width_kind: wk,
            hold_height_kind: hk,
        })
    }

    // Moves the key of the measurement the cache holds to `next`, a key its
    // hold covers.
    pub(super) fn move_key(&mut self, next: Constraints, size: Size) {
        let inner = self.inner_mut();
        if !inner.set_key(next)
            && let Some(measured) = inner.valid_measured(size)
        {
            Self::repack_key(inner, next, measured, size);
        }
    }

    // Moves the key of a valid measurement to `next`, a key its hold covers,
    // and keeps the hold's encoding. The hold keeps a bound relative to the
    // key only as `exactly(min)` or `exactly(max)`, which covers the key's
    // value alone, so `next` has the same value there and the hold reads the
    // same under either key. `false` when the variant keeps its key inline
    // and `next` has no inline form.
    #[inline]
    fn set_key(&mut self, next: Constraints) -> bool {
        match self {
            Self::ValidFull(full) => {
                full.constraints = next;
                true
            }
            Self::ValidZeroOffset { bounds, kind, .. }
            | Self::ValidPadded { bounds, kind, .. }
            | Self::ValidPlain { bounds, kind, .. }
            | Self::ValidSingleBaseline { bounds, kind, .. }
            | Self::ValidBaselines { bounds, kind, .. }
            | Self::ValidBaselinesBoundedWidth { bounds, kind, .. }
            | Self::ValidUniformPaddedBaselines { bounds, kind, .. }
            | Self::ValidPaddedBaselines { bounds, kind, .. } => {
                let Some((next_kind, next_bounds)) = pack_compact_constraints(next) else {
                    return false;
                };
                *kind = next_kind;
                *bounds = next_bounds;
                true
            }
            Self::Empty { .. } | Self::EmptyFull(_) => false,
            Self::WithIntrinsics(_) => unreachable!("unwrapped by inner"),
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
            | Self::EmptyFull(_) => None,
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
            Self::Empty { .. } | Self::EmptyFull(_) => None,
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
        size: Size,
    ) -> bool {
        let inner = self.inner_mut();
        let Some(measured) = inner.valid_measured(size) else {
            return false;
        };
        if expected.is_some_and(|expected| expected != measured) {
            return false;
        }
        if inner.last_constraints() == next {
            return true;
        }
        match inner.match_query(next, size) {
            Some((_, KeyMatch::Held)) if inner.set_key(next) => {}
            _ => Self::repack_key(inner, next, measured, size),
        }
        true
    }

    // Moves the key of a valid measurement to `next` and encodes its hold
    // again relative to `next`.
    fn repack_key(inner: &mut Self, next: Constraints, measured: MeasuredNode, size: Size) {
        if let Self::ValidFull(full) = inner {
            let unpacked = full.hold.unpack(full.constraints, measured);
            let reuse = full.hold.take_box();
            full.constraints = next;
            full.hold = CompactHold::pack(unpacked, next, measured, reuse);
            return;
        }
        if Self::rekey_compact_in_place(inner, next, measured) {
            return;
        }
        let unpacked = inner.valid_size_and_hold(size).map(|(_, hold)| hold);
        let (hold_box, full_box) = Self::take_boxes_slow(inner);
        let hold = CompactHold::pack(unpacked, next, measured, hold_box);
        *inner = Self::pack_valid(next, measured, hold, full_box);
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

    // Writes over the measurement the one `pack` builds from the boxes the
    // old one owned. The old one then owns no box, so no drop runs for it.
    #[inline]
    pub(super) fn repack(
        &mut self,
        pack: impl FnOnce(Option<Box<ConstraintsHold>>, Option<Box<FullMeasurement>>) -> Self,
    ) {
        let inner = self.inner_mut();
        let (hold_box, full_box) = Self::take_boxes(inner);
        std::mem::forget(std::mem::replace(inner, pack(hold_box, full_box)));
    }

    #[inline]
    fn take_boxes(
        inner: &mut Self,
    ) -> (Option<Box<ConstraintsHold>>, Option<Box<FullMeasurement>>) {
        // A variant that owns no box stays in place: the caller writes over
        // it.
        match inner {
            Self::Empty {
                hold_box: None,
                full_box: None,
                ..
            }
            | Self::ValidPlain { .. }
            | Self::ValidBaselines { .. }
            | Self::ValidBaselinesBoundedWidth { .. }
            | Self::ValidUniformPaddedBaselines { .. }
            | Self::ValidPaddedBaselines { .. } => (None, None),
            Self::ValidZeroOffset { hold, .. }
            | Self::ValidPadded { hold, .. }
            | Self::ValidSingleBaseline { hold, .. }
                if !matches!(hold, CompactHold::General(_)) =>
            {
                (None, None)
            }
            Self::Empty { .. }
            | Self::EmptyFull(_)
            | Self::ValidZeroOffset { .. }
            | Self::ValidPadded { .. }
            | Self::ValidSingleBaseline { .. }
            | Self::ValidFull(_)
            | Self::WithIntrinsics(_) => Self::take_boxes_slow(inner),
        }
    }

    #[inline(never)]
    fn take_boxes_slow(
        inner: &mut Self,
    ) -> (Option<Box<ConstraintsHold>>, Option<Box<FullMeasurement>>) {
        match std::mem::take(inner) {
            Self::Empty {
                hold_box, full_box, ..
            } => (hold_box, full_box),
            Self::EmptyFull(empty) => (empty.hold_box, empty.full_box),
            Self::ValidZeroOffset { mut hold, .. }
            | Self::ValidPadded { mut hold, .. }
            | Self::ValidSingleBaseline { mut hold, .. } => (hold.take_box(), None),
            Self::ValidFull(mut full) => (full.hold.take_box(), Some(full)),
            Self::ValidPlain { .. }
            | Self::ValidBaselines { .. }
            | Self::ValidBaselinesBoundedWidth { .. }
            | Self::ValidUniformPaddedBaselines { .. }
            | Self::ValidPaddedBaselines { .. } => (None, None),
            Self::WithIntrinsics(_) => unreachable!("unwrapped by inner_mut"),
        }
    }

    #[inline]
    pub(super) fn held_offset(&self) -> Option<Point> {
        match self.inner() {
            Self::Empty { .. } | Self::EmptyFull(_) => None,
            Self::ValidFull(full) => Some(full.measured.offset),
            Self::ValidZeroOffset { .. }
            | Self::ValidPadded { .. }
            | Self::ValidPlain { .. }
            | Self::ValidSingleBaseline { .. }
            | Self::ValidBaselines { .. }
            | Self::ValidBaselinesBoundedWidth { .. }
            | Self::ValidUniformPaddedBaselines { .. }
            | Self::ValidPaddedBaselines { .. } => Some(Point::default()),
            Self::WithIntrinsics(_) => unreachable!("unwrapped by inner"),
        }
    }
}

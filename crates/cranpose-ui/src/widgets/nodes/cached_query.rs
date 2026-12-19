// The queries a cached measurement answers: its size and hold, its
// measurement for a size, and whether it serves a query's constraints.

use cranpose_ui_layout::{AlignmentLines, Constraints, ConstraintsHold};

use super::{
    cached_measurement::{CachedMeasurement, KeyMatch},
    compact_hold::CompactHold,
    compact_measured::{decode_offset_q16, inline_hold, measured_with, unpack_compact_constraints},
};
use crate::{
    layout::MeasuredNode,
    modifier::{Point, Size},
};

#[expect(
    clippy::multiple_inherent_impl,
    reason = "the queries of a cached measurement in their file"
)]
impl CachedMeasurement {
    #[inline]
    fn hold_key_match(
        constraints: Constraints,
        size: Size,
        hold: &CompactHold,
        query: Constraints,
    ) -> Option<KeyMatch> {
        Self::key_match(constraints, query, || {
            hold.contains(constraints, size, query)
        })
    }

    #[inline]
    pub(super) fn valid_size_and_hold(&self, size: Size) -> Option<(Size, ConstraintsHold)> {
        match self.inner() {
            Self::ValidZeroOffset { bounds, kind, hold }
            | Self::ValidPadded {
                bounds, kind, hold, ..
            }
            | Self::ValidSingleBaseline {
                bounds, kind, hold, ..
            } => {
                let constraints = unpack_compact_constraints(*kind, *bounds);
                Some((size, hold.unpack_for_size(constraints, size)?))
            }
            Self::Empty { .. } | Self::EmptyFull(_) => None,
            other => other.valid_size_and_hold_cold(size),
        }
    }

    #[inline(never)]
    fn valid_size_and_hold_cold(&self, size: Size) -> Option<(Size, ConstraintsHold)> {
        match self {
            Self::ValidPlain {
                bounds,
                kind,
                hold_width_val,
                hold_height_val,
                hold_width_kind,
                hold_height_kind,
                ..
            }
            | Self::ValidBaselines {
                bounds,
                kind,
                hold_width_val,
                hold_height_val,
                hold_width_kind,
                hold_height_kind,
                ..
            }
            | Self::ValidUniformPaddedBaselines {
                bounds,
                kind,
                hold_width_val,
                hold_height_val,
                hold_width_kind,
                hold_height_kind,
                ..
            }
            | Self::ValidPaddedBaselines {
                bounds,
                kind,
                hold_width_val,
                hold_height_val,
                hold_width_kind,
                hold_height_kind,
                ..
            } => Some((
                size,
                inline_hold(
                    *hold_width_kind,
                    *hold_height_kind,
                    *hold_width_val,
                    *hold_height_val,
                )
                .unpack_for_size(unpack_compact_constraints(*kind, *bounds), size)?,
            )),
            Self::ValidBaselinesBoundedWidth {
                bounds,
                kind,
                max,
                height_val,
                min,
                height_kind,
                ..
            } => Some((
                size,
                CompactHold::BoundedWidth {
                    min: *min,
                    height_kind: *height_kind,
                    max: *max,
                    height_val: *height_val,
                }
                .unpack_for_size(unpack_compact_constraints(*kind, *bounds), size)?,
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
    pub(super) fn valid_measured(&self, size: Size) -> Option<MeasuredNode> {
        match self.inner() {
            Self::ValidZeroOffset { .. } => Some(measured_with(
                size,
                Point::default(),
                AlignmentLines::default(),
            )),
            Self::ValidPadded {
                offset_x_q16,
                offset_y_q16,
                ..
            } => Some(measured_with(
                size,
                decode_offset_q16(*offset_x_q16, *offset_y_q16),
                AlignmentLines::default(),
            )),
            Self::ValidSingleBaseline { baseline, .. } => Some(measured_with(
                size,
                Point::default(),
                AlignmentLines::new(Some(*baseline), Some(*baseline)),
            )),
            Self::Empty { .. } | Self::EmptyFull(_) => None,
            other => other.valid_measured_cold(size),
        }
    }

    #[inline(never)]
    fn valid_measured_cold(&self, size: Size) -> Option<MeasuredNode> {
        match self {
            Self::ValidPlain { content_offset, .. } => Some(measured_with(
                size,
                *content_offset,
                AlignmentLines::default(),
            )),
            Self::ValidBaselines {
                alignment_lines, ..
            }
            | Self::ValidBaselinesBoundedWidth {
                alignment_lines, ..
            } => Some(measured_with(size, Point::default(), *alignment_lines)),
            Self::ValidUniformPaddedBaselines {
                uniform_offset,
                alignment_lines,
                ..
            } => Some(measured_with(
                size,
                Point {
                    x: *uniform_offset,
                    y: *uniform_offset,
                },
                *alignment_lines,
            )),
            Self::ValidPaddedBaselines {
                offset_x_q16,
                offset_y_q16,
                alignment_lines,
                ..
            } => Some(measured_with(
                size,
                decode_offset_q16(*offset_x_q16, *offset_y_q16),
                *alignment_lines,
            )),
            Self::ValidFull(full) => Some(full.measured),
            _ => None,
        }
    }

    // The measurement the cache holds for `query`, with how it serves
    // `query`: made under it, or made under another key whose hold covers it.
    #[inline]
    pub(super) fn match_query(
        &self,
        query: Constraints,
        size: Size,
    ) -> Option<(MeasuredNode, KeyMatch)> {
        match self.inner() {
            Self::ValidZeroOffset { bounds, kind, hold } => {
                let key = Self::hold_key_match(
                    unpack_compact_constraints(*kind, *bounds),
                    size,
                    hold,
                    query,
                )?;
                Some((
                    measured_with(size, Point::default(), AlignmentLines::default()),
                    key,
                ))
            }
            Self::ValidPadded {
                bounds,
                kind,
                offset_x_q16,
                offset_y_q16,
                hold,
            } => {
                let key = Self::hold_key_match(
                    unpack_compact_constraints(*kind, *bounds),
                    size,
                    hold,
                    query,
                )?;
                let offset = decode_offset_q16(*offset_x_q16, *offset_y_q16);
                Some((measured_with(size, offset, AlignmentLines::default()), key))
            }
            Self::ValidSingleBaseline {
                bounds,
                kind,
                baseline,
                hold,
            } => {
                let key = Self::hold_key_match(
                    unpack_compact_constraints(*kind, *bounds),
                    size,
                    hold,
                    query,
                )?;
                let lines = AlignmentLines::new(Some(*baseline), Some(*baseline));
                Some((measured_with(size, Point::default(), lines), key))
            }
            other => other.match_query_cold(query, size),
        }
    }

    // `match_query` for the variants it does not match inline: one match
    // that decodes the key once, finds a miss of a variant that holds for
    // its key alone before any hold decodes, and builds the measurement on
    // a hit alone.
    #[inline(never)]
    fn match_query_cold(&self, query: Constraints, size: Size) -> Option<(MeasuredNode, KeyMatch)> {
        let key = match self {
            Self::ValidPlain {
                bounds,
                kind,
                hold_width_val,
                hold_height_val,
                hold_width_kind,
                hold_height_kind,
                ..
            }
            | Self::ValidBaselines {
                bounds,
                kind,
                hold_width_val,
                hold_height_val,
                hold_width_kind,
                hold_height_kind,
                ..
            }
            | Self::ValidUniformPaddedBaselines {
                bounds,
                kind,
                hold_width_val,
                hold_height_val,
                hold_width_kind,
                hold_height_kind,
                ..
            }
            | Self::ValidPaddedBaselines {
                bounds,
                kind,
                hold_width_val,
                hold_height_val,
                hold_width_kind,
                hold_height_kind,
                ..
            } => {
                let constraints = unpack_compact_constraints(*kind, *bounds);
                Self::key_match(constraints, query, || {
                    inline_hold(
                        *hold_width_kind,
                        *hold_height_kind,
                        *hold_width_val,
                        *hold_height_val,
                    )
                    .contains(constraints, size, query)
                })?
            }
            Self::ValidBaselinesBoundedWidth {
                bounds,
                kind,
                max,
                height_val,
                min,
                height_kind,
                ..
            } => {
                let constraints = unpack_compact_constraints(*kind, *bounds);
                Self::key_match(constraints, query, || {
                    CompactHold::BoundedWidth {
                        min: *min,
                        height_kind: *height_kind,
                        max: *max,
                        height_val: *height_val,
                    }
                    .contains(constraints, size, query)
                })?
            }
            Self::ValidFull(full) => Self::key_match(full.constraints, query, || {
                full.hold
                    .contains(full.constraints, full.measured.size(), query)
            })?,
            Self::Empty { .. } | Self::EmptyFull(_) => return None,
            Self::ValidZeroOffset { .. }
            | Self::ValidPadded { .. }
            | Self::ValidSingleBaseline { .. }
            | Self::WithIntrinsics(_) => unreachable!("matched by match_query"),
        };
        Some((self.valid_measured_cold(size)?, key))
    }

    // How a measurement made under `constraints` serves `query`: made under
    // it, held for it as `holds` tells, or neither.
    #[inline]
    fn key_match(
        constraints: Constraints,
        query: Constraints,
        holds: impl FnOnce() -> bool,
    ) -> Option<KeyMatch> {
        if constraints == query {
            return Some(KeyMatch::Same);
        }
        holds().then_some(KeyMatch::Held)
    }

    #[inline]
    pub(super) fn matches_constraints(
        &self,
        query: Constraints,
        size: Size,
    ) -> Option<MeasuredNode> {
        self.match_query(query, size).map(|(measured, _)| measured)
    }
}

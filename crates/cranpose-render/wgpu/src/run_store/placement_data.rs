use bytemuck::{Pod, Zeroable};
use cranpose_ui_graphics::{ColorFilter, Point};

use crate::{
    geometry::{SegmentTransform, snap_delta_for_anchor, snapped_anchor_device_origin},
    scene::{
        PLACEMENT_CANONICALIZE, PLACEMENT_CLIPPED, PLACEMENT_FILTERED, PLACEMENT_PAINTED,
        PLACEMENT_TURNED, Placement,
    },
};

/// A placement as the vertex stage reads it: the offset with the snap
/// delta folded in, the device clip and its corner radius, the dither
/// origin and the paint.
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
pub(crate) struct PlacementData {
    pub(super) offset: [f32; 2],
    pub(super) root_scale: f32,
    pub(super) flags: u32,
    pub(super) clip: [f32; 4],
    pub(super) dither_origin: [f32; 2],
    pub(super) alpha: f32,
    pub(super) clip_radius: f32,
    pub(super) color_matrix: [[f32; 4]; 4],
    pub(super) color_offset: [f32; 4],
    pub(super) transform: [f32; 4],
    pub(super) translation: [f32; 2],
    pub(super) depth_skip: f32,
    pub(super) depth_reserved: f32,
}

// A colour filter as the vertex stage reads it: its columns and what it adds.
type FilterColumns = ([[f32; 4]; 4], [f32; 4]);

const NO_FILTER: FilterColumns = (
    [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ],
    [0.0; 4],
);

fn filter_columns(filter: &ColorFilter) -> FilterColumns {
    let m = filter.as_matrix();
    let column = |j: usize| [m[j], m[5 + j], m[10 + j], m[15 + j]];
    (
        [column(0), column(1), column(2), column(3)],
        [m[4], m[9], m[14], m[19]],
    )
}

impl PlacementData {
    /// How the fallback triangles of a record under this placement land
    /// and paint (see [`crate::mesh_fallback`]).
    pub(crate) fn mesh(&self) -> crate::mesh_fallback::MeshPlacement {
        let flagged = |flag: u32| self.flags & flag != 0;
        crate::mesh_fallback::MeshPlacement {
            offset: self.offset,
            scale: self.root_scale,
            canonicalize: flagged(PLACEMENT_CANONICALIZE),
            clip: flagged(PLACEMENT_CLIPPED).then_some(self.clip),
            turn: flagged(PLACEMENT_TURNED).then_some((self.transform, self.translation)),
            paint: flagged(PLACEMENT_PAINTED).then(|| crate::mesh_fallback::MeshPaint {
                alpha: self.alpha,
                filter: flagged(PLACEMENT_FILTERED)
                    .then_some((self.color_matrix, self.color_offset)),
            }),
        }
    }

    /// The placement data of `placement` at `root_scale`, drawn in place
    /// under `turn`: the identity except for a layer that turns. `shift`
    /// moves its device space by whole pixels into the space of a binding
    /// the segment shares with others beside it: zero for every other
    /// segment.
    // `self` with its records placed `skip` further in the pass's order:
    // past the records of the stored runs drawn among their arena chunk's.
    pub(crate) fn with_depth_skip(self, skip: u32) -> Self {
        Self {
            depth_skip: skip as f32,
            ..self
        }
    }

    pub(crate) fn plain_zero(root_scale: f32, depth_skip: u32) -> Self {
        Self {
            offset: [0.0, 0.0],
            root_scale,
            flags: 0,
            clip: [0.0; 4],
            dither_origin: [0.0, 0.0],
            alpha: 1.0,
            clip_radius: 0.0,
            color_matrix: NO_FILTER.0,
            color_offset: NO_FILTER.1,
            transform: [1.0, 0.0, 0.0, 1.0],
            translation: [0.0; 2],
            depth_skip: depth_skip as f32,
            depth_reserved: 0.0,
        }
    }

    pub(crate) fn plain_snapped_zero(root_scale: f32, depth_skip: u32) -> Self {
        Self {
            flags: PLACEMENT_CANONICALIZE,
            ..Self::plain_zero(root_scale, depth_skip)
        }
    }

    pub(crate) fn of(
        placement: &Placement,
        root_scale: f32,
        turn: SegmentTransform,
        shift: [f32; 2],
    ) -> Self {
        let mut data = FoldedPlacement::of(placement, root_scale, 0).data();
        if data.flags & PLACEMENT_CLIPPED != 0 {
            data.clip[0] += shift[0];
            data.clip[1] += shift[1];
        }
        let offset = snapped_offset(placement, root_scale);
        data.offset = [
            offset.x + shift[0] / root_scale,
            offset.y + shift[1] / root_scale,
        ];
        let dither_origin = placement
            .snap_anchor()
            .map_or_default(|anchor| snapped_anchor_device_origin(anchor, root_scale));
        data.dither_origin = [dither_origin.x + shift[0], dither_origin.y + shift[1]];
        if !turn.is_identity() {
            data.flags |= PLACEMENT_TURNED;
        }
        (data.transform, data.translation, _) = turn.uniform_parts();
        data
    }
}

// Where `placement` puts its records, its snap delta added.
#[inline]
pub(super) fn snapped_offset(placement: &Placement, root_scale: f32) -> Point {
    if !placement.has_snap_anchor() {
        return placement.offset;
    }
    let delta = placement
        .snap_anchor()
        .map_or_default(|anchor| snap_delta_for_anchor(anchor, root_scale));
    Point::new(placement.offset.x + delta.x, placement.offset.y + delta.y)
}

fn same_bits(a: [f32; 4], b: [f32; 4]) -> bool {
    a.map(f32::to_bits) == b.map(f32::to_bits)
}

// The placement of a run whose offset its records carry: what tells it from
// another such placement, a few words of the whole [`PlacementData`]. The
// `memcmp` of wasm32 reads one byte at a time, 160 for a whole placement.
pub(super) struct FoldedPlacement<'a> {
    root_scale: f32,
    flags: u32,
    clip: [f32; 4],
    alpha: f32,
    clip_radius: f32,
    depth_skip: f32,
    filter: Option<&'a ColorFilter>,
}

impl<'a> FoldedPlacement<'a> {
    pub(super) fn of(placement: &'a Placement, root_scale: f32, depth_skip: u32) -> Self {
        let mut flags = placement.data_flags();
        let filter = placement.color_filter().map(|filter| &**filter);
        if filter.is_some() {
            flags |= PLACEMENT_FILTERED;
        }
        let clip = placement.tested_device_clip(root_scale);
        if clip.is_some() {
            flags |= PLACEMENT_CLIPPED;
        }
        Self {
            root_scale,
            flags,
            clip: clip.unwrap_or_default(),
            alpha: placement.alpha(),
            clip_radius: placement
                .rounding()
                .filter(|_| placement.clip_rounded())
                .map_or(0.0, |rounding| rounding.radius * root_scale),
            depth_skip: depth_skip as f32,
            filter,
        }
    }

    // Whether `data` is the whole of this placement.
    pub(super) fn is(&self, data: &PlacementData) -> bool {
        data.flags == self.flags
            && same_bits(data.clip, self.clip)
            && same_bits(
                [
                    data.root_scale,
                    data.alpha,
                    data.clip_radius,
                    data.depth_skip,
                ],
                [
                    self.root_scale,
                    self.alpha,
                    self.clip_radius,
                    self.depth_skip,
                ],
            )
            && data.offset.map(f32::to_bits) == [0; 2]
            && data.dither_origin.map(f32::to_bits) == [0; 2]
            && self.filter.is_none_or(|filter| {
                let (matrix, offset) = filter_columns(filter);
                let mut columns = data.color_matrix.into_iter().zip(matrix);
                same_bits(data.color_offset, offset) && columns.all(|(a, b)| same_bits(a, b))
            })
    }

    // Solid records never sample the dither origin, so it stays zero.
    #[inline(never)]
    pub(super) fn data(&self) -> PlacementData {
        let (color_matrix, color_offset) = self.filter.map_or(NO_FILTER, filter_columns);
        PlacementData {
            flags: self.flags,
            clip: self.clip,
            alpha: self.alpha,
            clip_radius: self.clip_radius,
            color_matrix,
            color_offset,
            depth_skip: self.depth_skip,
            ..PlacementData::plain_zero(self.root_scale, 0)
        }
    }
}

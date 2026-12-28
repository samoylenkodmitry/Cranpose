// Walk-time sink that records per-record shown areas into `TargetState`.

use cranpose_core::RecordRef;
use cranpose_render_common::scene_store::{LayerRef, Reach};
use cranpose_ui_graphics::{Point, Rect};

use super::{
    pixel_box::{PixelBox, PixelGrid, SNAP_CLIP_MARGIN},
    shown::{
        Area, AreaKind, ClipSnap, HAS_CLIP_BIT, SNAPPED_CLIP_BIT, ShownMeta, ShownOwn, ShownRecord,
        ShownTable,
    },
};
use crate::retained_pass::{ShownChunkMask, ShownChunks};

#[inline]
fn widen_or_cover_record(entry: &mut ShownRecord, child_box: Option<PixelBox>, grid: PixelGrid) {
    entry.area = match entry.area {
        Area::Hidden => child_box.map_or(Area::Hidden, Area::Drawn),
        other => other.widen_one(grid),
    };
    entry.meta.flags |= SNAPPED_CLIP_BIT;
}

// Where a walk records its per-record shown areas: buffered into
// `ShownRecord`s for a culled walk, or written straight into `TargetState`.
pub(crate) struct ShownSink<'a> {
    grid: PixelGrid,
    clip: PixelBox,
    outer_clip_buf_start: usize,
    dest: ShownDest<'a>,
}

enum ShownDest<'a> {
    Direct {
        table: &'a mut ShownTable,
        chunk_mask: Option<&'a ShownChunkMask>,
    },
    Buffered(&'a mut Vec<ShownRecord>),
}

impl<'a> ShownSink<'a> {
    pub(super) fn direct(
        table: &'a mut ShownTable,
        grid: PixelGrid,
        chunk_mask: Option<&'a ShownChunkMask>,
    ) -> Self {
        Self {
            grid,
            clip: PixelBox::ALL,
            outer_clip_buf_start: 0,
            dest: ShownDest::Direct { table, chunk_mask },
        }
    }

    pub(crate) fn buffered(list: &'a mut Vec<ShownRecord>, grid: PixelGrid) -> Self {
        Self {
            grid,
            clip: PixelBox::ALL,
            outer_clip_buf_start: 0,
            dest: ShownDest::Buffered(list),
        }
    }

    #[inline]
    pub(crate) fn is_clipped(&self) -> bool {
        self.clip != PixelBox::ALL
    }

    #[inline(never)]
    pub(crate) fn push_clip(&mut self, rect_in_root: Rect, space_snap_depth: u8) -> PixelBox {
        let prev = self.clip;
        if prev == PixelBox::ALL
            && let ShownDest::Buffered(list) = &self.dest
        {
            self.outer_clip_buf_start = list.len().saturating_sub(1);
        }
        let margin = f32::from(space_snap_depth) * SNAP_CLIP_MARGIN;
        self.clip = PixelBox::of_clip(rect_in_root, margin, self.grid)
            .and_then(|own| prev.intersect(own))
            .unwrap_or(PixelBox::EMPTY);
        prev
    }

    #[inline]
    pub(crate) fn restore_clip(&mut self, prev: PixelBox) {
        self.clip = prev;
    }

    #[cold]
    #[inline(never)]
    fn mark_clipped_ancestors(&mut self, layer: LayerRef<'_>, child_box: Option<PixelBox>) {
        let store = layer.store();
        let grid = self.grid;
        let mut current = store.parent(layer.id());
        match &mut self.dest {
            ShownDest::Direct { table, .. } => {
                while let Some(ancestor) = current {
                    let record = store.record_ref(ancestor);
                    let Some(slot) = table.rows.get_mut(record.id.index()) else {
                        break;
                    };
                    if slot.generation != record.generation
                        || !slot.is_clipped()
                        || slot.snapped_clip()
                    {
                        break;
                    }
                    slot.widen_or_cover(child_box, grid);
                    current = store.parent(ancestor);
                }
            }
            ShownDest::Buffered(list) => {
                let outer = self.outer_clip_buf_start.min(list.len());
                let mut end = list.len();
                while let Some(ancestor) = current {
                    let record = store.record_ref(ancestor);
                    let Some(pos) = list[outer..end]
                        .iter()
                        .rposition(|entry| entry.record == record)
                    else {
                        break;
                    };
                    let idx = outer + pos;
                    let entry = &mut list[idx];
                    if (entry.meta.flags & HAS_CLIP_BIT) == 0
                        || (entry.meta.flags & SNAPPED_CLIP_BIT) != 0
                    {
                        break;
                    }
                    widen_or_cover_record(entry, child_box, grid);
                    end = idx;
                    current = store.parent(ancestor);
                }
            }
        }
    }

    pub(crate) fn write_hidden(&mut self, record: RecordRef) {
        let meta = if self.clip == PixelBox::ALL {
            ShownMeta::unclipped(None)
        } else {
            ShownMeta::clipped(None, ClipSnap::Tight)
        };
        self.write_resolved(record, Area::Hidden, ShownOwn::SameAsArea, meta);
    }

    #[inline(never)]
    pub(crate) fn write_reach(
        &mut self,
        record: RecordRef,
        kind: AreaKind,
        (reach, own): (Reach, ShownOwn<Reach>),
        origin: Option<Point>,
    ) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let clip = self.clip;
            let (area, own, meta) = if clip == PixelBox::ALL {
                (
                    Area::from_reach(reach, kind, self.grid),
                    Area::own_unclipped(own, self.grid),
                    ShownMeta::unclipped(origin),
                )
            } else {
                (
                    Area::from_reach_clamped(reach, clip, kind, self.grid),
                    Area::own_clamped(own, clip, self.grid),
                    ShownMeta::clipped(origin, ClipSnap::Tight),
                )
            };
            self.write_resolved(record, area, own, meta);
        }
        #[cfg(target_arch = "wasm32")]
        {
            self.write_in_clip(
                self.clip,
                record,
                kind,
                (reach, own),
                origin,
                ClipSnap::Tight,
            );
        }
    }

    #[inline(never)]
    pub(crate) fn write_snapped_child_reach(
        &mut self,
        record: RecordRef,
        kind: AreaKind,
        reaches: (Reach, ShownOwn<Reach>),
        origin: Option<Point>,
    ) {
        let clip = self.clip.widen_one(self.grid);
        self.write_in_clip(clip, record, kind, reaches, origin, ClipSnap::Snapped);
    }

    #[inline(never)]
    fn write_in_clip(
        &mut self,
        clip: PixelBox,
        record: RecordRef,
        kind: AreaKind,
        (reach, own): (Reach, ShownOwn<Reach>),
        origin: Option<Point>,
        snap: ClipSnap,
    ) -> Option<PixelBox> {
        #[cfg(not(target_arch = "wasm32"))]
        let (area, own) = if clip == PixelBox::ALL {
            (
                Area::from_reach(reach, kind, self.grid),
                Area::own_unclipped(own, self.grid),
            )
        } else {
            (
                Area::from_reach_clamped(reach, clip, kind, self.grid),
                Area::own_clamped(own, clip, self.grid),
            )
        };
        #[cfg(target_arch = "wasm32")]
        let (area, own) = {
            let area = Area::from_reach_in(reach, clip, kind, self.grid);
            let own = match own {
                ShownOwn::Empty => ShownOwn::Empty,
                ShownOwn::SameAsArea => ShownOwn::SameAsArea,
                ShownOwn::Distinct(own_reach) => ShownOwn::Distinct(Area::from_reach_in(
                    own_reach,
                    clip,
                    AreaKind::Drawn,
                    self.grid,
                )),
            };
            (area, own)
        };
        let meta = if clip == PixelBox::ALL {
            ShownMeta::unclipped(origin)
        } else {
            ShownMeta::clipped(origin, snap)
        };
        self.write_resolved(record, area, own, meta);
        area.pixels()
    }

    #[cold]
    #[inline(never)]
    pub(crate) fn write_snapped_reach(
        &mut self,
        record: RecordRef,
        kind: AreaKind,
        reaches: (Reach, ShownOwn<Reach>),
        origin: Option<Point>,
        layer: LayerRef<'_>,
    ) {
        let clip = if self.clip == PixelBox::ALL {
            PixelBox::ALL
        } else {
            self.clip.widen_one(self.grid)
        };
        let child_box = self.write_in_clip(clip, record, kind, reaches, origin, ClipSnap::Snapped);
        if self.clip != PixelBox::ALL {
            self.mark_clipped_ancestors(layer, child_box);
        }
    }

    #[cold]
    #[inline(never)]
    pub(crate) fn write_clipped_reach(
        &mut self,
        record: RecordRef,
        kind: AreaKind,
        reaches: (Reach, ShownOwn<Reach>),
        origin: Option<Point>,
        (own_clip_in_root, snap_depth): (Rect, u8),
        layer: LayerRef<'_>,
    ) {
        let prev = self.clip;
        let outer = if prev != PixelBox::ALL && snap_depth > 0 {
            prev.widen_one(self.grid)
        } else {
            prev
        };
        let margin = f32::from(snap_depth) * SNAP_CLIP_MARGIN;
        let clip = PixelBox::of_clip(own_clip_in_root, margin, self.grid)
            .and_then(|own| outer.intersect(own))
            .unwrap_or(PixelBox::EMPTY);
        let snap = if snap_depth > 0 {
            ClipSnap::Snapped
        } else {
            ClipSnap::Tight
        };
        let child_box = self.write_in_clip(clip, record, kind, reaches, origin, snap);
        if prev != PixelBox::ALL && snap_depth > 0 {
            self.mark_clipped_ancestors(layer, child_box);
        }
    }

    #[cold]
    #[inline(never)]
    pub(crate) fn write_unclipped_reach(
        &mut self,
        record: RecordRef,
        kind: AreaKind,
        reaches: (Reach, ShownOwn<Reach>),
        origin: Option<Point>,
        layer: LayerRef<'_>,
    ) {
        let child_box = self.write_in_clip(
            PixelBox::ALL,
            record,
            kind,
            reaches,
            origin,
            ClipSnap::Tight,
        );
        if self.clip != PixelBox::ALL {
            self.mark_clipped_ancestors(layer, child_box);
        }
    }

    #[cfg_attr(
        not(target_arch = "wasm32"),
        expect(
            clippy::inline_always,
            reason = "hot tail of write_reach; out of line cost +176k Ir/frame on patchwork-t11-present"
        )
    )]
    #[cfg_attr(not(target_arch = "wasm32"), inline(always))]
    #[cfg_attr(target_arch = "wasm32", inline(never))]
    fn write_resolved(
        &mut self,
        record: RecordRef,
        area: Area,
        own: ShownOwn<Area>,
        meta: ShownMeta,
    ) {
        match &mut self.dest {
            ShownDest::Direct { table, chunk_mask } => {
                if let Some(mask) = *chunk_mask
                    && ShownChunks::mask_may_hold(mask, record)
                {
                    table.push_written_chunk_head(record);
                }
                table.write_areas(record, area, own, meta);
            }
            ShownDest::Buffered(list) => {
                list.push(ShownRecord {
                    record,
                    area,
                    own,
                    meta,
                });
            }
        }
    }
}

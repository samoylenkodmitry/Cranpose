// Walk-time sink that records per-record shown areas into `TargetState`.

use cranpose_core::RecordRef;
use cranpose_render_common::scene_store::{LayerRef, Reach};
use cranpose_ui_graphics::{Point, Rect};

use super::{
    pixel_box::{PixelBox, PixelGrid, SNAP_CLIP_MARGIN},
    shown::{
        Area, AreaKind, ClipSnap, HAS_CLIP_BIT, SNAPPED_CLIP_BIT, ShownMeta, ShownOwn, ShownRecord,
        ShownTable, layer_clips_children,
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

#[derive(Clone, Copy)]
pub(crate) enum SlowClip {
    Plain,
    Inherited,
    Snapped,
    Unclipped,
    Clipped { own_clip: Rect, snap_depth: u8 },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ClipMark {
    Inherited,
    OwnClip,
}

impl ShownSink<'_> {
    #[inline]
    fn clip_mark_for(layer: LayerRef<'_>) -> ClipMark {
        if layer_clips_children(layer) {
            ClipMark::OwnClip
        } else {
            ClipMark::Inherited
        }
    }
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
    pub(crate) fn widen_clip_for_surface(&mut self) -> PixelBox {
        let prev = self.clip;
        if prev != PixelBox::ALL {
            self.clip = prev.widen_one(self.grid);
        }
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
                    let mut idx = end;
                    let mut found = None;
                    while idx > outer {
                        idx -= 1;
                        if list[idx].record == record {
                            found = Some(idx);
                            break;
                        }
                    }
                    let Some(idx) = found else {
                        break;
                    };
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
    pub(crate) fn write_drawn_reach(
        &mut self,
        record: RecordRef,
        reach: Reach,
        own: ShownOwn<Reach>,
        origin: Point,
    ) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let area = Area::from_drawn_reach(reach, self.grid);
            let own = Area::own_unclipped(own, self.grid);
            let clip = self.clip;
            let (area, own, meta) = if clip == PixelBox::ALL {
                (area, own, ShownMeta::unclipped_at(origin))
            } else {
                (
                    area.intersect(clip),
                    Area::intersect_own(own, clip),
                    ShownMeta::clipped_at(origin),
                )
            };
            self.write_resolved(record, area, own, meta);
        }
        #[cfg(target_arch = "wasm32")]
        {
            self.write_in_clip(
                self.clip,
                record,
                AreaKind::Drawn,
                (reach, own),
                Some(origin),
                (ClipSnap::Tight, ClipMark::Inherited),
            );
        }
    }

    #[cold]
    #[inline(never)]
    pub(crate) fn write_slow_reach(
        &mut self,
        record: RecordRef,
        kind: AreaKind,
        reaches: (Reach, ShownOwn<Reach>),
        origin: Option<Point>,
        (mode, layer): (SlowClip, LayerRef<'_>),
    ) {
        let prev = self.clip;
        let (clip, snap, mark, widen_ancestors) = match mode {
            SlowClip::Plain => (prev, ClipSnap::Tight, ClipMark::Inherited, false),
            SlowClip::Inherited => (prev, ClipSnap::Tight, Self::clip_mark_for(layer), false),
            SlowClip::Snapped => {
                let widened = if prev == PixelBox::ALL {
                    PixelBox::ALL
                } else {
                    prev.widen_one(self.grid)
                };
                (
                    widened,
                    ClipSnap::Snapped,
                    Self::clip_mark_for(layer),
                    prev != PixelBox::ALL,
                )
            }
            SlowClip::Unclipped => (
                PixelBox::ALL,
                ClipSnap::Tight,
                Self::clip_mark_for(layer),
                prev != PixelBox::ALL,
            ),
            SlowClip::Clipped {
                own_clip,
                snap_depth,
            } => {
                let outer = if prev != PixelBox::ALL && snap_depth > 0 {
                    prev.widen_one(self.grid)
                } else {
                    prev
                };
                let margin = f32::from(snap_depth) * SNAP_CLIP_MARGIN;
                let clip = PixelBox::of_clip(own_clip, margin, self.grid)
                    .and_then(|own| outer.intersect(own))
                    .unwrap_or(PixelBox::EMPTY);
                let snap = if snap_depth > 0 {
                    ClipSnap::Snapped
                } else {
                    ClipSnap::Tight
                };
                (
                    clip,
                    snap,
                    ClipMark::OwnClip,
                    prev != PixelBox::ALL && snap_depth > 0,
                )
            }
        };
        #[cfg(not(target_arch = "wasm32"))]
        let child_box = {
            let (reach, own) = reaches;
            let area = Area::from_reach_in(reach, clip, kind, self.grid);
            let own = Area::own_in(own, clip, self.grid);
            let meta = if clip == PixelBox::ALL && mark == ClipMark::Inherited {
                ShownMeta::unclipped(origin)
            } else {
                ShownMeta::clipped(origin, snap)
            };
            self.write_resolved(record, area, own, meta);
            area.pixels()
        };
        #[cfg(target_arch = "wasm32")]
        let child_box = self.write_in_clip(clip, record, kind, reaches, origin, (snap, mark));
        if widen_ancestors {
            self.mark_clipped_ancestors(layer, child_box);
        }
    }

    #[cfg(target_arch = "wasm32")]
    fn write_in_clip(
        &mut self,
        clip: PixelBox,
        record: RecordRef,
        kind: AreaKind,
        (reach, own): (Reach, ShownOwn<Reach>),
        origin: Option<Point>,
        (snap, mark): (ClipSnap, ClipMark),
    ) -> Option<PixelBox> {
        let area = Area::from_reach_in(reach, clip, kind, self.grid);
        let own = Area::own_in(own, clip, self.grid);
        let meta = if clip == PixelBox::ALL && mark == ClipMark::Inherited {
            ShownMeta::unclipped(origin)
        } else {
            ShownMeta::clipped(origin, snap)
        };
        self.write_resolved(record, area, own, meta);
        area.pixels()
    }

    #[cfg_attr(
        not(target_arch = "wasm32"),
        expect(
            clippy::inline_always,
            reason = "hot tail of write_drawn_reach; out of line cost +176k Ir/frame on patchwork-t11-present"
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

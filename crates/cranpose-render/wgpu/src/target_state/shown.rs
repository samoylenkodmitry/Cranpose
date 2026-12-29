// Compact per-record shown state kept by `TargetState`.

use cranpose_core::{RecordId, RecordRef, collections::growth_slack::GrowthSlack};
use cranpose_render_common::scene_store::{LayerRef, Placement, Reach, SceneStore};
use cranpose_ui_graphics::{FxHashMap, LayerShape, Point, Rect};

use super::pixel_box::{PixelBox, PixelGrid, SNAP_CLIP_MARGIN};
use crate::pipeline::layer_casts_shadow;

// Which `Area` variant a non-hidden finite reach lowers into.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum AreaKind {
    Drawn,
    Composite,
}

// How a record's own-draw area relates to its subtree area.
#[derive(Clone, Copy, Debug)]
pub(crate) enum ShownOwn<T> {
    Empty,
    SameAsArea,
    Distinct(T),
}

// How a frame's collect walk wrote into a `TargetState`.
#[derive(Clone, Copy)]
pub(crate) enum ShownWrite<'a> {
    None,
    Direct,
    Buffered(&'a [ShownRecord]),
}

// Packed origin and clip-state bits shared by `ShownRecord` and `Shown` so
// `ShownRecord` stays 40 B and `Shown` stays 24 B.
#[derive(Clone, Copy, Debug)]
pub(super) struct ShownMeta {
    origin: Point,
    pub(super) flags: u8,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ClipSnap {
    Tight,
    Snapped,
}

impl ShownMeta {
    #[cfg(not(target_arch = "wasm32"))]
    #[inline]
    pub(super) fn unclipped_at(origin: Point) -> Self {
        Self {
            origin,
            flags: HAS_ORIGIN_BIT,
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[inline]
    pub(super) fn clipped_at(origin: Point) -> Self {
        Self {
            origin,
            flags: HAS_ORIGIN_BIT | HAS_CLIP_BIT,
        }
    }

    #[inline]
    pub(super) fn unclipped(origin: Option<Point>) -> Self {
        let (origin, flags) = match origin {
            Some(point) => (point, HAS_ORIGIN_BIT),
            None => (Point { x: 0.0, y: 0.0 }, 0),
        };
        Self { origin, flags }
    }

    #[inline]
    pub(super) fn clipped(origin: Option<Point>, snap: ClipSnap) -> Self {
        let mut meta = Self::unclipped(origin);
        meta.flags |= HAS_CLIP_BIT;
        if snap == ClipSnap::Snapped {
            meta.flags |= SNAPPED_CLIP_BIT;
        }
        meta
    }
}

// A record, how a culled walk drew it in target pixels, and where it drew its
// own draws.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ShownRecord {
    pub(crate) record: RecordRef,
    pub(super) area: Area,
    pub(super) own: ShownOwn<Area>,
    pub(super) meta: ShownMeta,
}

const _: () = assert!(
    size_of::<ShownRecord>() <= 40,
    "ShownRecord stays at most 40 B"
);

// How the target drew a record's subtree.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Area {
    // In place, within bounds the walk did not know.
    #[default]
    Unknown,
    Hidden,
    Drawn(PixelBox),
    // Through the record's own surface, with no areas of what lies beneath
    // it: a change there changes all of it.
    Composite(PixelBox),
}

impl Area {
    #[inline]
    fn from_pixels(pixels: Option<PixelBox>, kind: AreaKind) -> Self {
        match (pixels, kind) {
            (Some(pixels), AreaKind::Drawn) => Self::Drawn(pixels),
            (Some(pixels), AreaKind::Composite) => Self::Composite(pixels),
            (None, _) => Self::Hidden,
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[inline]
    pub(super) fn from_drawn_reach(reach: Reach, grid: PixelGrid) -> Self {
        match reach {
            Reach::Empty => Self::Hidden,
            Reach::Finite(rect) => PixelBox::of(rect, grid).map_or(Self::Hidden, Self::Drawn),
            Reach::Unknown => Self::Unknown,
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[inline]
    pub(super) fn own_unclipped(own: ShownOwn<Reach>, grid: PixelGrid) -> ShownOwn<Self> {
        match own {
            ShownOwn::Empty => ShownOwn::Empty,
            ShownOwn::SameAsArea => ShownOwn::SameAsArea,
            ShownOwn::Distinct(reach) => ShownOwn::Distinct(Self::from_drawn_reach(reach, grid)),
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[inline]
    pub(super) fn intersect(self, clip: PixelBox) -> Self {
        match self {
            Self::Drawn(pixels) => pixels.intersect(clip).map_or(Self::Hidden, Self::Drawn),
            Self::Composite(pixels) => pixels.intersect(clip).map_or(Self::Hidden, Self::Composite),
            other => other,
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[inline]
    pub(super) fn intersect_own(own: ShownOwn<Self>, clip: PixelBox) -> ShownOwn<Self> {
        match own {
            ShownOwn::Distinct(area) => ShownOwn::Distinct(area.intersect(clip)),
            other => other,
        }
    }

    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    #[cfg_attr(target_arch = "wasm32", inline(never))]
    pub(super) fn from_reach_in(
        reach: Reach,
        clip: PixelBox,
        kind: AreaKind,
        grid: PixelGrid,
    ) -> Self {
        match reach {
            Reach::Empty => Self::Hidden,
            Reach::Finite(rect) => {
                // `PixelBox::ALL` is an identity under `intersect`, so one
                // branchless path handles both clipped and unclipped records.
                let pixels = PixelBox::of(rect, grid).and_then(|pixels| pixels.intersect(clip));
                Self::from_pixels(pixels, kind)
            }
            Reach::Unknown => Self::Unknown,
        }
    }

    #[inline]
    pub(super) fn own_in(own: ShownOwn<Reach>, clip: PixelBox, grid: PixelGrid) -> ShownOwn<Self> {
        match own {
            ShownOwn::Empty => ShownOwn::Empty,
            ShownOwn::SameAsArea => ShownOwn::SameAsArea,
            ShownOwn::Distinct(reach) => {
                ShownOwn::Distinct(Self::from_reach_in(reach, clip, AreaKind::Drawn, grid))
            }
        }
    }

    pub(super) fn pixels(self) -> Option<PixelBox> {
        match self {
            Self::Drawn(pixels) | Self::Composite(pixels) => Some(pixels),
            Self::Hidden | Self::Unknown => None,
        }
    }

    pub(super) fn widen_one(self, grid: PixelGrid) -> Self {
        match self {
            Self::Drawn(pixels) => Self::Drawn(pixels.widen_one(grid)),
            Self::Composite(pixels) => Self::Composite(pixels.widen_one(grid)),
            other => other,
        }
    }

    fn split(self) -> (u8, PixelBox) {
        match self {
            Self::Unknown => (KIND_UNKNOWN, PixelBox::ANYWHERE),
            Self::Hidden => (KIND_HIDDEN, PixelBox::HIDDEN),
            Self::Drawn(pixels) => (KIND_DRAWN, pixels),
            Self::Composite(pixels) => (KIND_COMPOSITE, pixels),
        }
    }

    fn join(kind: u8, pixels: PixelBox) -> Self {
        match kind {
            KIND_HIDDEN => Self::Hidden,
            KIND_DRAWN => Self::Drawn(pixels),
            KIND_COMPOSITE => Self::Composite(pixels),
            _ => Self::Unknown,
        }
    }
}

const KIND_UNKNOWN: u8 = 0;
const KIND_HIDDEN: u8 = 1;
const KIND_DRAWN: u8 = 2;
const KIND_COMPOSITE: u8 = 3;

const OWN_SHIFT: u8 = 2;
const OWN_MASK: u8 = 0b111;
const OWN_UNKNOWN: u8 = 0;
const OWN_HIDDEN: u8 = 1;
const OWN_SAME_AS_AREA: u8 = 2;
const OWN_DRAWN_RARE: u8 = 3;
const OWN_COMPOSITE_RARE: u8 = 4;

const HAS_ORIGIN_BIT: u8 = 1 << 5;
pub(super) const HAS_CLIP_BIT: u8 = 1 << 6;
pub(super) const SNAPPED_CLIP_BIT: u8 = 1 << 7;

// What a record's own change takes of the target's areas: the part of the
// record's own area it covers, and where it lands when it reaches past
// that area, which the prediction of the frame's damage places anew.
#[derive(Clone, Copy)]
pub(super) struct OwnPart {
    pub(super) area: Area,
    pub(super) past: Option<PixelBox>,
}

// Tags for area, own area, and origin sit in one byte so `Shown` fits in 24 bytes.
// Records whose own area differs from `area` (neither equal nor hidden/unknown)
// spill their own `PixelBox` to `ShownTable::rare_own`.
#[derive(Clone, Copy, Debug)]
pub(super) struct Shown {
    pub(super) generation: u32,
    origin: Point,
    area: PixelBox,
    flags: u8,
}

const _: () = assert!(size_of::<Shown>() == 24, "Shown stays 24 B");

impl Default for Shown {
    fn default() -> Self {
        Self {
            generation: 0,
            origin: Point { x: 0.0, y: 0.0 },
            area: PixelBox::ANYWHERE,
            flags: 0,
        }
    }
}

impl Shown {
    #[inline]
    fn with_own_tag(generation: u32, area: Area, own_tag: u8, meta: ShownMeta) -> Self {
        let (area_kind, area_box) = area.split();
        Self {
            generation,
            origin: meta.origin,
            area: area_box,
            flags: area_kind | (own_tag << OWN_SHIFT) | meta.flags,
        }
    }

    fn new(
        row: usize,
        generation: u32,
        area: Area,
        own: Area,
        meta: ShownMeta,
        prev_was_rare: bool,
        rare_own: &mut FxHashMap<u32, PixelBox>,
    ) -> Self {
        let (area_kind, area_box) = area.split();
        let (own_kind, own_box) = own.split();
        let (own_tag, rare_box) = match own_kind {
            KIND_UNKNOWN => (OWN_UNKNOWN, None),
            KIND_HIDDEN => (OWN_HIDDEN, None),
            kind if kind == area_kind && own_box == area_box => (OWN_SAME_AS_AREA, None),
            KIND_DRAWN => (OWN_DRAWN_RARE, Some(own_box)),
            _ => (OWN_COMPOSITE_RARE, Some(own_box)),
        };
        if let Some(pixels) = rare_box {
            insert_rare_own(row, pixels, rare_own);
        } else if prev_was_rare {
            remove_rare_own(row, rare_own);
        }
        Self {
            generation,
            origin: meta.origin,
            area: area_box,
            flags: area_kind | (own_tag << OWN_SHIFT) | meta.flags,
        }
    }

    #[inline]
    fn is_rare_own(self) -> bool {
        matches!(
            (self.flags >> OWN_SHIFT) & OWN_MASK,
            OWN_DRAWN_RARE | OWN_COMPOSITE_RARE
        )
    }

    // The pixels a culled walk compares: of a record whose area is hidden or
    // not known, a box that overlaps none or all of them.
    #[inline]
    pub(super) fn pixels(&self) -> PixelBox {
        self.area
    }

    pub(super) fn area(self) -> Area {
        Area::join(self.flags & 3, self.area)
    }

    pub(super) fn own(self, row: usize, rare_own: &FxHashMap<u32, PixelBox>) -> Area {
        match (self.flags >> OWN_SHIFT) & OWN_MASK {
            OWN_HIDDEN => Area::Hidden,
            OWN_SAME_AS_AREA => self.area(),
            OWN_DRAWN_RARE => u32::try_from(row)
                .ok()
                .and_then(|key| rare_own.get(&key).copied())
                .map_or(Area::Unknown, Area::Drawn),
            OWN_COMPOSITE_RARE => u32::try_from(row)
                .ok()
                .and_then(|key| rare_own.get(&key).copied())
                .map_or(Area::Unknown, Area::Composite),
            _ => Area::Unknown,
        }
    }

    pub(super) fn origin(self) -> Option<Point> {
        ((self.flags & HAS_ORIGIN_BIT) != 0).then_some(self.origin)
    }

    #[inline]
    pub(super) fn is_clipped(self) -> bool {
        (self.flags & HAS_CLIP_BIT) != 0
    }

    #[inline]
    pub(super) fn snapped_clip(self) -> bool {
        (self.flags & SNAPPED_CLIP_BIT) != 0
    }

    pub(super) fn widen_or_cover(&mut self, child_box: Option<PixelBox>, grid: PixelGrid) {
        match self.area() {
            Area::Drawn(pixels) | Area::Composite(pixels) => self.area = pixels.widen_one(grid),
            Area::Hidden => {
                if let Some(child_box) = child_box {
                    self.area = child_box;
                    self.flags = (self.flags & !3) | KIND_DRAWN;
                }
            }
            Area::Unknown => {}
        }
        self.flags |= SNAPPED_CLIP_BIT;
    }

    // Where `within`, in the record's space, lies in the target at the
    // record's origin: drawn or hidden; `None` when the reach is not known
    // or the target did not draw the record in place.
    fn landing(self, within: Reach, grid: PixelGrid) -> Option<Area> {
        match (within, self.origin()) {
            (Reach::Empty, _) => Some(Area::Hidden),
            (Reach::Finite(rect), Some(origin)) => Some(
                PixelBox::of(rect.translate(origin.x, origin.y), grid)
                    .map_or(Area::Hidden, Area::Drawn),
            ),
            _ => None,
        }
    }

    // The part of the record's own area that `within`, in the record's
    // space, covers, and where `within` lands when it reaches past the own
    // area, as a record whose own draws grow does.
    pub(super) fn own_part(
        self,
        row: usize,
        rare_own: &FxHashMap<u32, PixelBox>,
        within: Reach,
        grid: PixelGrid,
    ) -> OwnPart {
        let held = |area| OwnPart { area, past: None };
        match (self.landing(within, grid), self.own(row, rare_own)) {
            (None, own) => held(own),
            (Some(Area::Drawn(part)), Area::Hidden) => OwnPart {
                area: Area::Hidden,
                past: Some(part),
            },
            (Some(Area::Drawn(part)), Area::Drawn(own)) => {
                let kept = part.intersect(own);
                OwnPart {
                    area: kept.map_or(Area::Hidden, Area::Drawn),
                    past: (kept != Some(part)).then_some(part),
                }
            }
            (Some(Area::Drawn(part)), Area::Unknown) => held(Area::Drawn(part)),
            (Some(Area::Drawn(_)), own @ Area::Composite(_)) => held(own),
            (Some(_), _) => held(Area::Hidden),
        }
    }
}

#[derive(Default)]
pub(super) struct ShownTable {
    // By record row, how the target last drew the record.
    pub(super) rows: Vec<Shown>,
    // Sparse own-area boxes for records whose own area differs from `area`.
    pub(super) rare_own: FxHashMap<u32, PixelBox>,
    // Chunk-head candidates touched during a direct walk whose `ShownChunks`
    // entries may need invalidation at frame end.
    written_chunk_heads: Vec<RecordRef>,
    wrote_any: bool,
}

impl ShownTable {
    pub(super) fn get(&self, record: RecordRef) -> Option<Shown> {
        self.rows
            .get(record.id.index())
            .filter(|shown| shown.generation == record.generation)
            .copied()
    }

    // Where the subtree of `record` lands at the origin the frame before
    // drew its parent's space at: its reach there, clamped to its own hard
    // clip and those of its ancestors whose translation origins the frame
    // before kept. `None` when the parent's origin is not known, or the
    // record casts an elevation shadow, which the window's light places.
    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    #[cfg_attr(target_arch = "wasm32", inline(never))]
    pub(super) fn landed_reach(
        &self,
        store: &SceneStore,
        record: RecordRef,
        grid: PixelGrid,
    ) -> Option<Area> {
        let id = store.resolve(record)?;
        let layer = store.layer(id);
        let extent = layer.extent();
        let rect = match (extent.reach, extent.caster) {
            (Reach::Unknown, _) => return Some(Area::Unknown),
            (Reach::Empty, None) => return Some(Area::Hidden),
            (Reach::Finite(rect), None) => rect,
            (_, Some(_)) => return None,
        };
        let parent = store.parent(id)?;
        let parent_shown = self.get(store.record_ref(parent))?;
        let origin = parent_shown.origin()?;
        let Some(pixels) = PixelBox::of(rect.translate(origin.x, origin.y), grid) else {
            return Some(Area::Hidden);
        };
        if !parent_shown.is_clipped() && !layer.clip_to_bounds() && !layer.has_graphics_layer() {
            return Some(Area::Drawn(pixels));
        }
        Some(self.landed_reach_clipped(
            store,
            (id, record, parent),
            (pixels, origin, parent_shown),
            grid,
        ))
    }

    #[cold]
    #[inline(never)]
    fn landed_reach_clipped(
        &self,
        store: &SceneStore,
        (id, record, parent): (RecordId, RecordRef, RecordId),
        (mut pixels, origin, parent_shown): (PixelBox, Point, Shown),
        grid: PixelGrid,
    ) -> Area {
        let layer = store.layer(id);
        let prev_shown = self.get(record);
        let own_clip = if layer.clip_to_bounds() || layer.has_graphics_layer() {
            let graphics = layer.graphics_layer();
            (!layer_casts_shadow(graphics)
                && graphics.render_effect.is_none()
                && graphics.backdrop_effect.is_none())
            .then(|| layer.visual_clip_rect())
            .flatten()
        } else {
            None
        };
        let has_ancestor_clip =
            prev_shown.map_or_else(|| parent_shown.is_clipped(), Shown::is_clipped);
        if own_clip.is_none() && !has_ancestor_clip {
            return Area::Drawn(pixels);
        }
        let snap_depth =
            u8::from(prev_shown.is_some_and(Shown::snapped_clip) || layer_shifts_clip(layer));
        if let Some(own_clip) = own_clip
            && let Some(delta) = layer.placement().as_translation()
        {
            let Some(clamped) = clamp_to_clip(
                pixels,
                own_clip,
                Point::new(origin.x + delta.x, origin.y + delta.y),
                f32::from(snap_depth) * SNAP_CLIP_MARGIN,
                grid,
            ) else {
                return Area::Hidden;
            };
            pixels = clamped;
        }
        if !has_ancestor_clip {
            return Area::Drawn(pixels);
        }
        self.clip_to_ancestors(store, Some(parent), pixels, snap_depth, grid)
            .map_or(Area::Hidden, Area::Drawn)
    }

    // Clamps `pixels` to the hard rectangular clips of `from` and its
    // ancestors whose translation origins the frame before kept, stopping at
    // the first ancestor without one or without any enclosing clip.
    pub(super) fn clip_to_ancestors(
        &self,
        store: &SceneStore,
        mut current: Option<RecordId>,
        mut pixels: PixelBox,
        mut snap_depth: u8,
        grid: PixelGrid,
    ) -> Option<PixelBox> {
        while let Some(ancestor) = current {
            let Some(shown) = self.get(store.record_ref(ancestor)) else {
                break;
            };
            let Some(origin) = shown.origin() else {
                break;
            };
            let layer = store.layer(ancestor);
            if (layer.clip_to_bounds() || layer.has_graphics_layer())
                && let Some(clip) = layer.visual_clip_rect()
            {
                let margin = f32::from(snap_depth) * SNAP_CLIP_MARGIN;
                pixels = clamp_to_clip(pixels, clip, origin, margin, grid)?;
            }
            if layer_shifts_clip(layer) {
                snap_depth = snap_depth.saturating_add(1);
            }
            if !shown.is_clipped() {
                break;
            }
            current = store.parent(ancestor);
        }
        Some(pixels)
    }

    pub(super) fn reserve_rows(&mut self, needed: usize) {
        if needed > self.rows.len() {
            if self.rows.capacity() == 0 {
                self.rows.reserve_exact(needed);
            }
            self.rows.resize(needed, Shown::default());
        }
    }

    pub(super) fn begin_direct(&mut self, slots: usize) {
        self.wrote_any = false;
        self.written_chunk_heads.clear();
        self.reserve_rows(slots);
    }

    pub(super) fn take_wrote_any(&mut self) -> bool {
        std::mem::take(&mut self.wrote_any)
    }

    pub(super) fn drain_written_chunk_heads(&mut self) -> std::vec::Drain<'_, RecordRef> {
        self.written_chunk_heads.drain(..)
    }

    pub(super) fn clear_written_chunk_heads(&mut self) {
        self.written_chunk_heads.clear();
    }

    pub(super) fn clear_rare_own(&mut self) {
        self.rare_own.clear();
    }

    pub(super) fn clear(&mut self) {
        self.rows = Vec::new();
        self.rare_own.clear();
        self.written_chunk_heads.clear();
        self.wrote_any = false;
    }

    pub(super) fn trim_growth_slack(&mut self) {
        self.rows.trim_growth_slack();
    }

    #[cold]
    #[inline(never)]
    fn grow_to_row(&mut self, needed: usize) {
        self.reserve_rows(needed);
    }

    #[cold]
    #[inline(never)]
    pub(super) fn push_written_chunk_head(&mut self, record: RecordRef) {
        self.written_chunk_heads.push(record);
    }

    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    #[cfg_attr(target_arch = "wasm32", inline(never))]
    pub(super) fn write_areas(
        &mut self,
        record: RecordRef,
        area: Area,
        own: ShownOwn<Area>,
        meta: ShownMeta,
    ) {
        self.wrote_any = true;
        let row = record.id.index();
        if row >= self.rows.len() {
            self.grow_to_row(row + 1);
        }
        let slot = &mut self.rows[row];
        let prev_was_rare = slot.is_rare_own();
        *slot = match own {
            // Most records draw all they draw themselves (leaves and isolated
            // surfaces) or draw nothing of their own (layout containers).
            ShownOwn::SameAsArea | ShownOwn::Empty => {
                if prev_was_rare {
                    remove_rare_own(row, &mut self.rare_own);
                }
                let own_tag = match own {
                    ShownOwn::SameAsArea => OWN_SAME_AS_AREA,
                    _ => OWN_HIDDEN,
                };
                Shown::with_own_tag(record.generation, area, own_tag, meta)
            }
            ShownOwn::Distinct(own_area) => Shown::new(
                row,
                record.generation,
                area,
                own_area,
                meta,
                prev_was_rare,
                &mut self.rare_own,
            ),
        };
    }
}

// forwards on purpose: outlines `#[inline(always)]` placement for cold shown-area callers
#[inline(never)]
pub(crate) fn layer_placement(layer: LayerRef<'_>) -> Placement {
    layer.placement()
}

// forwards on purpose: outlines `#[inline(always)]` visual clip for shown-area callers
#[inline(never)]
fn layer_visual_clip(layer: LayerRef<'_>) -> Option<Rect> {
    layer.visual_clip_rect()
}

// Whether `layer` imposes a rectangular clip on its children.
pub(super) fn layer_clips_children(layer: LayerRef<'_>) -> bool {
    (layer.clip_to_bounds() || layer.has_graphics_layer()) && layer_visual_clip(layer).is_some()
}

// The hard rectangular clip of `layer` in its own space when it casts no
// elevation shadow and applies no effect that can paint outside its bounds.
#[inline(never)]
pub(crate) fn own_hard_clip(layer: LayerRef<'_>) -> Option<Rect> {
    let graphics = layer.graphics_layer();
    (!layer_casts_shadow(graphics)
        && graphics.render_effect.is_none()
        && graphics.backdrop_effect.is_none())
    .then(|| layer_visual_clip(layer))
    .flatten()
}

// Whether `layer` itself may draw through an isolated surface, backdrop or
// shadow whose renderer translates its ancestor clip by a rigid snap delta.
fn layer_shifts_clip(layer: LayerRef<'_>) -> bool {
    if layer.needs_surface() || layer.placement().as_translation().is_none() {
        return true;
    }
    if !layer.has_graphics_layer() {
        return false;
    }
    let graphics = layer.graphics_layer();
    graphics.backdrop_effect.is_some()
        || layer_casts_shadow(graphics)
        || (graphics.clip && matches!(graphics.shape, LayerShape::Rounded(_)))
}

fn clamp_to_clip(
    pixels: PixelBox,
    clip: Rect,
    origin: Point,
    margin: f32,
    grid: PixelGrid,
) -> Option<PixelBox> {
    let clip_box = PixelBox::of_clip(clip.translate(origin.x, origin.y), margin, grid)?;
    pixels.intersect(clip_box)
}

#[cold]
#[inline(never)]
fn insert_rare_own(row: usize, pixels: PixelBox, rare_own: &mut FxHashMap<u32, PixelBox>) {
    let key = u32::try_from(row).expect("shown row index fits in u32");
    rare_own.insert(key, pixels);
}

#[cold]
#[inline(never)]
fn remove_rare_own(row: usize, rare_own: &mut FxHashMap<u32, PixelBox>) {
    let key = u32::try_from(row).expect("shown row index fits in u32");
    rare_own.remove(&key);
}

// Writes into `table`, at each record's row, the pixel areas recorded in
// `shown`; the rows grow to take a record. Kept out of line so its registers
// do not depend on its caller's.
#[inline(never)]
pub(super) fn record_shown(table: &mut ShownTable, shown: &[ShownRecord]) {
    let max_needed = shown
        .iter()
        .map(|entry| entry.record.id.index() + 1)
        .max()
        .unwrap_or(0);
    table.reserve_rows(max_needed);
    for entry in shown {
        table.write_areas(entry.record, entry.area, entry.own, entry.meta);
    }
}

// What a window target drew of each record of its scene, and the damage the
// scene's changes since make to it. Each frame reads the scene's journal and
// puts the areas the changed records were drawn in into the frame's damage;
// after the collect, which records how it drew each record, it adds the
// areas they are drawn in now.

use std::sync::Arc;

mod pixel_box;

use cranpose_core::{RecordId, RecordRef, collections::growth_slack::GrowthSlack};
use cranpose_render_common::{
    scene_store::{
        JournalEntry, JournalRead, Reach, RecordEvent, RecordEvents, SceneStore, SceneVersion,
    },
    space::scene_of,
};
use cranpose_ui_graphics::{Point, Rect};
use pixel_box::{PixelBox, PixelGrid, PixelRegion};

use crate::{
    collect::{ShownArea, ShownRecord},
    frame::{
        Capture, Damage, DamageRects, DamageRectsPool, DamageRun, DeviceRect, OwnSake, OwnedRects,
        SharedRects, collect_captures, widen,
    },
    retained_pass::{RetainedChunkKey, ShownChunks, ShownRecorded, ShownReset},
    scenes::SceneView,
};

// The area `rect` takes in the pixels of `grid`, placed at `origin`.
fn area_at(rect: Rect, origin: Point, grid: PixelGrid) -> Area {
    PixelBox::of(rect.translate(origin.x, origin.y), grid).map_or(Area::Hidden, Area::Drawn)
}

// How the target drew a record's subtree.
#[derive(Clone, Copy, Debug, Default)]
enum Area {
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
    fn of(shown: ShownArea, grid: PixelGrid) -> Self {
        let pixels = |rect| PixelBox::of(rect, grid);
        match shown {
            ShownArea::Drawn(rect) => pixels(rect).map_or(Self::Hidden, Self::Drawn),
            ShownArea::Composite(rect) => pixels(rect).map_or(Self::Hidden, Self::Composite),
            ShownArea::Hidden => Self::Hidden,
            ShownArea::Unknown => Self::Unknown,
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct Shown {
    generation: u32,
    area: Area,
    // Where the record drew its own draws, beside its children.
    own: Area,
    // Where the origin of the record's space lay, when the target drew the
    // record in place and only moved its space there.
    origin: Option<Point>,
}

// Writes into `rows`, at each record's row, the areas that `shown` took on
// `grid`; the rows grow to take a record. The loop is a function of its own
// so that its registers do not depend on its caller's.
#[inline(never)]
fn record_shown(rows: &mut Vec<Shown>, shown: &[ShownRecord], grid: PixelGrid) {
    for shown in shown {
        let row = shown.record.id.index();
        if row >= rows.len() {
            rows.resize(row + 1, Shown::default());
        }
        let area = Area::of(shown.area, grid);
        // Most records draw all they draw themselves: a leaf, and a
        // record drawn through its own surface.
        let own = if shown.own == shown.area {
            area
        } else {
            Area::of(shown.own, grid)
        };
        rows[row] = Shown {
            generation: shown.record.generation,
            area,
            own,
            origin: shown.origin,
        };
    }
}

impl Shown {
    // Where `within`, in the record's space, lies in the target at the
    // record's origin: drawn or hidden; `None` when the reach is not known
    // or the target did not draw the record in place.
    fn landing(self, within: Reach, grid: PixelGrid) -> Option<Area> {
        match (within, self.origin) {
            (Reach::Empty, _) => Some(Area::Hidden),
            (Reach::Finite(rect), Some(origin)) => Some(area_at(rect, origin, grid)),
            _ => None,
        }
    }

    // The part of the record's own area that `within`, in the record's
    // space, covers, and where `within` lands when it reaches past the own
    // area, as a record whose own draws grow does.
    fn own_part(self, within: Reach, grid: PixelGrid) -> OwnPart {
        let held = |area| OwnPart { area, past: None };
        match (self.landing(within, grid), self.own) {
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

// What a record's own change takes of the target's areas: the part of the
// record's own area it covers, and where it lands when it reaches past
// that area, which the prediction of the frame's damage places anew.
#[derive(Clone, Copy)]
struct OwnPart {
    area: Area,
    past: Option<PixelBox>,
}

// Which areas `TargetState::own_area` reads for a changed record.
#[derive(Clone, Copy)]
enum Moment {
    // The areas a walk kept: the frame before's as a frame begins, its own
    // as it ends.
    Kept,
    // Before the frame's walk, where the change lands at the origins the
    // frame before kept, when it may land past the area the begin took for
    // it: a record's own change at the record's origin, a moved, new or
    // changed record's reach at its parent's.
    Predicted,
}

// What the prediction of a frame's damage tells the frame's walk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Prediction {
    // The target knows no damage to place the changes over: the walk works
    // the areas out.
    Unknown,
    // The frame changes most of the window, or an area it cannot place:
    // the walk takes every record.
    Whole,
    // Every predicted area already fits inside `TargetState::begun()`, so no
    // copy of the damage list was needed.
    Begun,
    // The caller's scratch list holds the widened predicted areas.
    Scratch,
}

// How a culled walk takes a record.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Visit {
    // It leaves the record out: it lies outside the region, as it did.
    Skip,
    // It walks the record, culling beneath it.
    Walk,
    // It walks all the record's subtree: the subtree moved or is new.
    WalkAll,
}

// What a window's walk leaves out: the records that did not change and lie
// outside a region, as the target last drew them.
pub(crate) struct Cull<'a> {
    region: PixelRegion,
    shown: &'a [Shown],
    marks: &'a [(u32, Visit)],
    stamp: u32,
}

impl Cull<'_> {
    // How the walk takes `record`.
    pub(crate) fn visit(&self, record: RecordRef) -> Visit {
        let row = record.id.index();
        if let Some(&(stamp, visit)) = self.marks.get(row)
            && stamp == self.stamp
        {
            return visit;
        }
        let Some(shown) = self
            .shown
            .get(row)
            .filter(|shown| shown.generation == record.generation)
        else {
            return Visit::Walk;
        };
        match shown.area {
            Area::Drawn(pixels) | Area::Composite(pixels) if !self.region.meets(pixels) => {
                Visit::Skip
            }
            Area::Hidden => Visit::Skip,
            Area::Drawn(_) | Area::Composite(_) | Area::Unknown => Visit::Walk,
        }
    }
}

// What of a record a change reaches.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Scope {
    // All the record's subtree draws.
    Subtree,
    // All the record's subtree draws, placed anew: the record moved or is
    // new.
    Placed,
    // What the record draws of its own, within the reach in its space.
    Own(Reach),
}

impl Scope {
    fn of(event: RecordEvent) -> Self {
        match event {
            RecordEvent::Redrawn(within) => Self::Own(within),
            RecordEvent::Moved | RecordEvent::Inserted => Self::Placed,
            _ => Self::Subtree,
        }
    }
}

/// What draws every pixel of a frame beside its records: a frame of another
/// setting than the frame before draws whole.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct TargetSetting {
    pub(crate) viewport: (u32, u32),
    pub(crate) root_scale: f32,
    pub(crate) clear: wgpu::Color,
    // The generation of the debug toggles, which any thread may flip.
    pub(crate) debug_toggles: u64,
}

/// The most frames in a row a target whose frames keep changing most of
/// the window skips working out their damage: about four seconds at 60 Hz.
const MAX_SKIPPED: u32 = 256;
/// The frames to skip at or past which a target lets its areas go until it
/// records them again: after four frames in a row changed most of the
/// window.
const RELEASE_SKIPS: u32 = 64;

// Summary of how a frame's damage landed in a target that keeps its frames.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DrawnKind {
    Part,
    Skipped,
    Full,
}

impl DrawnKind {
    pub(crate) fn of(damage: &Damage) -> Self {
        match damage {
            Damage::Part(_) => Self::Part,
            Damage::Skipped => Self::Skipped,
            Damage::Full => Self::Full,
        }
    }
}

/// How a frame went into a target that keeps its frames.
#[derive(Clone, Copy, Debug)]
pub(crate) struct TargetDrawn {
    /// What kind of damage the frame changed in the target.
    pub(crate) damage: DrawnKind,
    /// Whether the packet was one to skip working out its damage.
    pub(crate) skipped: bool,
    /// Whether the packet knew the frame before it.
    pub(crate) knew_before: bool,
    // Why the frame drew whole for the target's sake.
    pub(crate) own_sake: Option<OwnSake>,
}

#[derive(Default)]
pub(crate) struct TargetState {
    // The version of the records read last.
    read: Option<SceneVersion>,
    // By record row, how the target last drew the record.
    shown: Vec<Shown>,
    setting: Option<TargetSetting>,
    // The frame's damage: from its begin to its end the damage of the old
    // areas, which the end adds the new areas to.
    damage: Option<Arc<OwnedRects>>,
    // Whether the frame changes the whole window: an area it changes is not
    // known.
    whole: bool,
    // Whether the frame before is not known: the frame draws whole, and that
    // says nothing of how much of the window it changes.
    unknown_before: bool,
    // The records the frame's changes leave and what of each they reach,
    // whose new areas the frame adds after its collect.
    changed: Vec<(RecordRef, Scope)>,
    // Whether the begin took the old area of the last record in `changed`:
    // it takes none for a new or claimed record.
    last_took_area: bool,
    // By row, the frame that marked the record and how a culled walk of
    // that frame takes it.
    marks: Vec<(u32, Visit)>,
    stamp: u32,
    path: Vec<RecordId>,
    captures: Vec<Capture>,
    // While frames keep changing most of the window, the frames left to
    // skip: 1, 4, 16, 64 and then [`MAX_SKIPPED`] after each such frame.
    skipped: u32,
    // The frames in a row that changed most of the window.
    full_frames: u32,
    // Whether the areas describe a frame before skipped ones, so the next
    // frame that records them draws whole.
    stale: bool,
    // Whether the frame in progress records its areas and works out its
    // damage.
    recording: bool,
    // Whether the frame in progress, skipped, changes nothing at all.
    still: bool,
    // The root the frame before drew.
    last_root: Option<RecordRef>,
    // When the records' changes since the frame before are lost, the area
    // the frame before drew the root in.
    lost_root: Option<Area>,
    shown_chunks: ShownChunks,
}

impl TargetState {
    /// Ends a run of frames that changed most of the window: the app held
    /// still since the frame before.
    pub(crate) fn held_still(&mut self) {
        self.skipped = 0;
        self.full_frames = 0;
    }

    fn damage_rects(&self) -> &DamageRects {
        self.damage
            .as_deref()
            .map_or(&DamageRects::EMPTY, OwnedRects::rects)
    }

    fn take_cleared_damage(&mut self, pool: &mut DamageRectsPool) -> Arc<OwnedRects> {
        if let Some(mut buf) = self.damage.take()
            && let Some(owned) = Arc::get_mut(&mut buf)
        {
            owned.rects_mut().clear();
            return buf;
        }
        pool.take()
    }

    // Whether the frame records its areas: none while frames skip, and a
    // stale target's only once one changes something, as a frame that holds
    // `still` would draw whole for no change.
    fn records_frame(&self, still: impl Fn() -> bool) -> bool {
        self.skipped == 0 && !(self.stale && still())
    }

    /// Starts a frame of `setting` of the records of `source`: reads their
    /// changes since the frame before, and puts the areas the frame before
    /// drew the changed records in into the frame's damage.
    pub(crate) fn begin(
        &mut self,
        store: &SceneStore,
        setting: TargetSetting,
        pool: &mut DamageRectsPool,
    ) {
        self.changed.clear();
        let read = self.read.replace(store.version());
        let held = self.setting;
        let still = || held == Some(setting) && !store.changed_since(read);
        self.recording = self.records_frame(still);
        if !self.recording {
            if let Some(buf) = self.damage.take() {
                pool.give(buf);
            }
            // A frame that changes nothing says so, skipped or not.
            self.still = still();
            return;
        }
        let mut buf = self.take_cleared_damage(pool);
        self.whole = false;
        self.lost_root = None;
        let prev_setting = self.setting;
        let was_stale = std::mem::take(&mut self.stale);
        self.unknown_before = was_stale || prev_setting != Some(setting);
        self.setting = Some(setting);
        let reset = if was_stale {
            ShownReset::Clear
        } else {
            ShownReset::Keep
        };
        self.shown_chunks.begin(prev_setting, setting, reset);
        match store.changes_since(read) {
            // The records went or were replaced: all the root drew before
            // and draws now changes.
            JournalRead::Lost => {
                self.shown_chunks.clear();
                self.lost_root = Some(
                    self.last_root
                        .and_then(|root| self.shown(root))
                        .map_or(Area::Hidden, |shown| shown.area),
                );
            }
            JournalRead::Changes(entries) => {
                let mut run = Arc::get_mut(&mut buf)
                    .expect("target damage buffer is uniquely owned")
                    .rects_mut()
                    .run();
                let mut track_chunks = !self.shown_chunks.is_empty();
                if !(self.whole || self.unknown_before) || track_chunks {
                    for entry in entries {
                        if track_chunks && entry.event.leaves() {
                            self.shown_chunks.remove(entry.record);
                            track_chunks = !self.shown_chunks.is_empty();
                        }
                        if !(self.whole || self.unknown_before) {
                            self.note(store, entry, &mut run);
                        } else if !track_chunks {
                            break;
                        }
                    }
                }
            }
        }
        self.damage = Some(buf);
    }

    // The changes the records keep for the target from the next update on:
    // a frame that skips working out its damage needs only whether
    // anything changed, which the store tells without entries.
    pub(crate) fn followed(&self) -> RecordEvents {
        if self.recording {
            RecordEvents::ALL
        } else {
            RecordEvents::NONE
        }
    }

    // Between the frame's begin and its end, the damage of the areas the
    // frame before drew the changed records in; `None` when the frame works
    // out no damage or one of them is not known.
    pub(crate) fn begun(&self) -> Option<&DamageRects> {
        let known = self.recording && !self.unknown_before && self.lost_root.is_none();
        (known && !self.whole).then_some(self.damage_rects())
    }

    // Predicts the frame's damage when each change lands at the frame before's
    // origins. Avoids copying `begun` when every predicted area already lies
    // inside `begun`; otherwise copies `begun` into `scratch` once and adds
    // the escaping areas.
    pub(crate) fn predict_damage(
        &mut self,
        store: &SceneStore,
        scratch: &mut DamageRects,
    ) -> Prediction {
        let Some(setting) = self.setting else {
            return Prediction::Unknown;
        };
        if self.begun().is_none() {
            return Prediction::Unknown;
        }
        let viewport = setting.viewport;
        let window_limit = crate::frame::FULL_SHARE * (viewport.0 as f32) * (viewport.1 as f32);
        if self.damage_rects().pixels() > window_limit {
            return Prediction::Whole;
        }
        let mut indices = 0..self.changed.len();
        let mut first_escaped = None;
        for at in &mut indices {
            let change = self.changed[at];
            match self.own_area(store, change, Moment::Predicted, setting) {
                Area::Drawn(pixels) | Area::Composite(pixels) => {
                    let rect = pixels.rect().snap_out();
                    if !self.damage_rects().covers_rect(rect) {
                        first_escaped = Some(rect);
                        break;
                    }
                }
                Area::Hidden => {}
                Area::Unknown => return Prediction::Whole,
            }
        }
        let Some(first) = first_escaped else {
            return Prediction::Begun;
        };
        scratch.assign(self.damage_rects());
        let mut run = scratch.run();
        run.add(first);
        for at in indices {
            let change = self.changed[at];
            match self.own_area(store, change, Moment::Predicted, setting) {
                Area::Drawn(pixels) | Area::Composite(pixels) => {
                    run.add(pixels.rect().snap_out());
                }
                Area::Hidden => {}
                Area::Unknown => return Prediction::Whole,
            }
        }
        if scratch.pixels() > window_limit {
            Prediction::Whole
        } else {
            Prediction::Scratch
        }
    }

    // What a walk of the frame leaves out of `region` of the records of
    // `store`: it walks every changed record and its ancestors, and all of
    // a moved or new record's subtree.
    pub(crate) fn cull<'a>(&'a mut self, store: &SceneStore, region: &'a DamageRects) -> Cull<'a> {
        self.stamp = self.stamp.wrapping_add(1).max(1);
        for at in 0..self.changed.len() {
            let (record, scope) = self.changed[at];
            let Some(id) = store.resolve(record) else {
                continue;
            };
            let visit = match scope {
                Scope::Subtree | Scope::Placed => Visit::WalkAll,
                Scope::Own(_) => Visit::Walk,
            };
            let mut next = self.mark(id.index(), visit).then_some(id);
            while let Some(parent) = next.and_then(|id| store.parent(id)) {
                next = self.mark(parent.index(), Visit::Walk).then_some(parent);
            }
        }
        Cull {
            region: PixelRegion::from_damage(region),
            shown: &self.shown,
            marks: &self.marks,
            stamp: self.stamp,
        }
    }

    // Marks the record at `row` for the frame's walk to take as `visit` at
    // least; returns whether the frame marked it first now.
    fn mark(&mut self, row: usize, visit: Visit) -> bool {
        if row >= self.marks.len() {
            self.marks.resize(row + 1, (0, Visit::Skip));
        }
        let mark = &mut self.marks[row];
        let first = mark.0 != self.stamp;
        *mark = (self.stamp, if first { visit } else { mark.1.max(visit) });
        first
    }

    // Puts the area the frame before drew the record of `entry` in into the
    // damage, and keeps the record to add its area after the collect.
    fn note(&mut self, store: &SceneStore, entry: &JournalEntry, run: &mut DamageRun<'_>) {
        let scope = Scope::of(entry.event);
        // A record that moves and changes in one update logs the two one
        // after the other, as a layer that a translation moves does. Each
        // takes all the record's subtree, so the second adds nothing once
        // the begin took the old area for the first.
        if entry.event != RecordEvent::Removed
            && self.last_took_area
            && let Some(last) = self.changed.last_mut()
            && last.0 == entry.record
            && let (Scope::Subtree | Scope::Placed, Scope::Subtree | Scope::Placed) =
                (last.1, scope)
        {
            if scope == Scope::Placed {
                last.1 = Scope::Placed;
            }
            return;
        }
        let takes_area = !matches!(entry.event, RecordEvent::Inserted | RecordEvent::Claimed);
        if takes_area {
            let area = self.area_of(store, (entry.record, scope), entry.parent);
            Self::add_area(&mut self.whole, run, area);
        }
        if entry.event != RecordEvent::Removed {
            self.changed.push((entry.record, scope));
            self.last_took_area = takes_area;
        }
    }

    // Whether the frame records how it draws each record: a frame skipped
    // while frames keep changing most of the window does not.
    pub(crate) fn records(&self) -> bool {
        self.recording
    }

    // Whether the walk must emit `ShownRecord`s to update `self.shown`: false
    // on a recording frame with identical setting and no scene changes since
    // the previous recorded walk (e.g. a full-repaint retry of a still frame).
    pub(crate) fn needs_shown(&self) -> bool {
        self.recording
            && (self.unknown_before || self.lost_root.is_some() || !self.changed.is_empty())
    }

    pub(crate) fn current_setting(&self) -> Option<TargetSetting> {
        self.setting
    }

    pub(crate) fn retained_metadata_bytes(&self) -> usize {
        self.shown_chunks.heap_bytes()
    }

    pub(crate) fn shown_valid_for_chunk(
        &self,
        first: RecordRef,
        key: RetainedChunkKey,
        bounds: Rect,
        setting: TargetSetting,
    ) -> bool {
        !self.needs_shown()
            || (self.lost_root.is_none()
                && self.shown_chunks.valid_for(first, key, bounds, setting))
    }

    // Ends the frame whose collect drew `root`, each record as `shown`
    // says: keeps how it drew each record, adds the areas the changed
    // records are drawn in now, and writes the frame's damage into
    // `damage`.
    pub(crate) fn end(
        &mut self,
        store: &SceneStore,
        root: Option<SceneView<'_>>,
        shown: &[ShownRecord],
        damage: &mut Damage,
        pool: &mut DamageRectsPool,
    ) {
        if !self.recording {
            if self.still {
                pool.give_damage(std::mem::replace(damage, Damage::NONE));
            } else {
                pool.give_damage(std::mem::replace(damage, Damage::Skipped));
            }
            return;
        }
        self.ended(store, root, shown, damage, pool);
        self.last_root = store.root().map(|root| store.record_ref(root));
    }

    /// Whether the frame in progress knew the frame before it: one that did
    /// not draws whole, as the frame later frames compare with.
    pub(crate) fn knew_before(&self) -> bool {
        !self.recording || !self.unknown_before
    }

    /// Follows how the renderer drew a frame into a target that keeps its
    /// frames. A frame skipped counts towards the frames to skip. After a
    /// frame that changed the whole target, though its packet knew the frame
    /// before, frames skip working out their damage: 1, 4, 16, 64 and then
    /// [`MAX_SKIPPED`] frames, each such frame in a row quadrupling them;
    /// past [`RELEASE_SKIPS`], the areas go until a frame records them
    /// again.
    pub(crate) fn drawn(&mut self, drawn: TargetDrawn) {
        if drawn.skipped {
            self.skipped = self.skipped.saturating_sub(1);
            return;
        }
        match (drawn.damage, drawn.own_sake) {
            // Stand-ins go once their pipelines land: a frame drawn whole
            // over them says nothing of what the page changes.
            (DrawnKind::Full, Some(OwnSake::StandIns)) => return,
            (DrawnKind::Full, _) if drawn.knew_before => {}
            (DrawnKind::Full | DrawnKind::Skipped, _) => return,
            (DrawnKind::Part, _) => {
                self.full_frames = 0;
                return;
            }
        }
        self.full_frames = self.full_frames.saturating_add(1);
        // A target that held no frame took this one whole for its own sake:
        // the skips start with the second such frame in a row.
        let run = self.full_frames - u32::from(drawn.own_sake == Some(OwnSake::NoFrame));
        if run == 0 {
            return;
        }
        let doublings = 2 * (run - 1);
        self.skipped = 1u32 << doublings.min(MAX_SKIPPED.trailing_zeros());
        self.stale = true;
        if self.skipped >= RELEASE_SKIPS {
            self.shown = Vec::new();
            // The working lists keep their room for the frame that records again.
            self.changed.clear();
            self.path.clear();
            self.captures.clear();
            self.shown_chunks.clear();
        }
    }

    fn ended(
        &mut self,
        store: &SceneStore,
        root: Option<SceneView<'_>>,
        shown: &[ShownRecord],
        damage: &mut Damage,
        pool: &mut DamageRectsPool,
    ) {
        let Some(setting) = self.setting else {
            pool.give_damage(std::mem::replace(damage, Damage::Full));
            return;
        };
        let grid = PixelGrid::of(setting);
        record_shown(&mut self.shown, shown, grid);
        let spans = root.map_or(&[][..], SceneView::retained_spans);
        if !self.shown_chunks.is_empty() || !spans.is_empty() {
            self.finish_shown_chunks(shown, spans, setting);
        }
        // By row arrays doubled to take a record; the room past a quarter
        // of their rows goes back.
        self.shown.trim_growth_slack();
        self.marks.trim_growth_slack();
        if self.unknown_before {
            pool.give_damage(std::mem::replace(damage, Damage::Full));
            return;
        }
        let mut buf = self.damage.take().unwrap_or_else(|| pool.take());
        if !self.whole {
            // The end's adds start a run of their own over the old areas: the
            // merges of the frame's damage follow those areas, not the order
            // the begin merged them in.
            let mut run = Arc::get_mut(&mut buf)
                .expect("target damage buffer is uniquely owned")
                .rects_mut()
                .run();
            if let Some(before) = self.lost_root {
                let now = store
                    .root()
                    .and_then(|root| self.shown(store.record_ref(root)))
                    .map_or(Area::Hidden, |shown| shown.area);
                Self::add_area(&mut self.whole, &mut run, before);
                Self::add_area(&mut self.whole, &mut run, now);
            }
            for at in 0..self.changed.len() {
                if self.whole {
                    break;
                }
                let (record, scope) = self.changed[at];
                if store.resolve(record).is_some() {
                    let area = self.area_of(store, (record, scope), None);
                    Self::add_area(&mut self.whole, &mut run, area);
                }
            }
        }
        self.damage = Some(buf);
        self.write_damage(setting, root, damage, pool);
    }

    #[inline(never)]
    fn finish_shown_chunks(
        &mut self,
        shown: &[ShownRecord],
        spans: &[crate::retained_pass::RetainedSpan],
        setting: TargetSetting,
    ) {
        if !self.shown_chunks.is_empty() {
            self.shown_chunks.remove_written(shown);
        }
        let recorded = if shown.is_empty() {
            ShownRecorded::No
        } else {
            ShownRecorded::Yes
        };
        self.shown_chunks.finish(spans, setting, recorded);
    }

    // Writes into `damage` the frame's damage again for `root`, a later walk
    // of the frame. That walk takes in every record the first walk took. The
    // areas and the damage stay as the frame's end worked them out. The
    // captures of `root`'s backdrops widen the damage.
    pub(crate) fn end_again(
        &mut self,
        root: SceneView<'_>,
        damage: &mut Damage,
        pool: &mut DamageRectsPool,
    ) {
        if let (true, false, Some(setting)) = (self.recording, self.unknown_before, self.setting) {
            self.write_damage(setting, Some(root), damage, pool);
        }
    }

    // Writes into `damage` the damage the frame's end worked out, widened by
    // the captures of the backdrops of `root`, a walk of the frame. When no
    // backdrop widens it, shares the target's built `Arc<DamageRects>` directly
    // with zero copy.
    fn write_damage(
        &mut self,
        setting: TargetSetting,
        root: Option<SceneView<'_>>,
        damage: &mut Damage,
        pool: &mut DamageRectsPool,
    ) {
        if self.whole {
            pool.give_damage(std::mem::replace(damage, Damage::Full));
            return;
        }
        let window = DeviceRect {
            x: 0.0,
            y: 0.0,
            width: setting.viewport.0 as f32,
            height: setting.viewport.1 as f32,
        };
        if let Some(root) = root
            && !self.damage_rects().is_empty()
            && root.contains_backdrop()
        {
            self.captures.clear();
            let place = (setting.root_scale, setting.viewport);
            if !collect_captures(root, place, &mut self.captures) {
                pool.give_damage(std::mem::replace(damage, Damage::Full));
                return;
            }
            let mut rects = SharedRects::from_rects(self.damage_rects(), pool);
            widen(&self.captures, rects.make_mut(pool));
            pool.give_damage(std::mem::replace(damage, Damage::Part(rects)));
            damage.settle(setting.viewport, pool);
            return;
        }
        if let Some(buf) = self.damage.as_mut()
            && !buf.is_empty()
        {
            if Arc::strong_count(buf) > 1 {
                let mut fresh = pool.take();
                Arc::get_mut(&mut fresh)
                    .expect("pooled rects buffer is uniquely owned")
                    .rects_mut()
                    .assign(buf.rects());
                *buf = fresh;
            }
            Arc::get_mut(buf)
                .expect("target damage buffer is uniquely owned")
                .rects_mut()
                .keep_within(window);
        }
        let next = if self.damage_rects().pixels()
            > crate::frame::FULL_SHARE * window.width * window.height
        {
            Damage::Full
        } else {
            let shared = self.damage.as_ref().map_or(SharedRects::EMPTY, |buf| {
                SharedRects::from_arc(Arc::clone(buf))
            });
            Damage::Part(shared)
        };
        pool.give_damage(std::mem::replace(damage, next));
    }

    // The area a change of `record` of `scope` takes, as the target's areas
    // say: that of its topmost ancestor drawn hidden or through a surface,
    // or that shows a scene, else its own as the walk kept it. A record gone
    // from the store is found under `parent`.
    fn area_of(
        &mut self,
        store: &SceneStore,
        (record, scope): (RecordRef, Scope),
        parent: Option<RecordRef>,
    ) -> Area {
        match (self.ancestor_area(store, record, parent), self.setting) {
            (Some(area), _) => area,
            (None, None) => Area::Unknown,
            (None, Some(setting)) => self.own_area(store, (record, scope), Moment::Kept, setting),
        }
    }

    // The area a change of `record` of `scope` takes beside what its
    // ancestors hold, as `moment` reads it in a frame of `setting`.
    fn own_area(
        &mut self,
        store: &SceneStore,
        (record, scope): (RecordRef, Scope),
        moment: Moment,
        setting: TargetSetting,
    ) -> Area {
        // A leaf whose redraw changed only where it reached before redraws
        // within its own area, which the begin took: a load of its flags in
        // place of placing its reach.
        if let (Moment::Predicted, Scope::Own(_)) = (moment, scope)
            && store
                .resolve(record)
                .is_some_and(|id| store.layer(id).redrawn_within())
        {
            return Area::Hidden;
        }
        let kept = self.shown(record);
        let grid = PixelGrid::of(setting);
        match (moment, scope) {
            (_, Scope::Own(within)) => kept.map_or(Area::Hidden, |shown| {
                let part = shown.own_part(within, grid);
                match moment {
                    Moment::Kept => part.area,
                    Moment::Predicted => part.past.map_or(Area::Hidden, Area::Drawn),
                }
            }),
            (Moment::Kept, Scope::Subtree | Scope::Placed) => {
                kept.map_or(Area::Hidden, |shown| shown.area)
            }
            // A moved, new or changed record may land anywhere; one whose
            // reach is not known lies in the area of an ancestor that holds
            // it, which the begin took.
            (Moment::Predicted, Scope::Subtree | Scope::Placed) => {
                match self.landed_reach(store, record, grid) {
                    Some(Area::Unknown) if self.ancestor_area(store, record, None).is_some() => {
                        Area::Hidden
                    }
                    landed => landed.unwrap_or(Area::Hidden),
                }
            }
        }
    }

    // The area of the topmost ancestor of `record` that holds the record's
    // area: one drawn hidden or through a surface, or that shows a scene;
    // `None` when the record's own area tells. The walk keeps no area of a
    // record in a scene's space, and a change there changes all the scene
    // draws. A record gone from the store is found under `parent`; one whose
    // parent went too lies in the area of that parent.
    fn ancestor_area(
        &mut self,
        store: &SceneStore,
        record: RecordRef,
        parent: Option<RecordRef>,
    ) -> Option<Area> {
        let mut current = match store.resolve(record) {
            Some(id) => store.parent(id),
            None => match parent {
                Some(parent) => match store.resolve(parent) {
                    Some(id) => Some(id),
                    None => return Some(Area::Hidden),
                },
                None => None,
            },
        };
        self.path.clear();
        while let Some(id) = current {
            self.path.push(id);
            current = store.parent(id);
        }
        for &ancestor in self.path.iter().rev() {
            let area = self
                .shown(store.record_ref(ancestor))
                .map(|shown| shown.area);
            if scene_of(store.layer(ancestor)).is_some() {
                return Some(match area {
                    Some(Area::Drawn(pixels)) => Area::Composite(pixels),
                    Some(area) => area,
                    None => Area::Hidden,
                });
            }
            match area {
                Some(Area::Drawn(_) | Area::Unknown) => {}
                Some(area) => return Some(area),
                // An ancestor new since the frame: the record moved under
                // it, and its old parent's change holds where it was.
                None => return Some(Area::Hidden),
            }
        }
        None
    }

    // Where the subtree of `record` lands at the origin the frame before
    // drew its parent's space at: its reach there. `None` when that origin
    // is not known, or the record casts an elevation shadow, which the
    // window's light places.
    fn landed_reach(&self, store: &SceneStore, record: RecordRef, grid: PixelGrid) -> Option<Area> {
        let id = store.resolve(record)?;
        let extent = store.layer(id).extent();
        let rect = match (extent.reach, extent.caster) {
            (Reach::Unknown, _) => return Some(Area::Unknown),
            (Reach::Empty, None) => return Some(Area::Hidden),
            (Reach::Finite(rect), None) => rect,
            (_, Some(_)) => return None,
        };
        let origin = store
            .parent(id)
            .and_then(|parent| self.shown(store.record_ref(parent)))
            .and_then(|shown| shown.origin)?;
        Some(area_at(rect, origin, grid))
    }

    fn shown(&self, record: RecordRef) -> Option<Shown> {
        self.shown
            .get(record.id.index())
            .filter(|shown| shown.generation == record.generation)
            .copied()
    }

    fn add_area(whole: &mut bool, run: &mut DamageRun<'_>, area: Area) {
        match area {
            Area::Drawn(pixels) | Area::Composite(pixels) => run.add(pixels.rect()),
            Area::Hidden => {}
            Area::Unknown => *whole = true,
        }
    }
}

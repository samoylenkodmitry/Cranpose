use std::ops::Range;

use bytemuck::{Pod, Zeroable};

use crate::{
    Rect, ShapeRecord, SliceSide,
    rare_list::RareList,
    record::{rect_row, row_rect},
    slice_side::{SideBounds, bounds_of},
};

/// Shape properties independent of an arc's angles, in instance-buffer layout.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct ShapeRecordBody {
    /// The stored local rectangle.
    pub rect: [f32; 4],
    /// The solid colour or first gradient stop.
    pub color: [f32; 4],
    /// The stroke width.
    pub stroke_width: f32,
    /// Packed shape, stroke, blend and arc facts from [`ShapeRecord::flags`].
    pub flags: u32,
    /// Zero for a solid brush, otherwise one plus its table index.
    pub brush: u32,
    /// The placement index when a renderer combines recordings.
    pub placement: u32,
    /// Arc centre x and y, followed by normalised inner and outer radii.
    pub arc_geometry: [f32; 4],
}

impl ShapeRecordBody {
    /// Whether the shape is drawn as a curved band whose centre lies in `arc_geometry`.
    #[inline]
    pub fn is_banded(&self) -> bool {
        self.flags & crate::record::ARC_BANDED_BIT != 0
    }

    /// Whether the fill carries a two-stop vertex gradient in its curve payload.
    #[inline]
    pub fn is_vertex_gradient(&self) -> bool {
        self.flags & crate::record::VERTEX_GRADIENT_BIT != 0
    }
}

/// Corner radii and arc-angle properties, in instance-buffer layout.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct ShapeRecordCurve {
    /// Corner radii for rectangles; zero for bands, whose trig the GPU
    /// derives from `arc_normalized` once per uploaded band and writes here.
    /// No other record's row equals the row of a band that draws: such a
    /// band's sweep, `arc_normalized[1]`, is positive and its radii and
    /// `arc_normalized[2..]` zero, while a rect's and an unbanded round
    /// rect's `arc_normalized` is zero, a banded ring's radii are positive,
    /// a line of positive length carries its half length in
    /// `arc_normalized[2]` and one of no length points along +X. A record
    /// that becomes or stops being a band therefore uploads a row of its
    /// own, and a band whose row is unchanged keeps its trig.
    pub radii: [f32; 4],
    /// A band's normalised start and sweep, the rest zero; a line's unit
    /// direction and half length.
    pub arc_normalized: [f32; 4],
}

/// A record's original line or arc arguments, kept on the CPU only for the
/// records that have any.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
struct RecordSource {
    index: u32,
    arguments: [f32; 4],
}

/// Recorded shapes stored in parallel columns, ready for GPU upload.
///
/// Angle changes leave the body column intact. Original line and arc
/// arguments remain on the CPU so materialisation preserves exactly what
/// the caller supplied; the rects, round rects and paths that make up
/// most recordings have none, and keep no column for them. A path is one
/// record, which names the sides of its slices.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ShapeRecords {
    bodies: Vec<ShapeRecordBody>,
    curves: Vec<ShapeRecordCurve>,
    /// By record index.
    sources: RareList<RecordSource>,
    // Of the paths, in the order of their records.
    sides: RareList<SliceSide>,
}

impl ShapeRecords {
    pub(crate) fn with_capacity(capacity: usize) -> Self {
        Self {
            bodies: Vec::with_capacity(capacity),
            curves: Vec::with_capacity(capacity),
            sources: RareList::default(),
            sides: RareList::default(),
        }
    }

    // Empty records with room for as many as these have room for.
    pub(crate) fn with_capacity_of(&self) -> Self {
        let mut records = Self::with_capacity(self.capacity());
        let sides = self.sides.capacity();
        if sides > 0 {
            records.sides.storage().reserve_exact(sides);
        }
        records
    }

    /// The number of recorded shapes.
    pub fn len(&self) -> usize {
        self.bodies.len()
    }

    /// Whether the recording has no shapes.
    pub fn is_empty(&self) -> bool {
        self.bodies.is_empty()
    }

    /// The angle-independent column, directly usable as GPU instance data.
    pub fn bodies(&self) -> &[ShapeRecordBody] {
        &self.bodies
    }

    /// The radius and angle column, directly usable as GPU instance data.
    pub fn curves(&self) -> &[ShapeRecordCurve] {
        &self.curves
    }

    /// The sides of every path's slices, directly usable as GPU instance data.
    /// [`ShapeRecordBody::path_sides`] gives a path's range.
    pub fn sides(&self) -> &[SliceSide] {
        &self.sides
    }

    /// The range of [`Self::sides`] that bounds the slices of the paths at
    /// `paths`, records that are all path fills.
    pub fn sides_of(&self, paths: Range<usize>) -> Range<usize> {
        let paths = &self.bodies[paths];
        match (paths.first(), paths.last()) {
            (Some(first), Some(last)) => first.path_sides().start..last.path_sides().end,
            _ => 0..0,
        }
    }

    /// Whether the record at `index` is an opaque fill whose interior is worth
    /// laying down ahead of later paint: the test that marks a segment's
    /// [`occluders`](crate::RecordSegment::occluders). `false` past the end.
    pub fn occludes(&self, index: usize) -> bool {
        self.bodies
            .get(index)
            .zip(self.curves.get(index))
            .is_some_and(|(body, curve)| crate::record::interior_occludes(body, curve))
    }

    /// Reconstructs one complete record, including the original arc arguments.
    pub fn get(&self, index: usize) -> Option<ShapeRecord> {
        self.bodies
            .get(index)
            .map(|body| reconstruct(body, &self.curves[index], self.source(index)))
    }

    /// Iterates over complete records in draw order without allocating.
    pub fn iter(&self) -> impl ExactSizeIterator<Item = ShapeRecord> + DoubleEndedIterator + '_ {
        self.bodies
            .iter()
            .zip(&self.curves)
            .enumerate()
            .map(|(index, (body, curve))| reconstruct(body, curve, self.source(index)))
    }

    /// The original arguments of record `index`: zeros for a record kept
    /// without any.
    fn source(&self, index: usize) -> [f32; 4] {
        let Ok(index) = u32::try_from(index) else {
            return [0.0; 4];
        };
        self.sources
            .binary_search_by_key(&index, |source| source.index)
            .map_or([0.0; 4], |found| self.sources[found].arguments)
    }

    pub(crate) fn capacity(&self) -> usize {
        self.bodies.capacity().min(self.curves.capacity())
    }

    pub(crate) fn heap_bytes(&self) -> usize {
        self.bodies.capacity() * size_of::<ShapeRecordBody>()
            + self.curves.capacity() * size_of::<ShapeRecordCurve>()
            + self.sources.heap_bytes()
            + self.sides.heap_bytes()
    }

    pub(crate) fn source_bytes(&self) -> &[u8] {
        bytemuck::cast_slice(&self.sources[..])
    }

    pub(crate) fn clear(&mut self) {
        self.bodies.clear();
        self.curves.clear();
        self.sources.clear();
        self.sides.clear();
    }

    pub(crate) fn trim_growth(&mut self) {
        trim_growth(&mut self.bodies);
        trim_growth(&mut self.curves);
        if let Some(sources) = self.sources.storage_mut() {
            trim_growth(sources);
        }
        if let Some(sides) = self.sides.storage_mut() {
            trim_growth(sides);
        }
    }

    pub(crate) fn reserve(&mut self, additional: usize) {
        self.bodies.reserve(additional);
        self.curves.reserve(additional);
    }

    // Drops the records from `len` on.
    pub(crate) fn truncate(&mut self, len: usize) {
        if let Some(sides) = self.sides.storage_mut()
            && let Some(path) = self.bodies.iter().skip(len).find(|body| body.is_path())
        {
            sides.truncate(path.path_sides().start);
        }
        self.bodies.truncate(len);
        self.curves.truncate(len);
        if let Some(sources) = self.sources.storage_mut() {
            let kept = sources.partition_point(|source| (source.index as usize) < len);
            sources.truncate(kept);
        }
    }

    // Keeps the records of `kept`, ascending ranges of record indexes that
    // do not overlap, moved to the front in order, and drops the others.
    pub(crate) fn keep(&mut self, kept: impl Iterator<Item = Range<usize>>) {
        let Self {
            bodies,
            curves,
            sources,
            sides,
        } = self;
        let mut sources = sources.storage_mut();
        let (mut to, mut source_from, mut source_to) = (0, 0, 0);
        for range in kept {
            bodies.copy_within(range.clone(), to);
            curves.copy_within(range.clone(), to);
            if let Some(sources) = sources.as_deref_mut() {
                while let Some(&source) = sources.get(source_from)
                    && (source.index as usize) < range.end
                {
                    if source.index as usize >= range.start {
                        sources[source_to] = RecordSource {
                            index: (source.index as usize - range.start + to) as u32,
                            ..source
                        };
                        source_to += 1;
                    }
                    source_from += 1;
                }
            }
            to += range.len();
        }
        bodies.truncate(to);
        curves.truncate(to);
        if let Some(sources) = sources {
            sources.truncate(source_to);
        }
        if let Some(sides) = sides.storage_mut() {
            keep_sides(bodies, sides);
        }
    }

    // Has `lay` append the sides of the next path, which has no record yet, and
    // gives the first one's index in the table. `None` when it finds none.
    #[inline]
    pub(crate) fn lay_sides(
        &mut self,
        lay: impl FnOnce(&mut Vec<SliceSide>) -> Option<()>,
    ) -> Option<usize> {
        self.sides.write(|sides| {
            let from = sides.len();
            let laid = lay(sides);
            if laid.is_none() {
                sides.truncate(from);
            }
            laid.map(|()| from)
        })
    }

    // Appends the sides of the next path, and gives the first one's index in
    // the table.
    pub(crate) fn push_sides(&mut self, added: &[SliceSide]) -> usize {
        let from = self.sides.len();
        self.sides.storage().extend_from_slice(added);
        from
    }

    // Drops the sides from `from` on, which no path has, and gives their box.
    pub(crate) fn drop_sides(&mut self, from: usize) -> Rect {
        let sides = self.sides.storage();
        let bounds = bounds_of(&sides[from..]);
        sides.truncate(from);
        bounds
    }

    // Gives the sides from `from` on to the path recorded last, after those it
    // has, and returns their box. The first of them takes the place of the
    // path's last side where it goes on from there.
    pub(crate) fn extend_path(&mut self, mut from: usize) -> Rect {
        let index = column_index(self.bodies.len()) - 1;
        let path = self.bodies.last_mut().expect("a path was recorded");
        let sides = self.sides.storage();
        let held = path.path_sides();
        if !held.is_empty() && sides[from - 1].meets(sides[from]) {
            from -= 1;
            sides.remove(from);
        }
        let mut bounds = SideBounds::EMPTY;
        for side in &mut sides[from..] {
            bounds.include(side);
            *side = side.of_path(index);
        }
        let bounds = bounds.rect();
        let (start, whole) = if held.is_empty() {
            (from, bounds)
        } else {
            (held.start, row_rect(path.rect).union(bounds))
        };
        path.rect = rect_row(whole);
        *path = path.with_path_sides(column_index(start)..column_index(sides.len()));
        bounds
    }

    // A row with no line or arc arguments to keep, as every row of a run is.
    // Each column makes its part of the row in place: `extend` takes the
    // room first, so no row waits on the stack while its column grows.
    #[inline]
    pub(crate) fn push_row_with(
        &mut self,
        body: impl FnOnce() -> ShapeRecordBody,
        curve: impl FnOnce() -> ShapeRecordCurve,
    ) {
        self.bodies.extend(std::iter::once_with(body));
        self.curves.extend(std::iter::once_with(curve));
    }

    pub(crate) fn push(
        &mut self,
        body: ShapeRecordBody,
        curve: ShapeRecordCurve,
        source: [f32; 4],
    ) {
        if source.iter().any(|argument| argument.to_bits() != 0)
            && let Ok(index) = u32::try_from(self.bodies.len())
        {
            self.sources.push(RecordSource {
                index,
                arguments: source,
            });
        }
        self.bodies.push(body);
        self.curves.push(curve);
    }
}

// Moves the sides of the paths among `bodies` to the front of `sides`, in
// order, and drops the others.
fn keep_sides(bodies: &mut [ShapeRecordBody], sides: &mut Vec<SliceSide>) {
    let mut to = 0;
    for (index, path) in (0..).zip(bodies.iter_mut()) {
        if !path.is_path() {
            continue;
        }
        let from = path.path_sides();
        let kept = to..to + from.len();
        sides.copy_within(from, to);
        for side in &mut sides[kept.clone()] {
            *side = side.of_path(index);
        }
        *path = path.with_path_sides(column_index(kept.start)..column_index(kept.end));
        to = kept.end;
    }
    sides.truncate(to);
}

fn column_index(index: usize) -> u32 {
    u32::try_from(index).expect("a recording's columns are shorter than 2^32")
}

/// Gives back the room past an eighth more than `items` holds once growth
/// left over a quarter more: a recording drawn again keeps its capacity,
/// so room its first growth left would stay for as long as its node.
pub(crate) fn trim_growth<T>(items: &mut Vec<T>) {
    let len = items.len();
    if items.capacity() > len + len / 4 {
        items.shrink_to(len + len / 8);
    }
}

fn reconstruct(body: &ShapeRecordBody, curve: &ShapeRecordCurve, source: [f32; 4]) -> ShapeRecord {
    ShapeRecord {
        rect: body.rect,
        radii: curve.radii,
        color: body.color,
        stroke_width: body.stroke_width,
        flags: body.flags,
        brush: body.brush,
        reserved: body.placement,
        arc: [
            body.arc_geometry[0],
            body.arc_geometry[1],
            source[0],
            source[1],
        ],
        arc_band: [
            source[2],
            source[3],
            body.arc_geometry[2],
            body.arc_geometry[3],
        ],
        arc_normalized: curve.arc_normalized,
    }
}

#[cfg(test)]
#[path = "tests/shape_records_tests.rs"]
mod tests;

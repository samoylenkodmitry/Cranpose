// Where a record sits in its parent's layer: its placement, its origin and
// its content offset, as the store keeps and reads them.

use cranpose_core::RecordId;
use cranpose_ui::{Point, Rect};
use cranpose_ui_graphics::ProjectiveTransform;

use super::{RecordKind, SceneStore, TransformId};

/// Where a record sits in its parent's layer: at a point, where layout
/// placed a record that nothing transforms, or by a transform. A transform
/// that only moves a record is a point, so two equal placements compare
/// equal.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Placement {
    /// At the point, past the parent's content offset.
    At(Point),
    /// By the transform, which takes the record's space to its parent's.
    By(ProjectiveTransform),
}

impl Placement {
    /// Returns the transform from the record's space to the space that
    /// `parent` maps the record's parent into.
    pub fn then(self, parent: ProjectiveTransform) -> ProjectiveTransform {
        match self {
            Self::At(origin) => parent.after_translation(origin.x, origin.y),
            Self::By(transform) => transform.then(parent),
        }
    }

    /// The bounds in the parent's layer of `rect`, in the record's space:
    /// [`ProjectiveTransform::bounds_for_rect`] of the placement's
    /// transform, to the bit.
    #[inline]
    pub fn bounds_for_rect(self, rect: Rect) -> Rect {
        match self {
            // The arithmetic of a translation's transform, whose unit scale
            // leaves each coordinate as it is.
            Self::At(origin) => {
                let x0 = rect.x + origin.x;
                let x1 = (rect.x + rect.width) + origin.x;
                let y0 = rect.y + origin.y;
                let y1 = (rect.y + rect.height) + origin.y;
                Rect {
                    x: x0.min(x1),
                    y: y0.min(y1),
                    width: (x1 - x0).abs(),
                    height: (y1 - y0).abs(),
                }
            }
            Self::By(transform) => transform.bounds_for_rect(rect),
        }
    }

    /// The point the placement moves the record's origin to, when it only
    /// moves the record.
    #[inline]
    pub fn as_translation(self) -> Option<Point> {
        match self {
            Self::At(origin) => Some(origin),
            Self::By(transform) => transform.as_translation(),
        }
    }
}

#[expect(clippy::multiple_inherent_impl, reason = "one file per concern")]
impl SceneStore {
    #[inline]
    pub(super) fn raw_content_offset(&self, index: usize) -> [f32; 2] {
        let packed = self.warm[index].content_offset;
        if packed.is_rare() {
            let key = u32::try_from(index).expect("fewer than 2^32 records");
            self.rare_content_offsets
                .get(&key)
                .copied()
                .unwrap_or([0.0, 0.0])
        } else {
            packed.decode()
        }
    }

    #[inline]
    pub(super) fn write_content_offset(&mut self, index: usize, offset: [f32; 2]) -> bool {
        let current = self.raw_content_offset(index);
        if super::records::same_pair(current, offset) {
            return false;
        }
        self.store_content_offset(index, offset);
        true
    }

    #[inline]
    pub(super) fn store_content_offset(&mut self, index: usize, offset: [f32; 2]) {
        let was_rare = self.warm[index].content_offset.is_rare();
        if let Some(packed) = super::records::PackedOffset::try_encode(offset) {
            self.warm[index].content_offset = packed;
            if was_rare {
                let key = u32::try_from(index).expect("fewer than 2^32 records");
                self.rare_content_offsets.remove(&key);
            }
        } else {
            self.warm[index].content_offset = super::records::PackedOffset::RARE;
            let key = u32::try_from(index).expect("fewer than 2^32 records");
            self.rare_content_offsets.insert(key, offset);
        }
    }

    #[inline]
    pub(super) fn drop_rare_content_offset(&mut self, index: usize) {
        if self.warm[index].content_offset.is_rare() {
            let key = u32::try_from(index).expect("fewer than 2^32 records");
            self.rare_content_offsets.remove(&key);
        }
    }

    /// The offset of the content box of `id` from its origin.
    #[inline]
    pub fn content_offset(&self, id: RecordId) -> Point {
        let [x, y] = self.raw_content_offset(id.index());
        Point::new(x, y)
    }

    /// Sets the offset of the content box of `id`, and returns whether it
    /// changed.
    #[inline]
    pub fn set_content_offset(&mut self, id: RecordId, offset: Point) -> bool {
        let index = id.index();
        let offset = [offset.x, offset.y];
        let changed = !super::records::same_pair(self.raw_content_offset(index), offset);
        if changed {
            let has_owned = !self.owned_leaves(id).is_empty();
            if has_owned {
                self.prepare_own_redraw(id);
            }
            self.store_content_offset(index, offset);
            if has_owned {
                self.note_content_change(id);
            }
            self.stale(index);
            self.moved(index);
        }
        changed
    }

    /// Where layout placed `id` in its parent's content, before the
    /// parent's content offset.
    #[inline]
    pub fn origin_in_parent(&self, id: RecordId) -> Point {
        let [x, y] = self.geo[id.index()].placement;
        Point::new(x, y)
    }

    /// The top left of `id` in its parent's layer: its placement and the
    /// parent's content offset.
    #[inline]
    pub fn origin(&self, id: RecordId) -> Point {
        let index = id.index();
        match self.tree[index].transform {
            Some(transform) => self.transforms[transform.index()]
                .as_translation()
                .unwrap_or_else(|| self.placed_origin(index)),
            None => self.placed_origin(index),
        }
    }

    // Where the placement of the record at `index` puts it in its parent's
    // layer, past the parent's content offset.
    #[inline]
    fn placed_origin(&self, index: usize) -> Point {
        let [x, y] = self.geo[index].placement;
        let offset = self.parent_content_offset(index);
        match self.tree[index].kind {
            RecordKind::Leaf => Point::new(x + offset.x, y + offset.y),
            // A layer sums its origin as `placed_transform` does, with its
            // graphics layer's translation, zero where the store keeps no
            // transform: the sum turns a negative zero positive, so the
            // origin keeps the bits a transform of the layer would hold.
            RecordKind::Layer | RecordKind::Wrapper => {
                Point::new(x + 0.0 + offset.x, y + 0.0 + offset.y)
            }
            // A draw group lies in its node's own space, where the content
            // offset does not move it.
            RecordKind::DrawGroup => Point::new(x, y),
        }
    }

    #[inline]
    fn parent_content_offset(&self, index: usize) -> Point {
        self.tree[index]
            .parent
            .map_or_default(|parent| self.content_offset(parent))
    }

    #[expect(
        clippy::inline_always,
        reason = "the collect walk and the update call it for every record; out of line the gauntlet frame took 2% more instructions"
    )]
    /// The transform from `id` to its parent's content.
    #[inline(always)]
    pub fn transform_to_parent(&self, id: RecordId) -> ProjectiveTransform {
        match self.tree[id.index()].transform {
            Some(transform) => self.transforms[transform.index()],
            None => {
                let origin = self.placed_origin(id.index());
                ProjectiveTransform::translation(origin.x, origin.y)
            }
        }
    }

    #[expect(
        clippy::inline_always,
        reason = "the pixel push reads it for every record; out of line it built the placement in memory"
    )]
    /// Where `id` sits in its parent's layer.
    #[inline(always)]
    pub fn placement(&self, id: RecordId) -> Placement {
        match self.tree[id.index()].transform {
            Some(transform) => Placement::By(self.transforms[transform.index()]),
            None => Placement::At(self.placed_origin(id.index())),
        }
    }

    /// Places `id` at `origin_in_parent` in its parent's content by
    /// `transform`, or by a translation there alone, past the parent's
    /// content offset, for `None`. A transform that only moves the record
    /// there takes no entry of its own. The parent's content offset is set
    /// before. Returns whether the placement changed.
    pub fn set_placement(
        &mut self,
        id: RecordId,
        origin_in_parent: Point,
        transform: Option<ProjectiveTransform>,
    ) -> bool {
        let index = id.index();
        let placement = [origin_in_parent.x, origin_in_parent.y];
        let moved = !super::records::same_pair(self.geo[index].placement, placement);
        self.geo[index].placement = placement;
        // An entry holds a transform that does more than place the record.
        let transform = transform.filter(|transform| {
            let origin = self.placed_origin(index);
            !super::records::same_bits(
                *transform,
                ProjectiveTransform::translation(origin.x, origin.y),
            )
        });
        let entry = self.tree[index].transform;
        let unchanged = !moved
            && match (entry, transform) {
                (Some(entry), Some(transform)) => {
                    super::records::same_bits(self.transforms[entry.index()], transform)
                }
                (None, None) => true,
                (Some(_), None) | (None, Some(_)) => false,
            };
        if unchanged {
            return false;
        }
        self.moved(index);
        if let Some(parent) = self.tree[index].parent {
            self.stale(parent.index());
        }
        #[cfg(feature = "window-damage")]
        if transform.is_some() != entry.is_some() {
            super::facts::forget_children(self, index);
        }
        match (transform, entry) {
            (None, Some(old)) => {
                self.tree[index].transform = None;
                self.transforms.remove(old.index());
            }
            (None, None) => {}
            (Some(transform), Some(old)) => self.transforms[old.index()] = transform,
            (Some(transform), None) => {
                let entry = TransformId::from_index(self.transforms.insert(transform));
                self.tree[index].transform = Some(entry);
            }
        }
        true
    }
}

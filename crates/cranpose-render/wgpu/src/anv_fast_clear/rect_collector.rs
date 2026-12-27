const MAX_COVERS: usize = 16;
pub(in crate::anv_fast_clear) const MAX_PRE_CLEAR_RECTS: usize = 8;
const MAX_SUBTRACT_PIECES: usize = 8;
const MAX_COALESCE_WASTE_PX: u64 = 4096;
const MAX_INSPECTED_OPS: usize = 512;

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Rect4 {
    pub(super) x0: f32,
    pub(super) y0: f32,
    pub(super) x1: f32,
    pub(super) y1: f32,
}

impl Rect4 {
    const ZERO: Self = Self {
        x0: 0.0,
        y0: 0.0,
        x1: 0.0,
        y1: 0.0,
    };

    #[inline]
    pub(super) fn intersects(self, other: Self) -> bool {
        self.x0 < other.x1 && other.x0 < self.x1 && self.y0 < other.y1 && other.y0 < self.y1
    }

    pub(super) fn intersect(self, other: Self) -> Option<Self> {
        let x0 = self.x0.max(other.x0);
        let y0 = self.y0.max(other.y0);
        let x1 = self.x1.min(other.x1);
        let y1 = self.y1.min(other.y1);
        (x1 > x0 && y1 > y0).then_some(Self { x0, y0, x1, y1 })
    }

    fn area(self) -> f32 {
        (self.x1 - self.x0) * (self.y1 - self.y0)
    }

    fn union(self, other: Self) -> Self {
        Self {
            x0: self.x0.min(other.x0),
            y0: self.y0.min(other.y0),
            x1: self.x1.max(other.x1),
            y1: self.y1.max(other.y1),
        }
    }

    fn contains(self, other: Self) -> bool {
        other.x0 >= self.x0 && other.y0 >= self.y0 && other.x1 <= self.x1 && other.y1 <= self.y1
    }
}

#[derive(Clone, Copy)]
pub(in crate::anv_fast_clear) struct PixelRect([u32; 4]);

impl PixelRect {
    const ZERO: Self = Self([0; 4]);

    fn area(self) -> u64 {
        u64::from(self.0[2] - self.0[0]) * u64::from(self.0[3] - self.0[1])
    }

    fn contains(self, other: Self) -> bool {
        other.0[0] >= self.0[0]
            && other.0[1] >= self.0[1]
            && other.0[2] <= self.0[2]
            && other.0[3] <= self.0[3]
    }

    fn contains_rect4(self, raw: Rect4) -> bool {
        raw.x0 >= self.0[0] as f32
            && raw.y0 >= self.0[1] as f32
            && raw.x1 <= self.0[2] as f32
            && raw.y1 <= self.0[3] as f32
    }

    fn union(self, other: Self) -> Self {
        Self([
            self.0[0].min(other.0[0]),
            self.0[1].min(other.0[1]),
            self.0[2].max(other.0[2]),
            self.0[3].max(other.0[3]),
        ])
    }

    fn near_or_overlapping(self, other: Self) -> bool {
        self.0[0] <= other.0[2].saturating_add(8)
            && other.0[0] <= self.0[2].saturating_add(8)
            && self.0[1] <= other.0[3].saturating_add(8)
            && other.0[1] <= self.0[3].saturating_add(8)
    }

    fn merge_waste(self, other: Self) -> u64 {
        self.union(other)
            .area()
            .saturating_sub(self.area())
            .saturating_sub(other.area())
    }

    pub(in crate::anv_fast_clear) fn scissor(self) -> (u32, u32, u32, u32) {
        (
            self.0[0],
            self.0[1],
            self.0[2] - self.0[0],
            self.0[3] - self.0[1],
        )
    }
}

struct BoundedList<T: Copy, const N: usize> {
    items: [T; N],
    len: usize,
}

impl<T: Copy, const N: usize> BoundedList<T, N> {
    const fn new(fill: T) -> Self {
        Self {
            items: [fill; N],
            len: 0,
        }
    }

    #[inline]
    fn as_slice(&self) -> &[T] {
        &self.items[..self.len]
    }

    #[inline]
    fn as_mut_slice(&mut self) -> &mut [T] {
        &mut self.items[..self.len]
    }

    #[inline]
    fn len(&self) -> usize {
        self.len
    }

    #[inline]
    fn is_empty(&self) -> bool {
        self.len == 0
    }

    #[inline]
    fn clear(&mut self) {
        self.len = 0;
    }

    #[inline]
    fn push(&mut self, value: T) {
        if self.len < N {
            self.items[self.len] = value;
            self.len += 1;
        }
    }

    #[inline]
    fn swap_remove(&mut self, index: usize) -> T {
        let removed = self.items[index];
        self.len -= 1;
        self.items[index] = self.items[self.len];
        removed
    }
}

pub(in crate::anv_fast_clear) struct PreClearRects(BoundedList<PixelRect, MAX_PRE_CLEAR_RECTS>);

impl PreClearRects {
    #[inline]
    pub(in crate::anv_fast_clear) fn as_slice(&self) -> &[PixelRect] {
        self.0.as_slice()
    }

    #[inline]
    pub(in crate::anv_fast_clear) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

pub(super) struct RectCollector {
    target_size: (u32, u32),
    covers: BoundedList<Rect4, MAX_COVERS>,
    rects: BoundedList<PixelRect, MAX_PRE_CLEAR_RECTS>,
    inspected: usize,
}

impl RectCollector {
    pub(super) fn new(target_size: (u32, u32)) -> Self {
        Self {
            target_size,
            covers: BoundedList::new(Rect4::ZERO),
            rects: BoundedList::new(PixelRect::ZERO),
            inspected: 0,
        }
    }

    pub(super) fn reset_budget(&mut self) {
        self.inspected = 0;
    }

    pub(super) fn budget_exhausted(&self) -> bool {
        self.inspected > MAX_INSPECTED_OPS
    }

    pub(super) fn take_budget(&mut self, seg_clip: Rect4) -> bool {
        if self.inspected >= MAX_INSPECTED_OPS {
            if self.inspected == MAX_INSPECTED_OPS {
                self.inspected = MAX_INSPECTED_OPS + 1;
                self.record_blended(seg_clip);
            }
            return false;
        }
        self.inspected += 1;
        true
    }

    pub(super) fn clear_covers(&mut self) {
        self.covers.clear();
    }

    pub(super) fn covers_all(&self, clip: Rect4) -> bool {
        self.covers
            .as_slice()
            .iter()
            .any(|cover| cover.contains(clip))
    }

    pub(super) fn rects_cover_all(&self, clip: Rect4) -> bool {
        self.rects
            .as_slice()
            .iter()
            .any(|rect| rect.contains_rect4(clip))
    }

    pub(super) fn push_cover(&mut self, incoming: Rect4) {
        push_cover(&mut self.covers, incoming);
    }

    pub(super) fn record_blended(&mut self, raw: Rect4) {
        record_blended(
            raw,
            self.covers.as_slice(),
            &mut self.rects,
            self.target_size,
        );
    }

    pub(super) fn into_rects(self) -> PreClearRects {
        PreClearRects(self.rects)
    }
}

fn push_cover(covers: &mut BoundedList<Rect4, MAX_COVERS>, incoming: Rect4) {
    if covers.len() < MAX_COVERS {
        covers.push(incoming);
        return;
    }
    let incoming_area = incoming.area();
    if let Some((min_idx, min_area)) = covers
        .as_slice()
        .iter()
        .enumerate()
        .map(|(idx, cover)| (idx, cover.area()))
        .min_by(|a, b| a.1.total_cmp(&b.1))
        && incoming_area > min_area
    {
        covers.as_mut_slice()[min_idx] = incoming;
    }
}

#[inline]
fn push_subtract_piece(pieces: &mut [Rect4; MAX_SUBTRACT_PIECES], len: &mut usize, part: Rect4) {
    if *len < MAX_SUBTRACT_PIECES {
        pieces[*len] = part;
        *len += 1;
    } else {
        let last = &mut pieces[MAX_SUBTRACT_PIECES - 1];
        *last = last.union(part);
    }
}

fn subtract_rect(
    rect: Rect4,
    cover: Rect4,
    out: &mut [Rect4; MAX_SUBTRACT_PIECES],
    len: &mut usize,
) {
    let Some(cut) = rect.intersect(cover) else {
        push_subtract_piece(out, len, rect);
        return;
    };
    if cut.y0 > rect.y0 {
        push_subtract_piece(
            out,
            len,
            Rect4 {
                x0: rect.x0,
                y0: rect.y0,
                x1: rect.x1,
                y1: cut.y0,
            },
        );
    }
    if rect.y1 > cut.y1 {
        push_subtract_piece(
            out,
            len,
            Rect4 {
                x0: rect.x0,
                y0: cut.y1,
                x1: rect.x1,
                y1: rect.y1,
            },
        );
    }
    if cut.x0 > rect.x0 {
        push_subtract_piece(
            out,
            len,
            Rect4 {
                x0: rect.x0,
                y0: cut.y0,
                x1: cut.x0,
                y1: cut.y1,
            },
        );
    }
    if rect.x1 > cut.x1 {
        push_subtract_piece(
            out,
            len,
            Rect4 {
                x0: cut.x1,
                y0: cut.y0,
                x1: rect.x1,
                y1: cut.y1,
            },
        );
    }
}

fn record_blended(
    raw: Rect4,
    covers: &[Rect4],
    rects: &mut BoundedList<PixelRect, MAX_PRE_CLEAR_RECTS>,
    target_size: (u32, u32),
) {
    if rects.as_slice().iter().any(|rect| rect.contains_rect4(raw)) {
        return;
    }
    // Single pass over covers: bail if any cover contains `raw`, skip
    // subtraction if none intersects `raw`, else start at the first hit.
    // Every subtracted piece stays inside `raw`, so a cover disjoint from
    // `raw` cannot intersect any piece either.
    let mut first_hit = None;
    for (idx, &cover) in covers.iter().enumerate() {
        if raw.intersects(cover) {
            if cover.contains(raw) {
                return;
            }
            if first_hit.is_none() {
                first_hit = Some(idx);
            }
        }
    }
    let Some(first_hit) = first_hit else {
        if let Some(aligned) = align_ccs_rect(raw, target_size) {
            if rects.is_empty() {
                rects.push(aligned);
                collapse_overdraw(rects, target_size);
            } else {
                push_coalesced_rect(rects, aligned, target_size);
            }
        }
        return;
    };
    let mut pieces = [raw; MAX_SUBTRACT_PIECES];
    let mut pieces_len = 1usize;
    let mut next = [raw; MAX_SUBTRACT_PIECES];
    for &cover in &covers[first_hit..] {
        if !raw.intersects(cover) {
            continue;
        }
        let mut next_len = 0usize;
        for &piece in &pieces[..pieces_len] {
            subtract_rect(piece, cover, &mut next, &mut next_len);
        }
        if next_len == 0 {
            return;
        }
        pieces[..next_len].copy_from_slice(&next[..next_len]);
        pieces_len = next_len;
    }
    for &piece in &pieces[..pieces_len] {
        if let Some(aligned) = align_ccs_rect(piece, target_size) {
            push_coalesced_rect(rects, aligned, target_size);
        }
    }
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "coordinates are floored/ceiled and clamped to [0, limit] before conversion"
)]
fn clamp_px(value: f32, limit: u32) -> u32 {
    (value.max(0.0) as u32).min(limit)
}

fn align_ccs_rect(rect: Rect4, (target_w, target_h): (u32, u32)) -> Option<PixelRect> {
    let x0 = clamp_px(rect.x0.floor(), target_w) & !7;
    let y0 = clamp_px(rect.y0.floor(), target_h) & !3;
    let x1 = (clamp_px(rect.x1.ceil(), target_w).saturating_add(7) & !7).min(target_w);
    let y1 = (clamp_px(rect.y1.ceil(), target_h).saturating_add(3) & !3).min(target_h);
    (x1 > x0 && y1 > y0).then_some(PixelRect([x0, y0, x1, y1]))
}

fn absorb_nearby(
    rects: &mut BoundedList<PixelRect, MAX_PRE_CLEAR_RECTS>,
    mut incoming: PixelRect,
) -> PixelRect {
    let mut idx = 0;
    while idx < rects.len() {
        let current = rects.as_slice()[idx];
        if incoming.near_or_overlapping(current)
            && incoming.merge_waste(current) <= MAX_COALESCE_WASTE_PX
        {
            incoming = incoming.union(rects.swap_remove(idx));
            idx = 0;
        } else {
            idx += 1;
        }
    }
    incoming
}

fn collapse_overdraw(
    rects: &mut BoundedList<PixelRect, MAX_PRE_CLEAR_RECTS>,
    target_size: (u32, u32),
) {
    let slice = rects.as_slice();
    if slice.is_empty() {
        return;
    }
    let total_area: u64 = slice.iter().map(|rect| rect.area()).sum();
    let target_area = u64::from(target_size.0) * u64::from(target_size.1);
    if total_area.saturating_mul(4) >= target_area.saturating_mul(3) {
        rects.clear();
        rects.push(PixelRect([0, 0, target_size.0, target_size.1]));
        return;
    }
    if slice.len() <= 1 {
        return;
    }
    let mut bounds = slice[0];
    for &rect in &slice[1..] {
        bounds = bounds.union(rect);
    }
    if bounds.area() <= total_area {
        rects.clear();
        rects.push(bounds);
    }
}

fn push_coalesced_rect(
    rects: &mut BoundedList<PixelRect, MAX_PRE_CLEAR_RECTS>,
    incoming: PixelRect,
    target_size: (u32, u32),
) {
    if rects.as_slice().iter().any(|rect| rect.contains(incoming)) {
        return;
    }
    // Merge nearby rects only when their union adds little dead area, so
    // L-shaped edge strips and rounded-card borders do not collapse back
    // into the covered interior.
    let incoming = absorb_nearby(rects, incoming);
    if rects.len() < MAX_PRE_CLEAR_RECTS {
        rects.push(incoming);
        collapse_overdraw(rects, target_size);
        return;
    }
    let mut best_a = 0usize;
    let mut best_b = rects.len();
    let mut best_waste = u64::MAX;
    let slice = rects.as_slice();
    let count = slice.len();
    for (a, &ra) in slice.iter().enumerate() {
        for (offset, &rb) in slice[a + 1..].iter().enumerate() {
            let waste = ra.merge_waste(rb);
            if waste < best_waste {
                best_waste = waste;
                best_a = a;
                best_b = a + 1 + offset;
            }
        }
        let waste = ra.merge_waste(incoming);
        if waste < best_waste {
            best_waste = waste;
            best_a = a;
            best_b = count;
        }
    }
    if best_b == count {
        let union = rects.swap_remove(best_a).union(incoming);
        let merged = absorb_nearby(rects, union);
        rects.push(merged);
    } else {
        let rb = rects.swap_remove(best_b);
        let ra = rects.swap_remove(best_a);
        let merged = absorb_nearby(rects, ra.union(rb));
        rects.push(merged);
        let next = absorb_nearby(rects, incoming);
        rects.push(next);
    }
    collapse_overdraw(rects, target_size);
}

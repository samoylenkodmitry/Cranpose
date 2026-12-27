// The items of one owner in a list that many owners share.
#[derive(Clone, Copy, Default)]
pub(super) struct SlabSpan {
    pub(super) start: u32,
    pub(super) len: u32,
    // How many items the owner may write here before it needs another place.
    pub(super) cap: u32,
}

impl SlabSpan {
    pub(super) fn range(self) -> std::ops::Range<usize> {
        let start = self.start as usize;
        start..start + self.len as usize
    }

    pub(super) fn write_slice<T: Copy>(&mut self, slab: &mut Vec<T>, src: &[T]) -> bool {
        let Ok(len) = u32::try_from(src.len()) else {
            return false;
        };
        if len <= self.cap {
            let start = self.start as usize;
            slab[start..start + src.len()].copy_from_slice(src);
            self.len = len;
            return true;
        }
        let Ok(start) = u32::try_from(slab.len()) else {
            return false;
        };
        slab.extend_from_slice(src);
        *self = Self {
            start,
            len,
            cap: len,
        };
        true
    }
}

// The owners of a list and where each one's items lie, in that order, while
// the list closes its gaps.
pub(super) type Order = Vec<(u32, u32)>;

// Moves the items of every owner to the front of `slab`, in the order they lie
// there, and drops what no owner names.
pub(super) fn close_gaps<Owner, T: Copy>(
    slab: &mut Vec<T>,
    owners: &mut [Owner],
    order: &mut Order,
    span: impl Fn(&mut Owner) -> &mut SlabSpan,
) {
    if slab.is_empty() {
        return;
    }
    order.clear();
    for (span, owner) in owners.iter_mut().map(&span).zip(0..) {
        if span.len == 0 {
            *span = SlabSpan::default();
        } else {
            order.push((span.start, owner));
        }
    }
    order.sort_unstable();
    let mut end = 0;
    for &(_, owner) in &*order {
        let span = span(&mut owners[owner as usize]);
        slab.copy_within(span.range(), end as usize);
        *span = SlabSpan {
            start: end,
            len: span.len,
            cap: span.len,
        };
        end += span.len;
    }
    slab.truncate(end as usize);
}

//! One sort routine for the sorts off a frame's path. Each call of a
//! standard library sort takes its own copy of the routine for its item type
//! and its comparison, 4 to 11 KB of code on an ESP32; the callers of this
//! module share one copy. A comparison costs an indirect call more.

use std::cmp::Ordering;

/// Sorts `positions`, positions in a list the caller compares, by `compare`,
/// and positions that compare equal by their own values: positions handed
/// over in ascending order keep equal items in their order, as
/// [`slice::sort_by`] does. Every caller shares one sort routine, which
/// allocates nothing.
pub fn sort_positions(positions: &mut [usize], compare: &mut dyn FnMut(usize, usize) -> Ordering) {
    positions.sort_unstable_by(|&a, &b| compare(a, b).then(a.cmp(&b)));
}

// The longest list `sort_by` sorts in place, with no list of positions.
const SORTED_IN_PLACE: usize = 20;
// The longest list `sort_by` sorts with a stack position buffer before allocating.
const STACK_POSITIONS: usize = 128;

/// Sorts `items` by `compare` and keeps equal items in their order, as
/// [`slice::sort_by`] does. Already-sorted lists return immediately; lists of
/// up to 20 items sort in place; lists of up to 128 items use a stack buffer of
/// positions; longer lists allocate `items.len()` positions.
pub fn sort_by<T>(items: &mut [T], mut compare: impl FnMut(&T, &T) -> Ordering) {
    if items.len() <= SORTED_IN_PLACE {
        insert_in_order(items, &mut compare);
        return;
    }
    if is_sorted(items, &mut compare) {
        return;
    }
    let mut stack = [0usize; STACK_POSITIONS];
    let mut heap = Vec::new();
    let order = if items.len() <= STACK_POSITIONS {
        &mut stack[..items.len()]
    } else {
        heap.resize(items.len(), 0);
        &mut heap[..]
    };
    sort_with_positions(items, order, &mut compare);
}

/// Sorts `items` by `compare` and keeps equal items in their order, reusing
/// `order` for the position scratch so steady-frame callers do not allocate.
pub fn sort_by_with_scratch<T>(
    items: &mut [T],
    order: &mut Vec<usize>,
    mut compare: impl FnMut(&T, &T) -> Ordering,
) {
    if items.len() <= SORTED_IN_PLACE {
        insert_in_order(items, &mut compare);
        return;
    }
    if is_sorted(items, &mut compare) {
        return;
    }
    order.resize(items.len(), 0);
    sort_with_positions(items, order, &mut compare);
}

fn is_sorted<T>(items: &[T], compare: &mut impl FnMut(&T, &T) -> Ordering) -> bool {
    items
        .windows(2)
        .all(|pair| compare(&pair[0], &pair[1]) != Ordering::Greater)
}

// Out of line in a page: most lists are short or in order already.
#[cfg_attr(target_arch = "wasm32", inline(never))]
fn sort_with_positions<T>(
    items: &mut [T],
    order: &mut [usize],
    compare: &mut impl FnMut(&T, &T) -> Ordering,
) {
    for (index, slot) in order.iter_mut().enumerate() {
        *slot = index;
    }
    sort_positions(order, &mut |a, b| compare(&items[a], &items[b]));
    place_in_order(items, order);
}

// Moves each item back past the items before it that compare greater.
fn insert_in_order<T>(items: &mut [T], compare: &mut impl FnMut(&T, &T) -> Ordering) {
    for end in 1..items.len() {
        let mut at = end;
        while at > 0 && compare(&items[at - 1], &items[at]) == Ordering::Greater {
            items.swap(at - 1, at);
            at -= 1;
        }
    }
}

// Moves the item at `order[place]` to `place` for every place, following
// each cycle of the order once; marks each place done in `order`.
fn place_in_order<T>(items: &mut [T], order: &mut [usize]) {
    let Some(lo) = order.iter().enumerate().position(|(i, &pos)| pos != i) else {
        return;
    };
    let hi = order
        .iter()
        .enumerate()
        .rposition(|(i, &pos)| pos != i)
        .map_or(lo, |i| i + 1);
    let sub = &order[lo..hi];
    let len = sub.len();
    if let Some(&first) = sub.first()
        && first > lo
        && first < hi
    {
        let shift = first - lo;
        if sub
            .iter()
            .enumerate()
            .all(|(k, &pos)| pos == lo + (k + shift) % len)
        {
            items[lo..hi].rotate_left(shift);
            return;
        }
    }
    for start in lo..hi {
        let mut place = start;
        loop {
            let source = order[place];
            order[place] = place;
            if source == start {
                break;
            }
            items.swap(place, source);
            place = source;
        }
    }
}

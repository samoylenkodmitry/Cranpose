//! One small sort for the short lists that wgpu orders off the frame's path.

/// Sorts `items` by `key` and keeps items of an equal key in their order, as
/// [`slice::sort_by_key`] does. Its time grows with the square of the length:
/// it serves the adapters of a machine, the formats of a surface and the
/// entries of a bind group. The library's sort takes 4 to 9 KB of code for
/// each type of item.
pub(crate) fn sort_short<T, K: Ord>(items: &mut [T], key: impl Fn(&T) -> K) {
    for end in 1..items.len() {
        let mut at = end;
        while at > 0 && key(&items[at - 1]) > key(&items[at]) {
            items.swap(at - 1, at);
            at -= 1;
        }
    }
}

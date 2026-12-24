// The room a store's arrays keep past their entries, given back at rest: an
// array that doubled to take one more record would keep room for as many
// again, so the trim gives back room past a quarter of the entries. With
// more than half of the rows free, it cuts the free rows at the end, and the
// free entries at the end of the other arrays with them, so a scene that
// shrank gives back the room of its peak; the row arrays keep room for a
// sixteenth of their rows past the cut. The item spans move together once
// free spans hold more than half of their room, and the shape chunks drop
// the shapes no item draws. The kept recordings of nodes the store no longer
// draws go, and the journal's logs give back their room. Free lists keep
// their room, which the next removals take again. A tree that replaced
// another in one update made its records past the rows of the one it
// replaced, which free only after: past REBUILT_FREE_ROWS free rows that
// no cut reaches, the store is better built anew.

use cranpose_core::collections::growth_slack::GrowthSlack;

use super::SceneStore;

// Free rows past which a store that no cut can shrink is built anew: a row
// takes about 120 bytes over the store's arrays, so these hold a quarter of
// a megabyte, more than a rebuild of the records left costs at rest.
const REBUILT_FREE_ROWS: usize = 2048;

// Returns whether more than half of the rows and `REBUILT_FREE_ROWS` stay
// free past the cut, which only a store built anew gives back.
pub(super) fn trim(store: &mut SceneStore) -> bool {
    if 2 * store.free_rows.len() > store.tree.len() && cut_free_rows(store) {
        cut_free_tails(store);
    }
    if 2 * store.free_rows.len() > store.tree.len() && store.free_rows.len() > REBUILT_FREE_ROWS {
        return true;
    }
    store
        .items
        .pack(store.tree.iter_mut().map(|row| &mut row.items));
    let max_items = store
        .tree
        .iter()
        .map(|row| row.items.len())
        .max()
        .unwrap_or(0);
    store
        .lists
        .shrink_to(max_items, store.owned_leaves.max_span_len());
    #[cfg(feature = "window-damage")]
    store
        .marks
        .pool
        .pack(store.warm.iter_mut().map(|row| &mut row.own_marks));
    store.trim_shapes();
    store.owned_leaves.trim();
    let records = &store.node_records;
    store.recordings.trim(|node| records.is_live(node));
    store.journal.trim();
    store.tree.trim_growth_slack();
    store.geo.trim_growth_slack();
    store.warm.trim_growth_slack();
    if store.rare_content_offsets.is_empty() {
        store.rare_content_offsets.shrink_to_fit();
    }
    store.generations.trim_growth_slack();
    store.node_records.trim_growth_slack();
    store.facts.trim_growth_slack();
    store.items.trim_growth_slack();
    #[cfg(feature = "window-damage")]
    store.marks.pool.trim_growth_slack();
    store.props.trim_growth_slack();
    store.graphics_layers.trim_growth_slack();
    store.transforms.trim_growth_slack();
    store.sides.trim_growth_slack();
    store.draws.trim_growth_slack();
    store.texts.trim_growth_slack();
    store.runs.trim_growth_slack();
    store.shape_runs.trim_growth_slack();
    false
}

// Cuts the free entries at the end of the arrays the records of the cut
// rows held entries of.
fn cut_free_tails(store: &mut SceneStore) {
    store.props.cut_free_tail();
    store.graphics_layers.cut_free_tail();
    store.transforms.cut_free_tail();
    store.sides.cut_free_tail();
    store.draws.cut_free_tail();
    store.texts.cut_free_tail();
    store.runs.cut_free_tail();
    store.shape_runs.cut_free_tail();
}

// Cuts the free rows at the end of the row arrays. The free list is sorted
// once, so its tail holds the rows to cut; then it is turned, so new records
// take the lowest rows first and leave the end free for the next cut. A row
// made past the cut starts at a generation past those of the rows cut.
fn cut_free_rows(store: &mut SceneStore) -> bool {
    let rows = store.tree.len();
    let mut keep = rows;
    store.free_rows.sort_unstable();
    while store
        .free_rows
        .last()
        .is_some_and(|&row| row as usize + 1 == keep)
    {
        store.free_rows.pop();
        keep -= 1;
    }
    store.free_rows.reverse();
    if keep == rows {
        return false;
    }
    if let Some(&last) = store.generations[keep..].iter().max() {
        store.generation_floor = store.generation_floor.max(last);
    }
    store.free_rows.trim_growth_slack();
    cut_rows(&mut store.tree, keep);
    cut_rows(&mut store.geo, keep);
    cut_rows(&mut store.warm, keep);
    cut_rows(&mut store.generations, keep);
    store.facts.cut_rows(keep);
    store.owned_leaves.cut_rows(keep);
    true
}

// Cuts a row array to `keep` rows with room for a sixteenth of them more,
// half the room that a trim leaves: a scene that shrank holds about the heap
// of a scene built for the rows left, whose arrays fit their rows, and a
// scene that grows by a little past the cut moves no row array.
pub(super) fn cut_rows<T>(rows: &mut Vec<T>, keep: usize) {
    rows.truncate(keep);
    rows.shrink_to(keep + keep / 16);
}

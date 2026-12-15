use cranpose_ui_graphics::shared_sort;

// Keys with ties and orders that put items through cycles of every length,
// from a fixed generator, so a run is the same each time.
fn keys(count: usize, seed: u32) -> Vec<(u32, usize)> {
    let mut state = seed;
    (0..count)
        .map(|position| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            ((state >> 24) % 7, position)
        })
        .collect()
}

#[test]
fn shared_sort_matches_the_standard_stable_sort() {
    for count in [0, 1, 2, 3, 17, 20, 21, 64, 128, 129, 1500] {
        for seed in 0..4 {
            let mut shared = keys(count, seed);
            let mut standard = shared.clone();
            shared_sort::sort_by(&mut shared, |a, b| a.0.cmp(&b.0));
            standard.sort_by_key(|&(key, _)| key);
            assert_eq!(shared, standard, "{count} items, seed {seed}");
        }
    }
}

#[test]
fn sorted_positions_keep_ties_in_order() {
    let items = keys(1500, 9);
    let mut positions: Vec<usize> = (0..items.len()).collect();
    shared_sort::sort_positions(&mut positions, &mut |a, b| items[b].0.cmp(&items[a].0));
    let sorted: Vec<_> = positions.iter().map(|&position| items[position]).collect();
    let mut standard = items;
    standard.sort_by_key(|&(key, _)| std::cmp::Reverse(key));
    assert_eq!(sorted, standard);
}

#[test]
fn sort_by_with_scratch_matches_the_standard_stable_sort() {
    let mut scratch = Vec::new();
    for count in [0, 1, 20, 21, 64, 128, 129, 400] {
        for seed in 0..3 {
            let mut shared = keys(count, seed);
            let mut standard = shared.clone();
            shared_sort::sort_by_with_scratch(&mut shared, &mut scratch, |a, b| a.0.cmp(&b.0));
            standard.sort_by_key(|&(key, _)| key);
            assert_eq!(shared, standard, "{count} items, seed {seed}");
        }
    }
}

#[test]
fn shared_sort_handles_full_and_subslice_rotations() {
    let mut scratch = Vec::new();
    for len in [21usize, 25, 65, 140] {
        let base: Vec<(usize, usize)> = (0..len).map(|i| (i / 2, i)).collect();
        for (lo, hi, shift) in [
            (0, len, 1),
            (0, len, len - 1),
            (0, len, len / 3),
            (3, len - 2, 1),
            (3, len - 2, (len - 5) - 1),
        ] {
            let mut input = base.clone();
            input[lo..hi].rotate_right(shift);
            let mut expected = input.clone();
            expected.sort_by_key(|&(key, _)| key);

            let mut by_slice = input.clone();
            shared_sort::sort_by(&mut by_slice, |a, b| a.0.cmp(&b.0));
            assert_eq!(
                by_slice, expected,
                "sort_by rotation len={len} slice={lo}..{hi} shift={shift}"
            );

            let mut by_scratch = input;
            shared_sort::sort_by_with_scratch(&mut by_scratch, &mut scratch, |a, b| a.0.cmp(&b.0));
            assert_eq!(
                by_scratch, expected,
                "sort_by_with_scratch rotation len={len} slice={lo}..{hi} shift={shift}"
            );
        }
    }
}

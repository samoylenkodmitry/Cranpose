use std::thread;

use cranpose_core::collections::map::HashMap;

fn iteration_order(map: &HashMap<u32, ()>) -> Vec<u32> {
    map.keys().copied().collect()
}

fn filled_map() -> HashMap<u32, ()> {
    (0..256).map(|key| (key, ())).collect()
}

fn first_maps_of_a_new_thread() -> (Vec<u32>, Vec<u32>) {
    thread::spawn(|| {
        let first = filled_map();
        let second = filled_map();
        (iteration_order(&first), iteration_order(&second))
    })
    .join()
    .expect("the thread that fills the maps panicked")
}

#[test]
fn threads_that_create_maps_alike_hash_them_alike() {
    assert_eq!(first_maps_of_a_new_thread(), first_maps_of_a_new_thread());
}

#[test]
fn each_map_of_a_thread_hashes_with_its_own_seed() {
    let (first, second) = first_maps_of_a_new_thread();
    assert_ne!(first, second);
}

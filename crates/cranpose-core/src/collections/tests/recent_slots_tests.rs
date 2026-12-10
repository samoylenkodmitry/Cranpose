use super::*;

#[test]
fn a_clear_forgets_every_entry_put_since_the_clear_before() {
    let mut slots = RecentSlots::<u32, u32>::new();
    slots.put(3, 3, 30);
    slots.clear();
    for key in [5, 69, 63] {
        slots.put(key, key, key * 10);
    }
    slots.clear();
    for key in [3, 5, 69, 63] {
        assert_eq!(slots.get(key, &key), None, "key {key} outlived the clear");
    }
}

#[test]
fn a_key_put_in_a_taken_slot_pushes_the_entry_there_out() {
    let mut slots = RecentSlots::<u32, u32>::new();
    slots.put(1, 1, 10);
    slots.put(65, 65, 650);
    assert_eq!(slots.get(1, &1), None);
    assert_eq!(slots.get(65, &65), Some(650));
}

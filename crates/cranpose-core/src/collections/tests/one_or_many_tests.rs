use super::OneOrMany;

#[test]
fn inline_single_item_spills_on_second_push_and_preserves_order() {
    let mut seq = OneOrMany::new();
    assert!(seq.is_empty());

    seq.reserve_exact(1);
    seq.push(10);
    assert_eq!(seq.as_slice(), &[10]);

    seq.push(20);
    assert_eq!(seq.as_slice(), &[10, 20]);

    seq.push(30);
    assert_eq!(seq.into_iter().collect::<Vec<_>>(), vec![10, 20, 30]);
}

#[test]
fn truncate_and_split_off_preserve_equality_across_storage() {
    let mut inline = OneOrMany::new();
    inline.push(1);

    let mut spilled = OneOrMany::new();
    spilled.push(1);
    spilled.push(2);
    let mut dropped = Vec::new();
    spilled.truncate_with(1, |item| dropped.push(item));
    assert_eq!(dropped, vec![2]);
    assert_eq!(spilled, inline);

    dropped.clear();
    inline.truncate_with(0, |item| dropped.push(item));
    assert_eq!(dropped, vec![1]);
    assert!(inline.is_empty());

    spilled.truncate_with(0, |_| {});
    assert!(spilled.is_empty());
    assert_eq!(spilled, inline);

    let mut one = OneOrMany::new();
    one.push(7);
    assert!(one.split_off_vec(1).is_empty());
    assert_eq!(one.as_slice(), &[7]);
    assert_eq!(one.split_off_vec(0), vec![7]);
    assert!(one.is_empty());

    let mut many = OneOrMany::new();
    many.reserve_exact(3);
    many.push(4);
    many.push(5);
    many.push(6);
    assert_eq!(many.split_off_vec(1), vec![5, 6]);
    assert_eq!(many.as_slice(), &[4]);
}

#[test]
fn insert_extend_clear_and_shrink_preserve_order_and_inline_round_trip() {
    let mut seq = OneOrMany::new();
    seq.insert(0, 2);
    assert_eq!(seq.as_slice(), &[2]);
    assert_eq!(seq.heap_capacity(), 0);

    seq.insert(0, 1);
    assert_eq!(seq.as_slice(), &[1, 2]);
    seq.insert(2, 4);
    seq.insert(2, 3);
    assert_eq!(seq.as_slice(), &[1, 2, 3, 4]);

    seq.clear();
    assert!(seq.is_empty());
    seq.shrink_to_fit();
    assert_eq!(seq.heap_capacity(), 0);

    seq.extend([10]);
    assert_eq!(seq.as_slice(), &[10]);
    assert_eq!(seq.heap_capacity(), 0);

    seq.extend([20, 30]);
    assert_eq!(seq.as_slice(), &[10, 20, 30]);
    seq.truncate_with(1, |_| {});
    seq.shrink_to_fit();
    assert_eq!(seq.as_slice(), &[10]);
    assert_eq!(seq.heap_capacity(), 0);
}

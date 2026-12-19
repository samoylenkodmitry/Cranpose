use std::sync::Arc;

use super::Pending;

#[test]
fn a_take_with_nothing_waiting_leaves_the_taken_value_alone() {
    let pending = Pending::new(Vec::<u32>::new());
    let mut taken = vec![7];
    assert!(!pending.take_into(&mut taken));
    assert_eq!(taken, [7]);

    pending.update(|value| value.push(1));
    taken.clear();
    assert!(pending.take_into(&mut taken));
    assert_eq!(taken, [1]);
    taken.clear();
    assert!(!pending.take_into(&mut taken), "a value is taken once");
}

#[test]
fn every_change_another_thread_makes_reaches_the_loop_once() {
    const COUNT: u32 = 20_000;
    let pending = Arc::new(Pending::new(Vec::<u32>::new()));
    let producer = {
        let pending = Arc::clone(&pending);
        std::thread::spawn(move || {
            for item in 0..COUNT {
                pending.update(|value| value.push(item));
            }
        })
    };
    let mut seen = Vec::new();
    let mut taken = Vec::new();
    while !producer.is_finished() {
        if pending.take_into(&mut taken) {
            seen.append(&mut taken);
        }
    }
    producer.join().expect("the producer finishes");
    if pending.take_into(&mut taken) {
        seen.append(&mut taken);
    }
    assert_eq!(seen, (0..COUNT).collect::<Vec<_>>());
}

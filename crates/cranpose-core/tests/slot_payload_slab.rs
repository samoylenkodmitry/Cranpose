use std::{cell::Cell, rc::Rc};

use cranpose_core::{
    Composition, Key, MemoryApplier, location_key, movable, remember, with_current_composer,
};

struct TrackedPayload {
    tag: u32,
    drops: Rc<Cell<usize>>,
}

impl Drop for TrackedPayload {
    fn drop(&mut self) {
        self.drops.set(self.drops.get() + 1);
    }
}

struct SlabProbe {
    drops: Rc<Cell<usize>>,
    sum: Rc<Cell<u64>>,
    moved: Rc<Cell<u32>>,
}

impl SlabProbe {
    fn new() -> Self {
        Self {
            drops: Rc::new(Cell::new(0)),
            sum: Rc::new(Cell::new(0)),
            moved: Rc::new(Cell::new(0)),
        }
    }

    fn render(
        &self,
        composition: &mut Composition<MemoryApplier>,
        root_key: Key,
        count: usize,
        in_second: bool,
    ) {
        let drops = Rc::clone(&self.drops);
        let sum_out = Rc::clone(&self.sum);
        let moved_out = Rc::clone(&self.moved);
        composition
            .render(root_key, move || {
                sum_out.set(compose_counted_items(count, &drops));
                compose_movable_item(in_second, &drops, &moved_out);
            })
            .expect("composition render should succeed");
    }
}

fn compose_counted_items(count: usize, drops: &Rc<Cell<usize>>) -> u64 {
    let mut total = 0u64;
    with_current_composer(|composer| {
        for idx in 0..count {
            composer.with_group(Key(idx as u64 + 10_000), |_| {
                let plain = remember(|| idx as u64 + 1);
                let tracked = remember(|| TrackedPayload {
                    tag: u32::try_from(idx).unwrap_or(0),
                    drops: Rc::clone(drops),
                });
                total += plain.with(|v| *v) + u64::from(tracked.with(|p| p.tag));
            });
        }
    });
    total
}

fn compose_movable_item(in_second: bool, drops: &Rc<Cell<usize>>, moved_out: &Rc<Cell<u32>>) {
    let emit_moved = || {
        movable("slab-moved-subtree", || {
            let tracked = remember(|| TrackedPayload {
                tag: 77,
                drops: Rc::clone(drops),
            });
            let plain = remember(|| 1234u64);
            moved_out.set(tracked.with(|p| p.tag) + u32::from(plain.with(|v| *v == 1234)));
        });
    };
    if !in_second {
        emit_moved();
    } else {
        with_current_composer(|composer| {
            composer.with_group(Key(999_999), |_| emit_moved());
        });
    }
}

fn expected_sum(count: u64) -> u64 {
    (0..count).map(|i| (i + 1) + i).sum()
}

#[test]
fn remembered_payloads_grow_past_chunks_move_and_drop_once() {
    let probe = SlabProbe::new();
    let root_key = location_key(file!(), line!(), column!());
    let mut composition = Composition::new(MemoryApplier::new());

    probe.render(&mut composition, root_key, 300, false);
    assert_eq!(
        probe.sum.get(),
        expected_sum(300),
        "all 300 slab-backed payloads should read their initial values"
    );
    assert_eq!(probe.moved.get(), 78, "movable payload should initialize");
    assert_eq!(probe.drops.get(), 0, "no live payloads should be dropped");

    probe.render(&mut composition, root_key, 300, true);
    assert_eq!(probe.moved.get(), 78, "moved payload should stay intact");
    assert_eq!(probe.drops.get(), 0, "moving must not drop live payloads");

    probe.render(&mut composition, root_key, 10, true);
    assert_eq!(probe.sum.get(), expected_sum(10), "10 items stay intact");
    assert_eq!(probe.drops.get(), 290, "290 removed payloads must drop");

    probe.render(&mut composition, root_key, 300, true);
    assert_eq!(
        probe.sum.get(),
        expected_sum(300),
        "regrown slab-backed payloads should initialize cleanly"
    );

    drop(composition);
    assert_eq!(
        probe.drops.get(),
        290 + 301,
        "dropping the composition must drop every remaining tracked payload"
    );
}

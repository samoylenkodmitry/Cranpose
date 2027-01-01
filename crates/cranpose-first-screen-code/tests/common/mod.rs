#![allow(dead_code, reason = "each test binary uses a part of the support")]

// Runs a module, its marked copy, the module with its branches moved and the
// module with its functions in another order.

use cranpose_first_screen_code::{
    MARKS_EXPORT, Moved, mark_blocks, move_branches, order_functions,
};
use tinywasm::{HostFunction, Imports, ModuleInstance, Store, parse_bytes};

pub(crate) type Input = (i32, i32);

// What `run` gives back, or the reason of its trap, with the module's memory
// after it.
#[derive(Debug, PartialEq)]
pub(crate) struct Outcome {
    result: Result<i64, String>,
    memory: Vec<u8>,
}

struct Page {
    store: Store,
    instance: ModuleInstance,
}

impl Page {
    fn start(wasm: &[u8]) -> Self {
        let module = parse_bytes(wasm).expect("a valid module");
        let mut store = Store::default();
        let mut host = Imports::new();
        host.define(
            "host",
            "twice",
            HostFunction::from(|_, a: i32| Ok(a.wrapping_mul(2))),
        );
        let instance = ModuleInstance::instantiate(&mut store, &module, Some(&host));
        let instance = instance.expect("it starts");
        Self { store, instance }
    }

    fn run(&mut self, input: Input) -> Outcome {
        let run = self
            .instance
            .func::<Input, i64>(&self.store, "run")
            .expect("`run`");
        let result = run
            .call(&mut self.store, input)
            .map_err(|error| error.to_string());
        let memory = self.instance.memory("memory").map_or_else(
            |_| Vec::new(),
            |memory| {
                memory
                    .read_vec(&self.store, 0, 64)
                    .expect("the memory's start")
            },
        );
        Outcome { result, memory }
    }
}

// The marks that `recorded` leaves in the marked copy of `wasm`.
pub(crate) fn marks(wasm: &[u8], recorded: &[Input]) -> Vec<u8> {
    let mut page = Page::start(&mark_blocks(wasm).expect("a marked copy"));
    for &input in recorded {
        page.run(input);
    }
    let marks = page.instance.memory(MARKS_EXPORT).expect("the marks");
    let size = marks.len(&page.store).expect("their size");
    marks.read_vec(&page.store, 0, size).expect("their bytes")
}

// Moves the branches of `wasm` that the runs of `recorded` leave out and
// compares both modules on a grid of inputs.
pub(crate) fn moved(wasm: &[u8], recorded: &[Input]) -> Moved {
    let marks = marks(wasm, recorded);
    let moved = move_branches(wasm, &marks).expect("the branches move");
    assert_eq!(
        moved.wasm,
        move_branches(wasm, &marks).expect("again").wasm,
        "the same input gives the same bytes"
    );
    does_the_same(wasm, &moved.wasm);
    moved
}

// Puts the functions of `wasm` into their order and compares both modules on
// a grid of inputs.
pub(crate) fn ordered(wasm: &[u8]) -> Vec<u8> {
    let ordered = order_functions(wasm).expect("the functions move");
    assert_eq!(
        ordered,
        order_functions(wasm).expect("again"),
        "the same input gives the same bytes"
    );
    does_the_same(wasm, &ordered);
    ordered
}

fn does_the_same(wasm: &[u8], written: &[u8]) {
    let (mut before, mut after) = (Page::start(wasm), Page::start(written));
    for input in (-1..=5).flat_map(|a| (0..=2).map(move |b| (a, b))) {
        assert_eq!(before.run(input), after.run(input), "input {input:?}");
    }
}
